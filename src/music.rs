//! Mission 88: optional MP3 background music for SWFii's own menus (never during a Flash game).
//!
//! ```text
//!  sd:/wiiflash/music/*.mp3 --(scan at startup / Rescan, sorted)--> Player (playlist)
//!  mixer thread (audio::pump, ONLY while no game session exists and the menu wants music):
//!      Player::produce --> Stream (File -> 64 KiB MediaSourceStream -> Symphonia MpaReader -> MpaDecoder
//!                                   -> f32 -> linear resampler to 48 kHz stereo -> volume -> i16)
//!      --> audio::RING (the same ring, DMA interrupt and output as the game sound: no second audio backend)
//! ```
//!
//! * Ownership: a game's mixer (audio::SLOT) always wins. audio::pump calls `pump_menu` only when no game session exists,
//!   under the same lock `audio::start_session` takes, so a game start can never interleave with a music write, and
//!   `start_session` clears the ring. While a game runs the decoder is released (`release_if_open`) and never called.
//! * The decoder is created when music starts and dropped when it stops (menu left, music Off): about 100 KiB in use only
//!   while music plays. Tracks are streamed in small pieces: no whole file is ever read into memory.
//! * Bounded failure handling: a file that cannot be opened or decoded is skipped; when every track in the playlist failed
//!   in a row, music stops until the next Rescan or Music Off/On (never an endless retry loop).
//! * Settings (global, in sd:/wiiflash/config/browser.txt beside the colour and theme): `music = on|off` (default on),
//!   `music_volume = 0..100` (default 50). Older files without them get the defaults.
//! * Mission 89: Music Player. `music_shuffle = on|off` (default on, also for older files). Shuffle plays every track
//!   once per cycle in a random order (Fisher-Yates over track indices, splitmix64 seeded from the Wii's timebase and
//!   clock at startup and at every Rescan), then a new cycle that never starts with the track just played (when there
//!   is more than one). Off: alphabetical order, looping. Previous / Next / a chosen track start at once (the decoder is
//!   dropped, queued samples cleared); Play / Pause is the user's own pause (kept apart from the stop for a game: a
//!   game always stops music; after it, music resumes unless the user had paused it).
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions, ReadOnlySource};
use symphonia::default::codecs::MpaDecoder;
use symphonia::default::formats::MpaReader;

/// The music folder on the SD card (created at startup when missing; music is optional).
pub const MUSIC_DIR: &str = "sd:/wiiflash/music";
/// Playlist bound (memory for names only; far more than anyone puts on an SD card).
pub const MAX_TRACKS: usize = 4096;
/// Longest file name accepted (FAT long names are at most 255 characters).
pub const MAX_NAME_BYTES: usize = 255;
/// Directory entries looked at, at most (a folder with huge numbers of other files cannot stall startup).
pub const MAX_ENTRIES: usize = 16384;
pub const DEFAULT_VOLUME: u8 = 50;
pub const VOLUME_STEP: u8 = 5;
/// Read buffer of the streamed file (Symphonia's minimum is just over 32 KiB; power of two).
pub const STREAM_BUFFER: usize = 64 * 1024;
/// Consecutive undecodable MP3 frames before a track counts as broken.
pub const MAX_BAD_FRAMES: u32 = 64;
/// Output rate (audio::SAMPLE_RATE).
pub const OUT_RATE: u32 = 48_000;

