//! Mission 144 (K): emergency diagnostics that survive a crash.
//!
//! Why: physical beta 1.43, Jurassic Fight Club: the FATAL out-of-memory screen saved no crash report (M141 writes one
//! only when >= 256 KiB can be obtained, and builds an owned copy of the text, a formatted name and a thread first), and
//! the running performance capture (M105 recorder: samples in memory, report written at its end) was lost entirely.
//!
//! What (no work is added to the allocation-error hook or to any interrupt context):
//! 1. Checkpoints during healthy play: `SD:/wiiflash/diagnostics/checkpoint-a.txt` / `-b.txt`, written alternately
//!    (a write cut by a crash or power loss never destroys the previous one), first line
//!    `SWFii checkpoint | seq N | state S | build ...`. State RUNNING (every `EVERY_S` s of play), CAPTURE (every
//!    `CAPTURE_EVERY_S` s while a performance capture runs, with its statistics so far), ENDED (at the game's unload).
//!    Critical fields are formatted without allocation into one static buffer (`Fixed`); the longer summary lines
//!    (which allocate) are added only while the largest obtainable block is >= `RICH_MIN`.
//! 2. Start-up: when the newest checkpoint is not ENDED, the previous session did not end normally: it is kept as
//!    `interrupted-<seq>.txt` (at most `KEEP` kept; never more card space), logged in the session log and shown on
//!    the game list.
//! 3. Crash time: `DIAG_RESERVE` bytes taken at boot are released only by the FATAL screen's crash-report writer
//!    (src/wii.rs m141_crash_save), so the report can be written after the heap ran out; the text is written straight
//!    from the static capture buffer (no copy).
//!    Developer Settings "Crash checkpoints" (m144-checkpoints-off.txt) turns 1 and 2 off.
use std::cell::UnsafeCell;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);
pub const EVERY_S: u64 = 60;
pub const CAPTURE_EVERY_S: u64 = 15;
pub const RICH_MIN: u32 = 1 << 20;
pub const KEEP: usize = 4;
pub const DIAG_RESERVE: usize = 64 << 10;
const CAP: usize = 12 << 10;

/// [checkpoints written, write failures, total write us, slowest write us, interrupted sessions found, rich parts
/// skipped for memory, last write us, crash reserve released]
pub static STATS: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];
static SEQ: AtomicU32 = AtomicU32::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
static RESERVE: AtomicUsize = AtomicUsize::new(0);
/// Mission 156 (L): the first half of the reserve, kept as the stack of the crash-report writer. With a full heap the
/// writer's own stack could not be allocated, even right after the whole reserve went back (Run 3, Dolphin session 14:
/// "its writer could not start; 16 KiB obtainable").
static STACK: AtomicUsize = AtomicUsize::new(0);
pub const STACK_BYTES: usize = DIAG_RESERVE / 2;
/// The writer's stack (taken once: a second report needs one of its own).
pub fn crash_stack() -> *mut u8 {
    STACK.swap(0, Relaxed) as *mut u8
}

struct Buf(UnsafeCell<[u8; CAP]>);
// SAFETY: only the holder of BUSY touches the buffer
unsafe impl Sync for Buf {}
static BUF: Buf = Buf(UnsafeCell::new([0; CAP]));

/// Formatting into a fixed byte buffer: never allocates; text past the end is cut (`cut` set).
pub struct Fixed<'a> {
    b: &'a mut [u8],
    pub n: usize,
    pub cut: bool,
}
impl<'a> Fixed<'a> {
    pub fn new(b: &'a mut [u8]) -> Self {
        Fixed { b, n: 0, cut: false }
    }
    pub fn bytes(&self) -> &[u8] {
        &self.b[..self.n]
    }
}
impl fmt::Write for Fixed<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let room = self.b.len() - self.n;
        let mut k = s.len().min(room);
        while k < s.len() && !s.is_char_boundary(k) {
            k -= 1;
        }
        self.b[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
        self.n += k;
        if k < s.len() {
            self.cut = true;
        }
        Ok(())
    }
}

pub fn read_switches_in(dir: &str) {
    ON.store(crate::m145d::auto_on() && !crate::devcfg::marker_in(dir, "m144-checkpoints-off.txt"), Relaxed); // M145 (I)
    // R3: development builds only (TEST_HOOK is a compile-time false in tester/release builds: marker and census compiled out)
    TEXTDUMP.store(crate::m1161::TEST_HOOK && crate::devcfg::marker_in(dir, "m144-textdump.txt"), Relaxed);
}

