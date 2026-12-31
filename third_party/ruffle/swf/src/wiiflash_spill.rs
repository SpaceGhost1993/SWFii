//! WiiFlash Mission 118 (R4): media payloads kept on the SD card instead of in memory.
//!
//! The frontend may replace the payload of large media tags (DefineSound data, JPEG data, lossless zlib data) inside a
//! movie's in-memory body with a MARKER (16 bytes) and keep the real bytes in a cache file on the SD card. Code that
//! needs the real bytes calls `resolve`, which returns them (read from the card, checked against a CRC) or the input
//! unchanged when it is not a marker. Markers exist only while the frontend has installed a resolver for the movie's
//! session; without one `is_marker` is always false, so other builds and the PC tests are unaffected.
//!
//! Marker layout: MAGIC (8 bytes) | entry index (u32 LE) | original length (u32 LE).
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::RwLock;

pub const MAGIC: [u8; 8] = *b"\x00WFSPL\x01\x00";
pub const MARKER_LEN: usize = 16;

/// The resolver: (entry index, original length, bytes wanted) -> the payload bytes (the first `wanted` bytes; the whole
/// payload, CRC-checked, when wanted == length), or an error text.
pub type Resolver = fn(u32, u32, u32) -> Result<Vec<u8>, String>;

static RESOLVER: RwLock<Option<Resolver>> = RwLock::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Reads served, and failures (shown by the frontend's diagnostics).
pub static READS: AtomicU32 = AtomicU32::new(0);
pub static FAILURES: AtomicU32 = AtomicU32::new(0);

/// Installs (Some) or removes (None) the resolver of the current session.
pub fn set_resolver(r: Option<Resolver>) {
    if let Ok(mut g) = RESOLVER.write() {
        *g = r;
    }
    ACTIVE.store(r.is_some(), Relaxed);
}

pub fn active() -> bool {
    ACTIVE.load(Relaxed)
}

/// WiiFlash Mission 119 (S4/G5): called with the decompressed body of every SWF a Loader loads (Loader.load and
/// loadBytes), before the movie is shared, so the frontend can move its large media to the card as it does for the
/// root movie. The marker index then names the cache file too (entry | file slot << 16; slot 0 = the root movie).
/// Mission 146 (E4): returns the SHA-256 of the body when the frontend hashed it (its content identity).
pub type ChildHook = fn(&mut Vec<u8>, &str) -> Option<[u8; 32]>;
static CHILD_HOOK: RwLock<Option<ChildHook>> = RwLock::new(None);

pub fn set_child_hook(h: Option<ChildHook>) {
    if let Ok(mut g) = CHILD_HOOK.write() {
        *g = h;
    }
}

/// A loaded SWF's body (`url` for the log): handed to the frontend's hook, if any.
pub fn child_loaded(body: &mut Vec<u8>, url: &str) -> Option<[u8; 32]> {
    let h = CHILD_HOOK.read().ok().and_then(|g| *g);
    h.and_then(|h| h(body, url))
}

/// (index, original length) when `data` is a marker and a resolver is installed.
#[inline]
pub fn marker(data: &[u8]) -> Option<(u32, u32)> {
    if !ACTIVE.load(Relaxed) || data.len() != MARKER_LEN || data[..8] != MAGIC {
        return None;
    }
    let idx = u32::from_le_bytes(data[8..12].try_into().ok()?);
    let len = u32::from_le_bytes(data[12..16].try_into().ok()?);
    Some((idx, len))
}

#[inline]
pub fn is_marker(data: &[u8]) -> bool {
    marker(data).is_some()
}

/// The real bytes of `data` (read from the card when it is a marker). A failed read gives Err; the caller treats it
/// like corrupt media (the same path as an undecodable payload).
pub fn resolve(data: &[u8]) -> Result<Cow<'_, [u8]>, String> {
    let Some((idx, len)) = marker(data) else { return Ok(Cow::Borrowed(data)) };
    let r = RESOLVER.read().ok().and_then(|g| *g).ok_or_else(|| "media file not available".to_string())?;
    match r(idx, len, len) {
        Ok(v) if v.len() == len as usize => {
            READS.fetch_add(1, Relaxed);
            Ok(Cow::Owned(v))
        }
        Ok(v) => {
            FAILURES.fetch_add(1, Relaxed);
            Err(format!("media entry {idx}: {} bytes instead of {len}", v.len()))
        }
        Err(e) => {
            FAILURES.fetch_add(1, Relaxed);
            Err(e)
        }
    }
}

