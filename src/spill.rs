//! Mission 118 (R4): large media payloads of the root SWF are kept on the SD card instead of in memory.
//!
//! After a SWF is loaded and hashed, `compact` walks the top-level tags of its decompressed body and moves the payload of
//! every large DefineSound / DefineBitsJPEG2/3/4 / DefineBitsLossless(2) tag (>= MIN_PAYLOAD bytes) into a
//! cache file SD:/wiiflash/cache/<sha256>.media, leaving a 16-byte marker (swf::wiiflash_spill) in the body; the body
//! is then compacted in place and shrunk. Code that needs the bytes resolves the marker: the entry is read from the
//! card and checked against its CRC-32 (a mismatch = the media is treated as corrupt, logged, and the cache file is
//! removed so the next start writes it again). Tag lengths and JPEG3/4 alpha offsets are rewritten to match.
//!
//! The cache file is written once per SWF content (name = the SWF's SHA-256) and reused at later starts when its header
//! matches (same SHA-256, same entry table). The cache folder is bounded (CACHE_CAP bytes; the oldest .media files
//! SWFii wrote are removed first). Only SWFs with at least MIN_TOTAL bytes of such payloads are changed.
//! Switch: m118-media-ondemand-off.txt (or m118-off.txt) = the whole body stays in memory as before.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use swf::wiiflash_spill::{make_marker, MARKER_LEN};

pub static ON: AtomicBool = AtomicBool::new(true);
/// Mission 119 (C2-C4): size limit with a free-space reserve, least-recently-used removal, start-up cleanup of entries
/// for games that are gone and of old/broken files. Switch m119-cachelimit-off.txt = Mission 118 (CACHE_CAP, oldest
/// file first, no cleanup).
pub static M119: AtomicBool = AtomicBool::new(true);
/// The cache limit in MiB (browser.txt `media_cache_mib`, 0..=512; 0 = no cache: media stays in memory).
pub static LIMIT_MIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(512);
/// What the cache always leaves free on the card.
pub const KEEP_FREE: u64 = 256 << 20;
const LRU_FILE: &str = "lru.txt";
const LRU_MAX: usize = 4096;
static CLEANED: AtomicBool = AtomicBool::new(false);
/// The game file whose media is being cached (recorded in lru.txt for the cleanup of games that are gone).
pub(crate) static GAME: Mutex<String> = Mutex::new(String::new());

/// Mission 119: the game about to be loaded (call before `compact`).
pub fn set_game(path: &str) {
    if let Ok(mut g) = GAME.lock() {
        *g = path.to_string();
    }
}

/// Parses `media_cache_mib` from browser.txt text (None: no such line or no number; values above 512 are 512).
pub fn parse_limit(text: &str) -> Option<u32> {
    text.lines().filter(|l| !l.trim_start().starts_with('#')).find_map(|l| {
        let (k, v) = l.split_once('=')?;
        if !k.trim().eq_ignore_ascii_case("media_cache_mib") {
            return None;
        }
        v.trim().parse::<u32>().ok().map(|n| n.min(512))
    })
}

/// Free bytes on the card holding the cache (None: unknown; then only the size limit applies).
fn free_bytes() -> Option<u64> {
    #[cfg(target_os = "rvl-ios")]
    {
        unsafe extern "C" {
            fn wiiflash_m119_free_bytes(path: *const core::ffi::c_char) -> u64;
        }
        let v = unsafe { wiiflash_m119_free_bytes(c"sd:/".as_ptr()) };
        return (v != u64::MAX).then_some(v);
    }
    #[cfg(not(target_os = "rvl-ios"))]
    std::env::var("WIIFLASH_M119_FREE_MIB").ok().and_then(|v| v.parse::<u64>().ok()).map(|m| m << 20)
}

/// The cache's byte limit now: min(limit, what is ours + free - KEEP_FREE).
fn allowed(ours: u64) -> u64 {
    let lim = (LIMIT_MIB.load(Relaxed) as u64) << 20;
    match free_bytes() {
        Some(f) => lim.min((ours + f).saturating_sub(KEEP_FREE)),
        None => lim,
    }
}

fn is_media_name(n: &str) -> bool {
    n.len() == 70 && n.ends_with(".media") && n[..64].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Mission 148 (D2): fixes of the cache's file handling (switch m148-off.txt; PC WIIFLASH_M148_CACHE_OFF):
/// - a file is removed only when it is positively SWFii's: its name AND its first 8 bytes (SWFIIMED); an empty
///   unfinished .tmp of SWFii's name has nothing to lose and is removed too. A same-named file without the magic is
///   left alone (counted, reported) and never counted as cache;
/// - this game's ByteArray sound files (snd-N.mp3) count against the limit (before: only .media files counted);
/// - a game on a drive that is not mounted at this start (usb:/ unplugged) is not "gone": its cache file stays;
/// - the start-up cleanup also runs before the first sound file (before: only before the first media file).
pub static M148: AtomicBool = AtomicBool::new(true);
/// files with SWFii's cache name but not its content: left alone (Measure / load log)
pub static FOREIGN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Some(true): the file starts with SWFii's magic; Some(false): it does not (or is shorter); None: it cannot be read.
fn has_magic(p: &std::path::Path) -> Option<bool> {
    let mut f = std::fs::File::open(p).ok()?;
    let mut h = [0u8; 8];
    Some(f.read_exact(&mut h).is_ok() && &h == FILE_MAGIC)
}

/// Mission 148 (D2): false when the game's drive (`usb:/`, `sd:/`) is not mounted now: the game is not gone, only
/// unreachable at this start.
fn drive_mounted(game: &str) -> bool {
    match game.find(":/").or_else(|| game.find(":\\")) {
        Some(k) if k > 0 && k <= 8 && game[..k].bytes().all(|b| b.is_ascii_alphanumeric()) => {
            std::fs::metadata(format!("{}:/", &game[..k])).is_ok()
        }
        _ => true,
    }
}

/// lru.txt: one line per cache file, `<sha> <use counter> <game path>`; the newest use has the highest counter.
fn lru_read() -> Vec<(String, u64, String)> {
    let Ok(t) = std::fs::read_to_string(format!("{}/{LRU_FILE}", cache_dir())) else { return Vec::new() };
    t.lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, ' ');
            let sha = it.next()?.to_ascii_lowercase();
            let n = it.next()?.parse().ok()?;
            (sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| (sha, n, it.next().unwrap_or("").to_string()))
        })
        .take(LRU_MAX)
        .collect()
}
fn lru_write(v: &[(String, u64, String)]) {
    let dir = cache_dir();
    let (tmp, path) = (format!("{dir}/{LRU_FILE}.tmp"), format!("{dir}/{LRU_FILE}"));
    let text: String = v.iter().take(LRU_MAX).map(|(s, n, g)| format!("{s} {n} {g}\n")).collect();
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::rename(&tmp, &path);
    }
}
/// Marks `sha` as just used (by the game GAME).
fn lru_touch(sha: &str) {
    let mut v = lru_read();
    let top = v.iter().map(|e| e.1).max().unwrap_or(0) + 1;
    let game = GAME.lock().map(|g| g.clone()).unwrap_or_default();
    v.retain(|e| e.0 != sha);
    v.push((sha.to_string(), top, game));
    lru_write(&v);
}

/// Mission 119 (S4): sound bytes of this game written to the cache (`snd-<n>.mp3`), removed when the game ends.
pub(crate) static SND_FILES: Mutex<Vec<String>> = Mutex::new(Vec::new());
const SND_MAX_FILES: usize = 64;

fn is_snd_name(n: &str) -> bool {
    n.starts_with("snd-") && n.ends_with(".mp3") && n.len() <= 20 && n[4..n.len() - 4].bytes().all(|b| b.is_ascii_digit())
}

