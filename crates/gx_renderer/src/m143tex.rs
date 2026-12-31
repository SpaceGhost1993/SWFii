//! Mission 143 (B2/B4): exact compressed backing of an evicted bitmap texture ("texture code").
//!
//! The texture is GX RGBA8: 4x4-texel blocks of 64 bytes, the first 32 = (A, R) pairs of the 16 texels, the last 32 =
//! (G, B) pairs. The code classifies every block once (at eviction) and stores only what the class leaves open:
//!   class 0 ZERO     all 64 bytes 0 (transparent, premultiplied)          -> 0 bytes
//!   class 1 UNIFORM  16 equal texels                                      -> 4 bytes (A R G B)
//!   class 2 OPAQUE   every A = 0xFF                                       -> 48 bytes (R x16, then G B pairs x16)
//!   class 3 RAW      anything else                                        -> 64 bytes (the block itself)
//! Classes: 2 bits per block, packed 4 per byte, ahead of the payload. A restore writes every block of the texture in
//! one pass (no JPEG entropy decoding, IDCT, alpha merge, colour conversion, crop arithmetic or swizzle), into the
//! final texture buffer: no intermediate image. Exact: the restore is byte-identical to the texture it was made from
//! (unit test over every class mix; PC check at every restore in verify mode).
//! The code is worth keeping only when it is clearly smaller than the texture (see `worth`): photographic opaque
//! content without transparency compresses to 75 % at best (the alpha bytes), so such textures are not kept.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed as R};

/// m143-texcode-off.txt = M142 (an evicted texture is dropped; its rebuild decodes the source again).
pub static ON: AtomicBool = AtomicBool::new(true);
/// PC only (WIIFLASH_M143_TEXCODE_VERIFY): every code is decoded again right after encoding and compared.
pub static VERIFY: AtomicBool = AtomicBool::new(false);
/// Bytes all kept codes may take together (Mission 143: fixed; Mission 144: the default when no memory reading exists,
/// and the fixed budget with m144-texbudget-off.txt).
pub const BUDGET: usize = 4 << 20;
/// Mission 144 (G1): the budget follows the obtainable memory (`budget()`); off = BUDGET.
pub static DYNAMIC: AtomicBool = AtomicBool::new(true);
pub const DYN_MIN: usize = 1 << 20;
pub const DYN_MAX: usize = 12 << 20;
static CUR: AtomicUsize = AtomicUsize::new(BUDGET);
/// [budget decisions, grows, shrinks, lowest budget KiB, highest budget KiB]
pub static DYN_STATS: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];
/// The pure rule (unit-tested): target = obtainable / 6 in [DYN_MIN, DYN_MAX]; shrink at once, grow only above 125 % of
/// the current budget and by at most 1 MiB per decision (a short memory peak never makes codes evict each other).
pub fn next_budget(cur: usize, avail_bytes: Option<usize>) -> usize {
    let Some(av) = avail_bytes else { return BUDGET };
    let target = (av / 6).clamp(DYN_MIN, DYN_MAX);
    if target < cur {
        target
    } else if target * 4 > cur * 5 {
        (cur + (1 << 20)).min(target)
    } else {
        cur
    }
}
/// The current budget (`avail_kib`: the last obtainable reading, u32::MAX = none).
pub fn budget(avail_kib: u32) -> usize {
    if !DYNAMIC.load(R) {
        return BUDGET;
    }
    let cur = CUR.load(R);
    let nb = next_budget(cur, (avail_kib != u32::MAX).then_some(avail_kib as usize * 1024));
    if nb != cur {
        CUR.store(nb, R);
        DYN_STATS[if nb > cur { 1 } else { 2 }].fetch_add(1, R);
    }
    DYN_STATS[0].fetch_add(1, R);
    let k = (nb >> 10) as u32;
    if DYN_STATS[3].load(R) == 0 || k < DYN_STATS[3].load(R) {
        DYN_STATS[3].store(k, R);
    }
    DYN_STATS[4].fetch_max(k, R);
    nb
}
pub static LIVE: AtomicUsize = AtomicUsize::new(0);
pub static PEAK: AtomicUsize = AtomicUsize::new(0);
pub const NAMES: [&str; 13] = ["kept", "restored", "not worth", "over budget", "encode refused", "restore unusable",
    "restore refused (memory)", "released", "encode us", "restore us", "texture KiB kept", "code KiB kept",
    "older codes dropped for newer"];