// ------------------------------------------------------------------ settings
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MusicPrefs {
    pub enabled: bool,
    /// 0..=100 percent.
    pub volume: u8,
}
impl Default for MusicPrefs {
    fn default() -> Self {
        Self { enabled: true, volume: DEFAULT_VOLUME }
    }
}
impl MusicPrefs {
    /// One volume step up or down, clamped to 0..=100 (None when already at that end).
    pub fn stepped(self, up: bool) -> Option<Self> {
        let v = if up { self.volume.saturating_add(VOLUME_STEP).min(100) } else { self.volume.saturating_sub(VOLUME_STEP) };
        (v != self.volume).then_some(Self { volume: v, ..self })
    }
}
/// `music = on|off`, `music_volume = 0..100` (other lines ignored). Missing or invalid values: the defaults.
pub fn parse_prefs(text: &str) -> MusicPrefs {
    let mut p = MusicPrefs::default();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k.eq_ignore_ascii_case("music") {
            if v.eq_ignore_ascii_case("on") {
                p.enabled = true;
            } else if v.eq_ignore_ascii_case("off") {
                p.enabled = false;
            }
        } else if k.eq_ignore_ascii_case("music_volume") {
            if let Ok(n) = v.trim_end_matches('%').trim().parse::<u32>() {
                p.volume = n.min(100) as u8;
            }
        }
    }
    p
}
/// Mission 89: `music_shuffle = on|off` (missing or invalid: on).
pub fn parse_shuffle(text: &str) -> bool {
    let mut on = true;
    for line in text.lines() {
        let line = line.trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if !line.starts_with('#') && k.trim().eq_ignore_ascii_case("music_shuffle") {
            match v.trim() {
                v if v.eq_ignore_ascii_case("on") => on = true,
                v if v.eq_ignore_ascii_case("off") => on = false,
                _ => {}
            }
        }
    }
    on
}
pub fn format_shuffle(on: bool) -> String {
    format!("# music_shuffle: on (random order) or off (alphabetical order)\nmusic_shuffle = {}\n", if on { "on" } else { "off" })
}
pub fn format_prefs(p: MusicPrefs) -> String {
    format!(
        "# music: on or off (MP3 files in sd:/wiiflash/music play in SWFii's menus, never during a game)\nmusic = {}\n# music_volume: 0 to 100 (percent)\nmusic_volume = {}\n",
        if p.enabled { "on" } else { "off" },
        p.volume.min(100)
    )
}

// ------------------------------------------------------------------ playlist
/// A playable candidate by name: ends in .mp3 (any case), not a hidden macOS "._" resource file.
pub fn is_mp3_name(name: &str) -> bool {
    name.len() > 4 && name.len() <= MAX_NAME_BYTES && !name.starts_with("._") && name.is_char_boundary(name.len() - 4) && name[name.len() - 4..].eq_ignore_ascii_case(".mp3")
}
#[derive(Debug, Default, PartialEq)]
pub struct Playlist {
    pub tracks: Vec<PathBuf>,
    /// Entries that are not MP3 candidates (other files, folders, unreadable names).
    pub ignored: usize,
    /// More than MAX_TRACKS candidates (or MAX_ENTRIES entries): the rest were not listed.
    pub truncated: bool,
}
/// The folder's MP3 candidates (files only; sub-folders are not searched), in a fixed alphabetical order: case-insensitive,
/// then by exact name. Err: the folder cannot be read (missing, SD error).
pub fn scan(dir: &Path) -> Result<Playlist, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut pl = Playlist::default();
    let mut names: Vec<String> = Vec::new();
    for (i, entry) in rd.enumerate() {
        if i >= MAX_ENTRIES {
            pl.truncated = true;
            break;
        }
        let Ok(entry) = entry else {
            pl.ignored += 1;
            continue;
        };
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        match entry.file_name().into_string() {
            Ok(n) if is_file && is_mp3_name(&n) => {
                if names.len() >= MAX_TRACKS {
                    pl.truncated = true;
                } else {
                    names.push(n);
                }
            }
            _ => pl.ignored += 1,
        }
    }
    names.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
    pl.tracks = names.into_iter().map(|n| dir.join(n)).collect();
    Ok(pl)
}

// ------------------------------------------------------------------ one track
/// Linear interpolation from the track's rate to 48 kHz stereo (16.16 fixed-point position). At 48 kHz it copies the
/// samples exactly. Mono is sent to both channels.
pub struct Resampler {
    step: u32,
    frac: u32,
    pos: usize,
    inp: Vec<[f32; 2]>,
}
impl Resampler {
    pub fn new(rate: u32) -> Self {
        let mut r = Self { step: 1 << 16, frac: 0, pos: 0, inp: Vec::with_capacity(1153 * 2) };
        r.set_rate(rate);
        r
    }
    pub fn set_rate(&mut self, rate: u32) {
        self.step = ((rate.max(1) as u64) << 16).div_euclid(OUT_RATE as u64).max(1) as u32;
    }
    /// Append decoded interleaved samples with `ch` (1 or 2) channels.
    pub fn push(&mut self, interleaved: &[f32], ch: usize) {
        if self.pos > 0 {
            self.inp.drain(..self.pos.min(self.inp.len()));
            self.pos = 0;
        }
        for f in interleaved.chunks_exact(ch.clamp(1, 2)) {
            self.inp.push(if ch >= 2 { [f[0], f[1]] } else { [f[0], f[0]] });
        }
    }
    /// Write as many output frames as the queued input allows (interleaved stereo i16, `gain` applied, saturating).
    pub fn output(&mut self, out: &mut [i16], gain: f32) -> usize {
        let mut n = 0;
        while n * 2 + 1 < out.len() && self.pos + 1 < self.inp.len() {
            let (a, b) = (self.inp[self.pos], self.inp[self.pos + 1]);
            let t = self.frac as f32 * (1.0 / 65536.0);
            for c in 0..2 {
                out[n * 2 + c] = to_i16((a[c] + (b[c] - a[c]) * t) * gain);
            }
            n += 1;
            self.frac += self.step;
            self.pos += (self.frac >> 16) as usize;
            self.frac &= 0xffff;
        }
        n
    }
}
/// f32 (full scale +-1.0) to i16, saturating (Rust's float cast saturates; no wrap).
pub fn to_i16(x: f32) -> i16 {
    (x * 32768.0) as i16
}

