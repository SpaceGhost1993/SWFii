//! WiiFlash Mission 119 (S2-S5): external MP3 files played straight from the SD card.
//!
//! ```text
//!  Sound.load / loadSound of a local .mp3 (navigator: wiiflash_local_file)
//!    -> AudioMixer::wiiflash_register_mp3_file: only a FileRef (path, offset, length) + the length/rate read from the
//!       first frame headers (the same symphonia reader as the in-memory path, so the same Sound.length)
//!  play() -> LazyMp3 (a SeekableDecoder): opens the file and reads it in pieces through symphonia's 64 KiB
//!            MediaSourceStream while the mixer pulls samples; nothing else of the file is ever in memory
//! ```
//!
//! * Bounds: at most `MAX_STREAMS` streamed sounds play at once (each holds one open file, a 64 KiB read buffer and the
//!   MP3 decoder state, about 100 KiB); a play() beyond that reads its file whole into memory for as long as it plays
//!   (the Mission 118 behaviour), and only when that memory is not there it is refused like a sound that cannot be
//!   decoded (logged). A file that cannot be opened again mid-game plays as silence (logged).
//! * play() opens the file and positions the decoder on the game thread; the mixer thread then only reads onward
//!   (a loop restart at a non-zero start offset re-reads the file up to that offset).
//! * Reads happen where samples are pulled: on the mixer thread (as the menu music does), plus the first header read
//!   when play() builds the stream. Reads are in symphonia's block sizes (up to 32 KiB).
//! * `ENABLED` is set by the frontend per game session (switch m119-mp3stream-off.txt = the old whole-file path).
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use super::decoders::{Decoder, SeekableDecoder};

/// Streaming of local MP3 files on/off (frontend, per session).
pub static ENABLED: AtomicBool = AtomicBool::new(false);
/// Streamed sounds playing at once, at most.
pub const MAX_STREAMS: u32 = 8;
/// Files larger than this are refused by the frontend's navigator anyway; a FileRef never claims more.
pub const MAX_FILE: u64 = 64 << 20;

pub fn enabled() -> bool {
    ENABLED.load(Relaxed)
}

/// Statistics (Measure Gameplay / load log / tests). 32-bit counters, wrapping.
pub struct Stats {
    /// Sounds registered as files.
    pub registered: AtomicU32,
    /// Streams started (play()).
    pub started: AtomicU32,
    /// play() with MAX_STREAMS streams playing: played from the whole file read into memory, or refused (no memory).
    pub in_memory: AtomicU32,
    pub refused: AtomicU32,
    /// A file could not be opened or decoded when a stream started (played as silence).
    pub open_failures: AtomicU32,
    /// Streams playing now (an open file each), and the most seen.
    pub open: AtomicU32,
    pub peak_open: AtomicU32,
    /// SD reads by streams, bytes read, the slowest read (microseconds).
    pub reads: AtomicU32,
    pub read_kib: AtomicU32,
    pub worst_read_us: AtomicU32,
}
pub static STATS: Stats = Stats {
    registered: AtomicU32::new(0),
    started: AtomicU32::new(0),
    in_memory: AtomicU32::new(0),
    refused: AtomicU32::new(0),
    open_failures: AtomicU32::new(0),
    open: AtomicU32::new(0),
    peak_open: AtomicU32::new(0),
    reads: AtomicU32::new(0),
    read_kib: AtomicU32::new(0),
    worst_read_us: AtomicU32::new(0),
};

/// Resets the counters (new session). `open` is left alone: it counts live objects.
pub fn reset() {
    for c in [&STATS.registered, &STATS.started, &STATS.in_memory, &STATS.refused, &STATS.open_failures, &STATS.reads, &STATS.read_kib,
        &STATS.worst_read_us] {
        c.store(0, Relaxed);
    }
    STATS.peak_open.store(STATS.open.load(Relaxed), Relaxed);
    if let Ok(mut l) = LOG.lock() {
        l.clear();
    }
}

/// One line per noteworthy event, drained by the frontend into its load log. Bounded.
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// WiiFlash Mission 142 (A2): see crate::wiiflash_m142::prewarm.
pub fn m142_prewarm() {
    drop(LOG.lock());
}
const LOG_MAX: usize = 64;
pub fn log(s: String) {
    if let Ok(mut l) = LOG.lock() {
        if l.len() < LOG_MAX {
            l.push(s);
        }
    }
}
pub fn take_log() -> Vec<String> {
    LOG.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default()
}