/// Mission 144 (I3, development diagnostic, opt-in m144-textdump.txt): every RUNNING/CAPTURE checkpoint also lists the
/// visible text fields (Player::wiiflash_m144_text_census) in its summary part. Off by default; costs a display-list
/// walk once a minute when on.
pub static TEXTDUMP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Boot: the crash-report reserve (app lifetime; MEM1 while the heap is young).
pub fn reserve_take() {
    if RESERVE.load(Relaxed) != 0 || !crate::m145d::auto_on() {
        // Mission 145 (I): no crash report can be saved with automatic diagnostics off: no reserve
        return;
    }
    let l = std::alloc::Layout::from_size_align(STACK_BYTES, 32).expect("layout");
    // SAFETY: plain allocations; the first is never freed, the second only by reserve_release
    STACK.store(unsafe { std::alloc::alloc(l) } as usize, Relaxed);
    let p = unsafe { std::alloc::alloc(l) };
    RESERVE.store(p as usize, Relaxed);
}

/// The crash-report writer: the reserve's second half back to the heap (once; for the file system's small structures). True when it was held.
pub fn reserve_release() -> bool {
    let p = RESERVE.swap(0, Relaxed);
    if p == 0 {
        return false;
    }
    let l = std::alloc::Layout::from_size_align(STACK_BYTES, 32).expect("layout");
    // SAFETY: allocated by reserve_take with this layout
    unsafe { std::alloc::dealloc(p as *mut u8, l) };
    STATS[7].fetch_add(1, Relaxed);
    true
}

fn path(seq: u32) -> &'static str {
    if seq % 2 == 0 { "sd:/wiiflash/diagnostics/checkpoint-a.txt" } else { "sd:/wiiflash/diagnostics/checkpoint-b.txt" }
}

/// Writes one checkpoint: header + `critical` (no allocation) + `rich` (only with memory to spare). Player thread,
/// at a frame boundary. Returns the write time in microseconds (None = off, busy or failed).
pub fn write(state: &str, game: &str, largest: u32, critical: &mut dyn FnMut(&mut dyn fmt::Write), rich: &mut dyn FnMut(&mut dyn fmt::Write)) -> Option<u32> {
    if !ON.load(Relaxed) || BUSY.swap(true, Relaxed) {
        return None;
    }
    let t0 = std::time::Instant::now();
    let seq = SEQ.fetch_add(1, Relaxed) + 1;
    // SAFETY: BUSY held
    let b = unsafe { &mut *BUF.0.get() };
    let mut w = Fixed::new(&mut b[..]);
    use fmt::Write as _;
    let _ = write!(w, "SWFii checkpoint | seq {seq} | state {state} | build {} | restart {} session {} | game {game}\n",
        crate::recorder::BUILD_ID, crate::m116::COUNT.load(Relaxed), crate::m124::session());
    critical(&mut w);
    let _ = w.write_str("\n");
    if largest >= RICH_MIN {
        rich(&mut w);
    } else {
        STATS[5].fetch_add(1, Relaxed);
        let _ = write!(w, "(summary lines left out: largest obtainable block {} KiB)\n", largest >> 10);
    }
    if w.cut {
        let _ = w.write_str("\n(cut at 12 KiB)\n");
    }
    let n = w.n;
    let _ = std::fs::create_dir_all(crate::m141::diag::DIR);
    let ok = std::fs::write(path(seq), &b[..n]).is_ok();
    BUSY.store(false, Relaxed);
    let us = t0.elapsed().as_micros().min(u32::MAX as u128) as u32;
    STATS[if ok { 0 } else { 1 }].fetch_add(1, Relaxed);
    STATS[2].fetch_add(us, Relaxed);
    STATS[3].fetch_max(us, Relaxed);
    STATS[6].store(us, Relaxed);
    ok.then_some(us)
}

/// (seq, state) of a checkpoint's first line.
pub fn parse_head(text: &str) -> Option<(u32, String)> {
    let first = text.lines().next()?;
    if !first.starts_with("SWFii checkpoint | seq ") {
        return None;
    }
    let mut seq = None;
    let mut state = None;
    for part in first.split(" | ") {
        if let Some(v) = part.strip_prefix("seq ") {
            seq = v.trim().parse::<u32>().ok();
        } else if let Some(v) = part.strip_prefix("state ") {
            state = Some(v.trim().to_string());
        }
    }
    Some((seq?, state?))
}

