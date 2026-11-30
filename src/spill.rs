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

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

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
        let big = |s: usize, e: usize| s <= e && e - s >= MIN_PAYLOAD;
        let mut cut = Cut { tag_start: p, hdr_len: hdr, tag_len: len, regions: Vec::new(), alpha_field: None };
        match code {
            0 => break,
            // DefineSound: id 2, flags 1, samples 4, data; MP3 data starts with 2 skip bytes that Ruffle reads when the
            // sound is registered, so they stay in the body
            14 if len > 9 => {
                let d0 = b0 + if body[b0 + 2] >> 4 == 2 { 9 } else { 7 };
                if big(d0, end) {
                    cut.regions.push((d0, end));
                }
            }
            // DefineBitsJPEG2: id 2, data. (DefineBits is glued to JPEGTables when it is parsed: not moved.)
            21 if len > 2 && big(b0 + 2, end) => cut.regions.push((b0 + 2, end)),
            // DefineBitsJPEG3: id 2, alpha offset 4, jpeg, alpha;  DefineBitsJPEG4: id 2, alpha offset 4, deblock 2, ...
            35 | 90 => {
                let d0 = b0 + if code == 35 { 6 } else { 8 };
                // each part is moved only when it is large itself (a marker never replaces fewer bytes than its own
                // size, so the in-place rewrite always writes behind what it reads)
                if let Some(aoff) = u32_at(body, b0 + 2) {
                    let split = d0.saturating_add(aoff);
                    if d0 <= end && split <= end {
                        if big(d0, split) {
                            cut.regions.push((d0, split));
                            cut.alpha_field = Some(b0 + 2);
                        }
                        if big(split, end) {
                            cut.regions.push((split, end));
                        }
                    }
                }
            }
            // DefineBitsLossless(2): id 2, format 1, w 2, h 2, [table size 1 if format 3], zlib data
            20 | 36 if len > 7 => {
                let d0 = b0 + if body[b0 + 2] == 3 { 8 } else { 7 };
                if big(d0, end) {
                    cut.regions.push((d0, end));
                }
            }
            _ => {}
        }
        if !cut.regions.is_empty() {
            cuts.push(cut);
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
fn rewrite(body: &mut Vec<u8>, cuts: &[Cut]) {
    let mut out = 0usize; // write position
    let mut src = 0usize; // read position
    let mut idx = 0u32;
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
fn make_room(need: u64) -> String {
    let dir = cache_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else { return String::new() };
    let mut files: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            let ok = n.len() == 70 && n.ends_with(".media") && n[..64].bytes().all(|b| b.is_ascii_hexdigit());
            let md = e.metadata().ok()?;
            ok.then(|| (md.modified().unwrap_or(std::time::UNIX_EPOCH), md.len(), e.path()))
        })
        .take(4096)
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    let mut removed = 0;
    for (_, len, p) in files {
        if total + need <= CACHE_CAP {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
            removed += 1;
        }
    }
    if removed > 0 { format!("; removed {removed} old cache file(s)") } else { String::new() }
}

fn write_file(path: &str, sha: &[u8; 32], body: &[u8], cuts: &[Cut]) -> Result<Vec<Entry>, String> {
    let regions: Vec<(usize, usize)> = cuts.iter().flat_map(|c| c.regions.iter().copied()).collect();
    let data_off = (HEADER_LEN + regions.len() * ENTRY_LEN) as u64;
    let mut entries = Vec::with_capacity(regions.len());
    let mut off = data_off;
    for &(s, e) in &regions {
        entries.push(Entry { off, len: (e - s) as u32, crc: crc32(&body[s..e]) });
        off += (e - s) as u64;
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
    w(&mut f, &h)?;
    for &(s, e) in &regions {
        w(&mut f, &body[s..e])?;
    }
    f.flush().map_err(|e| format!("cannot write {tmp}: {e}"))?;
    drop(f);
    let _ = std::fs::remove_file(path);
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot rename {tmp}: {e}"))?;
    Ok(entries)
}

/// Moves the large media payloads of `body` (the root movie's decompressed body) to the card. On any failure the body
/// is left unchanged and Report.note says why.
pub fn compact(body: &mut Vec<u8>, sha_hex: &str) -> Report {
    let mut r = Report { body_before: body.len(), body_after: body.len(), ..Default::default() };
    end_session();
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
            r.note.push_str(&make_room(moved as u64 + (n_regions * ENTRY_LEN + HEADER_LEN) as u64));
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
    rewrite(body, &cuts);
    r.moved_bytes = moved;
    r.entries = entries.len();
    r.body_after = body.len();
    if let Ok(mut g) = SESSION.lock() {
        *g = Some(Session { path, entries, file: Some(file), bad: false, recent: Vec::new() });
    }
    swf::wiiflash_spill::set_resolver(Some(read_entry));
    r
}

/// The resolver: reads entry `idx` from the card and checks its length and CRC.
fn read_entry(idx: u32, len: u32, want: u32) -> Result<Vec<u8>, String> {
    let mut g = SESSION.lock().map_err(|_| "media lock".to_string())?;
    let s = g.as_mut().ok_or("no media file for this game")?;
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
    let res = f.seek(SeekFrom::Start(e.off)).and_then(|_| f.read_exact(&mut v));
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
    swf::wiiflash_spill::set_resolver(None);
    if let Ok(mut g) = SESSION.lock() {
        *g = None;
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

    #[test]
    fn plan_rewrite_and_resolve_roundtrip() {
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

    #[test]
    fn crc_known_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