/// The hook of ruffle_core's wiiflash_m119::spill_bytes: writes `data` (temp file, renamed, length checked) into the
/// cache folder under the same limit and free-space rules as the media files. None = keep the bytes in memory.
pub fn sound_bytes(data: &[u8]) -> Option<std::path::PathBuf> {
    if !ON.load(Relaxed) || !M119.load(Relaxed) || LIMIT_MIB.load(Relaxed) == 0 {
        return None;
    }
    if M148.load(Relaxed) {
        let c = cleanup(); // once per boot: leftover sound files of a game that did not end normally go first
        if !c.is_empty() {
            crate::m117::load_log(&c);
        }
    }
    let mut list = SND_FILES.lock().ok()?;
    if list.len() >= SND_MAX_FILES {
        return None;
    }
    let dir = cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = format!("{dir}/snd-{}.mp3", list.len());
    let busy: Vec<String> = in_use().into_iter().chain(list.iter().cloned()).collect();
    if let Err(e) = make_room(data.len() as u64, &path, &busy) {
        crate::m117::load_log(&format!("M119 ByteArray sound ({} KiB): kept in memory: {e}", data.len() / 1024));
        return None;
    }
    let tmp = format!("{path}.tmp");
    let ok = std::fs::write(&tmp, data).is_ok()
        && std::fs::metadata(&tmp).is_ok_and(|m| m.len() == data.len() as u64)
        && { let _ = std::fs::remove_file(&path); std::fs::rename(&tmp, &path).is_ok() };
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        crate::m117::load_log(&format!("M119 ByteArray sound ({} KiB): could not be written to the card; kept in memory", data.len() / 1024));
        return None;
    }
    crate::m117::load_log(&format!("M119 ByteArray sound: {} KiB streamed from {path}", data.len() / 1024));
    list.push(path.clone());
    Some(std::path::PathBuf::from(path))
}

/// Mission 119 (C4): once per boot, before the first cache use: removes leftover .tmp files of interrupted writes, .media
/// files of an old format or with a broken header, and the files of games that are no longer on the card (as recorded
/// in lru.txt). Only SWFii's own file names are touched. Returns a log note (empty: nothing removed).
pub fn cleanup() -> String {
    if !M119.load(Relaxed) || CLEANED.swap(true, Relaxed) {
        return String::new();
    }
    let dir = cache_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else { return String::new() };
    let lru = lru_read();
    let (mut tmp, mut old, mut gone) = (0, 0, 0);
    let mut kept = Vec::new();
    for e in rd.flatten().take(LRU_MAX) {
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        if n.len() == 74 && n.ends_with(".media.tmp") && is_media_name(&n[..70]) {
            if M148.load(Relaxed)
                && has_magic(&e.path()) != Some(true)
                && !e.metadata().is_ok_and(|m| m.len() == 0)
            {
                FOREIGN.fetch_add(1, Relaxed);
                continue; // not positively SWFii's: left alone
            }
            if std::fs::remove_file(e.path()).is_ok() {
                tmp += 1;
            }
            continue;
        }
        if is_snd_name(&n) || (n.ends_with(".tmp") && is_snd_name(&n[..n.len() - 4])) {
            // S4 sound files of a game that did not end normally
            if std::fs::remove_file(e.path()).is_ok() {
                tmp += 1;
            }
            continue;
        }
        if !is_media_name(&n) {
            continue;
        }
        let mut h = [0u8; 12];
        let ok = std::fs::File::open(e.path()).and_then(|mut f| f.read_exact(&mut h)).is_ok()
            && &h[..8] == FILE_MAGIC
            && u32::from_le_bytes(h[8..12].try_into().unwrap()) == FILE_VERSION;
        if !ok && M148.load(Relaxed) && has_magic(&e.path()) != Some(true) {
            FOREIGN.fetch_add(1, Relaxed);
            continue; // SWFii's name but not its content: left alone
        }
        if !ok {
            if std::fs::remove_file(e.path()).is_ok() {
                old += 1;
            }
            continue;
        }
        let sha = &n[..64];
        if let Some(l) = lru.iter().find(|l| l.0 == sha) {
            if !l.2.is_empty() && std::fs::metadata(&l.2).is_err() && (!M148.load(Relaxed) || drive_mounted(&l.2)) {
                if std::fs::remove_file(e.path()).is_ok() {
                    gone += 1;
                }
                continue;
            }
            kept.push(l.clone());
        }
    }
    if kept.len() != lru.len() {
        lru_write(&kept);
    }
    let foreign = FOREIGN.load(Relaxed);
    if tmp + old + gone == 0 && foreign == 0 {
        return String::new();
    }
    let f = if foreign > 0 { format!("; {foreign} file(s) with a cache name but not SWFii's content left alone") } else { String::new() };
    format!("cache cleanup: removed {gone} file(s) of games no longer on the card, {old} old/broken, {tmp} unfinished{f}")
}
pub const MIN_PAYLOAD: usize = 4 * 1024;
pub const MIN_TOTAL: usize = 1 << 20;
pub const CACHE_CAP: u64 = 512 << 20;
pub const MAX_ENTRIES: usize = 8192;
const FILE_MAGIC: &[u8; 8] = b"SWFIIMED";
const FILE_VERSION: u32 = 1;
/// header: magic 8 | version 4 | count 4 | sha 32 | data offset 8 = 56 bytes; then the table (off u64, len u32, crc u32)
const HEADER_LEN: usize = 56;
const ENTRY_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub off: u64,
    pub len: u32,
    pub crc: u32,
}

struct Session {
    path: String,
    entries: Vec<Entry>,
    file: Option<std::fs::File>,
    bad: bool,
    /// recently read small entries (bounded: RECENT_MAX bytes, entries <= RECENT_ENTRY_MAX), newest last
    recent: Vec<(u32, Vec<u8>)>,
}

/// Bounded copy of recently read small payloads (sound effects that are started again and again).
pub const RECENT_MAX: usize = 1024 * 1024;
pub const RECENT_ENTRY_MAX: usize = 128 * 1024;
pub static RECENT_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static CARD_READS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static PREFIX_READS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Mission 119 (S4/G5): one media file per slot; slot 0 = the root movie, 1.. = SWFs loaded by the game (Loader).
/// A marker's index is `entry | slot << 16`.
pub(crate) static SESSIONS: Mutex<Vec<Option<Session>>> = Mutex::new(Vec::new());
pub const MAX_SLOTS: usize = 16;
const SLOT_SHIFT: u32 = 16;
/// Loaded SWFs whose media went to the card this game, and the bytes moved (Measure / load log).
pub static CHILD_FILES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static CHILD_KIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The cache files open in this game (never removed to make room).
fn in_use() -> Vec<String> {
    SESSIONS.lock().map(|g| g.iter().flatten().map(|s| s.path.clone()).collect()).unwrap_or_default()
}

pub fn cache_dir() -> String {
    #[cfg(not(target_os = "rvl-ios"))]
    if let Some(d) = std::env::var_os("WIIFLASH_M118_CACHE_DIR") {
        return d.to_string_lossy().into_owned();
    }
    "sd:/wiiflash/cache".to_string()
}

// ------------------------------------------------------------------ CRC-32 (IEEE, table)
fn crc_table() -> &'static [u32; 256] {
    static T: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    })
}
pub fn crc32(data: &[u8]) -> u32 {
    let t = crc_table();
    let mut c = !0u32;
    for &b in data {
        c = t[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

// ------------------------------------------------------------------ the body walk
/// One payload to move: [start, end) in the body, and how the tag changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    /// tag header start (its length field is rewritten)
    pub tag_start: usize,
    /// length of the tag header (2 or 6)
    pub hdr_len: usize,
    pub tag_len: usize,
    /// payload regions inside the tag body (absolute), each replaced by a marker
    pub regions: Vec<(usize, usize)>,
    /// JPEG3/4: absolute position of the u32 alpha offset to rewrite (= length of the first region's replacement)
    pub alpha_field: Option<usize>,
}

fn u16_at(b: &[u8], p: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(p..p + 2)?.try_into().ok()?) as usize)
}
fn u32_at(b: &[u8], p: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?) as usize)
}

/// Mission 149 (A): the payload regions worth moving in ONE top-level tag (`code`, payload `pay`), relative to the
/// payload, and the position of the JPEG3/4 alpha-offset field to rewrite. The per-tag part of `plan` (same rules).
pub fn plan_tag(code: usize, pay: &[u8]) -> (Vec<(usize, usize)>, Option<usize>) {
    let end = pay.len();
    let big = |s: usize, e: usize| s <= e && e - s >= MIN_PAYLOAD;
    let mut regions = Vec::new();
    let mut alpha = None;
    match code {
        // DefineSound: id 2, flags 1, samples 4, data; MP3 data starts with 2 skip bytes that Ruffle reads when the
        // sound is registered, so they stay in the body
        14 if end > 9 => {
            let d0 = if pay[2] >> 4 == 2 { 9 } else { 7 };
            if big(d0, end) {
                regions.push((d0, end));
            }
        }
        // DefineBitsJPEG2: id 2, data. (DefineBits is glued to JPEGTables when it is parsed: not moved.)
        21 if end > 2 && big(2, end) => regions.push((2, end)),
        // DefineBitsJPEG3: id 2, alpha offset 4, jpeg, alpha;  DefineBitsJPEG4: id 2, alpha offset 4, deblock 2, ...
        35 | 90 => {
            let d0: usize = if code == 35 { 6 } else { 8 };
            // each part is moved only when it is large itself (a marker never replaces fewer bytes than its own
            // size, so the in-place rewrite always writes behind what it reads)
            if let Some(aoff) = u32_at(pay, 2) {
                let split = d0.saturating_add(aoff);
                if d0 <= end && split <= end {
                    if big(d0, split) {
                        regions.push((d0, split));
                        alpha = Some(2);
                    }
                    if big(split, end) {
                        regions.push((split, end));
                    }
                }
            }
        }
        // DefineBitsLossless(2): id 2, format 1, w 2, h 2, [table size 1 if format 3], zlib data
        20 | 36 if end > 7 => {
            let d0 = if pay[2] == 3 { 8 } else { 7 };
            if big(d0, end) {
                regions.push((d0, end));
            }
        }
        _ => {}
    }
    (regions, alpha)
}