pub const KEPT: usize = 0;
pub const RESTORED: usize = 1;
pub const NOT_WORTH: usize = 2;
pub const OVER_BUDGET: usize = 3;
pub const REFUSED: usize = 4;
pub const UNUSABLE: usize = 5;
pub const RESTORE_REFUSED: usize = 6;
pub const RELEASED: usize = 7;
pub const ENCODE_US: usize = 8;
pub const RESTORE_US: usize = 9;
pub const TEX_KIB: usize = 10;
pub const CODE_KIB: usize = 11;
pub const REPLACED: usize = 12;
pub static STATS: [AtomicU32; 13] = [const { AtomicU32::new(0) }; 13];
/// Order of codes (oldest dropped first when a newer one needs the room).
static SEQ: AtomicU32 = AtomicU32::new(0);
/// Block classes seen at every eviction measured (zero, uniform, opaque, raw).
pub static CLASSES: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
#[inline]
pub fn add(i: usize, n: u64) {
    STATS[i].fetch_add(n.min(u32::MAX as u64) as u32, R);
}
/// Mission 143 (D): BitmapData texture updates write only the dirty region (m143-region-off.txt = the whole bitmap).
pub static REGION: AtomicBool = AtomicBool::new(true);
/// [updates by region, updates of the whole bitmap, region KiPixels written (same-size textures)]
pub static REGION_STATS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
/// Mission 143 (E1): BlendMode.INVERT drawn as Invert (m143-invert-off.txt = M142: drawn as Normal).
pub static INVERT: AtomicBool = AtomicBool::new(true);
/// Mission 143 (C): exact bilinear filtering across tile seams (m143-seams-off.txt / PC WIIFLASH_M143_SEAMS_OFF).
pub static SEAMS: AtomicBool = AtomicBool::new(true);
/// Seam counters: [smoothed tiled draws with seams, seam textures made, draws left unfixed (a tile missing / memory)].
pub static SEAM_STATS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

pub fn line() -> String {
    let s: Vec<String> = NAMES.iter().zip(&STATS).map(|(n, v)| format!("{n} {}", v.load(R))).collect();
    let c: Vec<u32> = CLASSES.iter().map(|v| v.load(R)).collect();
    let d: Vec<u32> = DYN_STATS.iter().map(|v| v.load(R)).collect();
    format!("texture code {} (live {} KiB, peak {} KiB, budget {} KiB (dynamic {}: decisions {} grew {} shrank {} range {}..{} KiB); {}; blocks zero {} uniform {} opaque {} raw {})", ON.load(R) as u8,
        LIVE.load(R) >> 10, PEAK.load(R) >> 10, CUR.load(R) >> 10, DYNAMIC.load(R) as u8, d[0], d[1], d[2], d[3], d[4], s.join(", "), c[0], c[1], c[2], c[3])
        + &format!(" | tile seams {} (draws {}, seam textures {}, unfixed {})", SEAMS.load(R) as u8,
            SEAM_STATS[0].load(R), SEAM_STATS[1].load(R), SEAM_STATS[2].load(R))
        + &format!(" | region updates {} (by region {}, whole {}, region kpx {})", REGION.load(R) as u8,
            REGION_STATS[0].load(R), REGION_STATS[1].load(R), REGION_STATS[2].load(R))
}

/// The code of an evicted texture: texture size (tw x th texels, GX RGBA8) and the M103 crop it held ([0; 4] = whole).
pub struct Code {
    pub code: Vec<u8>,
    pub tw: u32,
    pub th: u32,
    pub crop: [u32; 4],
    /// Mission 143: keep order (larger = newer).
    pub seq: u32,
    /// Mission 146 (E4): this code came from the keyed store (another load of the same image): verified on PC.
    pub keyed: bool,
}
impl Drop for Code {
    fn drop(&mut self) {
        LIVE.fetch_sub(self.code.capacity(), R);
    }
}