#[derive(Debug, PartialEq)]
pub enum Fill {
    /// The buffer is full (frames written).
    More(usize),
    /// The track ended (frames written before the end).
    End(usize),
    /// The track cannot be played further (frames written before the error).
    Failed(usize, String),
}

/// One MP3 file being decoded.
pub struct Stream {
    reader: MpaReader,
    decoder: MpaDecoder,
    sbuf: Option<SampleBuffer<f32>>,
    pub rate: u32,
    pub channels: usize,
    rs: Resampler,
    bad: u32,
    /// Decoded frames at the source rate (statistics).
    pub decoded: u64,
}

/// Skip an ID3v2 tag at the start (large album art could otherwise contain false MP3 frame syncs).
fn skip_id3<R: Read + Seek>(r: &mut R) -> std::io::Result<u64> {
    let mut h = [0u8; 10];
    let mut got = 0;
    while got < 10 {
        let n = r.read(&mut h[got..])?;
        if n == 0 {
            break;
        }
        got += n;
    }
    let start = if got == 10 && &h[..3] == b"ID3" && h[6..10].iter().all(|b| b & 0x80 == 0) {
        let size = h[6..10].iter().fold(0u64, |a, b| (a << 7) | *b as u64);
        10 + size + if h[5] & 0x10 != 0 { 10 } else { 0 }
    } else {
        0
    };
    r.seek(SeekFrom::Start(start))?;
    Ok(start)
}