/// The payload regions of the top-level tags of `body` (the SWF body after the header) that are worth moving.
/// Stops quietly at the End tag or at a malformed tag (everything after it stays in memory).
pub fn plan(body: &[u8]) -> Vec<Cut> {
    let mut cuts = Vec::new();
    let mut p = 0usize;
    while p + 2 <= body.len() && cuts.len() < MAX_ENTRIES / 2 {
        let Some(h) = u16_at(body, p) else { break };
        let (code, mut len, mut hdr) = (h >> 6, h & 0x3F, 2usize);
        if len == 0x3F {
            let Some(l) = u32_at(body, p + 2) else { break };
            len = l;
            hdr = 6;
        }
        let b0 = p + hdr;
        let Some(end) = b0.checked_add(len).filter(|e| *e <= body.len()) else { break };
        if code == 0 {
            break;
        }
        let (regions, alpha) = plan_tag(code, &body[b0..end]);
        if !regions.is_empty() {
            cuts.push(Cut { tag_start: p, hdr_len: hdr, tag_len: len, regions: regions.iter().map(|&(s, e)| (b0 + s, b0 + e)).collect(),
                alpha_field: alpha.map(|a| b0 + a) });
        }
        p = end;
    }
    cuts
}

/// Total bytes `plan` would move.
pub fn planned_bytes(cuts: &[Cut]) -> usize {
    cuts.iter().flat_map(|c| c.regions.iter()).map(|(s, e)| e - s).sum()
}

/// Rewrites `body` in place: every region becomes a marker (index = position in `entries` order), tag lengths and
/// alpha offsets are adjusted, the body is compacted and shrunk. Returns the payloads' (start, end) in the ORIGINAL
/// body, in marker-index order (the caller has already stored them).
fn rewrite(body: &mut Vec<u8>, cuts: &[Cut], base: u32) {
    let mut out = 0usize; // write position
    let mut src = 0usize; // read position
    let mut idx = base;
    let mut copy = |body: &mut Vec<u8>, from: usize, to: usize, out: &mut usize| {
        body.copy_within(from..to, *out);
        *out += to - from;
    };
    for c in cuts {
        // everything up to the tag start, unchanged
        copy(body, src, c.tag_start, &mut out);
        let new_len = c.tag_len - c.regions.iter().map(|(s, e)| e - s).sum::<usize>() + c.regions.len() * MARKER_LEN;
        let tag_out = out;
        // tag header: the long form (6 bytes). A cut tag holds >= MIN_PAYLOAD bytes, so its original header is already
        // the long form: out <= c.tag_start and the new header never overwrites bytes not yet read.
        let code = u16_at(body, c.tag_start).unwrap_or(0) >> 6;
        let hdr = (((code << 6) | 0x3F) as u16).to_le_bytes();
        let lenb = (new_len as u32).to_le_bytes();
        debug_assert_eq!(c.hdr_len, 6);
        let body_start = c.tag_start + c.hdr_len;
        let mut first_fixed = Vec::new();
        first_fixed.extend_from_slice(&body[body_start..c.regions[0].0]);
        body[out..out + 2].copy_from_slice(&hdr);
        body[out + 2..out + 6].copy_from_slice(&lenb);
        out += 6;
        body[out..out + first_fixed.len()].copy_from_slice(&first_fixed);
        out += first_fixed.len();
        let mut prev_end = c.regions[0].0;
        for (k, &(s, e)) in c.regions.iter().enumerate() {
            if k > 0 {
                copy(body, prev_end, s, &mut out);
            }
            let m = make_marker(idx, (e - s) as u32);
            body[out..out + MARKER_LEN].copy_from_slice(&m);
            out += MARKER_LEN;
            idx += 1;
            prev_end = e;
        }
        let tag_end = c.tag_start + c.hdr_len + c.tag_len;
        copy(body, prev_end, tag_end, &mut out);
        if let Some(af) = c.alpha_field {
            // the alpha offset = length of the jpeg part = one marker now
            let pos = tag_out + 6 + (af - body_start);
            body[pos..pos + 4].copy_from_slice(&(MARKER_LEN as u32).to_le_bytes());
        }
        src = tag_end;
    }
    let n = body.len();
    copy(body, src, n, &mut out);
    body.truncate(out);
    body.shrink_to_fit();
}

/// Result of `compact`, for the log.
#[derive(Debug, Default, Clone)]
pub struct Report {
    pub moved_bytes: usize,
    pub entries: usize,
    pub wrote_file: bool,
    pub reused_file: bool,
    pub body_before: usize,
    pub body_after: usize,
    pub note: String,
}

fn file_name(sha_hex: &str) -> String {
    format!("{}/{}.media", cache_dir(), &sha_hex[..sha_hex.len().min(64)])
}

fn read_header(path: &str, sha: &[u8; 32]) -> Option<Vec<Entry>> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = [0u8; HEADER_LEN];
    f.read_exact(&mut h).ok()?;
    if &h[..8] != FILE_MAGIC || u32::from_le_bytes(h[8..12].try_into().ok()?) != FILE_VERSION || h[16..48] != sha[..] {
        return None;
    }
    let n = u32::from_le_bytes(h[12..16].try_into().ok()?) as usize;
    if n > MAX_ENTRIES {
        return None;
    }
    let mut t = vec![0u8; n * ENTRY_LEN];
    f.read_exact(&mut t).ok()?;
    let flen = f.metadata().ok()?.len();
    let v: Vec<Entry> = t
        .chunks_exact(ENTRY_LEN)
        .map(|c| Entry {
            off: u64::from_le_bytes(c[0..8].try_into().unwrap()),
            len: u32::from_le_bytes(c[8..12].try_into().unwrap()),
            crc: u32::from_le_bytes(c[12..16].try_into().unwrap()),
        })
        .collect();
    v.iter().all(|e| e.off + e.len as u64 <= flen).then_some(v)
}

/// Removes the oldest .media files SWFii wrote until `need` more bytes fit under CACHE_CAP. Only files whose name is
/// 64 hex digits + ".media" are considered.
/// Mission 119 (C2): with M119 the limit is `allowed()` (browser.txt limit, and 256 MiB left free on the card), the
/// order is least recently used (lru.txt; files not listed first, then oldest), `keep` (the file about to be written)
/// is never removed, and Err = it still does not fit (the media then stays in memory, as before Mission 118).
fn make_room(need: u64, keep: &str, busy: &[String]) -> Result<String, String> {
    let dir = cache_dir();
    let m119 = M119.load(Relaxed);
    let lru = if m119 { lru_read() } else { Vec::new() };
    let m148 = M148.load(Relaxed);
    let mut snd_total = 0u64; // Mission 148 (D2): this game's sound files count against the limit (never removed here)
    let mut files: Vec<(u64, std::time::SystemTime, u64, std::path::PathBuf)> = match std::fs::read_dir(&dir) {
        Ok(rd) => rd
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                if m148 && m119 && is_snd_name(&n) {
                    snd_total += e.metadata().map_or(0, |m| m.len());
                    return None;
                }
                if !is_media_name(&n) {
                    return None;
                }
                if m148 && has_magic(&e.path()) != Some(true) {
                    return None; // not positively SWFii's: neither counted nor removed
                }
                let md = e.metadata().ok()?;
                let used = lru.iter().find(|l| l.0 == n[..64]).map_or(0, |l| l.1);
                Some((used, md.modified().unwrap_or(std::time::UNIX_EPOCH), md.len(), e.path()))
            })
            .take(4096)
            .collect(),
        Err(_) => Vec::new(),
    };
    let mut total: u64 = files.iter().map(|f| f.2).sum::<u64>() + snd_total;
    let cap = if m119 { allowed(total) } else { CACHE_CAP };
    if m119 && need > cap {
        // it cannot fit even with the cache empty: nothing is removed for it
        return Err(format!("the cache limit leaves no room ({} MiB needed, {} MiB allowed)", need.div_ceil(1 << 20), cap >> 20));
    }
    files.sort();
    let name_of = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase());
    let keep_names: Vec<_> = std::iter::once(keep).chain(busy.iter().map(|b| b.as_str()))
        .map(|k| name_of(std::path::Path::new(k))).collect();
    let mut removed = 0;
    for (_, _, len, p) in files {
        if total + need <= cap {
            break;
        }
        if m119 && keep_names.contains(&name_of(&p)) {
            continue; // the file being written, or one this game has open
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
            removed += 1;
        }
    }
    let note = if removed > 0 { format!("; removed {removed} old cache file(s)") } else { String::new() };
    if m119 && total + need > cap {
        return Err(format!("the cache limit leaves no room ({} MiB needed, {} MiB allowed{note})", need.div_ceil(1 << 20), cap >> 20));
    }
    Ok(note)
}

