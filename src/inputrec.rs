//! Mission 105: input recording file (host side) and the replay script parser.
//!
//! Wii: create `SD:/wiiflash/m105-inputrec.txt` (any content) to record the NEXT game started; the recording is
//! written to the one file `SD:/wiiflash/m105-input.log` (overwritten at each game start, at most `MAX_FILE` bytes),
//! appended every `FLUSH_SECS` seconds and when the game closes. Off by default. The player-side hooks are
//! `ruffle_core::wiiflash_inputlog` (one relaxed atomic load each when off).
//! PC harness: `WIIFLASH_INPUTREC=<file>` records the same format; `WIIFLASH_REPLAY=<file>` replays one.
use ruffle_core::wiiflash_inputlog as il;
use std::io::Write;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

pub const SWITCH: &str = "sd:/wiiflash/m105-inputrec.txt";
pub const LOG: &str = "sd:/wiiflash/m105-input.log";
/// File bound: the recording stops (and says so) when the file would grow past it.
pub const MAX_FILE: u64 = 4 * 1024 * 1024;
pub const FLUSH_SECS: u64 = 4;
pub const FORMAT: &str = "SWFii-inputrec 1";

/// Mission 106: write at most this many bytes per main loop (the rest goes out in the next loops).
pub const CHUNK: usize = 4096;
/// Mission 106: off (m106-off.txt / m106-rec-off.txt) = the M105 writer (one write per FLUSH_SECS, no fsync).
pub static M106_REC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 107 (m107-rec-off.txt): the header is written and fsynced at once by `start` (the game is still loading),
/// so the file's first cluster allocation (FatFs searches the FAT for a free cluster: the first search after mount can
/// read much of the FAT; export_3's worst write was 144 ms) and its directory entry happen before play. Later
/// clusters are found from FatFs's last allocated cluster onwards.
pub static M107_REC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub struct InputRec {
    file: Option<std::fs::File>,
    path: String,
    written: u64,
    next_flush: Instant,
    /// Mission 106: text taken from the recorder and not yet written (a new take happens only when everything taken
    /// before is written, so this holds at most one take: bounded by `wiiflash_inputlog::MAX_PENDING` + a marker).
    out: Vec<u8>,
    pos: usize,
    need_sync: bool,
    /// Bytes written when the last fsync finished, and the file size `stat` reported right after it.
    pub synced: u64,
    pub sd_size: Option<u64>,
    pub syncs: u32,
    pub worst_sync_us: u32,
    pub flushes: u32,
    pub worst_flush_us: u32,
    pub total_flush_us: u64,
    pub truncated: bool,
    pub error: Option<String>,
    /// Mission 107: microseconds of the header write + fsync done by `start` (None: not done, M107 off)
    pub start_us: Option<u32>,
}

impl InputRec {
    /// Starts recording to `path` (truncates it). `header` fields: swf name, stage size, fps, start UTC, ...
    pub fn start(path: &str, header: &str) -> Result<Self, String> {
        let file = std::fs::File::create(path).map_err(|e| format!("cannot create {path}: {e}"))?;
        if let Ok(mut s) = SAVES_SEEN.lock() {
            s.clear(); // Mission 107: a new recording records every save it reads again
        }
        il::start(&format!("{FORMAT} {header}"));
        let mut r = Self { file: Some(file), path: path.into(), written: 0, next_flush: Instant::now() + Duration::from_secs(FLUSH_SECS),
            out: Vec::new(), pos: 0, need_sync: false, synced: 0, sd_size: None, syncs: 0, worst_sync_us: 0,
            flushes: 0, worst_flush_us: 0, total_flush_us: 0, truncated: false, error: None, start_us: None };
        if M106_REC.load(Relaxed) && M107_REC.load(Relaxed) {
            // Mission 107: header out now, while the game loads (not counted in the in-game write/fsync figures)
            let t = Instant::now();
            r.flush();
            r.start_us = Some(t.elapsed().as_micros().min(u32::MAX as u128) as u32);
            (r.syncs, r.worst_sync_us, r.flushes, r.worst_flush_us, r.total_flush_us) = (0, 0, 0, 0, 0);
        }
        Ok(r)
    }