/// S4: Sound.loadCompressedDataFromByteArray of at least BYTES_MIN bytes: the frontend writes the bytes to a file in its
/// media cache (removed when the game ends) and the sound is streamed from it, so the mixer keeps no copy (the game's
/// own ByteArray is the game's business). None = keep the copy in memory as before.
pub type BytesHook = fn(&[u8]) -> Option<PathBuf>;
static BYTES_HOOK: std::sync::RwLock<Option<BytesHook>> = std::sync::RwLock::new(None);
pub const BYTES_MIN: usize = 256 << 10;
pub fn set_bytes_hook(h: Option<BytesHook>) {
    if let Ok(mut g) = BYTES_HOOK.write() {
        *g = h;
    }
}
pub fn spill_bytes(data: &[u8]) -> Option<PathBuf> {
    if !enabled() || data.len() < BYTES_MIN {
        return None;
    }
    let h = BYTES_HOOK.read().ok().and_then(|g| *g)?;
    h(data)
}

/// Where a streamed sound's bytes are: `len` bytes from `offset` in the file at `path`.
#[derive(Debug, Clone)]
pub struct FileRef {
    pub path: PathBuf,
    pub offset: u64,
    pub len: u64,
}

impl FileRef {
    pub fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// A window (offset, len) of a file as a seekable symphonia media source. `counted` sources (playing streams) are
/// included in `STATS.open` while they exist.
pub struct FileSource {
    file: std::fs::File,
    start: u64,
    len: u64,
    pos: u64,
    counted: bool,
}

impl FileSource {
    pub fn open(r: &FileRef, counted: bool) -> io::Result<Self> {
        let mut file = std::fs::File::open(&r.path)?;
        if r.offset != 0 {
            file.seek(SeekFrom::Start(r.offset))?;
        }
        if counted {
            let n = STATS.open.fetch_add(1, Relaxed) + 1;
            STATS.peak_open.fetch_max(n, Relaxed);
        }
        Ok(Self { file, start: r.offset, len: r.len, pos: 0, counted })
    }
}

impl Drop for FileSource {
    fn drop(&mut self) {
        if self.counted {
            STATS.open.fetch_sub(1, Relaxed);
        }
    }
}

impl Read for FileSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.len.saturating_sub(self.pos);
        let n = (buf.len() as u64).min(left) as usize;
        if n == 0 {
            return Ok(0);
        }
        let t = std::time::Instant::now();
        let k = self.file.read(&mut buf[..n])?;
        let us = t.elapsed().as_micros().min(u32::MAX as u128) as u32;
        self.pos += k as u64;
        STATS.reads.fetch_add(1, Relaxed);
        STATS.read_kib.fetch_add((k as u32).div_ceil(1024), Relaxed);
        STATS.worst_read_us.fetch_max(us, Relaxed);
        Ok(k)
    }
}

impl Seek for FileSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let new = match to {
            SeekFrom::Start(p) => p as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
            SeekFrom::End(d) => self.len as i128 + d as i128,
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"));
        }
        let new = (new as u64).min(self.len);
        self.file.seek(SeekFrom::Start(self.start + new))?;
        self.pos = new;
        Ok(new)
    }
}