impl Stream {
    pub fn open(path: &Path) -> Result<Self, String> {
        let f = std::fs::File::open(path).map_err(|e| format!("cannot open: {e}"))?;
        Self::from_reader(f)
    }
    pub fn from_reader<R: Read + Seek + Send + Sync + 'static>(mut r: R) -> Result<Self, String> {
        skip_id3(&mut r).map_err(|e| format!("cannot read: {e}"))?;
        // Mission 141 (G): the stream's ring buffer fallibly (a refusal = no menu music, never an abort)
        let mss = MediaSourceStream::try_new(Box::new(ReadOnlySource::new(r)), MediaSourceStreamOptions { buffer_len: STREAM_BUFFER })
            .ok_or("not enough memory for the music stream")?;
        let reader = MpaReader::try_new(mss, &FormatOptions::default()).map_err(|e| format!("not an MP3 stream: {e}"))?;
        let params = reader.tracks().first().ok_or("no audio track")?.codec_params.clone();
        let rate = params.sample_rate.ok_or("no sample rate")?;
        if !(8000..=48000).contains(&rate) {
            return Err(format!("unsupported sample rate {rate} Hz"));
        }
        let channels = params.channels.map(|c| c.count()).unwrap_or(0);
        if !(1..=2).contains(&channels) {
            return Err(format!("unsupported channel count {channels}"));
        }
        let decoder = MpaDecoder::try_new(&params, &DecoderOptions::default()).map_err(|e| format!("decoder: {e}"))?;
        Ok(Self { reader, decoder, sbuf: None, rate, channels, rs: Resampler::new(rate), bad: 0, decoded: 0 })
    }
    /// Fill `out` (interleaved stereo i16 at 48 kHz) with the next frames at `gain` (0.0..=1.0).
    pub fn fill(&mut self, out: &mut [i16], gain: f32) -> Fill {
        let want = out.len() / 2;
        let mut n = 0;
        loop {
            n += self.rs.output(&mut out[n * 2..want * 2], gain);
            if n >= want {
                return Fill::More(n);
            }
            let packet = match self.reader.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Fill::End(n),
                Err(SymError::ResetRequired) => return Fill::End(n),
                Err(SymError::DecodeError(e)) => {
                    self.bad += 1;
                    if self.bad >= MAX_BAD_FRAMES {
                        return Fill::Failed(n, format!("damaged MP3 data ({e})"));
                    }
                    continue;
                }
                Err(e) => return Fill::Failed(n, e.to_string()),
            };
            match self.decoder.decode(&packet) {
                Ok(buf) => {
                    let spec = *buf.spec();
                    let frames = buf.frames();
                    let ch = spec.channels.count();
                    if frames == 0 || !(1..=2).contains(&ch) {
                        self.bad += 1;
                        if self.bad >= MAX_BAD_FRAMES {
                            return Fill::Failed(n, "no decodable audio".into());
                        }
                        continue;
                    }
                    self.bad = 0;
                    if spec.rate != self.rate && (8000..=48000).contains(&spec.rate) {
                        self.rate = spec.rate;
                        self.rs.set_rate(spec.rate);
                    }
                    let cap = buf.capacity().max(1152);
                    let fits = self.sbuf.as_ref().is_some_and(|s| s.capacity() >= frames * ch && s.capacity() >= cap * ch);
                    if !fits || self.channels != ch {
                        self.sbuf = Some(SampleBuffer::new(cap as u64, spec));
                        self.channels = ch;
                    }
                    let sb = self.sbuf.as_mut().unwrap();
                    sb.copy_interleaved_ref(buf);
                    self.decoded += frames as u64;
                    self.rs.push(sb.samples(), ch);
                }
                Err(SymError::DecodeError(e)) => {
                    self.bad += 1;
                    if self.bad >= MAX_BAD_FRAMES {
                        return Fill::Failed(n, format!("damaged MP3 data ({e})"));
                    }
                }
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Fill::End(n),
                Err(e) => return Fill::Failed(n, e.to_string()),
            }
        }
    }
}

// ------------------------------------------------------------------ Mission 89: shuffle
/// splitmix64: tiny, fast, well mixed; enough for a playlist order (not for security).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in 0..n (n >= 1), by rejection (no modulo bias).
    pub fn below(&mut self, n: usize) -> usize {
        let n = n.max(1) as u64;
        let zone = u64::MAX - (u64::MAX % n);
        loop {
            let v = self.next_u64();
            if v < zone {
                return (v % n) as usize;
            }
        }
    }
}
/// Fisher-Yates: a uniformly random order of 0..n.
pub fn shuffled(n: usize, rng: &mut Rng) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    for i in (1..n).rev() {
        let j = rng.below(i + 1);
        v.swap(i, j);
    }
    v
}
/// One shuffle cycle: every track once. With more than one track it never starts with `avoid` (the track that just
/// ended the previous cycle), so no track plays twice in a row across the cycle boundary.
pub fn shuffle_cycle(n: usize, avoid: Option<usize>, rng: &mut Rng) -> Vec<usize> {
    let mut v = shuffled(n, rng);
    if n > 1 && avoid.is_some() && v[0] == avoid.unwrap() {
        let j = 1 + rng.below(n - 1);
        v.swap(0, j);
    }
    v
}
/// Mission 89: a seed from values that differ on every start: the Wii timebase (startup takes a different number of
/// ticks each time: SD card and controller timing) and the real-time clock, mixed by splitmix64.
pub fn mix_seed(parts: &[u64]) -> u64 {
    let mut r = Rng::new(0x5357_4669_6939_3839); // "SWFii989"
    let mut s = 0u64;
    for p in parts {
        r.0 ^= *p;
        s ^= r.next_u64();
    }
    s
}

