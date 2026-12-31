//! WiiFlash Mission 149 (A): segmented decompressed SWF bodies ("out-of-line definition tags").
//!
//! A decompressed SWF body used to be ONE contiguous block (FPAW2 10.6 MB, Raze 3 25 MB: up to 40 % of MEM2 in one
//! piece). Here the body is split while it is decompressed:
//! - the CORE is the tag stream itself: every control tag (PlaceObject, RemoveObject, ShowFrame, DoAction, FrameLabel,
//!   StartSound, SoundStream*, SymbolClass, ...) stays in it, in place, so every timeline position the engine keeps
//!   (tag_stream_pos, queued tag starts, goto frame positions, preload chunks, stream-sound positions) is unchanged:
//!   these are offsets inside one stream;
//! - a DEFINITION tag (shapes, bitmaps, sounds, fonts, texts, buttons, sprites, DoInitAction, DoABC, binary data,
//!   video frames, ...) whose payload has at least `threshold()` bytes is stored in a side SEGMENT and replaced in its
//!   stream by a 16-byte MARKER tag (code `MARKER_CODE`). A DefineSprite is rewritten the same way (its large inner
//!   definition tags out) and then moved out itself when still large;
//! - segments are POOLS (several whole payloads packed, `pool_size()` bytes, smaller when that block is refused) or one
//!   exact block for a payload of at least a quarter pool. A payload is never split, so every tag payload, every slice
//!   made from it and every Reader over it is one contiguous `&[u8]`, as before: no per-access lookup anywhere.
//!
//! `Reader`s made from a movie's slices carry the movie's `Segments`; ruffle's `decode_tags` (the one walker of tag
//! streams) hands a marker's real code and payload to its callback. Markers hold segment INDEX + offset + length
//! (bounds-checked on every use), never pointers, so a copy of the core can never dangle. Segments are immutable after
//! the build, shared by `Arc`, and live exactly as long as the movie data and every slice into them.
//!
//! `for_each_logical` gives back the original body bytes (tag headers in their original form), for the few users of
//! the original SWF bytes (LoaderInfo.bytes, content SHA-256 of a loaded SWF).
use crate::read::Reader;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;

/// The marker tag code (never used by Flash; tag codes are 10 bits). A tag of the source that already has this code is
/// always stored out of line (behind a marker with that original code), so the stream never holds a raw tag of it.
pub const MARKER_CODE: u16 = 1022;
/// Marker payload: orig (u16: code | 0x8000 when the original header was the long form), segment (u32), offset (u32),
/// length (u32).
pub const MARKER_PAYLOAD: usize = 14;
/// A whole marker tag: short header (2) + payload.
pub const MARKER_TAG: usize = 2 + MARKER_PAYLOAD;

/// Switch (m149-off.txt / m149-seg-off.txt; PC WIIFLASH_M149_OFF / WIIFLASH_M149_SEG_OFF). Off = one contiguous body.
pub static ON: AtomicBool = AtomicBool::new(true);
/// Payloads of at least this many bytes go out of line (PC WIIFLASH_M149_SEG_T).
pub static THRESHOLD: AtomicUsize = AtomicUsize::new(256);
/// Pool segment size (PC WIIFLASH_M149_SEG_POOL).
pub static POOL: AtomicUsize = AtomicUsize::new(128 << 10);
/// Bodies smaller than this stay contiguous (PC WIIFLASH_M149_SEG_MIN; 0 = every body is segmented).
pub static MIN_BODY: AtomicUsize = AtomicUsize::new(256 << 10);
/// A refused pool block is halved down to this size (or the payload's size) before the load fails for memory.
pub const MIN_POOL: usize = 16 << 10;

/// Diagnostics: [movies segmented, segments made, pools halved after a refusal, builds refused for memory,
/// bodies kept contiguous because they hold MARKER_CODE].
pub static STATS: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];
/// Largest core and largest segment made (bytes), and the logical size of the largest segmented body.
pub static LARGEST: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

#[inline]
pub fn threshold() -> usize {
    THRESHOLD.load(Relaxed).max(MARKER_TAG + 1)
}

#[inline]
pub fn pool_size() -> usize {
    POOL.load(Relaxed).max(MIN_POOL)
}

/// Tag codes that may live out of line: definition tags, read once by the preload's definition callback (which keeps
/// slices or parses at once), plus SoundStreamBlock (see below); AVM1 code stays in line (see below). PlaceObject/RemoveObject (queued by their
/// position in the stream), ShowFrame, FrameLabel, StartSound, SymbolClass and the header tags stay in the stream.
pub fn movable(code: u16) -> bool {
    matches!(code,
        2 | 22 | 32 | 83 // DefineShape 1-4
        | 46 | 84 // DefineMorphShape 1-2
        | 6 | 21 | 35 | 90 | 8 // DefineBits, JPEG2/3/4, JPEGTables
        | 20 | 36 // DefineBitsLossless 1-2
        | 10 | 48 | 75 | 91 | 13 | 62 | 73 | 88 // fonts, font info, font align zones, font name
        | 11 | 33 | 37 // DefineText 1-2, DefineEditText
        | 17 | 23 // button sound, button cxform
        | 14 // DefineSound
        | 39 // DefineSprite
        | 72 | 82 // DoAbc, DoAbc2
        | 87 // DefineBinaryData
        | 60 | 61 // DefineVideoStream, VideoFrame
        | 77 | 78 | 86 // Metadata, DefineScalingGrid, DefineSceneAndFrameLabelData
        | 56 | 57 | 71 // ExportAssets, ImportAssets 1-2
        // a control tag whose consumer only keeps a slice (position taken after decode_tags returns, i.e. inside the
        // stream): SoundStreamBlock (StreamTagReader: `to_subslice`). Root timeline only (see `top_only`).
        | 19
    )
}

// Mission 149 (R4 wide suite): AVM1 code containers stay IN LINE: DoAction 12, DoInitAction 59, DefineButton 7 and
// DefineButton2 34 (action records). Obfuscated SWFs (tag 253/255 "protectors", e.g. Thing Thing 1-4, Raft Wars,
// Rage, Line Runner, Bloons TD 1) branch from a DoAction into the bytes of the tag next to it; Ruffle's AVM1 follows
// such branches within the movie data, so the code needs its original neighbours. In-line tags keep their order and
// adjacency in the core (and inside a rewritten sprite), so this keeps those programs byte-for-byte as in 1.48.
// (The first M149 version moved them: 11 of 56 wide-suite games behaved differently.)