fn write_file(path: &str, sha: &[u8; 32], body: &[u8], cuts: &[Cut]) -> Result<Vec<Entry>, String> {
    let parts: Vec<&[u8]> = cuts.iter().flat_map(|c| c.regions.iter().map(|&(s, e)| &body[s..e])).collect();
    write_parts(path, sha, &parts)
}

/// Mission 149 (A): `write_file` from the payload pieces themselves (a segmented body has no single slice).
fn write_parts(path: &str, sha: &[u8; 32], parts: &[&[u8]]) -> Result<Vec<Entry>, String> {
    let data_off = (HEADER_LEN + parts.len() * ENTRY_LEN) as u64;
    let mut entries = Vec::with_capacity(parts.len());
    let mut off = data_off;
    for b in parts {
        entries.push(Entry { off, len: b.len() as u32, crc: crc32(b) });
        off += b.len() as u64;
    }
    let _ = std::fs::create_dir_all(cache_dir());
    let tmp = format!("{path}.tmp");
    let mut f = std::fs::File::create(&tmp).map_err(|e| format!("cannot create {tmp}: {e}"))?;
    let mut h = Vec::with_capacity(data_off as usize);
    h.extend_from_slice(FILE_MAGIC);
    h.extend_from_slice(&FILE_VERSION.to_le_bytes());
    h.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    h.extend_from_slice(sha);
    h.extend_from_slice(&data_off.to_le_bytes());
    for e in &entries {
        h.extend_from_slice(&e.off.to_le_bytes());
        h.extend_from_slice(&e.len.to_le_bytes());
        h.extend_from_slice(&e.crc.to_le_bytes());
    }
    let w = |f: &mut std::fs::File, b: &[u8]| f.write_all(b).map_err(|e| format!("cannot write {tmp}: {e}"));
    let res = (|| {
        w(&mut f, &h)?;
        for b in parts {
            w(&mut f, b)?;
        }
        f.flush().map_err(|e| format!("cannot write {tmp}: {e}"))
    })();
    drop(f);
    if let Err(e) = res {
        // Mission 119 (C3): a failed write (card full) leaves no partial file behind
        if M119.load(Relaxed) {
            let _ = std::fs::remove_file(&tmp);
        }
        return Err(e);
    }
    let _ = std::fs::remove_file(path);
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot rename {tmp}: {e}"))?;
    // Mission 119 (C3): the finished file is read back (header, entry table, length) before it is used
    if M119.load(Relaxed) && read_header(path, sha).as_deref() != Some(&entries[..]) {
        let _ = std::fs::remove_file(path);
        return Err(format!("{path} did not read back correctly"));
    }
    Ok(entries)
}

/// Moves the large media payloads of `body` (the root movie's decompressed body) to the card. On any failure the body
/// is left unchanged and Report.note says why.
pub fn compact(body: &mut Vec<u8>, sha_hex: &str) -> Report {
    end_session();
    compact_slot(body, sha_hex, 0)
}

/// Mission 119 (S4/G5): the Loader hook (swf::wiiflash_spill::child_loaded): a SWF the game loads (Loader.load or
/// loadBytes) gets its large media moved to the card like the root movie, in its own cache file (slot 1..15; the same
/// content loaded again reuses its slot). Switch m119-childmedia-off.txt.
pub static CHILD_ON: AtomicBool = AtomicBool::new(true);
/// Mission 146 (E4): returns the body's SHA-256 when it was hashed (the content identity of the movie: texture codes of its
/// images may then outlive this load and serve the next load of the same content).
pub fn child(body: &mut Vec<u8>, url: &str) -> Option<[u8; 32]> {
    if !ON.load(Relaxed) || !M119.load(Relaxed) || !CHILD_ON.load(Relaxed) {
        return None;
    }
    if planned_bytes(&plan(body)) < MIN_TOTAL {
        return None;
    }
    let t = std::time::Instant::now();
    let sha = crate::profile_id::sha256(body);
    let mut id = [0u8; 32];
    let id_ok = sha.len() == 64 && (0..32).all(|i| u8::from_str_radix(&sha[2 * i..2 * i + 2], 16).map(|v| id[i] = v).is_ok());
    let id = id_ok.then_some(id);
    let path = file_name(&sha);
    let slot = {
        let Ok(g) = SESSIONS.lock() else { return id };
        match g.iter().position(|s| s.as_ref().is_some_and(|s| s.path == path)) {
            Some(k) if k > 0 => Some(k),
            _ => (g.len().max(1) < MAX_SLOTS).then_some(g.len().max(1)),
        }
    };
    let name = url.rsplit('/').next().unwrap_or(url);
    let Some(slot) = slot else {
        crate::m117::load_log(&format!("M119 loaded SWF {name}: media kept in memory ({} loaded SWFs already on the card)", MAX_SLOTS - 1));
        return id;
    };
    let r = compact_slot(body, &sha, slot);
    if r.moved_bytes > 0 {
        CHILD_FILES.fetch_add(1, Relaxed);
        CHILD_KIB.fetch_add((r.moved_bytes / 1024) as u32, Relaxed);
    }
    crate::m117::load_log(&format!(
        "M119 loaded SWF {name}: {} KiB in {} entries {}; body {} -> {} KiB; {} ms{}{}",
        r.moved_bytes / 1024,
        r.entries,
        if r.wrote_file { "written to the card" } else if r.reused_file { "already on the card" } else { "kept in memory" },
        r.body_before / 1024,
        r.body_after / 1024,
        t.elapsed().as_millis(),
        if r.note.is_empty() { "" } else { "; " },
        r.note.trim_start_matches(|c| c == ';' || c == ' ')
    ));
    id
}

/// `compact` into cache-file slot `slot` (0 = the root movie).
fn compact_slot(body: &mut Vec<u8>, sha_hex: &str, slot: usize) -> Report {
    let mut r = Report { body_before: body.len(), body_after: body.len(), ..Default::default() };
    let mut sha = [0u8; 32];
    if sha_hex.len() != 64 || (0..32).any(|i| u8::from_str_radix(&sha_hex[2 * i..2 * i + 2], 16).map(|v| sha[i] = v).is_err()) {
        r.note = "no SHA-256".into();
        return r;
    }
    let sha = &sha;
    if !ON.load(Relaxed) {
        r.note = "off (switch)".into();
        return r;
    }
    let cuts: Vec<Cut> = plan(body).into_iter().filter(|c| c.tag_start >= 4).collect();
    let moved = planned_bytes(&cuts);
    if moved < MIN_TOTAL {
        r.note = format!("{} KiB of large media: kept in memory", moved / 1024);
        return r;
    }
    if M119.load(Relaxed) && LIMIT_MIB.load(Relaxed) == 0 {
        r.note = "media cache off (browser.txt media_cache_mib=0): kept in memory".into();
        return r;
    }
    let clean = cleanup();
    if !clean.is_empty() {
        r.note = format!("; {clean}");
    }
    let path = file_name(sha_hex);
    let n_regions: usize = cuts.iter().map(|c| c.regions.len()).sum();
    // reuse a cache file whose header matches exactly (same SWF content and same entry table)
    let entries = match read_header(&path, sha) {
        Some(v) if v.len() == n_regions
            && cuts.iter().flat_map(|c| c.regions.iter()).zip(&v).all(|(&(s, e), en)| en.len as usize == e - s) =>
        {
            r.reused_file = true;
            v
        }
        _ => {
            match make_room(moved as u64 + (n_regions * ENTRY_LEN + HEADER_LEN) as u64, &path, &in_use()) {
                Ok(n) => r.note.push_str(&n),
                Err(e) => {
                    r.note = format!("kept in memory: {e}{}", r.note);
                    return r;
                }
            }
            match write_file(&path, sha, body, &cuts) {
                Ok(v) => {
                    r.wrote_file = true;
                    v
                }
                Err(e) => {
                    r.note = format!("not moved: {e}{}", r.note);
                    return r;
                }
            }
        }
    };
    let file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) => {
            r.note = format!("not moved: cannot open {path}: {e}");
            return r;
        }
    };
    if M119.load(Relaxed) {
        lru_touch(&sha_hex.to_ascii_lowercase());
    }
    rewrite(body, &cuts, (slot as u32) << SLOT_SHIFT);
    r.moved_bytes = moved;
    r.entries = entries.len();
    r.body_after = body.len();
    if let Ok(mut g) = SESSIONS.lock() {
        if g.len() <= slot {
            g.resize_with(slot + 1, || None);
        }
        g[slot] = Some(Session { path, entries, file: Some(file), bad: false, recent: Vec::new() });
    }
    swf::wiiflash_spill::set_resolver(Some(read_entry));
    r
}