// ------------------------------------------------------------------ playlist player
/// Plays the playlist in order, from the first track again after the last (one track: it loops).
/// Mission 89: or in shuffle cycles (`with_shuffle`), with Previous / Next / select.
pub struct Player {
    pub tracks: Vec<PathBuf>,
    pub cur: usize,
    stream: Option<Stream>,
    produced: u64,
    fails: usize,
    pub gave_up: bool,
    pub log: Vec<String>,
    /// Tracks started (statistics / tests).
    pub started: u32,
    /// Mission 89: the play order (track indices; the identity without shuffle) and the position of `cur` in it.
    order: Vec<usize>,
    pos: usize,
    shuffle: bool,
    rng: Rng,
}
fn short(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
impl Player {
    pub fn new(tracks: Vec<PathBuf>) -> Self {
        let order = (0..tracks.len()).collect();
        Self { tracks, cur: 0, stream: None, produced: 0, fails: 0, gave_up: false, log: Vec::new(), started: 0, order, pos: 0, shuffle: false, rng: Rng::new(0) }
    }
    /// Mission 89: shuffle on: a random first track and a random order (one cycle); off: alphabetical from the first.
    pub fn with_shuffle(tracks: Vec<PathBuf>, shuffle: bool, seed: u64) -> Self {
        let mut p = Self::new(tracks);
        p.rng = Rng::new(seed);
        if shuffle && !p.tracks.is_empty() {
            p.shuffle = true;
            p.order = shuffle_cycle(p.tracks.len(), None, &mut p.rng);
            p.cur = p.order[0];
        }
        p
    }
    pub fn order(&self) -> &[usize] {
        &self.order
    }
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }
    /// Mission 89: Shuffle switched while playing: the current track keeps playing. On: it becomes the first of a new
    /// random cycle. Off: alphabetical order continues after it.
    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        let n = self.tracks.len();
        if n == 0 {
            return;
        }
        if on {
            let mut rest: Vec<usize> = shuffled(n, &mut self.rng).into_iter().filter(|t| *t != self.cur).collect();
            rest.insert(0, self.cur);
            self.order = rest;
            self.pos = 0;
        } else {
            self.order = (0..n).collect();
            self.pos = self.cur;
        }
    }
    /// Mission 89: Next Track: the next one in the play order starts now.
    pub fn next(&mut self) {
        self.stop();
        self.retry();
        self.advance();
    }
    /// Mission 89: Previous Track: the one before in the play order (from the first: the last of this order).
    pub fn previous(&mut self) {
        self.stop();
        self.retry();
        let n = self.tracks.len();
        if n == 0 {
            return;
        }
        if self.shuffle {
            self.pos = if self.pos == 0 { n - 1 } else { self.pos - 1 };
            self.cur = self.order[self.pos];
        } else {
            self.cur = (self.cur + n - 1) % n;
            self.pos = self.cur;
        }
    }
    /// Mission 89: play track `t` now. Shuffle on: it moves to the current place of this cycle (right after the track
    /// that was playing) and the cycle continues with the tracks not yet played; off: alphabetical order continues
    /// after it. False when `t` is not a track.
    pub fn select(&mut self, t: usize) -> bool {
        let n = self.tracks.len();
        if t >= n {
            return false;
        }
        self.stop();
        self.retry();
        if self.shuffle {
            let k = self.order.iter().position(|x| *x == t).unwrap_or(self.pos);
            if k != self.pos {
                self.order.remove(k);
                let here = if k < self.pos { self.pos - 1 } else { self.pos };
                self.order.insert(here + 1, t);
                self.pos = here + 1;
            }
        } else {
            self.pos = t;
        }
        self.cur = t;
        true
    }
    fn note(&mut self, s: String) {
        if self.log.len() < 32 {
            self.log.push(s);
        }
    }
    pub fn is_open(&self) -> bool {
        self.stream.is_some()
    }
    /// Release the decoder and file (the current track starts again from its beginning next time).
    pub fn stop(&mut self) {
        self.stream = None;
    }
    /// Music was switched on again or the playlist rescanned: broken tracks get another chance.
    pub fn retry(&mut self) {
        self.gave_up = false;
        self.fails = 0;
    }
    fn advance(&mut self) {
        let n = self.tracks.len();
        if n == 0 {
            return;
        }
        if self.shuffle {
            // Mission 89: next in this cycle; after the last, a new cycle that does not start with the track just played.
            self.pos += 1;
            if self.pos >= self.order.len() {
                self.order = shuffle_cycle(n, Some(self.cur), &mut self.rng);
                self.pos = 0;
            }
            self.cur = self.order[self.pos];
        } else {
            self.cur = (self.cur + 1) % n;
            self.pos = self.cur;
        }
    }
    fn failed(&mut self) {
        self.fails += 1;
        self.advance();
        if self.fails >= self.tracks.len() {
            self.gave_up = true;
            self.stream = None;
            let n = self.tracks.len();
            self.note(format!("none of the {n} MP3 file(s) could be played: menu music stopped (Rescan or Music Off/On tries again)"));
        }
    }
    /// Fill `out` (interleaved stereo 48 kHz) at `volume` percent. Returns frames written: `out.len() / 2` while
    /// music plays, fewer (0) when there is nothing playable. Bounded work: at most one open attempt per track per call.
    pub fn produce(&mut self, out: &mut [i16], volume: u8) -> usize {
        let want = out.len() / 2;
        let gain = volume.min(100) as f32 / 100.0;
        let mut n = 0;
        let mut opens = 0;
        while n < want && !self.gave_up && !self.tracks.is_empty() {
            if self.stream.is_none() {
                if opens > self.tracks.len() {
                    break;
                }
                opens += 1;
                let path = self.tracks[self.cur].clone();
                match Stream::open(&path) {
                    Ok(s) => {
                        self.note(format!("playing {} ({} Hz, {})", short(&path), s.rate, if s.channels == 1 { "mono" } else { "stereo" }));
                        self.stream = Some(s);
                        self.produced = 0;
                        self.started += 1;
                    }
                    Err(e) => {
                        self.note(format!("skipped {}: {e}", short(&path)));
                        self.failed();
                        continue;
                    }
                }
            }
            let r = self.stream.as_mut().unwrap().fill(&mut out[n * 2..want * 2], gain);
            match r {
                Fill::More(k) => {
                    n += k;
                    self.produced += k as u64;
                }
                Fill::End(k) | Fill::Failed(k, _) => {
                    n += k;
                    self.produced += k as u64;
                    self.stream = None;
                    let path = self.tracks[self.cur].clone();
                    if let Fill::Failed(_, e) = &r {
                        self.note(format!("stopped {}: {e}", short(&path)));
                    }
                    if self.produced == 0 {
                        if !matches!(r, Fill::Failed(..)) {
                            self.note(format!("skipped {}: no audio", short(&path)));
                        }
                        self.failed();
                    } else {
                        self.fails = 0;
                        self.advance();
                    }
                }
            }
        }
        n
    }
}

