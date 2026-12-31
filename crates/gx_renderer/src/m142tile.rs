//! Mission 142 (B2/B5): a full-resolution tile of a large BitmapData (M140 tiles) kept as an exact, lossless code
//! while nothing draws into it or shows it ("cold"), instead of being dropped.
//!
//! M140/M141 untiled a bitmap to make room (its full-resolution pixels were lost; it looked as in M139 from then on).
//! Measured on PC (FPA World 2 town walk, WIIFLASH_M142_TILE_MEASURE): 54 tiles of 6 bitmaps, 33.1 MB as GX RGBA8,
//! take 367 KiB as the run-length code below (1.1 %); 7 are a single colour. The code is over the texels in GX tile
//! order (the bytes of the texture itself, padding included), so a restore is the exact texture again.
//!
//! Code: tokens of a 2-byte little-endian header; bit 15 set = one texel (4 bytes A R G B) repeated `header & 0x7fff`
//! times; clear = `header` literal texels follow. A run of >= 3 equal texels is a repeat. Index: (first texel, byte
//! offset) of the first token starting at or after every IDX_STEP texels, for single-texel reads (read-backs).
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed as R};

/// m142-tilecode-off.txt = M141 (budget victims untiled, nothing compressed).
pub static ON: AtomicBool = AtomicBool::new(true);
pub static COLD_LIVE: AtomicUsize = AtomicUsize::new(0);
pub static COLD_PEAK: AtomicUsize = AtomicUsize::new(0);
pub const NAMES: [&str; 8] = ["compressed", "restored", "compress refused", "restore refused (shown downscaled)",
    "cold tiles updated", "cold tiles lost (update refused)", "idle passes", "victim bitmaps untiled (compress refused)"];
pub static STATS: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];
pub const COMPRESSED: usize = 0;
pub const RESTORED: usize = 1;
pub const COMPRESS_REFUSED: usize = 2;
pub const RESTORE_REFUSED: usize = 3;
pub const UPDATED: usize = 4;
pub const LOST: usize = 5;
pub const PASSES: usize = 6;
pub const UNTILED: usize = 7;
/// PC tests only (WIIFLASH_M142_TILE_STRESS): every loop, every tile not used in the current frame is compressed.
pub static STRESS: AtomicBool = AtomicBool::new(false);
/// PC tests only (WIIFLASH_M142_EVICT_STRESS=<idle frames>): texture eviction every loop (0 = off).
pub static EVICT_STRESS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// A hot tile not drawn into or shown for this many rendered frames is compressed by the idle pass.
pub const IDLE_FRAMES: u64 = 120;
/// At most this many tiles per idle pass (each costs one scan of the tile).
pub const IDLE_MAX: u32 = 2;
const IDX_STEP: u32 = 4096;
const MAX_RUN: usize = 0x7fff;

pub fn add(i: usize, n: u32) {
    STATS[i].fetch_add(n, R);
}

pub fn line() -> String {
    let s: Vec<String> = NAMES.iter().zip(&STATS).map(|(n, v)| format!("{n} {}", v.load(R))).collect();
    format!("tile code {} (tiles as textures {} KiB, peak {} KiB; as code {} KiB, peak {} KiB; {})", ON.load(R) as u8,
        crate::backend::M140_TILE_LIVE.load(R) >> 10, crate::backend::M140_TILE_PEAK.load(R) >> 10,
        COLD_LIVE.load(R) >> 10, COLD_PEAK.load(R) >> 10, s.join(", "))
}

#[inline]
fn texel(data: &[u8], k: usize) -> [u8; 4] {
    let (b, i) = (k / 16 * 64, k % 16 * 2);
    [data[b + i], data[b + i + 1], data[b + 32 + i], data[b + 32 + i + 1]]
}