// ------------------------------------------------------------------ Mission 149 (A): segmented bodies
/// One top-level tag of a segmented body: (position in the core, code, payload). Same walk as wiiflash_seg::rewrite_top
/// (stops after End or at a malformed tag), so index k names the same tag there.
fn seg_tags<'a>(core: &'a [u8], segs: &'a swf::wiiflash_seg::Segments) -> Vec<(usize, usize, &'a [u8])> {
    let mut v = Vec::new();
    let mut p = 0usize;
    while p + 2 <= core.len() {
        let Some(h) = u16_at(core, p) else { break };
        let (code, mut len, mut hdr) = (h >> 6, h & 0x3F, 2usize);
        if len == 0x3F {
            let Some(l) = u32_at(core, p + 2) else { break };
            len = l;
            hdr = 6;
        }
        let Some(pay) = core.get(p + hdr..p + hdr + len) else { break };
        let (c, real) = match if code == swf::wiiflash_seg::MARKER_CODE as usize { segs.resolve(pay) } else { None } {
            Some((c, _, r)) => (c as usize, r),
            None => (code, pay),
        };
        v.push((p, c, real));
        p += hdr + len;
        if code == 0 {
            break;
        }
    }
    v
}

/// The cuts of a segmented body: (tag index, regions relative to the payload, alpha field).
fn plan_seg(tags: &[(usize, usize, &[u8])]) -> Vec<(usize, Vec<(usize, usize)>, Option<usize>)> {
    let mut cuts = Vec::new();
    for (k, &(p, code, pay)) in tags.iter().enumerate() {
        if cuts.len() >= MAX_ENTRIES / 2 || code == 0 {
            break;
        }
        let (r, a) = plan_tag(code, pay);
        if !r.is_empty() && p >= 4 {
            cuts.push((k, r, a));
        }
    }
    cuts
}

/// The new payload of a cut tag: every region becomes a marker (indices from `idx`), the alpha offset is fixed.
fn cut_payload(pay: &[u8], regions: &[(usize, usize)], alpha: Option<usize>, idx: &mut u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(pay.len() - regions.iter().map(|(s, e)| e - s).sum::<usize>() + regions.len() * MARKER_LEN);
    let mut prev = 0;
    for &(s, e) in regions {
        out.extend_from_slice(&pay[prev..s]);
        out.extend_from_slice(&make_marker(*idx, (e - s) as u32));
        *idx += 1;
        prev = e;
    }
    out.extend_from_slice(&pay[prev..]);
    if let Some(a) = alpha {
        out[a..a + 4].copy_from_slice(&(MARKER_LEN as u32).to_le_bytes());
    }
    out
}

/// `compact` for a segmented root body (core + segments, not shared yet).
pub fn compact_seg(core: &mut Vec<u8>, segs: &mut swf::wiiflash_seg::Segments, sha_hex: &str) -> Report {
    end_session();
    compact_slot_seg(core, segs, sha_hex, 0)
}

fn compact_slot_seg(core: &mut Vec<u8>, segs: &mut swf::wiiflash_seg::Segments, sha_hex: &str, slot: usize) -> Report {
    let logical = segs.logical_len();
    let mut r = Report { body_before: logical, body_after: logical, ..Default::default() };
    let mut sha = [0u8; 32];
    if sha_hex.len() != 64 || (0..32).any(|i| u8::from_str_radix(&sha_hex[2 * i..2 * i + 2], 16).map(|v| sha[i] = v).is_err()) {
        r.note = "no SHA-256".into();
        return r;
    }
    let sha = &sha;
    if !ON.load(Relaxed) {
        r.note = "off (switch)".into();
        return r;
    }
    let (cuts, moved, n_regions, lens) = {
        let tags = seg_tags(core, segs);
        let cuts = plan_seg(&tags);
        let moved: usize = cuts.iter().flat_map(|c| c.1.iter()).map(|(s, e)| e - s).sum();
        let n: usize = cuts.iter().map(|c| c.1.len()).sum();
        let lens: Vec<u32> = cuts.iter().flat_map(|c| c.1.iter().map(|(s, e)| (e - s) as u32)).collect();
        (cuts, moved, n, lens)
    };
    if moved < MIN_TOTAL {
        r.note = format!("{} KiB of large media: kept in memory", moved / 1024);
        return r;
    }
    if M119.load(Relaxed) && LIMIT_MIB.load(Relaxed) == 0 {
        r.note = "media cache off (browser.txt media_cache_mib=0): kept in memory".into();
        return r;
    }
    let clean = cleanup();
    if !clean.is_empty() {
        r.note = format!("; {clean}");
    }
    let path = file_name(sha_hex);
    let entries = match read_header(&path, sha) {
        Some(v) if v.len() == n_regions && lens.iter().zip(&v).all(|(&l, en)| en.len == l) => {
            r.reused_file = true;
            v
        }
        _ => {
            match make_room(moved as u64 + (n_regions * ENTRY_LEN + HEADER_LEN) as u64, &path, &in_use()) {
                Ok(n) => r.note.push_str(&n),
                Err(e) => {
                    r.note = format!("kept in memory: {e}{}", r.note);
                    return r;
                }
            }
            let tags = seg_tags(core, segs);
            let parts: Vec<&[u8]> = cuts.iter().flat_map(|(k, rg, _)| { let pay = tags[*k].2; rg.iter().map(move |&(s, e)| &pay[s..e]) }).collect();
            match write_parts(&path, sha, &parts) {
                Ok(v) => {
                    r.wrote_file = true;
                    v
                }
                Err(e) => {
                    r.note = format!("not moved: {e}{}", r.note);
                    return r;
                }
            }
        }
    };
    let file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) => {
            r.note = format!("not moved: cannot open {path}: {e}");
            return r;
        }
    };
    let mut k = 0usize;
    let mut ci = 0usize;
    let mut idx = (slot as u32) << SLOT_SHIFT;
    let rw = swf::wiiflash_seg::rewrite_top(core, segs, &mut |_, pay| {
        let me = k;
        k += 1;
        match cuts.get(ci) {
            Some((ck, rg, a)) if *ck == me => {
                ci += 1;
                Some(cut_payload(pay, rg, *a, &mut idx))
            }
            _ => None,
        }
    });
    match rw {
        Ok(n) if n == cuts.len() => {}
        Ok(n) => {
            // cannot happen (same walk); the markers then name entries that do not match: do not install the session
            r.note = format!("not moved: {n} of {} tags rewritten", cuts.len());
            return r;
        }
        Err(_) => {
            r.note = format!("kept in memory: no memory for the new tag stream{}", r.note);
            return r;
        }
    }
    if M119.load(Relaxed) {
        lru_touch(&sha_hex.to_ascii_lowercase());
    }
    r.moved_bytes = moved;
    r.entries = entries.len();
    r.body_after = core.len() + segs.bytes();
    if let Ok(mut g) = SESSIONS.lock() {
        if g.len() <= slot {
            g.resize_with(slot + 1, || None);
        }
        g[slot] = Some(Session { path, entries, file: Some(file), bad: false, recent: Vec::new() });
    }
    swf::wiiflash_spill::set_resolver(Some(read_entry));
    r
}