// ------------------------------------------------------------------ the running app's music (mixer thread + menu)
static MENU: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(true);
static VOLUME: AtomicU32 = AtomicU32::new(DEFAULT_VOLUME as u32);
/// A decoder is allocated (set by the mixer thread).
static OPEN: AtomicBool = AtomicBool::new(false);
pub(crate) static PLAYER: Mutex<Option<Player>> = Mutex::new(None);
/// Mission 89: Shuffle (persistent, default on), the user's pause (not saved), and the seed source for new playlists.
static SHUFFLE: AtomicBool = AtomicBool::new(true);
static PAUSED: AtomicBool = AtomicBool::new(false);
/// Mission 89: the track playing (u32::MAX: none), so the menu can show it every frame without taking PLAYER (which the
/// mixer holds while it decodes).
static NOW: AtomicU32 = AtomicU32::new(u32::MAX);
fn publish_now(p: &Player) {
    NOW.store(if p.tracks.is_empty() || p.gave_up { u32::MAX } else { p.cur as u32 }, Release);
}
pub(crate) static SEED: Mutex<u64> = Mutex::new(0x9E37_79B9_7F4A_7C15);
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());
pub(crate) static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Mixer-thread time spent decoding music, microseconds, and frames sent (statistics).
pub static DECODE_US: AtomicU32 = AtomicU32::new(0);
pub static FRAMES_OUT: AtomicU32 = AtomicU32::new(0);