/// Makes the code of `tex` (whole texture bytes) when it is worth keeping and fits the budget. None otherwise (counted).
/// Over the budget, `room(bytes)` may drop older codes (the textures evicted longest ago, the least likely to come back:
/// most rebuilds follow their eviction within a few frames) and returns whether `bytes` now fit.
pub fn keep(tex: &[u8], tw: u32, th: u32, crop: [u32; 4], budget: usize, room: &mut dyn FnMut(usize) -> bool) -> Option<Code> {
    let Some((head, size, classes)) = classify(tex) else {
        add(REFUSED, 1);
        return None;
    };
    for (i, c) in classes.iter().enumerate() {
        CLASSES[i].fetch_add(*c, R);
    }
    if !worth(size, tex.len()) {
        add(NOT_WORTH, 1);
        return None;
    }
    if size > budget / 4 || (LIVE.load(R) + size > budget && !room(size)) {
        add(OVER_BUDGET, 1);
        return None;
    }
    let mut code = Vec::new();
    if encode_with(tex, &head, size, &mut code).is_none() {
        add(REFUSED, 1);
        return None;
    }
    if cfg!(not(target_os = "rvl-ios")) && VERIFY.load(R) {
        let mut back = vec![0u8; tex.len()];
        assert!(decode(&code, &mut back) && back == tex, "m143 texture code mismatch");
    }
    let live = LIVE.fetch_add(code.capacity(), R) + code.capacity();
    PEAK.fetch_max(live, R);
    add(KEPT, 1);
    add(TEX_KIB, tex.len() as u64 >> 10);
    add(CODE_KIB, code.capacity() as u64 >> 10);
    Some(Code { code, tw, th, crop, seq: SEQ.fetch_add(1, R), keyed: false })
}

/// Mission 146 (E4): exact texture codes that outlive their bitmap. A character bitmap with a content key (its SWF's
/// SHA-256 + character id, see `RenderBackend::wiiflash_set_bitmap_content_key`) leaves its code here when it is dropped
/// (the movie was unloaded): the code it already had (evicted texture) or, while the texture was resident, a code made
/// from it then (only when it fits the budget without dropping other codes). The next bitmap registered with the same
/// key gets the code and its first build is a restore (no decode). The SHA-256 covers every byte of the SWF (JPEG
/// tables, alpha planes, the image data), so equal keys mean equal source bytes, and the decode of equal bytes is the
/// same texture; PC verify mode rebuilds from the source after every keyed restore and compares. Codes here share the
/// M143 budget (LIVE): they are the first to go when a newer code needs room, and all go at hard memory pressure.
/// Switch m146-keyed-off.txt / WIIFLASH_M146_KEYED_OFF.
pub static KEYED_ON: AtomicBool = AtomicBool::new(true);
static KEYED: std::sync::Mutex<Vec<([u8; 36], Code)>> = std::sync::Mutex::new(Vec::new());
pub const KEYED_MAX: usize = 1024;
pub const KNAMES: [&str; 11] = ["codes kept at unload", "codes made at unload", "unload codes not made (budget/not worth)",
    "given to a later load", "dropped for newer codes", "dropped at pressure", "PC verify restores checked", "PC verify DIFFERENCES",
    "keys set", "first builds copied from a live twin's texture", "first builds decoded from a live twin's code"];
pub const K_KEPT: usize = 0;
pub const K_MADE: usize = 1;
pub const K_SKIP: usize = 2;
pub const K_GIVEN: usize = 3;
pub const K_DROPPED: usize = 4;
pub const K_PRESSURE: usize = 5;
pub const K_CHECKED: usize = 6;
pub const K_DIFF: usize = 7;
pub const K_KEYS: usize = 8;
pub const K_TWIN_TEX: usize = 9;
pub const K_TWIN_CODE: usize = 10;
pub static KSTATS: [AtomicU32; 11] = [const { AtomicU32::new(0) }; 11];
#[inline]
pub fn kadd(i: usize, n: u32) {
    KSTATS[i].fetch_add(n, R);
}

/// The current code budget without a new memory reading.
pub fn cur_budget() -> usize {
    if DYNAMIC.load(R) { CUR.load(R) } else { BUDGET }
}

/// A bitmap with `key` is gone: its code stays here (the oldest keyed codes go when over the count cap).
pub fn keyed_put(key: [u8; 36], mut code: Code) {
    let Ok(mut g) = KEYED.lock() else { return };
    code.keyed = false;
    g.retain(|(k, _)| *k != key);
    if g.len() >= KEYED_MAX {
        g.remove(0);
        kadd(K_DROPPED, 1);
    }
    if g.try_reserve(1).is_ok() {
        g.push((key, code));
    }
}