/// Movable only in the root tag stream: inside a DefineSprite they would shorten the sprite's own stream, whose length
/// a script sees (MovieClip.getBytesTotal / framesLoaded of a sprite = its tag stream length). The root's total is the
/// header's uncompressed length, independent of the core.
pub fn top_only(code: u16) -> bool {
    matches!(code, 19)
}

/// The out-of-line segments of one movie body.
#[derive(Default)]
pub struct Segments {
    list: Vec<Arc<Vec<u8>>>,
    /// (address, length, index), sorted by address: pointer -> segment for slices made from resolved payloads.
    by_addr: Vec<(usize, usize, u32)>,
    /// Size of the original (logical) body.
    logical_len: usize,
    /// Root stream: (core position after a top-level marker, logical bytes before that position minus the position),
    /// sorted. Maps a root-timeline position (preload progress) to the original body's. Empty if refused (then
    /// positions are reported as core positions: progress only, never data).
    top: Vec<(u32, u32)>,
    /// Character definitions in the root stream (Mission 149 E4).
    defs: u32,
}

impl std::fmt::Debug for Segments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Segments({} blocks, {} bytes, logical {})", self.list.len(), self.bytes(), self.logical_len)
    }
}

impl Segments {
    fn from_list(list: Vec<Arc<Vec<u8>>>, logical_len: usize) -> Self {
        let mut by_addr: Vec<(usize, usize, u32)> =
            list.iter().enumerate().map(|(i, s)| (s.as_ptr() as usize, s.len(), i as u32)).collect();
        by_addr.sort_unstable();
        Self { list, by_addr, logical_len, top: Vec::new(), defs: 0 }
    }

    /// Character definitions in the root stream (the movie library's table size).
    pub fn defs(&self) -> u32 {
        self.defs
    }

    /// Rebuilds the root position table from `core` (after a build or a rewrite).
    pub fn index_top(&mut self, core: &[u8]) {
        let mut top = Vec::new();
        let mut p = 0;
        let mut extra = 0usize;
        while p + 2 <= core.len() {
            let h = u16::from_le_bytes([core[p], core[p + 1]]);
            let (code, mut len, mut hl) = (h >> 6, (h & 0x3F) as usize, 2);
            if len == 0x3F {
                let Some(l) = core.get(p + 2..p + 6) else { break };
                len = u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize;
                hl = 6;
            }
            if core.len() - p - hl < len {
                break;
            }
            let logical = logical_size(&core[p..p + hl + len], Some(self), 0);
            if logical != hl + len {
                extra += logical.saturating_sub(hl + len);
                if top.len() == top.capacity() && top.try_reserve(top.len().max(64)).is_err() {
                    self.top = Vec::new();
                    return;
                }
                top.push(((p + hl + len) as u32, extra as u32));
            }
            p += hl + len;
            if code == 0 {
                break;
            }
        }
        top.shrink_to_fit();
        self.top = top;
    }

    /// Original body position of the root-stream position `pos` (a tag boundary of the core).
    pub fn logical_pos(&self, pos: usize) -> usize {
        let k = self.top.partition_point(|&(e, _)| e as usize <= pos);
        pos + if k == 0 { 0 } else { self.top[k - 1].1 as usize }
    }

    /// Number of segments.
    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Bytes held by the segments (their lengths).
    pub fn bytes(&self) -> usize {
        self.list.iter().map(|s| s.len()).sum()
    }

    /// Largest segment (bytes).
    pub fn largest(&self) -> usize {
        self.list.iter().map(|s| s.len()).max().unwrap_or(0)
    }

    /// Size of the original body (what one contiguous block would hold).
    pub fn logical_len(&self) -> usize {
        self.logical_len
    }

    /// Segment `i`.
    #[inline]
    pub fn get(&self, i: u32) -> Option<&Arc<Vec<u8>>> {
        self.list.get(i as usize)
    }

    /// The segment holding the whole of `[p, p + len)` and the offset of `p` in it.
    pub fn find(&self, p: *const u8, len: usize) -> Option<(&Arc<Vec<u8>>, usize)> {
        let a = p as usize;
        let k = self.by_addr.partition_point(|&(s, _, _)| s <= a);
        if k == 0 {
            return None;
        }
        let (s, l, i) = self.by_addr[k - 1];
        let off = a - s;
        (off < l.max(1) && len <= l - off.min(l)).then(|| (&self.list[i as usize], off))
    }

    /// The payload a marker tag's payload names: (original code, original header was long, payload bytes).
    #[inline]
    pub fn resolve<'a>(&'a self, marker_payload: &[u8]) -> Option<(u16, bool, &'a [u8])> {
        let (orig, seg, off, len) = parse_marker(marker_payload)?;
        let s = self.list.get(seg as usize)?;
        let b = s.get(off as usize..(off as usize).checked_add(len as usize)?)?;
        Some((orig & 0x3FF, orig & 0x8000 != 0, b))
    }

    /// Mutable access to the segment list while nothing else shares it (media-cache rewrite right after loading).
    pub fn list_mut(&mut self) -> &mut Vec<Arc<Vec<u8>>> {
        &mut self.list
    }

    /// Re-sorts the address table after `list_mut` changes.
    pub fn reindex(&mut self) {
        let list = std::mem::take(&mut self.list);
        *self = Self::from_list(list, self.logical_len);
    }
}

#[inline]
pub fn parse_marker(p: &[u8]) -> Option<(u16, u32, u32, u32)> {
    if p.len() != MARKER_PAYLOAD {
        return None;
    }
    let orig = u16::from_le_bytes([p[0], p[1]]);
    let seg = u32::from_le_bytes([p[2], p[3], p[4], p[5]]);
    let off = u32::from_le_bytes([p[6], p[7], p[8], p[9]]);
    let len = u32::from_le_bytes([p[10], p[11], p[12], p[13]]);
    Some((orig, seg, off, len))
}

/// A whole marker tag (short header + payload).
pub fn make_marker(code: u16, long: bool, seg: u32, off: u32, len: u32) -> [u8; MARKER_TAG] {
    let mut m = [0u8; MARKER_TAG];
    m[..2].copy_from_slice(&((MARKER_CODE << 6) | MARKER_PAYLOAD as u16).to_le_bytes());
    m[2..4].copy_from_slice(&((code & 0x3FF) | if long { 0x8000 } else { 0 }).to_le_bytes());
    m[4..8].copy_from_slice(&seg.to_le_bytes());
    m[8..12].copy_from_slice(&off.to_le_bytes());
    m[12..16].copy_from_slice(&len.to_le_bytes());
    m
}