/// Mission 152 (A5): whether the 16 texels of block `b` all have the value `v`, compared in 32-bit words (two texels
/// each) instead of 64 single bytes. Level bitmaps are mostly long runs.
#[inline(always)]
fn block_is(b: &[u8; 64], v: [u8; 4]) -> bool {
    let (ar, gb) = (u32::from_ne_bytes([v[0], v[1], v[0], v[1]]), u32::from_ne_bytes([v[2], v[3], v[2], v[3]]));
    let word = |i: usize| u32::from_ne_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let mut d = 0;
    for i in 0..8 {
        d |= (word(i * 4) ^ ar) | (word(32 + i * 4) ^ gb);
    }
    d == 0
}

/// Fills block `b` with the value `v`.
#[inline(always)]
pub(crate) fn block_fill(b: &mut [u8; 64], v: [u8; 4]) {
    let (ar, gb) = ([v[0], v[1], v[0], v[1]], [v[2], v[3], v[2], v[3]]);
    for i in 0..8 {
        b[i * 4..i * 4 + 4].copy_from_slice(&ar);
        b[32 + i * 4..36 + i * 4].copy_from_slice(&gb);
    }
}

/// Calls `f(first texel, repeat, count)` for each token of `data` (n texels).
fn tokens(data: &[u8], mut f: impl FnMut(usize, bool, usize)) {
    let n = data.len() / 4;
    let (mut k, mut lit0, mut lit) = (0usize, 0usize, 0usize);
    while k < n {
        let v = texel(data, k);
        let mut r = 1;
        while k + r < n && r < MAX_RUN {
            // Mission 152: whole blocks at once (same tokens: the run may only end inside the block that differs)
            if (k + r) % 16 == 0 && k + r + 16 <= n && r + 16 <= MAX_RUN {
                let at = (k + r) * 4;
                if block_is(data[at..at + 64].try_into().unwrap(), v) {
                    r += 16;
                    continue;
                }
            }
            // to the end of this block (or of the run) texel by texel
            let end = (k + r + 16 - (k + r) % 16).min(n).min(k + MAX_RUN);
            while k + r < end && texel(data, k + r) == v {
                r += 1;
            }
            if k + r < end {
                break;
            }
        }
        if r >= 3 {
            if lit > 0 {
                f(lit0, false, lit);
                lit = 0;
            }
            f(k, true, r);
        } else {
            if lit == 0 {
                lit0 = k;
            }
            for j in 0..r {
                lit += 1;
                if lit == MAX_RUN {
                    f(lit0, false, lit);
                    lit = 0;
                    lit0 = k + j + 1;
                }
            }
        }
        k += r;
    }
    if lit > 0 {
        f(lit0, false, lit);
    }
}

/// A cold tile: its code (see the module), the tile's width and texel count.
pub struct Cold {
    code: Vec<u8>,
    idx: Vec<(u32, u32)>,
    w: u32,
    n: u32,
    /// Mission 144 (C): every texel has this value (code order A R G B), found while encoding.
    uni: Option<[u8; 4]>,
    /// Mission 155.2: the same texels as small textures, while the whole one is refused (m1552parts).
    pub(crate) parts: std::cell::RefCell<Option<crate::backend::M1552Parts>>,
    /// Mission 155.2 (G): the code of a detailed cell (up to 256 KiB) in one block was refused: `code` and `idx` are empty
    /// and each entry is the code of the next `band` rows of 4x4 blocks. Before, the refusal lost the whole draw into
    /// the picture (Fancy Pants 2, PC, 48 KiB blocks: ground, hill and trees missing; plain sky cells were kept).
    bands: Vec<Cold>,
    band: u32,
}

/// Cells kept in bands (Mission 155.2).
pub static BANDED: AtomicU32 = AtomicU32::new(0);
/// Block rows per band: 16 KiB, then 4 KiB of texels in a 256 wide cell.
const BAND_ROWS: [u32; 2] = [4, 1];

impl Drop for Cold {
    fn drop(&mut self) {
        COLD_LIVE.fetch_sub(self.bytes(), R);
    }
}

impl Cold {
    pub fn bytes(&self) -> usize {
        self.code.capacity() + self.idx.capacity() * 8
    }