/// Code for a resident texture of a bitmap that is going away (only within the budget: nothing else is dropped).
pub fn keyed_encode(key: [u8; 36], tex: &[u8], tw: u32, th: u32, crop: [u32; 4]) {
    let budget = cur_budget();
    // a typical character texture codes to ~20 % (texbacking_m146): skip the classification when even that cannot fit
    if LIVE.load(R) + tex.len() / 5 > budget {
        kadd(K_SKIP, 1);
        return;
    }
    match keep(tex, tw, th, crop, budget, &mut |_| false) {
        Some(c) => {
            kadd(K_MADE, 1);
            keyed_put(key, c);
        }
        None => kadd(K_SKIP, 1),
    }
}

/// The code of an earlier load of the image with `key`, if kept.
pub fn keyed_take(key: &[u8; 36]) -> Option<Code> {
    let mut g = KEYED.lock().ok()?;
    let i = g.iter().position(|(k, _)| k == key)?;
    let (_, mut c) = g.remove(i);
    c.keyed = true;
    kadd(K_GIVEN, 1);
    Some(c)
}

/// Drops keyed codes (oldest first) until `bytes` more fit `budget`. True when they fit.
pub fn keyed_make_room(bytes: usize, budget: usize) -> bool {
    let Ok(mut g) = KEYED.lock() else { return false };
    while LIVE.load(R) + bytes > budget && !g.is_empty() {
        g.remove(0);
        kadd(K_DROPPED, 1);
    }
    LIVE.load(R) + bytes <= budget
}

/// Hard memory pressure: every keyed code goes. Returns how many.
/// Mission 146 (E4/Q2): set while a game is being destroyed (its bitmaps drop: nothing is handed off or encoded), and
/// cleared by `keyed_end_session`, which frees the whole store and its capacity (no code outlives its game).
pub static KEYED_ENDING: AtomicBool = AtomicBool::new(false);
pub fn keyed_begin_end() {
    KEYED_ENDING.store(true, R);
}
pub fn keyed_end_session() -> usize {
    let n = KEYED.lock().map(|mut g| std::mem::take(&mut *g).len()).unwrap_or(0);
    KEYED_ENDING.store(false, R);
    n
}

pub fn keyed_clear() -> usize {
    let Ok(mut g) = KEYED.lock() else { return 0 };
    let n = g.len();
    g.clear();
    kadd(K_PRESSURE, n as u32);
    n
}

pub fn keyed_line() -> String {
    let n = KEYED.lock().map(|g| g.len()).unwrap_or(0);
    let s: Vec<String> = KNAMES.iter().zip(&KSTATS).map(|(n, v)| format!("{n} {}", v.load(R))).collect();
    format!("M146 texture codes across loads {} (held {n}): {}", KEYED_ON.load(R) as u8, s.join(", "))
}

pub const ZERO: u8 = 0;
pub const UNIFORM: u8 = 1;
pub const OPAQUE: u8 = 2;
pub const RAW: u8 = 3;

/// Class of one 64-byte GX RGBA8 block (16 AR pairs, then 16 GB pairs), tested 8 bytes at a time. The masks are built
/// from native-endian byte pairs, so the same bytes give the same class on the Wii (big-endian) and the PC.
#[inline]
fn class_of(b: &[u8]) -> u8 {
    let w: [u64; 8] = std::array::from_fn(|i| u64::from_ne_bytes(b[i * 8..i * 8 + 8].try_into().unwrap()));
    if w.iter().fold(0, |x, y| x | y) == 0 {
        return ZERO;
    }
    const REP: u64 = 0x0001_0001_0001_0001;
    let ar = u16::from_ne_bytes([b[0], b[1]]) as u64 * REP;
    let gb = u16::from_ne_bytes([b[32], b[33]]) as u64 * REP;
    if w[..4].iter().all(|&x| x == ar) && w[4..].iter().all(|&x| x == gb) {
        return UNIFORM;
    }
    let alpha = u16::from_ne_bytes([0xff, 0]) as u64 * REP; // the A byte of every AR pair
    if w[..4].iter().all(|&x| x & alpha == alpha) {
        OPAQUE
    } else {
        RAW
    }
}

const BODY: [usize; 4] = [0, 4, 48, 64];

/// Bytes the code of `tex` (whole 64-byte blocks) would take, and the class counts. One pass, no allocation.
pub fn measure(tex: &[u8]) -> (usize, [u32; 4]) {
    let n = tex.len() / 64;
    let mut size = n.div_ceil(4);
    let mut counts = [0u32; 4];
    for blk in tex.chunks_exact(64) {
        let c = class_of(blk);
        counts[c as usize] += 1;
        size += BODY[c as usize];
    }
    (size, counts)
}