/// Mission 149 (A): the Loader hook for a SEGMENTED loaded SWF (see `child`).
pub fn child_seg(core: &mut Vec<u8>, segs: &mut swf::wiiflash_seg::Segments, url: &str) -> Option<[u8; 32]> {
    if !ON.load(Relaxed) || !M119.load(Relaxed) || !CHILD_ON.load(Relaxed) {
        return None;
    }
    {
        let tags = seg_tags(core, segs);
        let moved: usize = plan_seg(&tags).iter().flat_map(|c| c.1.iter()).map(|(s, e)| e - s).sum();
        if moved < MIN_TOTAL {
            return None;
        }
    }
    let t = std::time::Instant::now();
    // the content SHA-256 of the original body, hashed piece by piece (never put together)
    let mut h = crate::profile_id::Sha256::new();
    if swf::wiiflash_seg::for_each_logical(core, Some(segs), &mut |b| { h.update(b); Ok(()) }, &mut |_, _| Ok(None)).is_err() {
        return None;
    }
    let sha = h.finish();
    let mut id = [0u8; 32];
    let id_ok = sha.len() == 64 && (0..32).all(|i| u8::from_str_radix(&sha[2 * i..2 * i + 2], 16).map(|v| id[i] = v).is_ok());
    let id = id_ok.then_some(id);
    let path = file_name(&sha);
    let slot = {
        let Ok(g) = SESSIONS.lock() else { return id };
        match g.iter().position(|s| s.as_ref().is_some_and(|s| s.path == path)) {
            Some(k) if k > 0 => Some(k),
            _ => (g.len().max(1) < MAX_SLOTS).then_some(g.len().max(1)),
        }
    };
    let name = url.rsplit('/').next().unwrap_or(url);
    let Some(slot) = slot else {
        crate::m117::load_log(&format!("M119 loaded SWF {name}: media kept in memory ({} loaded SWFs already on the card)", MAX_SLOTS - 1));
        return id;
    };
    let r = compact_slot_seg(core, segs, &sha, slot);
    if r.moved_bytes > 0 {
        CHILD_FILES.fetch_add(1, Relaxed);
        CHILD_KIB.fetch_add((r.moved_bytes / 1024) as u32, Relaxed);
    }
    crate::m117::load_log(&format!(
        "M119 loaded SWF {name} (segmented): {} KiB in {} entries {}; body {} -> {} KiB; {} ms{}{}",
        r.moved_bytes / 1024,
        r.entries,
        if r.wrote_file { "written to the card" } else if r.reused_file { "already on the card" } else { "kept in memory" },
        r.body_before / 1024,
        r.body_after / 1024,
        t.elapsed().as_millis(),
        if r.note.is_empty() { "" } else { "; " },
        r.note.trim_start_matches(|c| c == ';' || c == ' ')
    ));
    id
}

/// The resolver: reads entry `idx` from the card and checks its length and CRC.
fn read_entry(idx: u32, len: u32, want: u32) -> Result<Vec<u8>, String> {
    let mut g = SESSIONS.lock().map_err(|_| "media lock".to_string())?;
    let slot = (idx >> SLOT_SHIFT) as usize;
    let idx = idx & ((1 << SLOT_SHIFT) - 1);
    let s = g.get_mut(slot).and_then(|s| s.as_mut()).ok_or("no media file for this game")?;
    if s.bad {
        return Err(format!("{} was found damaged earlier in this game", s.path));
    }
    let e = *s.entries.get(idx as usize).ok_or_else(|| format!("media entry {idx} missing"))?;
    if e.len != len {
        return Err(format!("media entry {idx}: length {} instead of {len}", e.len));
    }
    if want < len {
        // header only (JPEG size at parse time): the first bytes, no CRC (the whole read later is checked)
        if let Some((_, b)) = s.recent.iter().find(|(i, _)| *i == idx) {
            return Ok(b[..want as usize].to_vec());
        }
        let mut v = vec![0u8; want as usize];
        let f = s.file.as_mut().ok_or("media file closed")?;
        f.seek(SeekFrom::Start(e.off)).and_then(|_| f.read_exact(&mut v)).map_err(|err| format!("cannot read {}: {err}", s.path))?;
        PREFIX_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Ok(v);
    }
    if let Some(k) = s.recent.iter().position(|(i, _)| *i == idx) {
        let hit = s.recent.remove(k);
        let mut v = Vec::new();
        v.try_reserve_exact(hit.1.len()).map_err(|_| format!("no memory for {len} bytes of media"))?;
        v.extend_from_slice(&hit.1);
        s.recent.push(hit);
        RECENT_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Ok(v);
    }
    CARD_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut v = Vec::new();
    v.try_reserve_exact(len as usize).map_err(|_| format!("no memory for {len} bytes of media"))?;
    v.resize(len as usize, 0);
    let f = s.file.as_mut().ok_or("media file closed")?;
    // Mission 119 (S5): read in 64 KiB pieces, so a large picture does not hold the card (libfat's lock) for long
    // while the mixer thread streams music from it
    let res = f.seek(SeekFrom::Start(e.off)).and_then(|_| {
        if M119.load(Relaxed) {
            v.chunks_mut(64 * 1024).try_for_each(|c| f.read_exact(c))
        } else {
            f.read_exact(&mut v)
        }
    });
    let why = match res {
        Err(err) => Some(format!("cannot read {}: {err}", s.path)),
        Ok(()) if crc32(&v) != e.crc => Some(format!("{} entry {idx} is damaged (CRC)", s.path)),
        Ok(()) => None,
    };
    if let Some(w) = why {
        s.bad = true;
        // the next start writes the file again
        s.file = None;
        let _ = std::fs::remove_file(&s.path);
        crate::m117::load_log(&format!("M118 media: {w}; the file was removed and is written again at the next start"));
        return Err(w);
    }
    if v.len() <= RECENT_ENTRY_MAX {
        let mut copy = Vec::new();
        if copy.try_reserve_exact(v.len()).is_ok() {
            copy.extend_from_slice(&v);
            s.recent.push((idx, copy));
            while s.recent.iter().map(|(_, b)| b.len()).sum::<usize>() > RECENT_MAX {
                s.recent.remove(0);
            }
        }
    }
    Ok(v)
}

/// Ends the current game's media session (the file is closed; the cache file stays for later starts).
pub fn stats() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    format!(
        "M118 media reads: {} from the card, {} from the recent copy, {} header-only, {} failed",
        CARD_READS.load(Relaxed),
        RECENT_HITS.load(Relaxed),
        PREFIX_READS.load(Relaxed),
        swf::wiiflash_spill::FAILURES.load(Relaxed)
    )
}