    /// The code of `data`, a GX RGBA8 tiled texture `w` texels wide; None = its memory was refused (fallible).
    pub fn encode(data: &[u8], w: u32) -> Option<Cold> {
        let (mut size, mut nidx, mut mark) = (0usize, 0usize, 0usize);
        // Mission 144 (C): uniform = only repeat tokens, all of one value
        let (mut uni, mut mixed) = (None::<[u8; 4]>, data.len() < 4);
        tokens(data, |s, rep, c| {
            if s >= mark {
                nidx += 1;
                mark = (s / IDX_STEP as usize + 1) * IDX_STEP as usize;
            }
            size += 2 + if rep { 4 } else { c * 4 };
            if !mixed {
                // a repeat token holds one value; a literal one (1-2 texels after a maximum run, or mixed texels) is
                // compared texel by texel (stops at the first difference)
                for k in if rep { s..s + 1 } else { s..s + c } {
                    let v = texel(data, k);
                    match uni {
                        None => uni = Some(v),
                        Some(u) if u != v => {
                            mixed = true;
                            break;
                        }
                        _ => {}
                    }
                }
            }
        });
        let uni = if mixed { None } else { uni };
        let mut code = Vec::new();
        let mut idx = Vec::new();
        if code.try_reserve_exact(size).is_err() || idx.try_reserve_exact(nidx).is_err() {
            return BAND_ROWS.iter().find_map(|r| Self::encode_bands(data, w, *r, uni));
        }
        let mut mark = 0usize;
        tokens(data, |s, rep, c| {
            if s >= mark {
                idx.push((s as u32, code.len() as u32));
                mark = (s / IDX_STEP as usize + 1) * IDX_STEP as usize;
            }
            if rep {
                code.extend_from_slice(&((c as u16) | 0x8000).to_le_bytes());
                code.extend_from_slice(&texel(data, s));
            } else {
                code.extend_from_slice(&(c as u16).to_le_bytes());
                for k in s..s + c {
                    code.extend_from_slice(&texel(data, k));
                }
            }
        });
        let c = Cold { code, idx, w, n: (data.len() / 4) as u32, uni, parts: Default::default(), bands: Vec::new(), band: 0 };
        let live = COLD_LIVE.fetch_add(c.bytes(), R) + c.bytes();
        COLD_PEAK.fetch_max(live, R);
        Some(c)
    }

    /// Mission 155.2 (G): `encode` in bands of `rows` block rows; None = refused, or not larger than one band.
    fn encode_bands(data: &[u8], w: u32, rows: u32, uni: Option<[u8; 4]>) -> Option<Cold> {
        let step = (w.next_multiple_of(4) / 4 * rows) as usize * 64;
        if !crate::m1552parts::ON.load(R) || step == 0 || data.len() <= step {
            return None;
        }
        let mut bands: Vec<Cold> = Vec::new();
        bands.try_reserve_exact(data.len().div_ceil(step)).ok()?;
        for d in data.chunks(step) {
            bands.push(Self::encode(d, w)?);
        }
        BANDED.fetch_add(1, R);
        // (the bands count their own bytes)
        Some(Cold { code: Vec::new(), idx: Vec::new(), w, n: (data.len() / 4) as u32, uni, parts: Default::default(), bands, band: rows })
    }

    /// Mission 151R (B2): the code of a w x h tile whose every texel (padding included) is `rgba` (R G B A), without
    /// the tile texture: exactly what `encode` gives for such a texture (repeat tokens of at most MAX_RUN texels, the
    /// same index rule). None = its memory was refused (a few hundred bytes).
    pub fn uniform_of(rgba: [u8; 4], w: u32, h: u32) -> Option<Cold> {
        let n = (w.next_multiple_of(4) as usize) * (h.next_multiple_of(4) as usize);
        let v = [rgba[3], rgba[0], rgba[1], rgba[2]];
        let ntok = n.div_ceil(MAX_RUN).max(1);
        let mut code = Vec::new();
        let mut idx = Vec::new();
        if code.try_reserve_exact(ntok * 6).is_err() || idx.try_reserve_exact(n / IDX_STEP as usize + 2).is_err() {
            return None;
        }
        let (mut s, mut mark) = (0usize, 0usize);
        while s < n {
            let c = (n - s).min(MAX_RUN);
            if s >= mark {
                idx.push((s as u32, code.len() as u32));
                mark = (s / IDX_STEP as usize + 1) * IDX_STEP as usize;
            }
            code.extend_from_slice(&((c as u16) | 0x8000).to_le_bytes());
            code.extend_from_slice(&v);
            s += c;
        }
        let c = Cold { code, idx, w, n: n as u32, uni: if n > 0 { Some(v) } else { None }, parts: Default::default(), bands: Vec::new(), band: 0 };
        let live = COLD_LIVE.fetch_add(c.bytes(), R) + c.bytes();
        COLD_PEAK.fetch_max(live, R);
        Some(c)
    }