/// Is a code of `code` bytes worth keeping for a texture of `tex` bytes? At most half of the texture. (Mission 143,
/// Dolphin JFC: a 13/16 bar let an eviction free only 3/16 of a texture under real memory pressure, so the pressure
/// pass evicted far more often - 682 rebuild attempts against 285 without codes. A code must leave most of the
/// texture's memory free to pay for itself.)
#[inline]
pub fn worth(code: usize, tex: usize) -> bool {
    code * 2 <= tex
}

/// The class header of `tex` (2 bits per block, n/4 bytes; reserved fallibly), its code size and class counts.
fn classify(tex: &[u8]) -> Option<(Vec<u8>, usize, [u32; 4])> {
    let n = tex.len() / 64;
    let mut head = Vec::new();
    head.try_reserve_exact(n.div_ceil(4)).ok()?;
    head.resize(n.div_ceil(4), 0u8);
    let mut size = head.len();
    let mut counts = [0u32; 4];
    for (k, blk) in tex.chunks_exact(64).enumerate() {
        let c = class_of(blk);
        head[k / 4] |= c << ((k % 4) * 2);
        counts[c as usize] += 1;
        size += BODY[c as usize];
    }
    Some((head, size, counts))
}

/// Writes the code of `tex` with class header `head` (from `classify`) into `out` (exactly `size` bytes, reserved
/// fallibly). None = refused (allocation).
fn encode_with(tex: &[u8], head: &[u8], size: usize, out: &mut Vec<u8>) -> Option<()> {
    out.clear();
    out.try_reserve_exact(size).ok()?;
    out.resize(size, 0);
    out[..head.len()].copy_from_slice(head);
    let mut at = head.len();
    for (k, blk) in tex.chunks_exact(64).enumerate() {
        match (head[k / 4] >> ((k % 4) * 2)) & 3 {
            ZERO => {}
            UNIFORM => {
                out[at..at + 4].copy_from_slice(&[blk[0], blk[1], blk[32], blk[33]]);
                at += 4;
            }
            OPAQUE => {
                let o = &mut out[at..at + 48];
                for i in 0..16 {
                    o[i] = blk[2 * i + 1];
                }
                o[16..48].copy_from_slice(&blk[32..64]);
                at += 48;
            }
            _ => {
                out[at..at + 64].copy_from_slice(blk);
                at += 64;
            }
        }
    }
    debug_assert_eq!(at, size);
    Some(())
}

/// Encodes `tex` into `out` (cleared first; reserved fallibly to the exact size). None = refused (allocation).
pub fn encode(tex: &[u8], out: &mut Vec<u8>) -> Option<()> {
    let (head, size, _) = classify(tex)?;
    encode_with(tex, &head, size, out)
}