    /// The host's direct `run_frame` (its first update), which `Player::tick` does not record.
    pub fn direct_frame() {
        il::line(|b| b.push('F'));
    }

    /// Call once per main-loop iteration. Mission 106: at most ONE bounded step per call: write up to CHUNK bytes of
    /// the taken text, or (once it is all written) fsync + stat, or (every FLUSH_SECS) take the new text and write its
    /// first CHUNK. M106 off: the M105 writer (everything every FLUSH_SECS in one write, no fsync).
    pub fn poll(&mut self, now: Instant) {
        if !M106_REC.load(Relaxed) {
            if now >= self.next_flush {
                self.next_flush = now + Duration::from_secs(FLUSH_SECS);
                self.flush();
            }
            return;
        }
        if self.file.is_none() {
            return;
        }
        let t = Instant::now();
        if self.pos < self.out.len() {
            self.write_some(CHUNK);
        } else if self.need_sync {
            self.sync();
        } else if now >= self.next_flush {
            self.next_flush = now + Duration::from_secs(FLUSH_SECS);
            self.take_text();
            if self.pos < self.out.len() {
                self.write_some(CHUNK);
            }
        } else {
            return;
        }
        self.count(t);
    }

    fn count(&mut self, t: Instant) {
        let us = t.elapsed().as_micros() as u32;
        self.flushes += 1;
        self.worst_flush_us = self.worst_flush_us.max(us);
        self.total_flush_us += us as u64;
    }