/// A tag header in the short (len < 63, not `long`) or long form.
fn put_header(out: &mut Vec<u8>, code: u16, len: usize, long: bool) {
    if long || len >= 0x3F {
        out.extend_from_slice(&((code << 6) | 0x3F).to_le_bytes());
        out.extend_from_slice(&(len as u32).to_le_bytes());
    } else {
        out.extend_from_slice(&((code << 6) | len as u16).to_le_bytes());
    }
}

fn header_len(len: usize, long: bool) -> usize {
    if long || len >= 0x3F { 6 } else { 2 }
}

// ------------------------------------------------------------------------------------------------- the builder

/// Error of a build: `Memory` = a block was refused (the load may be retried later); `Format` = not segmentable here
/// (the caller decompresses contiguously as before: only raised before anything was consumed).
#[derive(Debug)]
pub enum BuildError {
    Memory,
    Io(std::io::Error),
}

/// Result of a segmented decompression: the core (header removed, like `SwfBuf::data`) and its segments.
pub struct Built {
    pub core: Vec<u8>,
    pub segs: Segments,
    /// Bytes of decompressed data consumed (= length of the contiguous body before M149).
    pub consumed: usize,
}

struct Pool {
    buf: Vec<u8>,
    idx: u32,
}

struct Builder {
    core: Vec<u8>,
    segs: Vec<Option<Vec<u8>>>,
    open: Vec<Pool>, // pools that still have room (at most 4)
    t: usize,
    pool: usize,
    /// character definitions in the root stream (library table size, Mission 149 E4)
    defs: u32,
}

const OPEN_POOLS: usize = 4;

/// Tags that register a character in the movie library (Mission 149 E4: the library table is reserved once).
fn defines_character(code: u16) -> bool {
    matches!(code, 2 | 22 | 32 | 83 | 46 | 84 | 6 | 21 | 35 | 90 | 20 | 36 | 10 | 48 | 75 | 91 | 11 | 33 | 37 | 7 | 34 | 14 | 39 | 60 | 87)
}

fn reserve(v: &mut Vec<u8>, extra: usize) -> Result<(), BuildError> {
    if v.capacity() - v.len() >= extra {
        return Ok(());
    }
    // growth: at least the need, at most +50 % (bounded transient) and at least 64 KiB
    let want = extra.max((v.capacity() / 2).max(64 << 10).min(4 << 20));
    if v.try_reserve_exact(want).is_err() && v.try_reserve_exact(extra).is_err() {
        return Err(BuildError::Memory);
    }
    Ok(())
}

/// Reads until `buf` is full or the stream ends; a read error ends it too (logged once, as decompress_swf did).
fn fill(r: &mut impl Read, buf: &mut [u8]) -> usize {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                log::error!("Error decompressing SWF: {e}");
                break;
            }
        }
    }
    got
}

impl Builder {
    /// Space for a payload of `len` bytes: (segment, offset). The bytes are appended (zeroed) to that segment.
    fn place(&mut self, len: usize) -> Result<(u32, usize), BuildError> {
        if len >= self.pool / 4 {
            let mut v = Vec::new();
            v.try_reserve_exact(len).map_err(|_| BuildError::Memory)?;
            v.resize(len, 0);
            self.segs.push(Some(v));
            return Ok(((self.segs.len() - 1) as u32, 0));
        }
        if let Some(k) = self.open.iter().position(|p| p.buf.capacity() - p.buf.len() >= len) {
            let p = &mut self.open[k];
            let off = p.buf.len();
            p.buf.resize(off + len, 0);
            return Ok((p.idx, off));
        }
        // a new pool; halved while refused
        let mut size = self.pool;
        let mut buf = Vec::new();
        loop {
            if buf.try_reserve_exact(size).is_ok() {
                break;
            }
            STATS[2].fetch_add(1, Relaxed);
            if size / 2 < len.max(MIN_POOL) {
                // last try: exactly this payload
                buf.try_reserve_exact(len).map_err(|_| BuildError::Memory)?;
                break;
            }
            size /= 2;
        }
        if self.open.len() >= OPEN_POOLS {
            // the fullest open pool is closed
            let k = (0..self.open.len()).min_by_key(|&k| self.open[k].buf.capacity() - self.open[k].buf.len()).unwrap_or(0);
            let p = self.open.swap_remove(k);
            self.close(p);
        }
        self.segs.push(None);
        let idx = (self.segs.len() - 1) as u32;
        buf.resize(len, 0);
        self.open.push(Pool { buf, idx });
        Ok((idx, 0))
    }

    fn close(&mut self, mut p: Pool) {
        p.buf.shrink_to_fit();
        self.segs[p.idx as usize] = Some(p.buf);
    }

    fn seg_mut(&mut self, idx: u32) -> &mut Vec<u8> {
        if let Some(p) = self.open.iter_mut().find(|p| p.idx == idx) {
            return &mut p.buf;
        }
        self.segs[idx as usize].as_mut().expect("closed segment")
    }

    /// Takes back the last `len` bytes placed at (idx, off) (a payload cut short by the end of the stream).
    fn unplace(&mut self, idx: u32, off: usize) {
        let s = self.seg_mut(idx);
        s.truncate(off);
    }

    /// Stores `bytes` (a finished payload) out of line: (segment, offset).
    fn store(&mut self, bytes: Vec<u8>) -> Result<(u32, usize), BuildError> {
        if bytes.len() >= self.pool / 4 {
            let mut v = bytes;
            v.shrink_to_fit();
            self.segs.push(Some(v));
            return Ok(((self.segs.len() - 1) as u32, 0));
        }
        let (i, off) = self.place(bytes.len())?;
        self.seg_mut(i)[off..off + bytes.len()].copy_from_slice(&bytes);
        Ok((i, off))
    }

    fn finish(mut self, consumed: usize) -> Built {
        for p in std::mem::take(&mut self.open) {
            self.close(p);
        }
        self.core.shrink_to_fit();
        let list: Vec<Arc<Vec<u8>>> = self.segs.into_iter().map(|s| Arc::new(s.unwrap_or_default())).collect();
        let mut segs = Segments::from_list(list, consumed);
        segs.defs = self.defs;
        segs.index_top(&self.core);
        Built { core: self.core, segs, consumed }
    }
}