/// The first `n` bytes of the real payload (all of it when shorter), for header-only readers such as the JPEG size
/// check at parse time. Not CRC-checked (the full read at decode time is).
pub fn resolve_prefix(data: &[u8], n: usize) -> Result<Cow<'_, [u8]>, String> {
    let Some((idx, len)) = marker(data) else { return Ok(Cow::Borrowed(data)) };
    let want = (n as u32).min(len);
    let r = RESOLVER.read().ok().and_then(|g| *g).ok_or_else(|| "media file not available".to_string())?;
    let v = r(idx, len, want)?;
    if v.len() != want as usize {
        return Err(format!("media entry {idx}: {} bytes instead of {want}", v.len()));
    }
    Ok(Cow::Owned(v))
}

pub fn make_marker(idx: u32, len: u32) -> [u8; MARKER_LEN] {
    let mut m = [0u8; MARKER_LEN];
    m[..8].copy_from_slice(&MAGIC);
    m[8..12].copy_from_slice(&idx.to_le_bytes());
    m[12..16].copy_from_slice(&len.to_le_bytes());
    m
}

/// Payload start offsets (inside a tag body) where the frontend may have put a marker, for the tag types it moves:
/// DefineSound (7, or 9 for MP3), DefineBitsJPEG2 (2), DefineBitsJPEG3/4 (jpeg at 6/8, alpha after it),
/// DefineBitsLossless(2) (7, or 8 for format 3).
fn marker_spots(code: u16, b: &[u8]) -> Vec<usize> {
    match code {
        14 if b.len() > 2 => vec![if b[2] >> 4 == 2 { 9 } else { 7 }],
        21 => vec![2],
        35 | 90 if b.len() >= 6 => {
            let d0 = if code == 35 { 6 } else { 8 };
            let aoff = u32::from_le_bytes([b[2], b[3], b[4], b[5]]) as usize;
            vec![d0, d0.saturating_add(aoff)]
        }
        20 | 36 if b.len() > 2 => vec![if b[2] == 3 { 8 } else { 7 }],
        _ => Vec::new(),
    }
}

/// WiiFlash Mission 149 (A): the real payload of ONE top-level tag (`code`, payload `tb`) when it holds markers (None =
/// unchanged): the per-tag part of `expand`, for segmented bodies walked by wiiflash_seg::for_each_logical.
pub fn expand_payload(code: u16, tb: &[u8]) -> Result<Option<Vec<u8>>, String> {
    if let Some(v) = crate::wiiflash_pack::expand_payload(code, tb)? {
        return Ok(Some(v)); // Mission 156 (E1)
    }
    if !active() {
        return Ok(None);
    }
    let spots: Vec<usize> = marker_spots(code, tb).into_iter()
        .filter(|&s| tb.get(s..s + MARKER_LEN).is_some_and(is_marker)).collect();
    if spots.is_empty() {
        return Ok(None);
    }
    let mut nb = Vec::new();
    let mut prev = 0;
    let mut jpeg_len = None;
    for (k, &s) in spots.iter().enumerate() {
        nb.extend_from_slice(&tb[prev..s]);
        let real = resolve(&tb[s..s + MARKER_LEN])?;
        if k == 0 && (code == 35 || code == 90) && s == if code == 35 { 6 } else { 8 } {
            jpeg_len = Some(real.len());
        }
        nb.extend_from_slice(&real);
        prev = s + MARKER_LEN;
    }
    nb.extend_from_slice(&tb[prev..]);
    if let Some(j) = jpeg_len {
        nb[2..6].copy_from_slice(&(j as u32).to_le_bytes());
    }
    Ok(Some(nb))
}