    /// Moves the recorder's pending text into `out`, cut to whole lines at the file bound (then recording stops).
    fn take_text(&mut self) {
        if self.truncated {
            let _ = il::take();
            return;
        }
        let mut bytes = il::take().into_bytes();
        let queued = self.written + (self.out.len() - self.pos) as u64;
        if queued + bytes.len() as u64 > MAX_FILE {
            let room = MAX_FILE.saturating_sub(queued + 32) as usize;
            let cut = bytes[..room.min(bytes.len())].iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1);
            bytes.truncate(cut);
            bytes.extend_from_slice(b"X file limit\n");
            self.truncated = true;
            il::stop();
        }
        if self.pos >= self.out.len() {
            self.out = bytes;
            self.pos = 0;
        } else {
            self.out.extend_from_slice(&bytes);
        }
    }

    fn write_some(&mut self, max: usize) {
        let Some(f) = self.file.as_mut() else { return };
        let end = (self.pos + max).min(self.out.len());
        match f.write_all(&self.out[self.pos..end]) {
            Ok(()) => {
                self.written += (end - self.pos) as u64;
                self.pos = end;
                if self.pos >= self.out.len() {
                    self.out = Vec::new();
                    self.pos = 0;
                    self.need_sync = true;
                }
            }
            Err(e) => self.fail(format!("write {}: {e}", self.path)),
        }
    }

    /// fsync. On the Wii (libfat 2.1 = FatFs + dvm cache) `write` only reaches FatFs f_write, which leaves the file
    /// size in the directory entry (and the dvm write-back cache) unwritten until f_sync/f_close; fsync ->
    /// _FAT_fsync_r -> f_sync writes the entry and flushes the cache (notes/M106_O1_INPUTREC.txt). Then stat reads
    /// the size back from the card's directory entry.
    fn sync(&mut self) {
        let Some(f) = self.file.as_mut() else { return };
        let t = Instant::now();
        let r = f.sync_all();
        self.need_sync = false;
        if let Err(e) = r {
            return self.fail(format!("fsync {}: {e}", self.path));
        }
        self.synced = self.written;
        self.sd_size = std::fs::metadata(&self.path).ok().map(|m| m.len());
        self.syncs += 1;
        self.worst_sync_us = self.worst_sync_us.max(t.elapsed().as_micros() as u32);
    }

    fn fail(&mut self, e: String) {
        self.error = Some(e);
        il::stop();
        self.file = None;
        self.out = Vec::new();
        self.pos = 0;
    }

    /// Writes everything pending now (the M105 writer when M106 is off; with M106 also fsync + stat).
    pub fn flush(&mut self) {
        let t = Instant::now();
        if M106_REC.load(Relaxed) {
            self.take_text();
            let n = self.out.len() - self.pos;
            if n > 0 {
                self.write_some(n);
            }
            if self.need_sync {
                self.sync();
            }
        } else {
            let text = il::take();
            if text.is_empty() {
                return;
            }
            let Some(f) = self.file.as_mut() else { return };
            let mut bytes = text.as_bytes();
            if self.written + bytes.len() as u64 > MAX_FILE {
                // keep only whole lines up to the bound, then stop recording
                let room = MAX_FILE.saturating_sub(self.written + 32) as usize;
                let cut = bytes[..room.min(bytes.len())].iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1);
                bytes = &bytes[..cut];
                self.truncated = true;
                il::stop();
            }
            let r = f.write_all(bytes).and_then(|_| if self.truncated { f.write_all(b"X file limit\n") } else { Ok(()) })
                .and_then(|_| f.flush());
            if let Err(e) = r {
                self.error = Some(format!("write {}: {e}", self.path));
                il::stop();
                self.file = None;
            }
            self.written += bytes.len() as u64;
        }
        self.count(t);
    }

    /// Stops and writes the rest (also on drop).
    pub fn finish(&mut self) {
        if self.file.is_some() {
            let overflow = il::OVERFLOW.load(Relaxed);
            il::stop();
            self.flush();
            if overflow {
                if let Some(f) = self.file.as_mut() {
                    let _ = f.write_all(b"X buffer overflow\n").and_then(|_| f.flush());
                    if M106_REC.load(Relaxed) {
                        self.written += 18;
                        self.sync();
                    }
                }
            }
            self.file = None;
        }
    }

    /// One status line (Measure Gameplay / Record Performance).
    pub fn status(&self) -> String {
        let state = if self.error.is_some() { "write error" } else if self.truncated { "stopped at 4 MiB" }
            else if il::OVERFLOW.load(Relaxed) { "stopped: buffer overflow" } else if il::on() { "recording" } else { "finished" };
        let sd = if !M106_REC.load(Relaxed) { " (M106 writer off)".to_string() } else {
            match self.sd_size {
                None => "; size on SD not checked yet".to_string(),
                Some(n) => format!("; size on SD {} KiB ({})", (n + 1023) / 1024,
                    if n == self.synced { "matches bytes written".to_string() } else { format!("DOES NOT MATCH bytes written {}", self.synced) }),
            }
        };
        let pre = self.start_us.map(|us| format!("; header + first cluster at game start {:.1} ms", us as f64 / 1000.0)).unwrap_or_default();
        format!("Input recording: {state}; {} lines, {} KiB written to {}; {} writes, worst {:.1} ms, total {:.1} ms; {} fsyncs, worst {:.1} ms{sd}{pre}{}",
            il::LINES.load(Relaxed), (self.written + 1023) / 1024, self.path, self.flushes,
            self.worst_flush_us as f64 / 1000.0, self.total_flush_us as f64 / 1000.0, self.syncs, self.worst_sync_us as f64 / 1000.0,
            self.error.as_ref().map(|e| format!(" ({e})")).unwrap_or_default())
    }
}

