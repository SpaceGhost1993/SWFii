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
        Self { dir: dir.as_ref().to_path_buf(), writes_ok: 0, writes_failed: 0, last_error: None }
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

impl StorageBackend for SdStorage {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        let (main, new) = self.paths(name);
        let v = std::fs::read(&main).ok().and_then(|b| decode(&b)).or_else(|| std::fs::read(&new).ok().and_then(|b| decode(&b)));
        crate::inputrec::note_save_read(name, v.as_deref()); // Mission 107: recorded while an input recording runs
        v
    }
    fn put(&mut self, name: &str, value: &[u8]) -> bool {
        match self.try_put(name, value) {
            Ok(()) => {
                self.writes_ok += 1;
                true
            }
            Err(e) => {
                self.writes_failed += 1;
                self.last_error = Some(format!("save '{name}': {e}"));
                false
            }
        }
    }
    fn remove_key(&mut self, name: &str) {
        let (main, new) = self.paths(name);
        let _ = std::fs::remove_file(main);
        let _ = std::fs::remove_file(new);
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
}