#[cfg(feature = "mp3")]
impl symphonia::core::io::MediaSource for FileSource {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

/// The whole file window in memory (S5: a play beyond MAX_STREAMS). Err = no memory or the file cannot be read.
/// Mission 121 (switch m121-nocopy-off.txt): sound bytes read from the SD card stay in the Vec they were read into
/// (no second full-size copy while starting a sound).
pub static M121_NOCOPY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn read_whole(r: &FileRef) -> Result<Vec<u8>, String> {
    let mut v = Vec::new();
    v.try_reserve_exact(r.len as usize).map_err(|_| format!("no memory for {} bytes", r.len))?;
    let mut f = FileSource::open(r, false).map_err(|e| e.to_string())?;
    f.read_to_end(&mut v).map_err(|e| e.to_string())?;
    Ok(v)
}

/// The bytes an ID3 reader looks at (`Tag::read_from2` reads an ID3v2 tag at the start only): the tag, or the first 10
/// bytes when there is none. Bounded to 1 MiB (a bigger tag - album art - is cut and its ID3 info is then not read).
pub fn id3_head(r: &FileRef) -> Vec<u8> {
    let Ok(mut f) = FileSource::open(r, false) else { return Vec::new() };
    let mut h = [0u8; 10];
    let mut got = 0;
    while got < 10 {
        match f.read(&mut h[got..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    let mut v = h[..got].to_vec();
    if got == 10 && &h[..3] == b"ID3" {
        let size = h[6..10].iter().fold(0u64, |a, b| (a << 7) | u64::from(b & 0x7F));
        let want = (size + if h[5] & 0x10 != 0 { 10 } else { 0 }).min((1 << 20) - 10) as usize;
        let mut rest = vec![0u8; want];
        let mut k = 0;
        while k < want {
            match f.read(&mut rest[k..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => k += n,
            }
        }
        rest.truncate(k);
        v.extend_from_slice(&rest);
    }
    v
}

/// Sample rate, length in sample frames and channel count of an MP3 file window (reads only its first frames).
#[cfg(feature = "mp3")]
pub fn metadata(r: &FileRef) -> Result<(u16, u32, u8), super::DecodeError> {
    let src = FileSource::open(r, false).map_err(|e| super::DecodeError::WiiflashMedia(format!("{}: {e}", r.name())))?;
    let (m, ch) = super::decoders::mp3_metadata_from_source(Box::new(src))?;
    Ok((m.sample_rate, m.num_sample_frames, ch))
}

/// A streamed MP3: the real decoder is created on the first sample or seek (opening the file then), so a sound that
/// is registered but never played costs no file handle and no buffers.
#[cfg(feature = "mp3")]
pub struct LazyMp3 {
    r: Arc<FileRef>,
    rate: u16,
    channels: u8,
    inner: Option<super::decoders::Mp3Decoder>,
    dead: bool,
}

#[cfg(feature = "mp3")]
impl LazyMp3 {
    pub fn new(r: Arc<FileRef>, rate: u16, channels: u8) -> Self {
        STATS.started.fetch_add(1, Relaxed);
        Self { r, rate, channels, inner: None, dead: false }
    }
    /// Opens the file and reads the first frame headers now (play() calls this on the game thread, so the mixer
    /// thread only ever reads further MP3 data). A failure is logged once; the sound then plays as silence.
    pub fn prepare(&mut self) {
        let _ = self.ensure();
    }
    fn ensure(&mut self) -> Option<&mut super::decoders::Mp3Decoder> {
        if self.inner.is_none() && !self.dead {
            let made = FileSource::open(&self.r, true)
                .map_err(|e| e.to_string())
                .and_then(|s| super::decoders::Mp3Decoder::new_from_source(Box::new(s)).map_err(|e| e.to_string()));
            match made {
                Ok(d) => self.inner = Some(d),
                Err(e) => {
                    self.dead = true;
                    STATS.open_failures.fetch_add(1, Relaxed);
                    log(format!("M119 stream {}: cannot play ({e}); silence", self.r.name()));
                }
            }
        }
        self.inner.as_mut()
    }
}

#[cfg(feature = "mp3")]
impl Iterator for LazyMp3 {
    type Item = [i16; 2];
    #[inline]
    fn next(&mut self) -> Option<[i16; 2]> {
        match &mut self.inner {
            Some(d) => d.next(),
            None => self.ensure()?.next(),
        }
    }
}

#[cfg(feature = "mp3")]
impl Decoder for LazyMp3 {
    fn num_channels(&self) -> u8 {
        self.channels
    }
    fn sample_rate(&self) -> u16 {
        self.rate
    }
}

#[cfg(feature = "mp3")]
impl SeekableDecoder for LazyMp3 {
    fn reset(&mut self) {
        // A decoder not created yet is at the start already.
        if let Some(d) = &mut self.inner {
            d.reset();
        }
    }
    fn seek_to_sample_frame(&mut self, frame: u32) {
        if frame == 0 && self.inner.is_none() {
            return;
        }
        if let Some(d) = self.ensure() {
            d.seek_to_sample_frame(frame);
        }
    }
}