impl Drop for InputRec {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Every key the Wii host can produce (USB keyboard codes with each modifier state; the controller mappings use the
/// same table), for decoding `kd`/`ku` lines.
pub fn key_table() -> Vec<ruffle_core::events::KeyDescriptor> {
    use crate::keyboard as k;
    let mut v: Vec<ruffle_core::events::KeyDescriptor> = Vec::new();
    for code in 0..=255u8 {
        for mods in [0, k::SHIFT, k::CAPS, k::NUMLOCK, k::SHIFT | k::NUMLOCK, k::SHIFT | k::CAPS, k::ALT] {
            if let Some(d) = k::descriptor(code, 0, mods) {
                if !v.contains(&d) { v.push(d); }
            }
        }
    }
    v
}

/// One replay step.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// `Player::tick(dt)` running exactly `frames` frames with getTimer at `timer` ms.
    Tick { dt: f64, timer: u32, frames: u32 },
    /// Direct run_frame.
    Frame,
    MouseInStage(bool),
    /// An `E` line body.
    Event(String),
}

#[derive(Debug, Default)]
pub struct Script {
    pub header: String,
    pub steps: Vec<Step>,
    pub seed: Option<u32>,
    pub caps: Vec<u32>,
    /// Lines that are not part of the format (reported, never replayed).
    pub bad_lines: usize,
    /// The recording ended early (file limit / overflow); a truncated last line is dropped.
    pub ended: Option<String>,
    /// Mission 107: saved data (SharedObject) the game read while recording: (storage key, Some(bytes) or None when no
    /// save existed). The replay writes these into its own saves folder before the player starts.
    pub saves: Vec<(String, Option<Vec<u8>>)>,
}

/// Mission 107: storage keys already recorded in this recording (cleared by `InputRec::start`; at most 64).
pub(crate) static SAVES_SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Mission 107: largest save recorded (bigger ones are recorded as "too large" and must be supplied by hand).
pub const MAX_SAVE: usize = 64 * 1024;

/// Mission 107: an `O <key> <hex>|-|! <len>` line for the first read of each storage key while recording (keys are
/// percent-escaped for spaces, '%' and control characters). Called by the storage backend.
pub fn note_save_read(key: &str, value: Option<&[u8]>) {
    if !il::on() || !M107_REC.load(Relaxed) {
        return;
    }
    let Ok(mut seen) = SAVES_SEEN.lock() else { return };
    if seen.iter().any(|k| k == key) || seen.len() >= 64 {
        return;
    }
    seen.push(key.to_string());
    let esc: String = key.chars().map(|c| if c == ' ' || c == '%' || c.is_control() { format!("%{:02X}", c as u32 & 0xff) } else { c.to_string() }).collect();
    il::line(|b| {
        use std::fmt::Write;
        let _ = write!(b, "O {esc} ");
        match value {
            None => b.push('-'),
            Some(v) if v.len() > MAX_SAVE => { let _ = write!(b, "! {}", v.len()); }
            Some(v) => for x in v { let _ = write!(b, "{x:02x}"); },
        }
    });
}

fn unescape(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '%' {
            let h: String = it.by_ref().take(2).collect();
            o.push(u8::from_str_radix(&h, 16).map_or('?', |b| b as char));
        } else {
            o.push(c);
        }
    }
    o
}