/// One tag header read from the stream: (code, length, header bytes).
fn read_header(r: &mut impl Read, remaining: usize, raw: &mut [u8; 6]) -> Option<(u16, usize, usize, usize)> {
    if remaining < 2 {
        return None;
    }
    let n = fill(r, &mut raw[..2]);
    if n < 2 {
        return Some((0, 0, n, usize::MAX)); // cut short: n raw bytes
    }
    let h = u16::from_le_bytes([raw[0], raw[1]]);
    let (code, len) = (h >> 6, (h & 0x3F) as usize);
    if len < 0x3F {
        return Some((code, len, 2, 0));
    }
    if remaining < 6 {
        let n2 = fill(r, &mut raw[2..2 + (remaining - 2).min(4)]);
        return Some((0, 0, 2 + n2, usize::MAX));
    }
    let n2 = fill(r, &mut raw[2..6]);
    if n2 < 4 {
        return Some((0, 0, 2 + n2, usize::MAX));
    }
    Some((code, u32::from_le_bytes([raw[2], raw[3], raw[4], raw[5]]) as usize, 6, 0))
}

/// Copies up to `len` stream bytes to the end of `out`; returns the number copied.
fn copy_into(r: &mut impl Read, out: &mut Vec<u8>, len: usize) -> Result<usize, BuildError> {
    reserve(out, len)?;
    let at = out.len();
    out.resize(at + len, 0);
    let got = fill(r, &mut out[at..]);
    out.truncate(at + got);
    Ok(got)
}

/// Walks one tag stream of `avail` bytes from `r`, writing the (rewritten) stream to `out` (`None` = the core).
/// `depth` 0 = the body, 1 = inside a DefineSprite (no further rewriting there). Returns (bytes consumed, ended early).
fn walk(b: &mut Builder, r: &mut impl Read, mut avail: usize, depth: u8, mut out: Option<&mut Vec<u8>>) -> Result<(usize, bool), BuildError> {
    let t = b.t;
    let start_avail = avail;
    let mut raw = [0u8; 6];
    macro_rules! dst {
        () => {
            match out.as_deref_mut() { Some(o) => o, None => &mut b.core }
        };
    }
    while avail >= 2 {
        let Some((code, len, hl, cut)) = read_header(r, avail, &mut raw) else { break };
        if cut == usize::MAX {
            // stream ended inside a header: keep the raw bytes, as the contiguous body did
            let d = dst!();
            reserve(d, hl)?;
            d.extend_from_slice(&raw[..hl]);
            avail -= hl.min(avail);
            return Ok((start_avail - avail, true));
        }
        avail -= hl;
        let long = hl == 6;
        if depth == 0 && defines_character(code) {
            b.defs += 1;
        }
        if len > avail {
            // a tag longer than what is left (decode_tags stops there): the rest stays raw
            let d = dst!();
            reserve(d, hl)?;
            d.extend_from_slice(&raw[..hl]);
            let got = copy_into(r, dst!(), avail)?;
            avail -= got;
            return Ok((start_avail - avail, true));
        }
        if code == 39 && depth == 0 && len >= t && len >= 4 {
            // DefineSprite: id + frame count, then its own tag stream (rewritten), then out of line when still large
            let mut sp = Vec::new();
            sp.try_reserve_exact(len).map_err(|_| BuildError::Memory)?;
            sp.resize(4, 0);
            let got = fill(r, &mut sp[..4]);
            sp.truncate(got);
            let mut used = got;
            let mut early = got < 4;
            if !early {
                let (u, e) = walk(b, r, len - 4, 1, Some(&mut sp))?;
                used += u;
                early = e;
            }
            avail -= used;
            // Mission 149 (R4 wide, 665992_complex): `early` with every byte read (used == len) = the sprite's OWN tag
            // stream has a malformed tail (an inner tag longer than the sprite): its bytes were kept raw inside `sp`,
            // exactly as in the contiguous body, and the ROOT stream goes on. Only a real end of the input
            // (used < len, or the 4-byte sprite head missing) ends the body here. (The first M149 version ended the whole
            // body at such a sprite: 665992_complex lost 32 of its 43 MB, the rest of its timeline.)
            let _ = early;
            if used < len || got < 4 {
                // cut short: what was read stays in this stream raw, with the original header
                let d = dst!();
                reserve(d, hl + sp.len())?;
                d.extend_from_slice(&raw[..hl]);
                d.extend_from_slice(&sp);
                return Ok((start_avail - avail, true));
            }
            if sp.len() >= t {
                let n = sp.len();
                let (seg, off) = b.store(sp)?;
                let m = make_marker(39, long, seg, off as u32, n as u32);
                let d = dst!();
                reserve(d, MARKER_TAG)?;
                d.extend_from_slice(&m);
            } else {
                let d = dst!();
                reserve(d, 6 + sp.len())?;
                put_header(d, 39, sp.len(), long);
                d.extend_from_slice(&sp);
            }
        // Mission 149 (library check, shift-2): nothing moves out of a sprite's own stream: that would shorten the
        // sprite's tag stream, whose length scripts see (getBytesTotal / framesLoaded of the sprite). Valid SWFs have
        // no definitions inside sprites; malformed ones that do (shift-2: a 1.2 MB sprite of images) keep them in the
        // sprite, which moves out of line as one unchanged payload.
        } else if (movable(code) && len >= t && depth == 0) || code == MARKER_CODE {
            let (seg, off) = b.place(len)?;
            let got = {
                let s = b.seg_mut(seg);
                fill(r, &mut s[off..off + len])
            };
            avail -= got;
            if got < len {
                // stream ended inside the payload: these bytes go back into the stream, raw (decode_tags stops there)
                let part = b.seg_mut(seg)[off..off + got].to_vec();
                b.unplace(seg, off);
                let d = dst!();
                reserve(d, hl + part.len())?;
                d.extend_from_slice(&raw[..hl]);
                d.extend_from_slice(&part);
                return Ok((start_avail - avail, true));
            }
            let m = make_marker(code, long, seg, off as u32, len as u32);
            let d = dst!();
            reserve(d, MARKER_TAG)?;
            d.extend_from_slice(&m);
        } else {
            let d = dst!();
            reserve(d, hl)?;
            d.extend_from_slice(&raw[..hl]);
            let got = copy_into(r, dst!(), len)?;
            avail -= got;
            if got < len {
                return Ok((start_avail - avail, true));
            }
            if code == 0 && depth == 0 {
                // End: whatever follows (normally nothing) stays raw
                let got = copy_into(r, dst!(), avail)?;
                avail -= got;
                return Ok((start_avail - avail, false));
            }
        }
    }
    if avail > 0 {
        let got = copy_into(r, dst!(), avail)?;
        avail -= got;
    }
    Ok((start_avail - avail, false))
}

