//! Flash SharedObject persistence on the SD card (Ruffle `StorageBackend`).
//!
//! Ruffle names every SharedObject by origin + movie path + object name
//! (e.g. "localhost/sd/wiiflash/games/game.swf/best"), so data is already
//! separated per SWF/origin and stable across restarts as long as the SWF
//! keeps its path. Each name maps to one file in the saves directory:
//!   <sanitised name, max 80 chars>_<64-bit FNV-1a of the full name>.sol
//! Only [A-Za-z0-9._-] survive sanitising, so names can never escape the
//! directory. File contents: b"WFSO" | u32 len | u32 crc32 | data.
//!
//! Write protocol (FAT has no atomic replace): write+sync `X.new`, remove `X.sol`,
//! rename `X.new` -> `X.sol`. Read prefers a valid `X.sol`, else a valid
//! `X.new`, so an interrupted write leaves either the old or the new data.
use ruffle_core::backend::storage::StorageBackend;
use std::path::{Path, PathBuf};

pub struct SdStorage {
    dir: PathBuf,
    pub writes_ok: u32,
    pub writes_failed: u32,
    pub last_error: Option<String>,
    /// Mission 124 (E3): per SharedObject name, a 128-bit fingerprint (two FNV-1a 64 hashes with different seeds) and
    /// the length of what is known to be on the card (written by this session, or read back equal at the first flush).
    /// A flush of identical data writes nothing. At most SAME_MAX names (then no new entries: those names always write).
    same: Vec<(u64, [u64; 2], usize)>,
}

/// Mission 124 (E3): flushes (put calls), flushes that wrote nothing because the card already held the same data,
/// microseconds spent in put (all), and bytes written. Cumulative since boot (wrapping).
pub mod m124c {
    use std::sync::atomic::AtomicU32;
    pub static PUTS: AtomicU32 = AtomicU32::new(0);
    pub static SAME: AtomicU32 = AtomicU32::new(0);
    pub static US: AtomicU32 = AtomicU32::new(0);
    pub static BYTES: AtomicU32 = AtomicU32::new(0);
    /// false = every flush writes (m124-saves-off.txt / m124-off.txt = Mission 123).
    pub static SKIP_SAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
}
const SAME_MAX: usize = 64;

fn fp(v: &[u8]) -> [u64; 2] {
    let mut a: u64 = 0xcbf29ce484222325;
    let mut b: u64 = 0x84222325cbf29ce4;
    for &x in v {
        a = (a ^ x as u64).wrapping_mul(0x100000001b3);
        b = (b ^ x as u64).wrapping_mul(0x1000193_0000_01b3 | 1);
    }
    [a, b ^ (v.len() as u64).rotate_left(17)]
}

const MAGIC: &[u8; 4] = b"WFSO";
/// Ruffle itself imposes no limit; keep a sane cap so a runaway game cannot fill the card.
pub const MAX_SO_BYTES: usize = 4 << 20;

fn fnv1a64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

pub fn file_stem_for(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    s = s.trim_start_matches('.').to_string();
    if s.len() > 80 {
        s.truncate(80);
    }
    format!("{s}_{:016x}", fnv1a64(name))
}

fn decode(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 12 || &bytes[..4] != MAGIC {
        return None;
    }
    let len = u32::from_le_bytes(bytes[4..8].try_into().ok()?) as usize;
    let crc = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let data = bytes.get(12..12 + len)?;
    (bytes.len() == 12 + len && crc32(data) == crc).then(|| data.to_vec())
}

fn encode(data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(12 + data.len());
    v.extend_from_slice(MAGIC);
    v.extend_from_slice(&(data.len() as u32).to_le_bytes());
    v.extend_from_slice(&crc32(data).to_le_bytes());
    v.extend_from_slice(data);
    v
}