pub fn end_session() {
    if swf::wiiflash_spill::active() {
        crate::m117::load_log(&stats());
    }
    if ruffle_core::bitmap::bitmap_data::WIIFLASH_M118_STATS[0].load(std::sync::atomic::Ordering::Relaxed) != 0 {
        crate::m117::load_log(&crate::m118::bitmapdata_line());
    }
    if CHILD_FILES.load(Relaxed) != 0 {
        crate::m117::load_log(&format!("M119 loaded SWFs with media on the card: {} ({} KiB)", CHILD_FILES.load(Relaxed),
            CHILD_KIB.load(Relaxed)));
    }
    CHILD_FILES.store(0, Relaxed);
    CHILD_KIB.store(0, Relaxed);
    swf::wiiflash_spill::set_resolver(None);
    if let Ok(mut g) = SESSIONS.lock() {
        g.clear();
    }
    // Mission 119 (S4): this game's ByteArray sound files (no sound plays any more)
    if let Ok(mut l) = SND_FILES.lock() {
        for p in l.drain(..) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(code: u16, body: &[u8]) -> Vec<u8> {
        let mut v = (((code << 6) | 0x3F) as u16).to_le_bytes().to_vec();
        v.extend_from_slice(&(body.len() as u32).to_le_bytes());
        v.extend_from_slice(body);
        v
    }

    /// A body with small tags, a big DefineSound, a big JPEG2, a JPEG3 with a big jpeg and a small alpha, lossless.
    fn sample() -> (Vec<u8>, Vec<Vec<u8>>) {
        let big = |seed: u8, n: usize| (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect::<Vec<u8>>();
        let snd = big(1, 300_000);
        let jpg = big(2, 300_000);
        let j3 = big(3, 200_000);
        let alpha = big(4, 200_000);
        let ll = big(5, 300_000);
        let mut b = Vec::new();
        b.extend(tag(69, &[0, 0, 0, 0])); // FileAttributes (small)
        let mut s = vec![1, 0, 0x2F, 0x10, 0x27, 0, 0];
        s.extend_from_slice(&snd);
        b.extend(tag(14, &s));
        b.extend(tag(9, &[1, 2, 3]));
        let mut j = vec![2, 0];
        j.extend_from_slice(&jpg);
        b.extend(tag(21, &j));
        let mut j3t = vec![3, 0];
        j3t.extend_from_slice(&(j3.len() as u32).to_le_bytes());
        j3t.extend_from_slice(&j3);
        j3t.extend_from_slice(&alpha);
        b.extend(tag(35, &j3t));
        let mut l = vec![4, 0, 5, 10, 0, 10, 0];
        l.extend_from_slice(&ll);
        b.extend(tag(36, &l));
        b.extend((1u16 << 6).to_le_bytes()); // ShowFrame
        b.extend([0, 0]); // End
        (b, vec![snd, jpg, j3, alpha, ll])
    }

    /// The spill tests share the cache-folder environment variable and the session: one at a time.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn plan_rewrite_and_resolve_roundtrip() {
        let _l = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        M119.store(true, Relaxed);
        LIMIT_MIB.store(512, Relaxed);
        let (mut body, payloads) = sample();
        let orig = body.clone();
        let cuts = plan(&body);
        assert_eq!(cuts.len(), 4);
        assert_eq!(cuts[2].regions.len(), 2, "JPEG3: jpeg + alpha");
        let dir = std::env::temp_dir().join(format!("m118_spill_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY of the test: single-threaded use of the env var inside this test binary's spill tests only
        unsafe { std::env::set_var("WIIFLASH_M118_CACHE_DIR", &dir) };
        let hex = "07".repeat(32);
        let r = compact(&mut body, &hex);
        assert!(r.wrote_file, "{r:?}");
        assert_eq!(r.entries, 5);
        assert!(body.len() < orig.len() - 1_290_000);
        // parse the rewritten body with the swf crate: every tag reads, payloads are markers that resolve exactly
        let mut rd = swf::read::Reader::new(&body, 10);
        let mut got = Vec::new();
        loop {
            match rd.read_tag() {
                // MP3 (the sample): the 2 skip bytes stay in the body, Ruffle resolves data[2..]
                Ok(swf::Tag::DefineSound(s)) => {
                    let mut v = s.data[..2].to_vec();
                    v.extend_from_slice(&swf::wiiflash_spill::resolve(&s.data[2..]).unwrap());
                    got.push(v);
                }
                Ok(swf::Tag::DefineBitsJpeg2 { jpeg_data, .. }) => got.push(swf::wiiflash_spill::resolve(jpeg_data).unwrap().into_owned()),
                Ok(swf::Tag::DefineBitsJpeg3(j)) => {
                    got.push(swf::wiiflash_spill::resolve(j.data).unwrap().into_owned());
                    got.push(swf::wiiflash_spill::resolve(j.alpha_data).unwrap().into_owned());
                }
                Ok(swf::Tag::DefineBitsLossless(l)) => got.push(swf::wiiflash_spill::resolve(&l.data).unwrap().into_owned()),
                Ok(swf::Tag::End) | Err(_) => break,
                Ok(_) => {}
            }
        }
        assert_eq!(got, payloads);
        // LoaderInfo.bytes: the original body comes back exactly
        assert_eq!(swf::wiiflash_spill::expand(&body).unwrap(), orig);
        // second start: the same content reuses the file
        end_session();
        let mut body2 = orig.clone();
        let r2 = compact(&mut body2, &hex);
        assert!(r2.reused_file && !r2.wrote_file);
        assert_eq!(body2, body);
        // damage: a CRC mismatch is an error, the file is removed
        end_session();
        let path = file_name(&hex);
        let mut bytes = std::fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        std::fs::write(&path, &bytes).unwrap();
        let mut body3 = orig.clone();
        let r3 = compact(&mut body3, &hex);
        assert!(r3.reused_file);
        let m = swf::wiiflash_spill::make_marker(4, payloads[4].len() as u32);
        assert!(swf::wiiflash_spill::resolve(&m).is_err());
        assert!(!std::path::Path::new(&path).exists());
        end_session();
        // small SWFs are untouched
        let mut small = tag(9, &[1, 2, 3]);
        let before = small.clone();
        let r4 = compact(&mut small, &hex);
        assert_eq!((small, r4.moved_bytes), (before, 0));
        let _ = std::fs::remove_dir(&dir);
        unsafe { std::env::remove_var("WIIFLASH_M118_CACHE_DIR") };
    }

    /// Mission 119 (C2-C5): limit, least-recently-used order, file in use kept, free-space reserve, limit 0, cleanup.
    #[test]
    fn m119_limit_lru_cleanup() {
        let _l = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("m119_cache_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe {
            std::env::set_var("WIIFLASH_M118_CACHE_DIR", &dir);
            std::env::remove_var("WIIFLASH_M119_FREE_MIB");
        }
        M119.store(true, Relaxed);
        M148.store(false, Relaxed); // the Mission 119 behaviour (Mission 148: m148_cache_fixes)
        CLEANED.store(true, Relaxed);
        let (orig, _) = sample(); // ~1.5 MB of media per file
        let hex = |c: char| c.to_string().repeat(64);
        let start = |c: char, game: &str| {
            set_game(game);
            let mut b = orig.clone();
            let r = compact(&mut b, &hex(c));
            end_session();
            r
        };
        let exists = |c: char| dir.join(format!("{}.media", hex(c))).exists();
        let game_a = dir.join("a.swf");
        std::fs::write(&game_a, b"x").unwrap();
        let ga = game_a.to_string_lossy().into_owned();
        // limit 3 MiB: two files fit
        LIMIT_MIB.store(3, Relaxed);
        assert!(start('a', &ga).wrote_file);
        assert!(start('b', "nowhere/b.swf").wrote_file);
        // 'a' used again (reused, now the most recent), then 'c' needs room: 'b' (least recently used) goes, not 'a'
        assert!(start('a', &ga).reused_file);
        let r = start('c', "nowhere/c.swf");
        assert!(r.wrote_file, "{r:?}");
        assert!(exists('a') && !exists('b') && exists('c'), "{r:?}");
        // a file bigger than the whole limit: kept in memory, nothing else removed
        LIMIT_MIB.store(1, Relaxed);
        let r = start('d', "nowhere/d.swf");
        assert!(!r.wrote_file && r.moved_bytes == 0 && r.note.contains("kept in memory"), "{r:?}");
        // free space: 256 MiB must stay free (only 257 MiB free + ours: a new 1.5 MB file still fits, 256 does not)
        LIMIT_MIB.store(512, Relaxed);
        unsafe { std::env::set_var("WIIFLASH_M119_FREE_MIB", "256") };
        let r = start('e', "nowhere/e.swf");
        // ours = a + c (~2.6 MB) and nothing free above the reserve: allowed = ours, so 'a' (used before 'c') goes
        assert!(r.wrote_file && r.note.contains("removed 1"), "{r:?}");
        assert!(!exists('a') && exists('c') && exists('e'));
        unsafe { std::env::remove_var("WIIFLASH_M119_FREE_MIB") };
        // limit 0 = cache off
        LIMIT_MIB.store(0, Relaxed);
        let r = start('f', "nowhere/f.swf");
        assert!(!r.wrote_file && r.note.contains("cache off"), "{r:?}");
        LIMIT_MIB.store(512, Relaxed);
        // cleanup: unfinished .tmp, old format, game gone; other files untouched
        assert!(start('a', &ga).moved_bytes > 0);
        assert!(start('7', "nowhere/g.swf").wrote_file);
        std::fs::write(dir.join(format!("{}.media.tmp", hex('1'))), b"partial").unwrap();
        std::fs::write(dir.join(format!("{}.media", hex('2'))), b"SWFIIMED\x09\0\0\0 old").unwrap();
        std::fs::write(dir.join("notes.txt"), b"mine").unwrap();
        CLEANED.store(false, Relaxed);
        let note = cleanup();
        assert!(note.contains("removed 3 file(s) of games no longer"), "{note}"); // c, e, 7
        assert!(note.contains("1 old/broken, 1 unfinished"), "{note}");
        assert!(exists('a') && !exists('c') && !exists('7') && dir.join("notes.txt").exists());
        assert!(!lru_read().iter().any(|l| l.0 == hex('7')));
        assert_eq!(cleanup(), "", "once per boot");
        // switch off: Mission 118 behaviour (no limit setting, no lru)
        M119.store(false, Relaxed);
        LIMIT_MIB.store(0, Relaxed);
        assert!(start('8', "nowhere/h.swf").wrote_file);
        M119.store(true, Relaxed);
        M148.store(true, Relaxed);
        LIMIT_MIB.store(512, Relaxed);
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let _ = std::fs::remove_file(e.path());
        }
        let _ = std::fs::remove_dir(&dir);
        unsafe { std::env::remove_var("WIIFLASH_M118_CACHE_DIR") };
    }

    /// Mission 148 (D2): only positively SWFii-owned files are removed; sound files count against the limit; a game on
    /// a drive that is not mounted keeps its cache file; the start-up cleanup runs before the first sound file.
    #[test]
    fn m148_cache_fixes() {
        let _l = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("m148_cache_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let _ = std::fs::remove_file(e.path());
        }
        unsafe {
            std::env::set_var("WIIFLASH_M118_CACHE_DIR", &dir);
            std::env::remove_var("WIIFLASH_M119_FREE_MIB");
        }
        M119.store(true, Relaxed);
        M148.store(true, Relaxed);
        LIMIT_MIB.store(512, Relaxed);
        CLEANED.store(true, Relaxed);
        FOREIGN.store(0, Relaxed);
        let (orig, _) = sample();
        let hex = |c: char| c.to_string().repeat(64);
        let start = |c: char, game: &str| {
            set_game(game);
            let mut b = orig.clone();
            let r = compact(&mut b, &hex(c));
            end_session();
            r
        };
        let exists = |n: &str| dir.join(n).exists();
        let media = |c: char| format!("{}.media", hex(c));
        // foreign files with SWFii's names: never removed, never counted
        let big_foreign = vec![0x55u8; 3 << 20];
        std::fs::write(dir.join(media('9')), &big_foreign).unwrap(); // not SWFIIMED
        std::fs::write(dir.join(format!("{}.media.tmp", hex('8'))), b"someone's data").unwrap();
        std::fs::write(dir.join(format!("{}.media.tmp", hex('6'))), b"").unwrap(); // empty unfinished: removed
        std::fs::write(dir.join(format!("{}.media.tmp", hex('5'))), b"SWFIIMED partial").unwrap(); // ours: removed
        // limit 3 MiB: the 3 MiB foreign file is not counted, so a 1.5 MB media file still fits and nothing is removed
        LIMIT_MIB.store(3, Relaxed);
        let r = start('a', "nowhere/a.swf");
        assert!(r.wrote_file && !r.note.contains("removed"), "{r:?}");
        assert!(start('b', "nowhere/b.swf").wrote_file);
        let r = start('c', "nowhere/c.swf"); // a (least recent) goes; the foreign file stays
        assert!(r.wrote_file && r.note.contains("removed 1"), "{r:?}");
        assert!(!exists(&media('a')) && exists(&media('9')));
        assert_eq!(std::fs::read(dir.join(media('9'))).unwrap(), big_foreign);
        // sound files of this game count against the limit: 2.5 MiB of sounds + b + c (~2.9 MB) > 3 MiB + need
        LIMIT_MIB.store(4, Relaxed);
        std::fs::write(dir.join("snd-0.mp3"), vec![1u8; 5 << 19]).unwrap();
        let r = start('d', "nowhere/d.swf");
        assert!(r.wrote_file && r.note.contains("removed 2"), "{r:?}"); // b and c removed for d (1.5 + 2.5 > 4 - 1.5)
        let _ = std::fs::remove_file(dir.join("snd-0.mp3"));
        LIMIT_MIB.store(512, Relaxed);
        // cleanup: drive not mounted = not gone; ours removed; foreign left alone and reported
        assert!(start('e', "nodrive9:/wiiflash/games/e.swf").wrote_file);
        assert!(start('f', "nowhere/f.swf").wrote_file);
        std::fs::write(dir.join(media('4')), b"SWFIIMED\x09\0\0\0 old").unwrap();
        CLEANED.store(false, Relaxed);
        let note = cleanup();
        assert!(note.contains("removed 2 file(s) of games no longer") && note.contains("1 old/broken, 2 unfinished"), "{note}"); // d, f
        assert!(note.contains("left alone"), "{note}");
        assert!(exists(&media('e')) && !exists(&media('d')) && !exists(&media('f')) && !exists(&media('4')));
        assert!(exists(&media('9')) && exists(&format!("{}.media.tmp", hex('8'))));
        assert!(!exists(&format!("{}.media.tmp", hex('6'))) && !exists(&format!("{}.media.tmp", hex('5'))));
        // the start-up cleanup also runs before the first sound file: a leftover snd-3.mp3 of a crashed game goes
        std::fs::write(dir.join("snd-3.mp3"), b"old sound").unwrap();
        CLEANED.store(false, Relaxed);
        let p = sound_bytes(&[7u8; 1000]).expect("sound file");
        assert!(!exists("snd-3.mp3") && p.exists());
        end_session();
        assert!(!p.exists(), "this game's sound file removed at the end");
        // switch off: the Mission 119 behaviour (the foreign .tmp is removed by name)
        M148.store(false, Relaxed);
        CLEANED.store(false, Relaxed);
        let _ = cleanup();
        assert!(!exists(&format!("{}.media.tmp", hex('8'))));
        M148.store(true, Relaxed);
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let _ = std::fs::remove_file(e.path());
        }
        let _ = std::fs::remove_dir(&dir);
        unsafe { std::env::remove_var("WIIFLASH_M118_CACHE_DIR") };
    }

    /// Mission 119 (S4/G5): a loaded SWF's media goes to its own slot; root and child markers both resolve exactly.
    #[test]
    fn m119_child_slots() {
        let _l = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("m119_child_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe {
            std::env::set_var("WIIFLASH_M118_CACHE_DIR", &dir);
            std::env::remove_var("WIIFLASH_M119_FREE_MIB");
        }
        let (on, m119, child_on) = (ON.load(Relaxed), M119.load(Relaxed), CHILD_ON.load(Relaxed));
        ON.store(true, Relaxed);
        M119.store(true, Relaxed);
        CHILD_ON.store(true, Relaxed);
        CLEANED.store(true, Relaxed);
        LIMIT_MIB.store(512, Relaxed);
        let (orig, payloads) = sample();
        let mut root = orig.clone();
        assert!(compact(&mut root, &"0a".repeat(32)).moved_bytes > 0);
        // a different child body (one payload byte changed): its own file, slot 1
        let mut child_orig = orig.clone();
        let k = child_orig.len() - 10;
        child_orig[k] ^= 0x55;
        let mut child_body = child_orig.clone();
        child(&mut child_body, "file:///sd/x/resources.swf");
        assert!(child_body.len() < child_orig.len() - 1_000_000);
        assert_eq!(swf::wiiflash_spill::expand(&root).unwrap(), orig);
        assert_eq!(swf::wiiflash_spill::expand(&child_body).unwrap(), child_orig);
        // the same child loaded again reuses slot 1 (identical markers)
        let mut again = child_orig.clone();
        child(&mut again, "file:///sd/x/resources.swf");
        assert_eq!(again, child_body);
        assert_eq!(SESSIONS.lock().unwrap().len(), 2);
        // child markers carry slot 1
        let m = swf::wiiflash_spill::make_marker((1 << 16) | 1, payloads[1].len() as u32); // entry 1 = the JPEG2
        assert_eq!(swf::wiiflash_spill::resolve(&m).unwrap().as_ref(), &payloads[1][..]);
        // switch off: untouched
        CHILD_ON.store(false, Relaxed);
        let mut off = child_orig.clone();
        child(&mut off, "x.swf");
        assert_eq!(off, child_orig);
        end_session();
        ON.store(on, Relaxed);
        M119.store(m119, Relaxed);
        CHILD_ON.store(child_on, Relaxed);
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let _ = std::fs::remove_file(e.path());
        }
        let _ = std::fs::remove_dir(&dir);
        unsafe { std::env::remove_var("WIIFLASH_M118_CACHE_DIR") };
    }

    #[test]
    fn m119_parse_limit() {
        assert_eq!(parse_limit("highlight=blue\nmedia_cache_mib = 300\n"), Some(300));
        assert_eq!(parse_limit("MEDIA_CACHE_MIB=9999"), Some(512));
        assert_eq!(parse_limit("media_cache_mib=0"), Some(0));
        assert_eq!(parse_limit("# media_cache_mib=5\nmedia_cache_mib=abc"), None);
        assert_eq!(parse_limit(""), None);
    }

    #[test]
    fn crc_known_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}

/// Mission 142 (A2): make SESSIONS' lock at boot (see m142::prewarm).
pub(crate) fn m142_prewarm() {
    drop(SESSIONS.lock());
}