/// Decompressed body stream `r` (positioned after the 8-byte file header) of `body_len` bytes: reads the movie header
/// (rect, frame rate, frame count) into `head` and builds core + segments.
pub fn build(r: impl Read, body_len: usize, head: &mut Vec<u8>) -> Result<Built, BuildError> {
    build_with(r, body_len, head, threshold(), pool_size())
}

/// `build` with an explicit threshold and pool size (tests, measurements).
pub fn build_with(mut r: impl Read, body_len: usize, head: &mut Vec<u8>, t: usize, pool: usize) -> Result<Built, BuildError> {
    let mut first = [0u8; 1];
    if fill(&mut r, &mut first) == 0 {
        return Err(BuildError::Io(std::io::ErrorKind::UnexpectedEof.into()));
    }
    let nbits = (first[0] >> 3) as usize;
    let rect = (5 + 4 * nbits).div_ceil(8);
    head.clear();
    head.push(first[0]);
    head.resize(rect + 4, 0);
    let got = fill(&mut r, &mut head[1..]);
    head.truncate(1 + got);
    if head.len() < rect + 4 || body_len < head.len() {
        return Err(BuildError::Io(std::io::ErrorKind::UnexpectedEof.into()));
    }
    let mut b = Builder { core: Vec::new(), segs: Vec::new(), open: Vec::new(), t: t.max(MARKER_TAG + 1), pool: pool.max(MIN_POOL), defs: 0 };
    // reads of at least 64 KiB: a zlib stream that ends early gives back everything its 32 KiB window still held, as
    // with the contiguous path's one large read (miniz drops a failed call's pending window bytes that did not fit)
    let mut r = std::io::BufReader::with_capacity(64 << 10, r.take((body_len - head.len()) as u64));
    let (used, _) = walk(&mut b, &mut r, body_len - head.len(), 0, None)?;
    if used + head.len() != body_len {
        log::warn!("SWF length doesn't match header, may be corrupt");
    }
    let built = b.finish(used);
    STATS[0].fetch_add(1, Relaxed);
    STATS[1].fetch_add(built.segs.len() as u32, Relaxed);
    LARGEST[0].fetch_max(built.core.len(), Relaxed);
    LARGEST[1].fetch_max(built.segs.largest(), Relaxed);
    LARGEST[2].fetch_max(built.consumed, Relaxed);
    Ok(built)
}

// ------------------------------------------------------------------------------------------- the logical view

/// Calls `sink` with the original (logical) bytes of the body `core` + `segs`, in order, in pieces (no copy of the
/// whole). `expand` may replace a payload's bytes (code, payload) -> Some(real bytes) (the media-cache markers).
pub fn for_each_logical(core: &[u8], segs: Option<&Segments>, sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    expand: &mut dyn FnMut(u16, &[u8]) -> Result<Option<Vec<u8>>, String>) -> Result<(), String> {
    stream_logical(core, segs, 0, sink, expand)
}

/// Original size of the tag stream `s`.
fn logical_size(s: &[u8], segs: Option<&Segments>, depth: u8) -> usize {
    let mut p = 0;
    let mut n = 0;
    while p + 2 <= s.len() {
        let h = u16::from_le_bytes([s[p], s[p + 1]]);
        let (code, mut len, mut hl) = (h >> 6, (h & 0x3F) as usize, 2);
        if len == 0x3F {
            let Some(l) = s.get(p + 2..p + 6) else { break };
            len = u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize;
            hl = 6;
        }
        let Some(pay) = s.get(p + hl..p + hl + len) else { break };
        match (code, segs.and_then(|g| if code == MARKER_CODE { g.resolve(pay) } else { None })) {
            (_, Some((c, long, real))) => {
                let l = if c == 39 && depth == 0 && real.len() >= 4 { 4 + logical_size(&real[4..], segs, 1) } else { real.len() };
                n += header_len(l, long) + l;
            }
            (39, None) if depth == 0 && len >= 4 => {
                let l = 4 + logical_size(&pay[4..], segs, 1);
                n += header_len(l, hl == 6) + l;
            }
            _ => n += hl + len,
        }
        p += hl + len;
        if code == 0 && depth == 0 {
            break;
        }
    }
    n + (s.len() - p.min(s.len()))
}

fn stream_logical(s: &[u8], segs: Option<&Segments>, depth: u8, sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    expand: &mut dyn FnMut(u16, &[u8]) -> Result<Option<Vec<u8>>, String>) -> Result<(), String> {
    let mut p = 0;
    let mut hdr = Vec::with_capacity(6);
    while p + 2 <= s.len() {
        let h = u16::from_le_bytes([s[p], s[p + 1]]);
        let (code, mut len, mut hl) = (h >> 6, (h & 0x3F) as usize, 2);
        if len == 0x3F {
            let Some(l) = s.get(p + 2..p + 6) else { break };
            len = u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize;
            hl = 6;
        }
        let Some(pay) = s.get(p + hl..p + hl + len) else { break };
        let resolved = if code == MARKER_CODE { segs.and_then(|g| g.resolve(pay)) } else { None };
        let (c, long, body) = match resolved {
            Some((c, long, real)) => (c, long, real),
            None => (code, hl == 6, pay),
        };
        if c == 39 && depth == 0 && body.len() >= 4 && (resolved.is_some() || code == 39) {
            let l = 4 + logical_size(&body[4..], segs, 1);
            hdr.clear();
            put_header(&mut hdr, 39, l, long);
            sink(&hdr)?;
            sink(&body[..4])?;
            stream_logical(&body[4..], segs, 1, sink, expand)?;
        } else if resolved.is_some() || depth == 0 {
            match expand(c, body)? {
                Some(real) => {
                    hdr.clear();
                    put_header(&mut hdr, c, real.len(), true);
                    sink(&hdr)?;
                    sink(&real)?;
                }
                None => {
                    hdr.clear();
                    put_header(&mut hdr, c, body.len(), long);
                    sink(&hdr)?;
                    sink(body)?;
                }
            }
        } else {
            sink(&s[p..p + hl + len])?;
        }
        p += hl + len;
        if code == 0 && depth == 0 {
            break;
        }
    }
    if p < s.len() {
        sink(&s[p..])?;
    }
    Ok(())
}