fn log_line(s: String) {
    if let Ok(mut l) = LOG.lock() {
        if l.len() < 64 {
            l.push(s);
        }
    }
}
/// New messages (decoder events, skipped files) for the console log; the menu prints them.
pub fn take_log() -> Vec<String> {
    LOG.try_lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default()
}
/// Install a (re)scanned playlist. The track position restarts at the first track.
/// Mission 89: with Shuffle on, at a random track of a new random order (a fresh seed for every install).
pub fn install(tracks: Vec<PathBuf>) {
    let seed = {
        let mut s = SEED.lock().unwrap_or_else(|e| e.into_inner());
        let mut r = Rng::new(*s);
        *s = r.next_u64();
        *s
    };
    let mut g = PLAYER.lock().unwrap_or_else(|e| e.into_inner());
    let p = Player::with_shuffle(tracks, SHUFFLE.load(Acquire), seed);
    publish_now(&p);
    *g = Some(p);
}
/// Mission 89: mix values that differ between starts into the seed of the next playlist (call before `install`).
pub fn add_entropy(parts: &[u64]) {
    let mut s = SEED.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = vec![*s];
    all.extend_from_slice(parts);
    *s = mix_seed(&all);
}
/// Mission 89: change something about the playing track from the menu thread; queued music of the old track is dropped.
fn with_player<R>(f: impl FnOnce(&mut Player) -> R) -> Option<R> {
    let r = PLAYER.lock().ok()?.as_mut().map(|p| {
        let r = f(p);
        publish_now(p);
        r
    });
    if !crate::audio::session_active() {
        crate::audio::RING.request_clear();
    }
    r
}
pub fn shuffle() -> bool {
    SHUFFLE.load(Acquire)
}
/// Mission 89: Shuffle on / off now (the current track continues).
pub fn set_shuffle(on: bool) {
    SHUFFLE.store(on, Release);
    if let Ok(mut g) = PLAYER.lock() {
        if let Some(p) = g.as_mut() {
            p.set_shuffle(on);
        }
    }
}
/// Mission 89: the user's pause (menu music only; a game stops music anyway). Pausing keeps the decoder and the
/// position; playing again continues there.
pub fn paused() -> bool {
    PAUSED.load(Acquire)
}
pub fn set_paused(on: bool) {
    let was = PAUSED.swap(on, AcqRel);
    if on && !was && !crate::audio::session_active() {
        crate::audio::RING.request_clear();
    }
}
/// Mission 89: Next / Previous / a chosen track: starts at once and lifts a pause. Returns the new track index.
pub fn next() -> Option<usize> {
    PAUSED.store(false, Release);
    with_player(|p| {
        p.next();
        p.cur
    })
    .filter(|_| track_count() > 0)
}
pub fn previous() -> Option<usize> {
    PAUSED.store(false, Release);
    with_player(|p| {
        p.previous();
        p.cur
    })
    .filter(|_| track_count() > 0)
}
pub fn select(t: usize) -> bool {
    PAUSED.store(false, Release);
    with_player(|p| p.select(t)).unwrap_or(false)
}
/// Mission 89: the track that is (or will be) playing, when there is one.
pub fn now_playing() -> Option<usize> {
    let n = NOW.load(Acquire);
    (n != u32::MAX).then_some(n as usize)
}
/// Mission 89: readable names for the track list: the file name without ".mp3".
pub fn track_names() -> Vec<String> {
    PLAYER.lock().map(|g| g.as_ref().map_or(Vec::new(), |p| p.tracks.iter().map(|t| display_name(t)).collect())).unwrap_or_default()
}
pub fn display_name(p: &Path) -> String {
    let n = short(p);
    if is_mp3_name(&n) { n[..n.len() - 4].to_string() } else { n }
}
pub fn track_count() -> usize {
    PLAYER.lock().map(|g| g.as_ref().map_or(0, |p| p.tracks.len())).unwrap_or(0)
}
pub fn prefs() -> MusicPrefs {
    MusicPrefs { enabled: ENABLED.load(Acquire), volume: VOLUME.load(Acquire).min(100) as u8 }
}
/// Apply settings now (volume: from the next 10 ms of music; Off: the decoder is released within one mixer step and the
/// queued music is dropped; On: the current track starts again).
pub fn set_prefs(p: MusicPrefs) {
    let was = ENABLED.swap(p.enabled, AcqRel);
    VOLUME.store(p.volume.min(100) as u32, Release);
    if p.enabled && !was {
        if let Ok(mut g) = PLAYER.lock() {
            if let Some(pl) = g.as_mut() {
                pl.retry();
            }
        }
    }
    if !p.enabled && was && !crate::audio::session_active() {
        crate::audio::RING.request_clear();
    }
}
/// The menu is on screen (no game): music may play. Also lifts a pause a closed game may have left on the output.
pub fn enter_menu() {
    if !crate::audio::session_active() {
        crate::audio::RING.set_flag(crate::audio::FLAG_PAUSE, false);
    }
    MENU.store(true, Release);
}
/// A game is about to load: stop menu music and wait (at most `wait`) until the mixer thread released the decoder;
/// queued music frames are dropped. Returns true when released within the wait.
pub fn leave_menu(wait: Duration) -> bool {
    MENU.store(false, Release);
    let t = Instant::now();
    while OPEN.load(Acquire) && t.elapsed() < wait {
        std::thread::sleep(Duration::from_millis(2));
    }
    if !crate::audio::session_active() {
        crate::audio::RING.request_clear();
    }
    !OPEN.load(Acquire)
}
pub fn menu_active() -> bool {
    MENU.load(Acquire)
}
pub fn decoder_open() -> bool {
    OPEN.load(Acquire)
}
/// Mixer thread, while a game session exists: drop the decoder if it is still allocated (normally already done).
pub fn release_if_open() {
    if OPEN.load(Acquire) {
        if let Ok(mut g) = PLAYER.try_lock() {
            if let Some(p) = g.as_mut() {
                p.stop();
            }
            OPEN.store(false, Release);
        }
    }
}
/// Mixer thread, while NO game session exists (called from audio::pump under the session lock): top the ring up with
/// menu music, or release the decoder when music should not play. Returns frames queued.
pub fn pump_menu(scratch: &mut [i16]) -> u32 {
    use crate::audio::{MIX_CHUNK, RING, TARGET_FRAMES};
    let Ok(mut g) = PLAYER.try_lock() else { return 0 };
    let Some(pl) = g.as_mut() else { return 0 };
    let play = MENU.load(Acquire) && ENABLED.load(Acquire);
    if !play {
        if pl.is_open() {
            pl.stop();
        }
        OPEN.store(false, Release);
        for l in pl.log.drain(..) {
            log_line(l);
        }
        return 0;
    }
    if PAUSED.load(Acquire) {
        // Mission 89: the user's pause: nothing is produced; the decoder and position are kept for Play.
        OPEN.store(pl.is_open(), Release);
        return 0;
    }
    let vol = VOLUME.load(Acquire).min(100) as u8;
    let t = Instant::now();
    let mut total = 0u32;
    let chunk = (scratch.len() / 2).min(MIX_CHUNK);
    while RING.fill() < TARGET_FRAMES {
        let want = ((TARGET_FRAMES - RING.fill()) as usize).min(chunk);
        let n = pl.produce(&mut scratch[..want * 2], vol);
        if n == 0 {
            break;
        }
        total += RING.push(&scratch[..n * 2]) as u32;
        if n < want {
            break;
        }
    }
    OPEN.store(pl.is_open(), Release);
    publish_now(pl);
    for l in pl.log.drain(..) {
        log_line(l);
    }
    if total > 0 {
        DECODE_US.fetch_add(t.elapsed().as_micros() as u32, Relaxed);
        FRAMES_OUT.fetch_add(total, Relaxed);
    }
    total
}
/// One line for the log / diagnostics.
pub fn status_line() -> String {
    let p = prefs();
    let (n, cur, gave_up) = PLAYER
        .lock()
        .map(|g| g.as_ref().map_or((0, 0, false), |p| (p.tracks.len(), p.cur, p.gave_up)))
        .unwrap_or((0, 0, false));
    let secs = FRAMES_OUT.load(Relaxed) as f64 / OUT_RATE as f64;
    let ms = DECODE_US.load(Relaxed) as f64 / 1000.0;
    format!(
        "Menu music: {} ({}%), {} MP3 file(s) in {MUSIC_DIR}{}{}, shuffle {}; played {:.1} s, decode CPU {:.1} ms ({:.2}%)",
        if p.enabled { "on" } else { "off" },
        p.volume,
        n,
        if n > 0 { format!(", track {}", cur + 1) } else { String::new() },
        if gave_up { ", stopped: no playable file" } else if PAUSED.load(Relaxed) { ", paused" } else { "" },
        if SHUFFLE.load(Relaxed) { "on" } else { "off" },
        secs,
        ms,
        if secs > 0.0 { ms / 10.0 / secs } else { 0.0 }
    )
}

#[cfg(test)]
#[path = "music_m88_tests.rs"]
mod m88_tests;
#[cfg(test)]
#[path = "music_m89_tests.rs"]
mod m89_tests;