/// Restores the texture of `blocks` 64-byte blocks from `code` into `tex` (exactly blocks * 64 bytes). False = the
/// code does not match (wrong size): nothing valid was written.
pub fn decode(code: &[u8], tex: &mut [u8]) -> bool {
    let n = tex.len() / 64;
    if tex.len() != n * 64 || code.len() < n.div_ceil(4) {
        return false;
    }
    let (head, mut body) = code.split_at(n.div_ceil(4));
    for (k, blk) in tex.chunks_exact_mut(64).enumerate() {
        let c = (head[k / 4] >> ((k % 4) * 2)) & 3;
        match c {
            ZERO => blk.fill(0),
            UNIFORM => {
                let Some((p, rest)) = body.split_first_chunk::<4>() else { return false };
                body = rest;
                for i in 0..16 {
                    blk[2 * i] = p[0];
                    blk[2 * i + 1] = p[1];
                    blk[32 + 2 * i] = p[2];
                    blk[32 + 2 * i + 1] = p[3];
                }
            }
            OPAQUE => {
                let Some((p, rest)) = body.split_first_chunk::<48>() else { return false };
                body = rest;
                for i in 0..16 {
                    blk[2 * i] = 0xff;
                    blk[2 * i + 1] = p[i];
                }
                blk[32..64].copy_from_slice(&p[16..48]);
            }
            _ => {
                let Some((p, rest)) = body.split_first_chunk::<64>() else { return false };
                body = rest;
                blk.copy_from_slice(p);
            }
        }
    }
    body.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m144_dynamic_budget_rule() {
        const M: usize = 1 << 20;
        assert_eq!(next_budget(4 * M, None), BUDGET); // no reading: M143
        assert_eq!(next_budget(4 * M, Some(6 * M)), DYN_MIN); // tight memory: shrink at once to the floor
        assert_eq!(next_budget(4 * M, Some(27 * M)), 4 * M); // target 4.5 MiB: within 125 % (hysteresis): unchanged
        assert_eq!(next_budget(4 * M, Some(36 * M)), 5 * M); // target 6 MiB (> 125 %): +1 MiB per decision
        assert_eq!(next_budget(9 * M, Some(200 * M)), 10 * M); // target capped at DYN_MAX (12 MiB) > 125 %: +1 MiB
        assert_eq!(next_budget(11 * M + M / 2, Some(200 * M)), 11 * M + M / 2); // 12 MiB within 125 %: unchanged
        assert_eq!(next_budget(DYN_MAX, Some(200 * M)), DYN_MAX); // never above the cap
        assert_eq!(next_budget(5 * M, Some(24 * M)), 4 * M); // shrink to the target
    }

    #[test]
    fn m143_block_class_matches_reference() {
        fn naive(b: &[u8]) -> u8 {
            if b.iter().all(|&v| v == 0) { return ZERO; }
            let px = |i: usize| (b[2 * i], b[2 * i + 1], b[32 + 2 * i], b[33 + 2 * i]);
            if (0..16).all(|i| px(i) == px(0)) { return UNIFORM; }
            if (0..16).all(|i| px(i).0 == 0xff) { OPAQUE } else { RAW }
        }
        let mut seed = 0x1430_u32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for t in 0..20000 {
            let mut b = [0u8; 64];
            let base = rnd().to_le_bytes();
            for i in 0..16 {
                let (a, r, g, bb) = match t % 5 {
                    0 => (0, 0, 0, 0),
                    1 => (base[0], base[1], base[2], base[3]),
                    2 => (0xff, rnd() as u8, rnd() as u8, rnd() as u8),
                    3 => if rnd() % 16 == 0 { (0xfe, base[1], base[2], base[3]) } else { (0xff, base[1], base[2], base[3]) },
                    _ => (rnd() as u8, rnd() as u8, rnd() as u8, rnd() as u8),
                };
                b[2 * i] = a; b[2 * i + 1] = r; b[32 + 2 * i] = g; b[33 + 2 * i] = bb;
            }
            if t % 7 == 0 { b[(rnd() % 64) as usize] ^= 1; }
            assert_eq!(class_of(&b), naive(&b), "block {t}");
        }
    }

    #[test]
    fn m143_texture_code_is_exact() {
        // blocks: zero, uniform, opaque noise, raw noise, opaque uniform, partly transparent
        let mut tex = vec![0u8; 64 * 7];
        let mut x = 12345u32;
        let mut rnd = || { x = x.wrapping_mul(1103515245).wrapping_add(12345); (x >> 16) as u8 };
        for i in 0..16 { let b = &mut tex[64..128]; b[2 * i] = 9; b[2 * i + 1] = 8; b[32 + 2 * i] = 7; b[33 + 2 * i] = 6; }
        for i in 0..16 { let v = (rnd(), rnd(), rnd()); let b = &mut tex[128..192]; b[2 * i] = 0xff; b[2 * i + 1] = v.0; b[32 + 2 * i] = v.1; b[33 + 2 * i] = v.2; }
        for v in &mut tex[192..256] { *v = rnd(); }
        for i in 0..16 { let b = &mut tex[256..320]; b[2 * i] = 0xff; b[2 * i + 1] = 1; b[32 + 2 * i] = 2; b[33 + 2 * i] = 3; }
        for v in &mut tex[320..384] { *v = rnd(); }
        tex[320] = 0; // one transparent alpha in a raw block
        let mut code = Vec::new();
        encode(&tex, &mut code).unwrap();
        let (size, counts) = measure(&tex);
        assert_eq!(code.len(), size);
        assert_eq!(counts, [2, 2, 1, 2]);
        let mut back = vec![0x55u8; tex.len()];
        assert!(decode(&code, &mut back));
        assert_eq!(back, tex);
        // a wrong-size target is refused (5 blocks: the raw sixth block's bytes are left over; a 6-block target would
        // be the same code, as the seventh block is zero and has no body bytes)
        let mut short = vec![0u8; 64 * 5];
        assert!(!decode(&code, &mut short));
    }
}