/// The whole logical body in one Vec (tests, small users; reserved fallibly).
pub fn logical_vec(core: &[u8], segs: Option<&Segments>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    out.try_reserve_exact(segs.map(|g| g.logical_len()).unwrap_or(core.len()).max(core.len())).map_err(|_| "no memory".to_string())?;
    for_each_logical(core, segs, &mut |b| {
        out.extend_from_slice(b);
        Ok(())
    }, &mut |_, _| Ok(None))?;
    Ok(out)
}

/// A Reader over `input` that resolves this movie's markers in decode_tags.
pub fn reader<'a>(input: &'a [u8], version: u8, segs: Option<&'a Segments>) -> Reader<'a> {
    Reader::new(input, version).wiiflash_with_segs(segs)
}

// ------------------------------------------------------------------------------------- rewriting (media cache)

/// The segments referenced by markers in `stream` (and, one level down, inside out-of-line DefineSprite payloads).
fn mark_used(stream: &[u8], segs: &Segments, used: &mut [bool], depth: u8) {
    let mut p = 0;
    while p + 2 <= stream.len() {
        let h = u16::from_le_bytes([stream[p], stream[p + 1]]);
        let (code, mut len, mut hl) = (h >> 6, (h & 0x3F) as usize, 2);
        if len == 0x3F {
            let Some(l) = stream.get(p + 2..p + 6) else { break };
            len = u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize;
            hl = 6;
        }
        let Some(pay) = stream.get(p + hl..p + hl + len) else { break };
        if code == MARKER_CODE {
            if let Some((orig, seg, _, _)) = parse_marker(pay) {
                if let Some(u) = used.get_mut(seg as usize) {
                    *u = true;
                }
                if orig & 0x3FF == 39 && depth == 0 {
                    if let Some((_, _, real)) = segs.resolve(pay) {
                        if real.len() >= 4 {
                            mark_used(&real[4..], segs, used, 1);
                        }
                    }
                }
            }
        } else if code == 39 && depth == 0 && len >= 4 {
            mark_used(&pay[4..], segs, used, 1);
        }
        p += hl + len;
        if code == 0 && depth == 0 {
            break;
        }
    }
}

/// Rewrites `core` (with `segs`, not shared yet) with some top-level payloads replaced: `f(code, payload)` returns the
/// new payload (written in line in the core, long header form) or None (unchanged). A new core is made (fallible: a
/// refusal changes nothing); segments no marker references any more are then freed (their index stays valid, empty).
/// Payloads that stay keep their place, so nothing else moves. Returns the number of payloads replaced.
pub fn rewrite_top(core: &mut Vec<u8>, segs: &mut Segments, f: &mut dyn FnMut(u16, &[u8]) -> Option<Vec<u8>>) -> Result<usize, BuildError> {
    let mut tags = Vec::new(); // (pos, header len, len)
    {
        let s = &core[..];
        let mut p = 0;
        while p + 2 <= s.len() {
            let h = u16::from_le_bytes([s[p], s[p + 1]]);
            let (code, mut len, mut hl) = (h >> 6, (h & 0x3F) as usize, 2);
            if len == 0x3F {
                let Some(l) = s.get(p + 2..p + 6) else { break };
                len = u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize;
                hl = 6;
            }
            if s.get(p + hl..p + hl + len).is_none() {
                break;
            }
            if tags.try_reserve(1).is_err() {
                return Err(BuildError::Memory);
            }
            tags.push((p, hl, len));
            p += hl + len;
            if code == 0 {
                break;
            }
        }
    }
    let mut repl: Vec<Option<Vec<u8>>> = Vec::new();
    repl.try_reserve_exact(tags.len()).map_err(|_| BuildError::Memory)?;
    let mut any = 0usize;
    let mut grow = 0usize;
    for &(p, hl, len) in &tags {
        let h = u16::from_le_bytes([core[p], core[p + 1]]);
        let pay = &core[p + hl..p + hl + len];
        let (c, body) = match if h >> 6 == MARKER_CODE { segs.resolve(pay) } else { None } {
            Some((c, _, real)) => (c, real),
            None => (h >> 6, pay),
        };
        let r = f(c, body);
        if let Some(n) = &r {
            any += 1;
            grow += 6 + n.len();
        }
        repl.push(r);
    }
    if any == 0 {
        return Ok(0);
    }
    let mut out = Vec::new();
    out.try_reserve_exact(core.len() + grow).map_err(|_| BuildError::Memory)?;
    let tail_from = tags.last().map(|&(p, hl, len)| p + hl + len).unwrap_or(0);
    for (k, &(p, hl, len)) in tags.iter().enumerate() {
        let h = u16::from_le_bytes([core[p], core[p + 1]]);
        match repl[k].take() {
            Some(newp) => {
                let pay = &core[p + hl..p + hl + len];
                let c = match if h >> 6 == MARKER_CODE { parse_marker(pay) } else { None } {
                    Some((orig, _, _, _)) => orig & 0x3FF,
                    None => h >> 6,
                };
                put_header(&mut out, c, newp.len(), true);
                out.extend_from_slice(&newp);
            }
            None => out.extend_from_slice(&core[p..p + hl + len]),
        }
    }
    out.extend_from_slice(&core[tail_from..]);
    out.shrink_to_fit();
    *core = out;
    let mut used = vec![false; segs.len()];
    mark_used(core, segs, &mut used, 0);
    for (i, u) in used.iter().enumerate() {
        if !*u {
            segs.list[i] = Arc::new(Vec::new());
        }
    }
    repack(core, segs);
    segs.reindex();
    segs.index_top(core);
    Ok(any)
}

/// Every marker of the body: (container: None = core / Some(segment), position of its payload there, segment, offset,
/// length). Top level and one level down (sprite streams in line or out of line).
fn all_markers(core: &[u8], segs: &Segments) -> Vec<(Option<u32>, usize, u32, u32, u32)> {
    fn scan(stream: &[u8], base: usize, container: Option<u32>, segs: &Segments, depth: u8, out: &mut Vec<(Option<u32>, usize, u32, u32, u32)>) {
        let mut p = 0;
        while p + 2 <= stream.len() {
            let h = u16::from_le_bytes([stream[p], stream[p + 1]]);
            let (code, mut len, mut hl) = (h >> 6, (h & 0x3F) as usize, 2);
            if len == 0x3F {
                let Some(l) = stream.get(p + 2..p + 6) else { break };
                len = u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize;
                hl = 6;
            }
            let Some(pay) = stream.get(p + hl..p + hl + len) else { break };
            if code == MARKER_CODE {
                if let Some((orig, seg, off, l)) = parse_marker(pay) {
                    out.push((container, base + p + hl, seg, off, l));
                    if orig & 0x3FF == 39 && depth == 0 && l >= 4 {
                        if let Some(sp) = segs.get(seg).and_then(|g| g.get(off as usize + 4..(off + l) as usize)) {
                            scan(sp, off as usize + 4, Some(seg), segs, 1, out);
                        }
                    }
                }
            } else if code == 39 && depth == 0 && len >= 4 {
                scan(&pay[4..], base + p + hl + 4, container, segs, 1, out);
            }
            p += hl + len;
            if code == 0 && depth == 0 {
                break;
            }
        }
    }
    let mut out = Vec::new();
    scan(core, 0, None, segs, 0, &mut out);
    out
}