    /// Mission 144 (C): Some(R G B A) when every texel of the tile has that value.
    pub fn uniform(&self) -> Option<[u8; 4]> {
        self.uni.map(|v| [v[1], v[2], v[3], v[0]])
    }

    /// Writes the texels back into `out` (the tiled texture, same size as the encoded one).
    pub fn decode_into(&self, out: &mut [u8]) {
        if !self.bands.is_empty() {
            let step = (self.w.next_multiple_of(4) / 4 * self.band) as usize * 64;
            for (b, o) in self.bands.iter().zip(out.chunks_mut(step)) {
                b.decode_into(o);
            }
            return;
        }
        let (mut p, mut k) = (0usize, 0usize);
        let n = (self.n as usize).min(out.len() / 4);
        while p + 2 <= self.code.len() && k < n {
            let h = u16::from_le_bytes([self.code[p], self.code[p + 1]]) as usize;
            p += 2;
            let c = h & MAX_RUN;
            if h & 0x8000 != 0 {
                let v = &self.code[p..p + 4];
                let (mut k, end) = (k, (k + c).min(n));
                while k < end {
                    if k % 16 == 0 && k + 16 <= end {
                        block_fill((&mut out[k * 4..k * 4 + 64]).try_into().unwrap(), [v[0], v[1], v[2], v[3]]); // Mission 152
                        k += 16;
                        continue;
                    }
                    let (b, i) = (k / 16 * 64, k % 16 * 2);
                    out[b + i] = v[0];
                    out[b + i + 1] = v[1];
                    out[b + 32 + i] = v[2];
                    out[b + 32 + i + 1] = v[3];
                    k += 1;
                }
                p += 4;
            } else {
                for j in 0..c.min(n - k) {
                    let v = &self.code[p + j * 4..p + j * 4 + 4];
                    let kk = k + j;
                    let (b, i) = (kk / 16 * 64, kk % 16 * 2);
                    out[b + i] = v[0];
                    out[b + i + 1] = v[1];
                    out[b + 32 + i] = v[2];
                    out[b + 32 + i + 1] = v[3];
                }
                p += c * 4;
            }
            k += c;
        }
    }

    /// Texel (x, y) of the tile as R G B A (as texels::tiled_texel).
    /// Mission 146 (J3): the texels of 4-row block row `br` in code order (block by block, 16 texels each), as RGBA -
    /// exactly `px` for each of them, with one index seek and one pass over the codes instead of one search per texel.
    /// `out` gets bw * 16 entries (bw = blocks per row).
    pub fn block_row(&self, br: u32, out: &mut [[u8; 4]]) {
        if !self.bands.is_empty() {
            return match self.bands.get((br / self.band) as usize) {
                Some(b) => b.block_row(br % self.band, out),
                None => out.fill([0; 4]),
            };
        }
        let bw = (self.w.next_multiple_of(4) / 4) as usize;
        let k0 = br as usize * bw * 16;
        let k1 = k0 + out.len().min(bw * 16);
        out.fill([0; 4]);
        let e = self.idx.partition_point(|e| e.0 as usize <= k0).saturating_sub(1);
        let (mut s, mut p) = self.idx.get(e).map_or((0, 0), |e| (e.0 as usize, e.1 as usize));
        let mut k = k0;
        while p + 2 <= self.code.len() && k < k1 {
            let h = u16::from_le_bytes([self.code[p], self.code[p + 1]]) as usize;
            let c = h & MAX_RUN;
            if k < s + c {
                let end = (s + c).min(k1);
                if h & 0x8000 != 0 {
                    let v = &self.code[p + 2..p + 6];
                    out[k - k0..end - k0].fill([v[1], v[2], v[3], v[0]]);
                } else {
                    for kk in k..end {
                        let o = p + 2 + (kk - s) * 4;
                        let v = &self.code[o..o + 4];
                        out[kk - k0] = [v[1], v[2], v[3], v[0]];
                    }
                }
                k = end;
            }
            p += 2 + if h & 0x8000 != 0 { 4 } else { c * 4 };
            s += c;
        }
    }