/// Of the two checkpoint files' texts: the newest (seq, state, text).
pub fn newest(a: Option<String>, b: Option<String>) -> Option<(u32, String, String)> {
    let mut best: Option<(u32, String, String)> = None;
    for t in [a, b].into_iter().flatten() {
        if let Some((seq, st)) = parse_head(&t) {
            if best.as_ref().is_none_or(|x| seq > x.0) {
                best = Some((seq, st, t));
            }
        }
    }
    best
}

/// Start-up (game list thread, before the first game): continues the sequence and reports a previous session that
/// did not end normally (Some(message) for the game list).
pub fn startup_check() -> Option<String> {
    if !ON.load(Relaxed) {
        return None;
    }
    let rd = |s: u32| std::fs::read_to_string(path(s)).ok();
    let (seq, state, text) = newest(rd(0), rd(1))?;
    SEQ.store(seq, Relaxed);
    if state == "ENDED" || state.starts_with("BOOT") {
        return None;
    }
    STATS[4].fetch_add(1, Relaxed);
    let dir = crate::m141::diag::DIR;
    let name = format!("{dir}/interrupted-{seq:06}.txt");
    if std::fs::metadata(&name).is_err() {
        let _ = std::fs::write(&name, text.as_bytes());
    }
    // at most KEEP interrupted copies (oldest removed; names sort by sequence)
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut v: Vec<String> = rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("interrupted-") && n.ends_with(".txt")).collect();
        v.sort();
        while v.len() > KEEP {
            let old = v.remove(0);
            let _ = std::fs::remove_file(format!("{dir}/{old}"));
        }
    }
    let game = text.lines().next().and_then(|l| l.split(" | game ").nth(1)).unwrap_or("?").to_string();
    let line = format!("previous session did not end normally (state {state}, game {game}); its last checkpoint is diagnostics/interrupted-{seq:06}.txt");
    crate::m141::diag::session_line(&line);
    // the report is made once: a BOOT checkpoint follows it
    let _ = write("BOOT (previous session reported)", "-", 0, &mut |_| {}, &mut |_| {});
    Some(format!("Previous session did not end normally ({game}): see diagnostics/interrupted-{seq:06}.txt"))
}

pub fn line() -> String {
    let s: [u32; 8] = std::array::from_fn(|i| STATS[i].load(Relaxed));
    format!("checkpoints {} (written {}, failed {}, write ms avg {:.1} max {:.1} last {:.1}, summary parts skipped for memory {}, \
             interrupted sessions found {}, crash reserve {} KiB held {} released {})",
        ON.load(Relaxed) as u8, s[0], s[1], s[2] as f64 / s[0].max(1) as f64 / 1000.0, s[3] as f64 / 1000.0, s[6] as f64 / 1000.0,
        s[5], s[4], DIAG_RESERVE >> 10, (RESERVE.load(Relaxed) != 0) as u8, s[7])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    #[test]
    fn fixed_cuts_without_allocating() {
        let mut b = [0u8; 8];
        let mut w = Fixed::new(&mut b);
        let _ = write!(w, "abc{}", 12345678);
        assert_eq!(w.bytes(), b"abc12345");
        assert!(w.cut);
        let mut b2 = [0u8; 4];
        let mut w2 = Fixed::new(&mut b2);
        let _ = w2.write_str("aé€"); // 1 + 2 + 3 bytes: cut on a character boundary
        assert_eq!(w2.bytes(), "aé".as_bytes());
    }

    #[test]
    fn newest_and_state() {
        let a = Some("SWFii checkpoint | seq 7 | state RUNNING | build x | restart 0 session 1 | game g.swf\nbody".to_string());
        let b = Some("SWFii checkpoint | seq 8 | state ENDED | build x | restart 0 session 1 | game g.swf\n".to_string());
        let (s, st, _) = newest(a.clone(), b).unwrap();
        assert_eq!((s, st.as_str()), (8, "ENDED"));
        let c = Some("garbage".to_string());
        let (s, st, _) = newest(a, c).unwrap();
        assert_eq!((s, st.as_str()), (7, "RUNNING"));
        assert!(newest(None, None).is_none());
        assert_eq!(parse_head("SWFii checkpoint | seq 3 | state CAPTURE | build b"), Some((3, "CAPTURE".into())));
    }
}