/// WiiFlash Mission 149 (A): the child hook for a SEGMENTED loaded SWF (core + segments, not shared yet).
pub type ChildSegHook = fn(&mut Vec<u8>, &mut crate::wiiflash_seg::Segments, &str) -> Option<[u8; 32]>;
static CHILD_SEG_HOOK: RwLock<Option<ChildSegHook>> = RwLock::new(None);

pub fn set_child_seg_hook(h: Option<ChildSegHook>) {
    if let Ok(mut g) = CHILD_SEG_HOOK.write() {
        *g = h;
    }
}

/// `child_loaded` for a segmented body.
pub fn child_loaded_seg(core: &mut Vec<u8>, segs: &mut crate::wiiflash_seg::Segments, url: &str) -> Option<[u8; 32]> {
    let h = CHILD_SEG_HOOK.read().ok().and_then(|g| *g);
    let r = h.and_then(|h| h(core, segs, url));
    crate::wiiflash_pack::pack(core, segs); // Mission 156 (E1)
    r
}

/// The original SWF body (as it was before the frontend moved payloads to the card): every marker is replaced by its
/// bytes and the tag lengths / JPEG3-4 alpha offsets are restored. Used where a game reads its own SWF bytes
/// (LoaderInfo.bytes). Unchanged when there is no marker.
pub fn expand(body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    out.try_reserve(body.len()).map_err(|_| "no memory".to_string())?;
    let mut p = 0usize;
    while p + 2 <= body.len() {
        let h = u16::from_le_bytes([body[p], body[p + 1]]);
        let (code, mut len, mut hdr) = (h >> 6, (h & 0x3F) as usize, 2usize);
        if len == 0x3F {
            let Some(l) = body.get(p + 2..p + 6) else { break };
            len = u32::from_le_bytes(l.try_into().unwrap()) as usize;
            hdr = 6;
        }
        let Some(tb) = body.get(p + hdr..p + hdr + len) else { break };
        let spots: Vec<usize> = marker_spots(code, tb).into_iter()
            .filter(|&s| tb.get(s..s + MARKER_LEN).is_some_and(is_marker)).collect();
        if spots.is_empty() {
            out.extend_from_slice(&body[p..p + hdr + len]);
        } else {
            let mut nb = Vec::new();
            let mut prev = 0;
            let mut jpeg_len = None;
            for (k, &s) in spots.iter().enumerate() {
                nb.extend_from_slice(&tb[prev..s]);
                let real = resolve(&tb[s..s + MARKER_LEN])?;
                if k == 0 && (code == 35 || code == 90) && s == if code == 35 { 6 } else { 8 } {
                    jpeg_len = Some(real.len());
                }
                nb.extend_from_slice(&real);
                prev = s + MARKER_LEN;
            }
            nb.extend_from_slice(&tb[prev..]);
            if let Some(j) = jpeg_len {
                nb[2..6].copy_from_slice(&(j as u32).to_le_bytes());
            }
            out.extend_from_slice(&(((code << 6) | 0x3F) as u16).to_le_bytes());
            out.extend_from_slice(&(nb.len() as u32).to_le_bytes());
            out.extend_from_slice(&nb);
        }
        p += hdr + len;
        if code == 0 {
            break;
        }
    }
    out.extend_from_slice(&body[p.min(body.len())..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(idx: u32, _len: u32, want: u32) -> Result<Vec<u8>, String> {
        if idx == 7 { Err("bad".into()) } else { Ok(vec![idx as u8; want as usize]) }
    }
    #[test]
    fn markers_resolve_only_with_a_resolver() {
        let m = make_marker(3, 5);
        assert!(!is_marker(&m));
        assert_eq!(resolve(&m).unwrap().as_ref(), &m[..]);
        set_resolver(Some(r));
        assert_eq!(resolve(&m).unwrap().as_ref(), &[3u8; 5][..]);
        assert!(resolve(&make_marker(7, 5)).is_err());
        assert_eq!(resolve(b"plain").unwrap().as_ref(), b"plain");
        assert_eq!(resolve_prefix(&m, 2).unwrap().as_ref(), &[3u8; 2][..]);
        assert_eq!(resolve_prefix(&m, 99).unwrap().as_ref(), &[3u8; 5][..]);
        set_resolver(None);
        assert!(!is_marker(&m));
    }
}