/// Segments with at least 1/32 dead bytes (payloads the media cache took out) are copied without the dead parts, one at
/// a time (extra memory: one segment), and every marker is patched. A refused copy leaves that segment as it is.
/// Returns the bytes given back.
fn repack(core: &mut Vec<u8>, segs: &mut Segments) -> usize {
    let marks = all_markers(core, segs);
    let n = segs.len();
    let mut live = vec![0usize; n];
    for m in &marks {
        if let Some(l) = live.get_mut(m.2 as usize) {
            *l += m.4 as usize;
        }
    }
    // relocation per repacked segment: sorted (old offset, length, new offset)
    let mut reloc: Vec<Option<Vec<(u32, u32, u32)>>> = (0..n).map(|_| None).collect();
    let mut saved = 0usize;
    for i in 0..n {
        let size = segs.list[i].len();
        if live[i] == 0 || live[i] + size / 32 > size {
            continue;
        }
        let mut ranges: Vec<(u32, u32)> = marks.iter().filter(|m| m.2 as usize == i).map(|m| (m.3, m.4)).collect();
        ranges.sort_unstable();
        ranges.dedup();
        let need: usize = ranges.iter().map(|r| r.1 as usize).sum();
        let mut v = Vec::new();
        if v.try_reserve_exact(need).is_err() {
            continue;
        }
        let mut table = Vec::with_capacity(ranges.len());
        for &(off, len) in &ranges {
            table.push((off, len, v.len() as u32));
            v.extend_from_slice(&segs.list[i][off as usize..(off + len) as usize]);
        }
        saved += size - v.len();
        segs.list[i] = Arc::new(v);
        reloc[i] = Some(table);
    }
    if saved == 0 {
        return 0;
    }
    let map = |t: &[(u32, u32, u32)], pos: u32| -> u32 {
        let k = t.partition_point(|&(o, _, _)| o <= pos);
        let (o, _, no) = t[k.max(1) - 1];
        no + (pos - o)
    };
    for &(container, pos, seg, off, _) in &marks {
        let new_off = match reloc.get(seg as usize).and_then(|r| r.as_deref()) {
            Some(t) => map(t, off),
            None => continue,
        };
        let (buf, at): (&mut [u8], usize) = match container {
            None => (&mut core[..], pos),
            Some(c) => {
                let at = match reloc[c as usize].as_deref() {
                    Some(t) => map(t, pos as u32) as usize,
                    None => pos,
                };
                match Arc::get_mut(&mut segs.list[c as usize]) {
                    Some(v) => (&mut v[..], at),
                    None => continue,
                }
            }
        };
        buf[at + 6..at + 10].copy_from_slice(&new_off.to_le_bytes());
    }
    REPACKED.fetch_add(saved, Relaxed);
    saved
}