pub fn parse(text: &str) -> Result<Script, String> {
    let mut lines = text.split('\n');
    let header = lines.next().unwrap_or_default();
    let Some(rest) = header.strip_prefix(FORMAT) else { return Err(format!("not a {FORMAT} file")) };
    let mut s = Script { header: rest.trim().to_string(), ..Default::default() };
    let complete = text.ends_with('\n');
    let all: Vec<&str> = lines.collect();
    let n = all.len();
    for (i, l) in all.into_iter().enumerate() {
        if l.is_empty() {
            continue;
        }
        if i + 1 == n && !complete {
            s.ended.get_or_insert_with(|| "truncated last line dropped".into());
            break;
        }
        let (k, v) = l.split_once(' ').unwrap_or((l, ""));
        let mut ok = true;
        match k {
            "T" => {
                let f: Vec<&str> = v.split(' ').collect();
                match (f.first().and_then(|x| x.parse().ok()), f.get(1).and_then(|x| x.parse().ok()), f.get(2).and_then(|x| x.parse().ok())) {
                    (Some(dt), Some(timer), Some(frames)) if f.len() == 3 => s.steps.push(Step::Tick { dt, timer, frames }),
                    _ => ok = false,
                }
            }
            "F" if v.is_empty() => s.steps.push(Step::Frame),
            "I" => match v { "0" => s.steps.push(Step::MouseInStage(false)), "1" => s.steps.push(Step::MouseInStage(true)), _ => ok = false },
            "S" => match v.parse() { Ok(x) if s.seed.is_none() => s.seed = Some(x), Ok(_) => {}, Err(_) => ok = false },
            "P" => match v.parse() { Ok(x) => s.caps.push(x), Err(_) => ok = false },
            "E" => s.steps.push(Step::Event(v.to_string())),
            "X" => { s.ended = Some(v.to_string()); }
            "O" => {
                let (key, val) = v.split_once(' ').unwrap_or((v, ""));
                let bytes = if val == "-" { Some(None) } else if val.len() % 2 == 0 && !val.starts_with('!') {
                    (0..val.len()).step_by(2).map(|i| u8::from_str_radix(&val[i..i + 2], 16).ok()).collect::<Option<Vec<u8>>>().map(Some)
                } else { None };
                match bytes { Some(b) => s.saves.push((unescape(key), b)), None => ok = false }
            }
            _ => ok = false,
        }
        if !ok {
            s.bad_lines += 1;
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    struct Restore107;
    impl Drop for Restore107 {
        fn drop(&mut self) {
            super::M107_REC.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Mission 107: save reads are recorded once per key (escaped key, hex bytes, '-' for no save, '!' too large)
    /// and parse back to the same keys and bytes.
    #[test]
    fn m107_save_reads_round_trip() {
        use super::*;
        let _g = REC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("m107-saves-test-{}", std::process::id()));
        let _ = std::fs::create_dir(&dir);
        let p = dir.join("rec.log");
        let mut r = InputRec::start(p.to_str().unwrap(), "h").unwrap();
        let big = vec![7u8; MAX_SAVE + 1];
        note_save_read("localhost/sd/wiiflash/games/a b%.swf/save", Some(&[0, 1, 0xab, 0xff]));
        note_save_read("other", None);
        note_save_read("other", Some(b"later")); // second read of a key: not recorded again
        note_save_read("big", Some(&big));
        il::tick(16.0, 1, 1);
        r.flush();
        drop(r);
        il::stop();
        let sc = parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(sc.saves, vec![("localhost/sd/wiiflash/games/a b%.swf/save".to_string(), Some(vec![0, 1, 0xab, 0xff])),
                                  ("other".to_string(), None)]);
        assert_eq!(sc.bad_lines, 1, "the too-large save is reported, not replayed");
        assert_eq!(sc.steps.len(), 1);
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_dir(&dir);
    }

    /// Mission 107: the header is on the card (written, fsynced, size checked) when `start` returns; the in-game
    /// writes then only append, in bounded chunks, and the size check still matches.
    #[test]
    fn m107_header_written_at_start_then_chunks() {
        use super::*;
        let _g = REC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        M107_REC.store(true, Relaxed);
        let dir = std::env::temp_dir().join(format!("m107-inputrec-test-{}", std::process::id()));
        let _ = std::fs::create_dir(&dir);
        let p = dir.join("rec.log");
        let mut r = InputRec::start(p.to_str().unwrap(), "test header").unwrap();
        let hl = (FORMAT.len() + " test header
".len()) as u64;
        assert_eq!(r.written, hl);
        assert_eq!(r.sd_size, Some(hl), "header on the card at start");
        assert!(r.start_us.is_some());
        assert_eq!((r.syncs, r.flushes, r.worst_sync_us), (0, 0, 0), "start is not counted as an in-game write");
        for i in 0..3000u32 {
            il::tick(16.666, i, 1);
        }
        let pending = il::BYTES.load(Relaxed) as u64;
        let now = Instant::now() + Duration::from_secs(FLUSH_SECS + 1);
        let mut last = r.written;
        while r.syncs == 0 {
            r.poll(now);
            assert!(r.written - last <= CHUNK as u64);
            last = r.written;
        }
        assert_eq!(r.written, pending);
        assert_eq!(r.sd_size, Some(pending));
        assert!(r.status().contains("matches bytes written") && r.status().contains("at game start"), "{}", r.status());
        drop(r);
        il::stop();
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_dir(&dir);
    }

    use super::*;

    #[test]
    fn m105_parse_round_trip_and_truncation() {
        let t = format!("{FORMAT} swf=a.swf w=640\nF\nI 1\nE mm 1 2\nP 100\nS 42\nT 33.3 120 1\nP 200\nS 7\nT 33.3 153 2\nE kd x\n");
        let s = parse(&t).unwrap();
        assert_eq!(s.header, "swf=a.swf w=640");
        assert_eq!(s.seed, Some(42), "first seed wins");
        assert_eq!(s.caps, vec![100, 200]);
        assert_eq!(s.steps, vec![Step::Frame, Step::MouseInStage(true), Step::Event("mm 1 2".into()),
            Step::Tick { dt: 33.3, timer: 120, frames: 1 }, Step::Tick { dt: 33.3, timer: 153, frames: 2 }, Step::Event("kd x".into())]);
        assert_eq!(s.bad_lines, 0);
        assert!(s.ended.is_none());
        // truncated mid-line: the partial line is dropped and reported
        let s = parse(&t[..t.len() - 3]).unwrap();
        assert_eq!(s.steps.len(), 5);
        assert!(s.ended.is_some());
        // bad lines are counted, not replayed
        let s = parse(&format!("{FORMAT}\nT 1 2\nQ\nI 5\nT 1 2 3\n")).unwrap();
        assert_eq!((s.steps.len(), s.bad_lines), (1, 3));
        assert!(parse("hello\n").is_err());
        let s = parse(&format!("{FORMAT}\nT 1 2 1\nX file limit\n")).unwrap();
        assert_eq!(s.ended.as_deref(), Some("file limit"));
    }

    /// The recorder state (`wiiflash_inputlog`) is global: tests that record take this lock.
    static REC_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn m106_chunked_writes_fsync_and_size_check() {
        let _g = REC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        M107_REC.store(false, Relaxed); // the M106 writer exactly (Mission 107 test below)
        let _restore = Restore107;
        let dir = std::env::temp_dir().join(format!("m106-inputrec-test-{}", std::process::id()));
        let _ = std::fs::create_dir(&dir);
        let p = dir.join("rec.log");
        let mut r = InputRec::start(p.to_str().unwrap(), "test").unwrap();
        for i in 0..3000u32 {
            il::tick(16.666, i, 1);
        }
        let pending = il::BYTES.load(Relaxed) as u64;
        assert!(pending > 3 * CHUNK as u64);
        let mut now = Instant::now();
        // nothing before the first FLUSH_SECS
        r.poll(now);
        assert_eq!(r.flushes, 0);
        now += Duration::from_secs(FLUSH_SECS + 1);
        let mut steps = 0;
        let mut last = 0;
        while r.syncs == 0 {
            r.poll(now);
            steps += 1;
            assert!(r.written - last <= CHUNK as u64, "one bounded write per loop");
            last = r.written;
            assert!(steps < 1000);
        }
        assert_eq!(r.written, pending);
        assert_eq!(steps as u64, (pending + CHUNK as u64 - 1) / CHUNK as u64 + 1, "chunks, then one fsync step");
        assert_eq!(r.sd_size, Some(pending));
        assert!(r.status().contains("(matches bytes written)"), "{}", r.status());
        // nothing more to do until the next period
        r.poll(now);
        assert_eq!(r.syncs, 1);
        il::tick(1.0, 1, 1);
        r.finish();
        let s = parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(s.steps.len(), 3001);
        assert_eq!(s.bad_lines, 0);
        assert_eq!(r.sd_size, Some(std::fs::metadata(&p).unwrap().len()));
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn m105_file_is_bounded() {
        let _g = REC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("m105-inputrec-test-{}", std::process::id()));
        let _ = std::fs::create_dir(&dir);
        let p = dir.join("rec.log");
        let mut r = InputRec::start(p.to_str().unwrap(), "test").unwrap();
        // ~6 MiB of lines in pieces below the pending bound
        for _ in 0..40 {
            for i in 0..8000u32 {
                il::tick(16.666, i, 1);
            }
            r.flush();
        }
        r.finish();
        let len = std::fs::metadata(&p).unwrap().len();
        assert!(len <= MAX_FILE, "{len}");
        assert!(r.truncated);
        let s = parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(s.ended.as_deref(), Some("file limit"));
        assert_eq!(s.bad_lines, 0);
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_dir(&dir);
    }
}