/// Create `p` and missing parents, never trying to create a device root such
/// as "sd:" (std's create_dir_all would ask libfat to mkdir/stat it).
pub fn ensure_dir(p: &Path) -> std::io::Result<()> {
    if p.is_dir() {
        return Ok(());
    }
    match std::fs::create_dir(p) {
        Ok(()) => Ok(()),
        Err(_) if p.is_dir() => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match p.parent() {
                Some(parent) if !parent.as_os_str().is_empty() && !parent.to_string_lossy().ends_with(':') => {
                    ensure_dir(parent)?;
                    std::fs::create_dir(p).or_else(|e| if p.is_dir() { Ok(()) } else { Err(e) })
                }
                _ => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

impl SdStorage {
    pub fn new(dir: impl AsRef<Path>) -> Self {
        Self { dir: dir.as_ref().to_path_buf(), writes_ok: 0, writes_failed: 0, last_error: None, same: Vec::new() }
    }
    fn paths(&self, name: &str) -> (PathBuf, PathBuf) {
        let stem = file_stem_for(name);
        (self.dir.join(format!("{stem}.sol")), self.dir.join(format!("{stem}.new")))
    }
    fn try_put(&self, name: &str, value: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        if value.len() > MAX_SO_BYTES {
            return Err(std::io::Error::other(format!("SharedObject too large ({} bytes)", value.len())));
        }
        ensure_dir(&self.dir)?;
        let (main, new) = self.paths(name);
        {
            let mut f = std::fs::File::create(&new)?;
            f.write_all(&encode(value))?;
            // Best effort: not every filesystem layer implements fsync.
            let _ = f.sync_all();
        }
        // Verify what reached the card before replacing the old copy.
        if decode(&std::fs::read(&new)?).as_deref() != Some(value) {
            return Err(std::io::Error::other("read-back verification failed"));
        }
        match std::fs::remove_file(&main) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        std::fs::rename(&new, &main)
    }
}

impl SdStorage {
    /// What `get` reads, without the Mission 107 input-recording note.
    fn read_card(&self, name: &str) -> Option<Vec<u8>> {
        let (main, new) = self.paths(name);
        std::fs::read(&main).ok().and_then(|b| decode(&b)).or_else(|| std::fs::read(&new).ok().and_then(|b| decode(&b)))
    }
}

impl StorageBackend for SdStorage {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        let v = self.read_card(name);
        crate::inputrec::note_save_read(name, v.as_deref()); // Mission 107: recorded while an input recording runs
        v
    }
    fn put(&mut self, name: &str, value: &[u8]) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        let t0 = std::time::Instant::now();
        m124c::PUTS.fetch_add(1, Relaxed);
        let r = self.put_m124(name, value);
        m124c::US.fetch_add(t0.elapsed().as_micros().min(u32::MAX as u128) as u32, Relaxed);
        r
    }
    fn remove_key(&mut self, name: &str) {
        let (main, new) = self.paths(name);
        let key = fnv1a64(name);
        self.same.retain(|e| e.0 != key);
        let _ = std::fs::remove_file(main);
        let _ = std::fs::remove_file(new);
    }
}

impl SdStorage {
    /// Mission 124 (E3): a flush whose data the card already holds writes nothing (Run 3 flushes its saves while
    /// playing; on a real SD card each write is create + write + fsync + read-back + remove + rename). The first flush
    /// of a name in a session compares with the file on the card (a read, much cheaper than the write).
    fn put_m124(&mut self, name: &str, value: &[u8]) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        let skip = m124c::SKIP_SAME.load(Relaxed);
        let key = fnv1a64(name);
        let f = fp(value);
        if skip {
            let known = self.same.iter().find(|e| e.0 == key).map(|e| (e.1, e.2));
            let same = match known {
                Some((kf, kl)) => kf == f && kl == value.len(),
                None if self.same.len() < SAME_MAX => self.read_card(name).is_some_and(|old| old.len() == value.len() && old == value),
                None => false,
            };
            if same {
                if known.is_none() && self.same.len() < SAME_MAX {
                    self.same.push((key, f, value.len()));
                }
                m124c::SAME.fetch_add(1, Relaxed);
                self.writes_ok += 1;
                return true;
            }
        }
        // the card's copy is about to change: forget it until the write succeeded
        self.same.retain(|e| e.0 != key);
        match self.try_put(name, value) {
            Ok(()) => {
                self.writes_ok += 1;
                m124c::BYTES.fetch_add(value.len() as u32, Relaxed);
                if skip && self.same.len() < SAME_MAX {
                    self.same.push((key, f, value.len()));
                }
                true
            }
            Err(e) => {
                self.writes_failed += 1;
                self.last_error = Some(format!("save '{name}': {e}"));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_recovery() {
        let dir = std::env::temp_dir().join(format!("wiiflash-so-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = SdStorage::new(dir.join("nested").join("saves"));
        let name = "localhost/sd/wiiflash/games/game.swf/best";
        assert_eq!(s.get(name), None);
        assert!(s.put(name, b"hello"));
        assert_eq!(s.get(name).as_deref(), Some(&b"hello"[..]));
        assert!(s.put(name, b"second"));
        assert_eq!(s.get(name).as_deref(), Some(&b"second"[..]));
        // Interrupted write after the old copy was removed: only X.new exists.
        let (main, new) = s.paths(name);
        std::fs::rename(&main, &new).unwrap();
        assert_eq!(s.get(name).as_deref(), Some(&b"second"[..]));
        // Corrupt main + no .new => treated as missing, never as garbage data.
        std::fs::write(&main, b"WFSOgarbage").unwrap();
        std::fs::remove_file(&new).unwrap();
        assert_eq!(s.get(name), None);
        s.remove_key(name);
        assert!(!main.exists());
        assert!(dir.join("nested").join("saves").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn names_are_sanitised() {
        let a = file_stem_for("../../etc/passwd");
        assert!(!a.contains('/') && !a.starts_with('.'), "{a}");
        assert_ne!(file_stem_for("a/b"), file_stem_for("a_b"));
    }

    #[test]
    fn m124_same_data_is_not_written_again() {
        use std::sync::atomic::Ordering::Relaxed;
        let dir = std::env::temp_dir().join(format!("wiiflash-so-m124-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = SdStorage::new(&dir);
        let name = "localhost/sd/wiiflash/games/run.swf/save";
        let (main, _) = s.paths(name);
        assert!(s.put(name, b"abc"));
        let t1 = std::fs::metadata(&main).unwrap().modified().unwrap();
        let same0 = m124c::SAME.load(Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(s.put(name, b"abc")); // identical: nothing written
        assert_eq!(std::fs::metadata(&main).unwrap().modified().unwrap(), t1);
        assert!(m124c::SAME.load(Relaxed) > same0);
        assert!(s.put(name, b"abd")); // changed: written
        assert_eq!(s.get(name).as_deref(), Some(&b"abd"[..]));
        // a new session: the first flush compares with the card
        let mut s2 = SdStorage::new(&dir);
        let t2 = std::fs::metadata(&main).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(s2.put(name, b"abd"));
        assert_eq!(std::fs::metadata(&main).unwrap().modified().unwrap(), t2);
        assert!(s2.put(name, b"xyz"));
        assert_eq!(s2.get(name).as_deref(), Some(&b"xyz"[..]));
        // removed key: the next flush writes again
        s2.remove_key(name);
        assert!(s2.put(name, b"xyz"));
        assert_eq!(s2.get(name).as_deref(), Some(&b"xyz"[..]));
        // switch off: identical data is written again
        m124c::SKIP_SAME.store(false, Relaxed);
        let t3 = std::fs::metadata(&main).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(s2.put(name, b"xyz"));
        m124c::SKIP_SAME.store(true, Relaxed);
        assert_ne!(std::fs::metadata(&main).unwrap().modified().unwrap(), t3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