/// Bytes given back by `repack` (diagnostics).
pub static REPACKED: AtomicUsize = AtomicUsize::new(0);

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(code: u16, payload: &[u8], long: bool) -> Vec<u8> {
        let mut v = Vec::new();
        put_header(&mut v, code, payload.len(), long);
        v.extend_from_slice(payload);
        v
    }

    fn body() -> Vec<u8> {
        // header: rect nbits=1 -> (5+4)/8 = 2 bytes, + fps 2 + frames 2
        let mut b = vec![0x08, 0x00, 0x00, 0x0C, 0x02, 0x00];
        b.extend(tag(69, &[0, 0, 0, 0], false));
        b.extend(tag(9, &[1, 2, 3], false));
        b.extend(tag(2, &vec![7u8; 600], true)); // shape: out of line
        b.extend(tag(2, &vec![8u8; 40], true)); // small, long header kept
        // sprite with an inner big DoInitAction? (59 inside a sprite is invalid; use a big DefineText inner: movable)
        let mut sp = vec![5, 0, 2, 0];
        sp.extend(tag(26, &vec![1u8; 30], false));
        sp.extend(tag(11, &vec![9u8; 700], true));
        sp.extend(tag(1, &[], false));
        sp.extend(tag(1, &[], false));
        sp.extend(tag(0, &[], false));
        b.extend(tag(39, &sp, true));
        b.extend(tag(26, &vec![3u8; 900], true)); // PlaceObject2 (queued by stream position): stays in line
        b.extend(tag(87, &vec![4u8; 70_000], true)); // binary: dedicated
        b.extend(tag(1, &[], false));
        b.extend(tag(0, &[], false));
        b.extend([0xAA, 0xBB]); // trailing bytes
        b
    }

    #[test]
    fn m149_build_and_logical_roundtrip() {
        let b = body();
        let mut head = Vec::new();
        let built = build_with(&b[..], b.len(), &mut head, 256, 16 << 10).unwrap();
        assert_eq!(head, b[..6]);
        assert_eq!(built.consumed, b.len() - 6);
        assert!(built.core.len() < 1200, "core {}", built.core.len());
        assert!(built.segs.len() >= 2);
        let l = logical_vec(&built.core, Some(&built.segs)).unwrap();
        assert_eq!(&l[..], &b[6..]);
        // the PlaceObject2 stays in the core, intact
        assert!(built.core.windows(900).any(|w| w.iter().all(|&x| x == 3)));
        // markers resolve to the exact payloads
        let mut found = 0;
        let mut r = reader(&built.core, 10, Some(&built.segs));
        while let Ok((code, len)) = r.read_tag_code_and_length() {
            let s = r.get_ref();
            if len > s.len() { break; }
            if code == MARKER_CODE {
                let (c, _, p) = built.segs.resolve(&s[..len]).unwrap();
                assert!(matches!(c, 2 | 39 | 87));
                let (sg, off) = built.segs.find(p.as_ptr(), p.len()).unwrap();
                assert_eq!(&sg[off..off + p.len()], p);
                found += 1;
            }
            *r.get_mut() = &s[len..];
        }
        // shape, sprite and binary at the top level (since the library check: nothing moves out of a sprite's own
        // stream, so the sprite, DefineText inside, goes out of line whole)
        assert_eq!(found, 3);
        assert_eq!(built.segs.len(), 2, "{:?}", built.segs); // one pool (shape + sprite) + the binary's own block
    }

    /// Mission 149 (R4 wide, 665992_complex): a sprite whose own tag stream has a malformed tail (an inner tag longer
    /// than the sprite) keeps those bytes raw and the ROOT stream goes on (the first version ended the body there).
    #[test]
    fn m149_sprite_with_malformed_inner_tail() {
        let mut b = vec![0x08, 0x00, 0x00, 0x0C, 0x02, 0x00];
        b.extend(tag(9, &[1, 2, 3], false));
        let mut sp = vec![5, 0, 1, 0];
        sp.extend(tag(26, &vec![1u8; 30], false));
        sp.extend(tag(11, &vec![9u8; 400], true)); // a definition inside the sprite (stays in the sprite's stream)
        // an inner tag claiming 5,000 bytes with only 300 left in the sprite
        put_header(&mut sp, 2, 5000, true);
        sp.extend(vec![6u8; 300]);
        b.extend(tag(39, &sp, true));
        b.extend(tag(2, &vec![7u8; 600], true)); // root shape AFTER the sprite: must still be there
        b.extend(tag(1, &[], false));
        b.extend(tag(0, &[], false));
        let mut head = Vec::new();
        let built = build_with(&b[..], b.len(), &mut head, 256, 16 << 10).unwrap();
        assert_eq!(built.consumed, b.len() - 6, "the whole body is read");
        let l = logical_vec(&built.core, Some(&built.segs)).unwrap();
        assert_eq!(&l[..], &b[6..]);
    }

    #[test]
    fn m149_truncated_and_refused() {
        let b = body();
        for cut in [7, 20, 700, 1500, 3000, b.len() - 1] {
            let mut head = Vec::new();
            match build_with(&b[..cut], b.len(), &mut head, 256, 16 << 10) {
                Ok(built) => {
                    let l = logical_vec(&built.core, Some(&built.segs)).unwrap();
                    assert_eq!(&l[..], &b[6..cut], "cut {cut}");
                }
                Err(_) => assert!(cut < 6),
            }
        }
        // a source tag with the marker code: stored out of line under its own code (never a raw marker in a stream)
        let mut x = b[..6].to_vec();
        x.extend(tag(MARKER_CODE, &[0u8; 14], false));
        x.extend(tag(2, &vec![1u8; 500], true));
        let mut head = Vec::new();
        let built = build_with(&x[..], x.len(), &mut head, 256, 16 << 10).unwrap();
        assert_eq!(built.segs.len(), 1);
        let first = parse_marker(&built.core[2..16]).unwrap();
        assert_eq!(first.0, MARKER_CODE);
        assert_eq!(logical_vec(&built.core, Some(&built.segs)).unwrap(), &x[6..]);
    }

    #[test]
    fn m149_rewrite_top_repacks() {
        let b = body();
        let mut head = Vec::new();
        let mut built = build_with(&b[..], b.len(), &mut head, 256, 16 << 10).unwrap();
        let before = logical_vec(&built.core, Some(&built.segs)).unwrap();
        let n = rewrite_top(&mut built.core, &mut built.segs, &mut |c, p| (c == 87).then(|| p[..10].to_vec())).unwrap();
        assert_eq!(n, 1);
        let after = logical_vec(&built.core, Some(&built.segs)).unwrap();
        assert!(after.len() < before.len() - 60_000);
        // everything else is unchanged; the binary's dedicated segment is freed
        let mut expect = before.clone();
        let k = expect.windows(4).position(|w| w == [4, 4, 4, 4]).unwrap();
        expect.splice(k..k + 70_000, before[k..k + 10].iter().copied());
        expect[k - 4..k].copy_from_slice(&10u32.to_le_bytes());
        assert_eq!(after, expect);
        assert!(built.segs.bytes() < 20_000);
        // a payload taken out of a POOL: the pool is repacked, markers (also inside an out-of-line sprite) patched
        let mut b2 = b[..6].to_vec();
        b2.extend(tag(2, &vec![7u8; 3000], true));
        b2.extend(tag(14, &vec![6u8; 9000], true));
        let mut sp = vec![5, 0, 1, 0];
        sp.extend(tag(26, &vec![1u8; 300], true));
        sp.extend(tag(11, &vec![9u8; 2000], true));
        sp.extend(tag(1, &[], false));
        b2.extend(tag(39, &sp, true));
        b2.extend(tag(2, &vec![5u8; 4000], true));
        b2.extend(tag(0, &[], false));
        let mut built = build_with(&b2[..], b2.len(), &mut head, 256, 64 << 10).unwrap();
        assert_eq!(built.segs.len(), 1, "{:?}", built.segs);
        let before = logical_vec(&built.core, Some(&built.segs)).unwrap();
        assert_eq!(&before[..], &b2[6..]);
        // root positions map to the original body's: every top-level tag boundary of the core
        let (mut p, mut q) = (0usize, 0usize);
        while p < built.core.len() {
            assert_eq!(built.segs.logical_pos(p), q);
            let h = u16::from_le_bytes([built.core[p], built.core[p + 1]]);
            let (mut l, mut hl) = ((h & 0x3F) as usize, 2);
            if l == 0x3F { l = u32::from_le_bytes(built.core[p + 2..p + 6].try_into().unwrap()) as usize; hl = 6; }
            q += logical_size(&built.core[p..p + hl + l], Some(&built.segs), 0);
            p += hl + l;
        }
        assert_eq!(built.segs.logical_pos(p), b2.len() - 6);
        let total = built.segs.bytes();
        rewrite_top(&mut built.core, &mut built.segs, &mut |c, p| (c == 14).then(|| p[..9].to_vec())).unwrap();
        assert!(built.segs.bytes() <= total - 8900, "{} of {total}", built.segs.bytes());
        let after = logical_vec(&built.core, Some(&built.segs)).unwrap();
        assert_eq!(after.len(), before.len() - 9000 + 9);
        assert_eq!(&after[..6 + 3000], &before[..6 + 3000]);
        assert_eq!(&after[after.len() - 4008..], &before[before.len() - 4008..]);
    }
}