    pub fn px(&self, x: u32, y: u32) -> [u8; 4] {
        if !self.bands.is_empty() {
            let k = self.band * 4;
            return self.bands.get((y / k) as usize).map_or([0; 4], |b| b.px(x, y % k));
        }
        let bw = self.w.next_multiple_of(4) / 4;
        let k = (((y / 4) * bw + x / 4) * 16 + (y % 4) * 4 + x % 4) as usize;
        let e = self.idx.partition_point(|e| e.0 as usize <= k).saturating_sub(1);
        let (mut s, mut p) = self.idx.get(e).map_or((0, 0), |e| (e.0 as usize, e.1 as usize));
        while p + 2 <= self.code.len() {
            let h = u16::from_le_bytes([self.code[p], self.code[p + 1]]) as usize;
            let c = h & MAX_RUN;
            if k < s + c {
                let o = if h & 0x8000 != 0 { p + 2 } else { p + 2 + (k - s) * 4 };
                let v = &self.code[o..o + 4];
                return [v[1], v[2], v[3], v[0]];
            }
            p += 2 + if h & 0x8000 != 0 { 4 } else { c * 4 };
            s += c;
        }
        [0; 4]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M155.2: a banded code reads exactly as the one-block code, by every reader, for whole and partial last bands.
    #[test]
    fn m1552_bands_equal_one_code() {
        for (w, h) in [(256u32, 256u32), (180, 204), (37, 129), (256, 20)] {
            let n = (w.next_multiple_of(4) * h.next_multiple_of(4) * 4) as usize;
            let data: Vec<u8> = (0..n).map(|i| if (i / 9000) % 3 == 1 { 7 } else { (i as u32).wrapping_mul(2654435761).rotate_left(9) as u8 }).collect();
            let one = Cold::encode(&data, w).unwrap();
            assert!(one.bands.is_empty());
            for rows in BAND_ROWS {
                let c = Cold::encode_bands(&data, w, rows, one.uni).unwrap();
                assert!(c.bands.len() > 1 && c.bands.iter().all(|b| b.code.len() <= (w.next_multiple_of(4) * rows * 4 * 4) as usize + 1024));
                let mut out = vec![0u8; n];
                c.decode_into(&mut out);
                assert!(out == data, "{w}x{h} {rows}");
                let bw = w.next_multiple_of(4) as usize / 4;
                let (mut a, mut b) = (vec![[0u8; 4]; bw * 16], vec![[1u8; 4]; bw * 16]);
                for br in 0..h.div_ceil(4) {
                    one.block_row(br, &mut a);
                    c.block_row(br, &mut b);
                    assert_eq!(a, b);
                }
                for y in 0..h {
                    for x in (0..w).step_by(7) {
                        assert_eq!(one.px(x, y), c.px(x, y));
                    }
                }
            }
        }
    }


    #[test]
    fn m146_block_row_matches_px() {
        for (w, h) in [(64u32, 64u32), (60, 52), (256, 8), (13, 9)] {
            let t = tiled(w, h, |x, y| {
                let seed = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)).wrapping_mul(1103515245).wrapping_add(12345);
                if (x / 7 + y / 5) % 3 == 0 { [9, 9, 9, 9] } else if x % 11 == 0 { [0, 0, 0, 0] } else { [(seed >> 8) as u8, (seed >> 16) as u8, x as u8, y as u8] }
            });
            let c = Cold::encode(&t, w).unwrap();
            let bw = w.next_multiple_of(4) / 4;
            let mut row = vec![[0u8; 4]; (bw * 16) as usize];
            for br in 0..h.div_ceil(4) {
                c.block_row(br, &mut row);
                for y in br * 4..(br * 4 + 4).min(h) {
                    for x in 0..w {
                        let e = row[((x / 4) * 16 + (y % 4) * 4 + x % 4) as usize];
                        assert_eq!(e, c.px(x, y), "{w}x{h} at {x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn m151r_uniform_of_equals_a_filled_tile() {
        for (w, h, p) in [(252u32, 252u32, [0u8, 0, 0, 0]), (108, 241, [1, 2, 3, 4]), (4, 8193, [9, 8, 7, 6]), (1, 1, [5, 5, 5, 5])] {
            // the tile texture with every texel (padding included) = p
            let bw = w.next_multiple_of(4);
            let bh = h.next_multiple_of(4);
            let t = tiled(bw, bh, |_, _| p);
            let u = Cold::uniform_of(p, w, h).unwrap();
            assert_eq!(u.uniform(), Some(p));
            let mut out = vec![0u8; t.len()];
            u.decode_into(&mut out);
            assert_eq!(out, t, "{w}x{h}");
            for (x, y) in [(0, 0), (w - 1, h - 1), (w / 2, h / 3)] {
                assert_eq!(u.px(x, y), p);
            }
            let mut row = vec![[0u8; 4]; (bw / 4 * 16) as usize];
            u.block_row(h.div_ceil(4) - 1, &mut row);
            assert!(row.iter().all(|&e| e == p));
        }
    }

    #[test]
    fn m144_uniform() {
        let u = tiled(64, 64, |_, _| [10, 20, 30, 40]);
        assert_eq!(Cold::encode(&u, 64).unwrap().uniform(), Some([10, 20, 30, 40]));
        let t = tiled(64, 64, |_, _| [0, 0, 0, 0]);
        assert_eq!(Cold::encode(&t, 64).unwrap().uniform(), Some([0, 0, 0, 0]));
        let m = tiled(64, 64, |x, y| if x == 63 && y == 63 { [1, 0, 0, 0] } else { [0, 0, 0, 0] });
        assert_eq!(Cold::encode(&m, 64).unwrap().uniform(), None);
        let m2 = tiled(64, 64, |x, _| if x == 0 { [1, 0, 0, 0] } else { [0, 0, 0, 0] });
        assert_eq!(Cold::encode(&m2, 64).unwrap().uniform(), None);
        // 32,768 texels (MAX_RUN + 1): the last one is a literal token
        let (w, h) = (4u32, (MAX_RUN as u32 + 1) / 4);
        let big = tiled(w, h, |_, _| [5, 6, 7, 8]);
        assert_eq!(Cold::encode(&big, w).unwrap().uniform(), Some([5, 6, 7, 8]));
    }

    fn tiled(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut d = vec![0u8; crate::texels::tiled_size(w, h)];
        let bw = w.next_multiple_of(4) / 4;
        for y in 0..h {
            for x in 0..w {
                let p = f(x, y);
                let block = (((y / 4) * bw + x / 4) * 64) as usize;
                let i = (((y % 4) * 4 + x % 4) * 2) as usize;
                d[block + i] = p[3];
                d[block + i + 1] = p[0];
                d[block + 32 + i] = p[1];
                d[block + 32 + i + 1] = p[2];
            }
        }
        d
    }

    /// Mission 152 (A5): the block-wise run scan finds the tokens of the texel-by-texel scan (runs of every length and
    /// start, runs past MAX_RUN, a difference in each single byte of a block).
    #[test]
    fn m152_block_scan_gives_the_same_tokens() {
        fn reference(data: &[u8]) -> Vec<(usize, bool, usize)> {
            let (mut out, n) = (Vec::new(), data.len() / 4);
            let (mut k, mut lit0, mut lit) = (0usize, 0usize, 0usize);
            while k < n {
                let v = texel(data, k);
                let mut r = 1;
                while k + r < n && r < MAX_RUN && texel(data, k + r) == v { r += 1; }
                if r >= 3 {
                    if lit > 0 { out.push((lit0, false, lit)); lit = 0; }
                    out.push((k, true, r));
                } else {
                    if lit == 0 { lit0 = k; }
                    for j in 0..r {
                        lit += 1;
                        if lit == MAX_RUN { out.push((lit0, false, lit)); lit = 0; lit0 = k + j + 1; }
                    }
                }
                k += r;
            }
            if lit > 0 { out.push((lit0, false, lit)); }
            out
        }
        let check = |d: &[u8], what: &str| {
            let mut got = Vec::new();
            tokens(d, |s, r, c| got.push((s, r, c)));
            assert!(got == reference(d), "{what}");
            let c = Cold::encode(d, 64).unwrap();
            let mut back = vec![0x55u8; d.len()];
            c.decode_into(&mut back);
            assert!(back == d, "{what}: round trip");
        };
        let mut seed = 0x1520_0a5eu32;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for case in 0..60 {
            let n = 4096usize;
            let mut texels = Vec::with_capacity(n);
            while texels.len() < n {
                let v = [[1u8, 2, 3, 4], [1, 2, 3, 5], [0; 4], [255; 4]][(rnd() % 4) as usize];
                let r = if case % 3 == 0 { rnd() % 5 } else { rnd() % 90 } + 1;
                for _ in 0..r { texels.push(v); }
            }
            let mut d = vec![0u8; n * 4];
            for (k, v) in texels[..n].iter().enumerate() {
                let (b, i) = (k / 16 * 64, k % 16 * 2);
                (d[b + i], d[b + i + 1], d[b + 32 + i], d[b + 33 + i]) = (v[0], v[1], v[2], v[3]);
            }
            check(&d, &format!("random {case}"));
        }
        for i in 0..64 {
            let mut d = vec![7u8; 64 * 5];
            d[64 * 2 + i] = 8;
            check(&d, &format!("byte {i}"));
        }
        for start in [0usize, 1, 15] {
            let mut d = vec![9u8; 64 * (2 * MAX_RUN / 16 + 40)];
            for k in 0..start { d[k * 2] = k as u8; }
            check(&d, &format!("long run from {start}"));
        }
    }

    /// Exact round trip and single-texel reads for flat art, noise, a uniform tile, odd sizes and long runs.
    #[test]
    fn m142_tile_code_is_exact() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let noise: Vec<u32> = (0..300 * 300).map(|_| rnd()).collect();
        let cases: Vec<(u32, u32, Box<dyn Fn(u32, u32) -> [u8; 4]>)> = vec![
            (512, 512, Box::new(|_, _| [10, 20, 30, 255])),
            (512, 300, Box::new(|x, y| if y > 100 + x / 8 { [90, 160, 40, 255] } else { [0, 0, 0, 0] })),
            (257, 131, Box::new(move |x, y| noise[(y * 300 + x) as usize].to_le_bytes())),
            (300, 300, Box::new(move |x, y| if (x / 3 + y) % 7 == 0 { [x as u8, y as u8, 7, 200] } else { [1, 2, 3, 4] })),
            (5, 3, Box::new(|x, y| [x as u8, y as u8, 0, 255])),
        ];
        for (w, h, f) in cases {
            let d = tiled(w, h, f);
            let c = Cold::encode(&d, w).expect("encode");
            let mut back = vec![0xAAu8; d.len()];
            c.decode_into(&mut back);
            assert!(back == d, "{w}x{h} round trip");
            for y in 0..h {
                for x in 0..w {
                    assert_eq!(c.px(x, y), crate::texels::tiled_texel(&d, w, x, y), "{w}x{h} ({x},{y})");
                }
            }
        }
        let u = Cold::encode(&tiled(512, 512, |_, _| [1, 1, 1, 1]), 512).unwrap();
        assert!(u.code.len() <= 6 * (512 * 512 / MAX_RUN + 1), "uniform code {}", u.code.len());
    }
}
