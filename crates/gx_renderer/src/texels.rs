//! Texel conversion for GX: RGBA8 4x4 tiling, and gradient baking.
//!
//! GX_TF_RGBA8 layout: the image is divided into 4x4 blocks (row-major order of
//! blocks; partial blocks padded). Each block is 64 bytes: 16 (A,R) byte pairs
//! for the block's pixels in row-major order, followed by 16 (G,B) pairs.

use crate::device::AlignedBuf;
use ruffle_render::shape_utils::GradientType;
use ruffle_render::tessellator::Gradient;
use swf::GradientSpread;

pub const MAX_TEX_DIM: u32 = 1024;

pub fn tiled_size(w: u32, h: u32) -> usize {
    (w.next_multiple_of(4) * h.next_multiple_of(4) * 4) as usize
}

/// Writes RGBA rows (`stride` bytes per row) into `out` in GX RGBA8 tile order.
pub fn tile_rgba8(rgba: &[u8], w: u32, h: u32, stride: usize, out: &mut [u8]) {
    // Mission 144 (G5): same bytes as before (tests: m144_g5_tiling_equals_reference), but one checked 64-byte block
    // per 4 texels and fixed in-block offsets instead of a bounds-checked index per byte (Broadway: per-texel
    // compares/branches dominated the old loop). Padding texels (x >= w or y >= h) are written 0, 0, 0, 0 as before.
    let bw = w.next_multiple_of(4) / 4;
    let bh = h.next_multiple_of(4) / 4;
    assert!(out.len() >= tiled_size(w, h));
    let row_bytes = bw as usize * 64;
    for by in 0..bh {
        let blocks = &mut out[by as usize * row_bytes..(by as usize + 1) * row_bytes];
        for py in 0..4u32 {
            let y = by * 4 + py;
            if y < h {
                let s0 = y as usize * stride;
                m144_tile_row(&rgba[s0..s0 + w as usize * 4], w, py, blocks);
            } else {
                m144_zero_row(py, blocks);
            }
        }
    }
}

/// Mission 144 (G5): one image row (`src` = w RGBA pixels) into tile row `blocks` at in-block row `py`; the texels of
/// the last block past `w` are written 0 (exactly what the per-texel loop wrote).
#[inline]
fn m144_tile_row(src: &[u8], w: u32, py: u32, blocks: &mut [u8]) {
    let o = (py & 3) as usize * 8;
    let mut px = src.chunks_exact(16);
    let mut bl = blocks.chunks_exact_mut(64);
    for (p, blk) in (&mut px).zip(&mut bl) { // px first: zip stops without taking an extra block
        let blk: &mut [u8; 64] = blk.try_into().unwrap();
        let p: &[u8; 16] = p.try_into().unwrap();
        for k in 0..4 {
            blk[o + 2 * k] = p[4 * k + 3];
            blk[o + 2 * k + 1] = p[4 * k];
            blk[32 + o + 2 * k] = p[4 * k + 1];
            blk[32 + o + 2 * k + 1] = p[4 * k + 2];
        }
    }
    let rem = px.remainder();
    if w % 4 != 0 {
        let blk: &mut [u8; 64] = bl.next().unwrap().try_into().unwrap();
        for k in 0..4 {
            let (a, r, g, b) = match rem.get(4 * k..4 * k + 4) {
                Some(p) => (p[3], p[0], p[1], p[2]),
                None => (0, 0, 0, 0),
            };
            blk[o + 2 * k] = a;
            blk[o + 2 * k + 1] = r;
            blk[32 + o + 2 * k] = g;
            blk[32 + o + 2 * k + 1] = b;
        }
    }
}

/// Mission 144 (G5): in-block row `py` of every block of a tile row set to 0 (padding rows below the image).
#[inline]
fn m144_zero_row(py: u32, blocks: &mut [u8]) {
    let o = (py & 3) as usize * 8;
    for blk in blocks.chunks_exact_mut(64) {
        let blk: &mut [u8; 64] = blk.try_into().unwrap();
        blk[o..o + 8].fill(0);
        blk[32 + o..32 + o + 8].fill(0);
    }
}

/// Mission 95: writes `rows` (1..=4) RGBA rows of a w-wide image, starting at row `y0` (a multiple of 4), into the GX
/// RGBA8 tiles of `out` (block row y0 / 4). Only texels of the image are written: over an all-zero texture (AlignedBuf
/// is zero-filled), calling it for every band gives exactly the bytes `tile_rgba8` writes (padding texels 0, 0, 0, 0).
pub fn tile_rgba8_band(band: &[u8], w: u32, y0: u32, rows: u32, out: &mut [u8]) {
    assert!(y0 % 4 == 0 && (1..=4).contains(&rows) && band.len() >= (w * rows * 4) as usize);
    let bw = w.next_multiple_of(4) / 4;
    let by = y0 / 4;
    assert!(out.len() >= ((by + 1) * bw * 64) as usize);
    // Mission 144 (G5): m144_tile_row (one checked block per 4 texels). It also writes 0 to the last block's texels
    // past w, which are 0 already in the zero-filled texture this function is specified for (same bytes).
    let row_bytes = bw as usize * 64;
    let blocks = &mut out[by as usize * row_bytes..(by as usize + 1) * row_bytes];
    for py in 0..rows {
        let src = &band[(py * w * 4) as usize..((py + 1) * w * 4) as usize];
        m144_tile_row(src, w, py, blocks);
    }
}

/// Mission 49: `tile_rgba8` of the opaque RGBA image (r, g, b, 255) built from tightly packed RGB rows, without
/// building that RGBA image. Writes exactly the bytes `tile_rgba8` writes for it (padding texels stay 0, 0, 0, 0).
pub fn tile_rgb8(rgb: &[u8], w: u32, h: u32, out: &mut [u8]) {
    let bw = w.next_multiple_of(4) / 4;
    let bh = h.next_multiple_of(4) / 4;
    assert!(out.len() >= tiled_size(w, h));
    assert!(rgb.len() >= w as usize * h as usize * 3);
    // Mission 144 (G5): same bytes, one checked block per 4 texels (see tile_rgba8).
    let stride = w as usize * 3;
    let row_bytes = bw as usize * 64;
    for by in 0..bh {
        let blocks = &mut out[by as usize * row_bytes..(by as usize + 1) * row_bytes];
        for py in 0..4u32 {
            let y = by * 4 + py;
            if y >= h {
                m144_zero_row(py, blocks);
                continue;
            }
            let src = &rgb[y as usize * stride..(y as usize + 1) * stride];
            let o = (py & 3) as usize * 8;
            let mut px = src.chunks_exact(12);
            let mut bl = blocks.chunks_exact_mut(64);
            for (p, blk) in (&mut px).zip(&mut bl) { // px first: zip stops without taking an extra block
                let blk: &mut [u8; 64] = blk.try_into().unwrap();
                let p: &[u8; 12] = p.try_into().unwrap();
                for k in 0..4 {
                    blk[o + 2 * k] = 255;
                    blk[o + 2 * k + 1] = p[3 * k];
                    blk[32 + o + 2 * k] = p[3 * k + 1];
                    blk[32 + o + 2 * k + 1] = p[3 * k + 2];
                }
            }
            let rem = px.remainder();
            if w % 4 != 0 {
                let blk: &mut [u8; 64] = bl.next().unwrap().try_into().unwrap();
                for k in 0..4 {
                    let (a, r, g, b) = match rem.get(3 * k..3 * k + 3) {
                        Some(p) => (255, p[0], p[1], p[2]),
                        None => (0, 0, 0, 0),
                    };
                    blk[o + 2 * k] = a;
                    blk[o + 2 * k + 1] = r;
                    blk[32 + o + 2 * k] = g;
                    blk[32 + o + 2 * k + 1] = b;
                }
            }
        }
    }
}

/// Reads texel (x, y) of a GX RGBA8 tiled texture as [r, g, b, a].
#[inline]
/// Inverse of tile_rgba8: GX RGBA8 tiles -> row-major RGBA (w*h*4).
/// Mission 53: `buf[..w*h*4]` holds a row-major RGBA image (stride w*4); rewrites `buf` into GX RGBA8 tile order in
/// place, with exactly the bytes `tile_rgba8` writes (padding texels 0). `buf.len() >= tiled_size(w, h)`.
/// Why in place works: tile row `by` (4 image rows) goes to bytes `by*T..(by+1)*T` with `T = ceil(w/4)*64 >= 16*w`,
/// which start at or after its own image rows (`by*16*w`). Going from the last tile row to the first, the target
/// range never reaches the image rows still to be converted (all before `by*16*w`); it can overlap only its own
/// rows, which are copied to `band` (at most 4 rows) first, and rows already converted.
pub fn tile_rgba8_in_place(buf: &mut [u8], w: u32, h: u32, band: &mut Vec<u8>) {
    assert!(buf.len() >= tiled_size(w, h));
    let stride = w as usize * 4;
    let tile_row = (w.next_multiple_of(4) / 4) as usize * 64;
    for by in (0..h.next_multiple_of(4) / 4).rev() {
        let y0 = by * 4;
        let rows = (h - y0).min(4);
        let src = y0 as usize * stride;
        band.clear();
        band.extend_from_slice(&buf[src..src + rows as usize * stride]);
        let dst = by as usize * tile_row;
        tile_rgba8(band, w, rows, stride, &mut buf[dst..dst + tile_row]);
    }
}

/// Mission 60: the inverse of `tile_rgba8_in_place`: GX RGBA8 texels (tiled, at least tiled_size(w, h) bytes) become
/// row-major RGBA rows (stride w*4) in the first w*h*4 bytes of the same buffer, one 4-row band at a time through
/// `band`. Each band's rows end no later than the next band's tiles begin (w*4*4 <= tile row bytes), so forward order
/// never overwrites tiles not yet read. Padding texels are dropped.
pub fn untile_rgba8_in_place(buf: &mut [u8], w: u32, h: u32, band: &mut Vec<u8>) {
    assert!(buf.len() >= tiled_size(w, h));
    let stride = w as usize * 4;
    let bw = w.next_multiple_of(4) / 4;
    let tile_row = bw as usize * 64;
    for by in 0..h.next_multiple_of(4) / 4 {
        let src = by as usize * tile_row;
        band.clear();
        band.extend_from_slice(&buf[src..src + tile_row]);
        let y0 = by * 4;
        let rows = (h - y0).min(4);
        for py in 0..rows {
            let row = &mut buf[(y0 + py) as usize * stride..(y0 + py + 1) as usize * stride];
            for x in 0..w {
                let block = ((x / 4) * 64) as usize;
                let i = ((py * 4 + x % 4) * 2) as usize;
                let o = x as usize * 4;
                row[o] = band[block + i + 1];
                row[o + 1] = band[block + 32 + i];
                row[o + 2] = band[block + 32 + i + 1];
                row[o + 3] = band[block + i];
            }
        }
    }
}

/// Mission 61: one 4-row band (`rows` = 1..4 image rows, `stride` bytes per row, in `band`) written as one GX tile row
/// (`out` = ceil(w/4) * 64 bytes): exactly the bytes of `tile_rgba8(band, w, rows, stride, out)`, including the zero
/// padding texels, without a per-texel bounds test for full blocks.
fn m61_tile_band(band: &[u8], w: usize, rows: usize, stride: usize, out: &mut [u8]) {
    let full = w / 4;
    for (bx, blk) in out.chunks_exact_mut(64).enumerate() {
        let (ar, gb) = blk.split_at_mut(32);
        if bx < full && rows == 4 {
            for py in 0..4 {
                let s = &band[py * stride + bx * 16..py * stride + bx * 16 + 16];
                let (a2, g2) = (&mut ar[py * 8..py * 8 + 8], &mut gb[py * 8..py * 8 + 8]);
                for (px, p) in s.chunks_exact(4).enumerate() {
                    a2[px * 2] = p[3];
                    a2[px * 2 + 1] = p[0];
                    g2[px * 2] = p[1];
                    g2[px * 2 + 1] = p[2];
                }
            }
        } else {
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let i = (py * 4 + px) * 2;
                    let p = if py < rows && x < w { let s = py * stride + x * 4; [band[s], band[s + 1], band[s + 2], band[s + 3]] } else { [0; 4] };
                    ar[i] = p[3];
                    ar[i + 1] = p[0];
                    gb[i] = p[1];
                    gb[i + 1] = p[2];
                }
            }
        }
    }
}

/// Mission 61: tile row `by` of the in-place conversion: image rows 4by.. (stride w*4, at most 4) are copied to `band`
/// and written as GX tile row `by`. Valid when every tile row after `by` is already converted (or when rows after
/// this band's are no longer needed): tile row `by` starts at or after its own image rows and ends where tile row
/// by + 1 begins.
pub fn m61_tile_band_in_place(buf: &mut [u8], w: u32, h: u32, by: u32, band: &mut Vec<u8>) {
    let stride = w as usize * 4;
    let tile_row = (w.next_multiple_of(4) / 4) as usize * 64;
    let y0 = by * 4;
    let rows = (h - y0).min(4) as usize;
    let src = y0 as usize * stride;
    band.clear();
    band.extend_from_slice(&buf[src..src + rows * stride]);
    let dst = by as usize * tile_row;
    m61_tile_band(band, w as usize, rows, stride, &mut buf[dst..dst + tile_row]);
}

/// Mission 61: `tile_rgba8_in_place` with the band conversion done block by block (same order, same band copies, same
/// bytes).
pub fn m61_tile_rgba8_in_place(buf: &mut [u8], w: u32, h: u32, band: &mut Vec<u8>) {
    assert!(buf.len() >= tiled_size(w, h));
    for by in (0..h.next_multiple_of(4) / 4).rev() {
        m61_tile_band_in_place(buf, w, h, by, band);
    }
}

/// Mission 61: tile row `by` of the in-place untile: the tile row is copied to `band` and written as image rows 4by..
/// (stride w*4). Valid in forward order (each band's rows end before the next tile row begins).
pub fn m61_untile_band_in_place(buf: &mut [u8], w: u32, h: u32, by: u32, band: &mut Vec<u8>) {
    let stride = w as usize * 4;
    let tile_row = (w.next_multiple_of(4) / 4) as usize * 64;
    let src = by as usize * tile_row;
    band.clear();
    band.extend_from_slice(&buf[src..src + tile_row]);
    let y0 = by as usize * 4;
    let rows = (h as usize - y0).min(4);
    for py in 0..rows {
        let row = &mut buf[(y0 + py) * stride..(y0 + py + 1) * stride];
        for (o, blk) in row.chunks_mut(16).zip(band.chunks_exact(64)) {
            let (ar, gb) = (&blk[py * 8..py * 8 + 8], &blk[32 + py * 8..32 + py * 8 + 8]);
            for (px, p) in o.chunks_exact_mut(4).enumerate() {
                p[0] = ar[px * 2 + 1];
                p[1] = gb[px * 2];
                p[2] = gb[px * 2 + 1];
                p[3] = ar[px * 2];
            }
        }
    }
}

/// Mission 61: `untile_rgba8_in_place` block by block (same order, same band copies, same bytes).
pub fn m61_untile_rgba8_in_place(buf: &mut [u8], w: u32, h: u32, band: &mut Vec<u8>) {
    assert!(buf.len() >= tiled_size(w, h));
    for by in 0..h.next_multiple_of(4) / 4 {
        m61_untile_band_in_place(buf, w, h, by, band);
    }
}

/// Mission 61: on by default; off = the M60 conversions (`tile_rgba8_in_place` / `untile_rgba8_in_place`). Follows the
/// M61 filter switch (set together).
pub static M61_TILING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 61: the in-place conversions used by the cache paths: M61 block-wise when M61_TILING is on, else M60.
pub fn tile_in_place_sw(buf: &mut [u8], w: u32, h: u32, band: &mut Vec<u8>) {
    if M61_TILING.load(std::sync::atomic::Ordering::Relaxed) { m61_tile_rgba8_in_place(buf, w, h, band) } else { tile_rgba8_in_place(buf, w, h, band) }
}
pub fn untile_in_place_sw(buf: &mut [u8], w: u32, h: u32, band: &mut Vec<u8>) {
    if M61_TILING.load(std::sync::atomic::Ordering::Relaxed) { m61_untile_rgba8_in_place(buf, w, h, band) } else { untile_rgba8_in_place(buf, w, h, band) }
}

/// Mission 60: what wgx_rtt_end does, in the same steps: region x0,y0 w x h of `efb` (row-major RGBA, `stride` bytes
/// per row, the region's pixels at their cache coordinates) into the tiled tex_w x tex_h texture `dst`. Full width: one
/// copy of w2 x h2 at block row y0/4; otherwise one copy per block row (4 lines, the last one 2 or 4) at block x0/4.
/// Returns false and copies nothing when the region breaks the C rule (it would overwrite a neighbouring region).
#[allow(clippy::too_many_arguments)]
pub fn gx_region_copy(efb: &[u8], stride: usize, dst: &mut [u8], tex_w: u32, tex_h: u32, x0: u32, y0: u32, w: u32, h: u32) -> bool {
    let (w2, h2) = ((w + 1) & !1, (h + 1) & !1);
    let ok = x0 & 3 == 0 && y0 & 3 == 0 && x0 + w <= tex_w && y0 + h <= tex_h
        && (x0 + w == tex_w || w & 3 == 0) && (y0 + h == tex_h || h & 3 == 0) && dst.len() >= tiled_size(tex_w, tex_h);
    if !ok {
        return false;
    }
    let tile_row = (tex_w as usize).div_ceil(4) * 64;
    let base = (y0 / 4) as usize * tile_row;
    // One GX_CopyTex: an EFB rectangle (sy.., cw x ch) becomes a contiguous cw x ch tiled texture at `at`. Lines and
    // columns past the region (the even rounding) read EFB pixels the region did not cover; here they read the
    // clamped region edge instead, which only ever lands in padding texels.
    let mut copy = |sy: u32, cw: u32, ch: u32, at: usize| {
        let mut tmp = vec![0u8; (cw * ch * 4) as usize];
        for y in 0..ch {
            for x in 0..cw {
                let (ex, ey) = (x0 + x.min(w - 1), y0 + (sy + y).min(h - 1));
                let o = ey as usize * stride + ex as usize * 4;
                tmp[((y * cw + x) * 4) as usize..((y * cw + x) * 4 + 4) as usize].copy_from_slice(&efb[o..o + 4]);
            }
        }
        let n = tiled_size(cw, ch);
        tile_rgba8(&tmp, cw, ch, cw as usize * 4, &mut dst[at..at + n]);
    };
    if x0 == 0 && w == tex_w {
        copy(0, w2, h2, base);
    } else {
        let mut y = 0;
        while y < h {
            let sh = if h - y < 4 { (h - y + 1) & !1 } else { 4 };
            copy(y, w2, sh, base + (y / 4) as usize * tile_row + (x0 / 4) as usize * 64);
            y += 4;
        }
    }
    true
}

/// Mission 90: the r = [x, y, rw, rh] rectangle of a w-wide tiled RGBA8 texture as RGBA rows (rw * 4 bytes each).
/// Same texels as `untile_rgba8` of the whole texture, cropped.
pub fn untile_rgba8_region(data: &[u8], w: u32, r: [u32; 4], out: &mut [u8]) {
    for y in 0..r[3] {
        for x in 0..r[2] {
            let i = ((y * r[2] + x) * 4) as usize;
            out[i..i + 4].copy_from_slice(&tiled_texel(data, w, r[0] + x, r[1] + y));
        }
    }
}

/// Mission 90: writes RGBA rows (`stride` bytes each) into the r = [x, y, rw, rh] rectangle of a w x h tiled RGBA8
/// texture; every other texel (padding included) is left as it is. For pixels inside the rectangle the same bytes as
/// `tile_rgba8` of a whole image holding those pixels.
pub fn tile_rgba8_region(rgba: &[u8], stride: usize, w: u32, h: u32, r: [u32; 4], out: &mut [u8]) {
    assert!(r[0] + r[2] <= w && r[1] + r[3] <= h && out.len() >= tiled_size(w, h));
    let bw = w.next_multiple_of(4) / 4;
    for y in 0..r[3] {
        let (ty, s0) = (r[1] + y, y as usize * stride);
        for x in 0..r[2] {
            let tx = r[0] + x;
            let block = (((ty / 4) * bw + tx / 4) * 64) as usize;
            let i = (((ty % 4) * 4 + tx % 4) * 2) as usize;
            let s = s0 + x as usize * 4;
            out[block + i] = rgba[s + 3];
            out[block + i + 1] = rgba[s];
            out[block + 32 + i] = rgba[s + 1];
            out[block + 32 + i + 1] = rgba[s + 2];
        }
    }
}

pub fn untile_rgba8(data: &[u8], w: u32, h: u32, out: &mut [u8]) {
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            out[i..i + 4].copy_from_slice(&tiled_texel(data, w, x, y));
        }
    }
}

pub fn tiled_texel(data: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let bw = w.next_multiple_of(4) / 4;
    let block = (((y / 4) * bw + x / 4) * 64) as usize;
    let i = (((y % 4) * 4 + x % 4) * 2) as usize;
    [data[block + i + 1], data[block + 32 + i], data[block + 32 + i + 1], data[block + i]]
}

/// A GX RGBA8 texture in DMA-capable memory.
pub struct TexImage {
    pub w: u32,
    pub h: u32,
    pub data: AlignedBuf,
}

impl TexImage {
    pub fn from_rgba(rgba: &[u8], w: u32, h: u32) -> Option<Self> {
        let mut data = AlignedBuf::new(tiled_size(w, h))?;
        tile_rgba8(rgba, w, h, w as usize * 4, data.as_mut_slice());
        Some(Self { w, h, data })
    }
    /// Mission 49: the same bytes as `from_rgba` of the opaque RGBA version of `rgb` (no w*h*4 intermediate).
    pub fn from_rgb(rgb: &[u8], w: u32, h: u32) -> Option<Self> {
        let mut data = AlignedBuf::new(tiled_size(w, h))?;
        tile_rgb8(rgb, w, h, data.as_mut_slice());
        Some(Self { w, h, data })
    }
    /// Mission 45: the same bytes as `from_rgba` of an all-zero image (AlignedBuf is zero-filled and tiling zeros
    /// writes zeros), without the w*h*4 zero image and its copy.
    pub fn zeroed(w: u32, h: u32) -> Option<Self> {
        Some(Self { w, h, data: AlignedBuf::new(tiled_size(w, h))? })
    }
}

/// Box-downscale RGBA so both dimensions fit GX's 1024 limit. Returns
/// (pixels, w, h). Used only for oversized bitmaps (reported as approximated).
pub fn downscale_to_fit(rgba: &[u8], w: u32, h: u32) -> (Vec<u8>, u32, u32) {
    let f = w.max(h).div_ceil(MAX_TEX_DIM);
    let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        for x in 0..nw {
            let mut acc = [0u32; 4];
            let mut n = 0;
            for sy in y * f..((y + 1) * f).min(h) {
                for sx in x * f..((x + 1) * f).min(w) {
                    let s = ((sy * w + sx) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += rgba[s + c] as u32;
                    }
                    n += 1;
                }
            }
            let d = ((y * nw + x) * 4) as usize;
            for c in 0..4 {
                out[d + c] = (acc[c] / n.max(1)) as u8;
            }
        }
    }
    (out, nw, nh)
}

/// Mission 141 (B): `TexImage::from_rgba(downscale_to_fit(..))` built straight into the texture, one 4-row band at a
/// time (`m97_box_row` = the same sums and divisions, so the same bytes): the texture first, then two small fallible
/// scratch rows; never the nw x nh RGBA copy (2,457,600 B infallible for a 1024x600 result: same size as the beta 1.40
/// FPA2 FATAL). None = memory refused (nothing kept).
pub fn m141_downscaled_tex(rgba: &[u8], w: u32, h: u32) -> Option<TexImage> {
    let (nw, nh, f) = m97_fit(w, h);
    let mut data = AlignedBuf::new(tiled_size(nw, nh))?;
    let (mut acc, mut out): (Vec<u32>, Vec<u8>) = (Vec::new(), Vec::new());
    acc.try_reserve_exact(nw as usize * 4).ok()?;
    out.try_reserve_exact(nw as usize * 16).ok()?;
    acc.resize(nw as usize * 4, 0);
    out.resize(nw as usize * 16, 0);
    let row_bytes = nw as usize * 4;
    for oy in 0..nh {
        let n = (h - oy * f).min(f);
        let s = (oy * f * w * 4) as usize;
        let k = (oy % 4) as usize;
        m97_box_row(&rgba[s..s + (n * w * 4) as usize], w, n, f, nw, &mut acc, &mut out[k * row_bytes..(k + 1) * row_bytes]);
        if k == 3 || oy + 1 == nh {
            tile_rgba8_band(&out, nw, oy - oy % 4, k as u32 + 1, data.as_mut_slice());
        }
    }
    Some(TexImage { w: nw, h: nh, data })
}

/// Mission 97: output size and box factor of `downscale_to_fit` for a w x h image (f = 1: no downscale).
pub fn m97_fit(w: u32, h: u32) -> (u32, u32, u32) {
    let f = w.max(h).div_ceil(MAX_TEX_DIM).max(1);
    (w.div_ceil(f), h.div_ceil(f), f)
}

/// Mission 97: one output row of `downscale_to_fit` from the `rows` (1..=f) source rows of its box, given as tightly
/// packed RGBA rows (`src`, rows * w * 4 bytes): per output pixel the same u32 channel sums over the same source pixels
/// and the same division by their count, so the bytes equal that row of `downscale_to_fit` (integer sums do not depend
/// on the order they are added in). `acc` is scratch of at least nw * 4 entries; `out` gets nw * 4 bytes.
pub fn m97_box_row(src: &[u8], w: u32, rows: u32, f: u32, nw: u32, acc: &mut [u32], out: &mut [u8]) {
    let (wu, fu, nwu) = (w as usize, f as usize, nw as usize);
    let acc = &mut acc[..nwu * 4];
    acc.fill(0);
    for r in 0..rows as usize {
        let row = &src[r * wu * 4..(r + 1) * wu * 4];
        for (x, a) in acc.chunks_exact_mut(4).enumerate() {
            let (x0, x1) = (x * fu, ((x + 1) * fu).min(wu));
            for p in row[x0 * 4..x1 * 4].chunks_exact(4) {
                a[0] += p[0] as u32;
                a[1] += p[1] as u32;
                a[2] += p[2] as u32;
                a[3] += p[3] as u32;
            }
        }
    }
    for (x, (a, o)) in acc.chunks_exact(4).zip(out[..nwu * 4].chunks_exact_mut(4)).enumerate() {
        let cols = (((x + 1) * fu).min(wu) - x * fu) as u32;
        let n = (cols * rows).max(1);
        for c in 0..4 {
            o[c] = (a[c] / n) as u8;
        }
    }
}

/// Mission 49: `downscale_to_fit` of the opaque RGBA version (r, g, b, 255) of tightly packed RGB pixels, computed
/// from the RGB pixels directly. Same box size, same integer sums and divisions, so the same output bytes (the alpha
/// sum of n opaque pixels is 255 * n, divided by n). Returns RGBA (pixels, w, h) like `downscale_to_fit`.
pub fn downscale_rgb_to_fit(rgb: &[u8], w: u32, h: u32) -> (Vec<u8>, u32, u32) {
    let f = w.max(h).div_ceil(MAX_TEX_DIM);
    let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        for x in 0..nw {
            let mut acc = [0u32; 3];
            let mut n = 0u32;
            for sy in y * f..((y + 1) * f).min(h) {
                for sx in x * f..((x + 1) * f).min(w) {
                    let s = ((sy * w + sx) * 3) as usize;
                    for c in 0..3 {
                        acc[c] += rgb[s + c] as u32;
                    }
                    n += 1;
                }
            }
            let d = ((y * nw + x) * 4) as usize;
            for c in 0..3 {
                out[d + c] = (acc[c] / n.max(1)) as u8;
            }
            out[d + 3] = (255 * n / n.max(1)) as u8;
        }
    }
    (out, nw, nh)
}

/// Colour of a gradient at parameter t (already in [0,1]), straight alpha,
/// sRGB interpolation (same piecewise-linear rule as Ruffle's gradient shader).
/// Maximum colour records Ruffle's reference renderers evaluate (webgl: 15).
pub const MAX_GRADIENT_COLORS: usize = 15;

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
fn linear_to_srgb(c: f32) -> f32 {
    if c < 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// Gradient colour at `t` (already spread-adjusted), with exactly the semantics
/// of Ruffle's reference gradient shader: at most 15 records (missing entries
/// repeat the last one), stops walked in order with `t <= ratio[i]` (so
/// non-sequential ratios behave as in Ruffle), linear-RGB interpolation done in
/// linear space and converted back to sRGB.
pub fn gradient_color(g: &Gradient, t: f32) -> [u8; 4] {
    let r = &g.records;
    if r.is_empty() {
        return [0, 0, 0, 0];
    }
    let linear = g.interpolation == swf::GradientInterpolation::LinearRgb;
    let n = r.len().min(MAX_GRADIENT_COLORS);
    let mut ratios = [0f32; MAX_GRADIENT_COLORS];
    let mut cols = [[0f32; 4]; MAX_GRADIENT_COLORS];
    for i in 0..MAX_GRADIENT_COLORS {
        if i < n {
            let k = r[i].color;
            let mut c = [k.r as f32 / 255.0, k.g as f32 / 255.0, k.b as f32 / 255.0, k.a as f32 / 255.0];
            if linear {
                for v in &mut c[..3] {
                    *v = srgb_to_linear(*v);
                }
            }
            cols[i] = c;
            ratios[i] = r[i].ratio as f32 / 255.0;
        } else {
            cols[i] = cols[i - 1];
            ratios[i] = ratios[i - 1];
        }
    }
    let mut out = cols[MAX_GRADIENT_COLORS - 1];
    if t <= ratios[0] {
        out = cols[0];
    } else {
        for i in 1..MAX_GRADIENT_COLORS {
            if t <= ratios[i] {
                // Reaching here implies t > ratios[i-1], hence ratios[i] > ratios[i-1].
                let f = (t - ratios[i - 1]) / (ratios[i] - ratios[i - 1]);
                out = [0, 1, 2, 3].map(|k| cols[i - 1][k] + (cols[i][k] - cols[i - 1][k]) * f);
                break;
            }
        }
    }
    if linear {
        for v in &mut out[..3] {
            *v = linear_to_srgb(*v);
        }
    }
    out.map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// Mission 97: on (default) = gradient bakes build the stop table once per gradient (`GradStops`); off = M96 (rebuilt for
/// every texel by `gradient_color`). Both give the same bytes.
pub static M97_GRAD_STOPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 98: on (default) = plain radial gradients over the unit square are evaluated in one octant and mirrored
/// (exactly the same texels, see `bake_impl_inner`); off = M97 (every texel evaluated).
pub static M98_GRAD_SYMMETRY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 98: bakes done by the octant path (bounded u32 counter, wrapping).
pub static M98_GRAD_SYM_BAKES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Mission 97: the per-gradient part of `gradient_color` (stop table, linear-RGB conversion), built once; `color(t)` is
/// the per-`t` part. `GradStops::new(g).color(t)` performs exactly the float operations of `gradient_color(g, t)` in the
/// same order, so the bytes are identical.
pub struct GradStops {
    empty: bool,
    linear: bool,
    ratios: [f32; MAX_GRADIENT_COLORS],
    cols: [[f32; 4]; MAX_GRADIENT_COLORS],
}

impl GradStops {
    pub fn new(g: &Gradient) -> Self {
        let r = &g.records;
        let mut ratios = [0f32; MAX_GRADIENT_COLORS];
        let mut cols = [[0f32; 4]; MAX_GRADIENT_COLORS];
        let linear = g.interpolation == swf::GradientInterpolation::LinearRgb;
        if r.is_empty() {
            return GradStops { empty: true, linear, ratios, cols };
        }
        let n = r.len().min(MAX_GRADIENT_COLORS);
        for i in 0..MAX_GRADIENT_COLORS {
            if i < n {
                let k = r[i].color;
                let mut c = [k.r as f32 / 255.0, k.g as f32 / 255.0, k.b as f32 / 255.0, k.a as f32 / 255.0];
                if linear {
                    for v in &mut c[..3] {
                        *v = srgb_to_linear(*v);
                    }
                }
                cols[i] = c;
                ratios[i] = r[i].ratio as f32 / 255.0;
            } else {
                cols[i] = cols[i - 1];
                ratios[i] = ratios[i - 1];
            }
        }
        GradStops { empty: false, linear, ratios, cols }
    }

    #[inline]
    pub fn color(&self, t: f32) -> [u8; 4] {
        if self.empty {
            return [0, 0, 0, 0];
        }
        let (ratios, cols) = (&self.ratios, &self.cols);
        let mut out = cols[MAX_GRADIENT_COLORS - 1];
        if t <= ratios[0] {
            out = cols[0];
        } else {
            for i in 1..MAX_GRADIENT_COLORS {
                if t <= ratios[i] {
                    let f = (t - ratios[i - 1]) / (ratios[i] - ratios[i - 1]);
                    out = [0, 1, 2, 3].map(|k| cols[i - 1][k] + (cols[i][k] - cols[i - 1][k]) * f);
                    break;
                }
            }
        }
        if self.linear {
            for v in &mut out[..3] {
                *v = linear_to_srgb(*v);
            }
        }
        out.map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8)
    }
}

/// Mission 156 (I1): on (default) = 128x128 radial gradients over the unit square are baked from a fixed table of the
/// distances (`RadialGrid`), and the colours of gradients in the RGB space with ascending stops without a search or a
/// library call per channel; off = M98. Both give the same bytes (test `m156_radial_grid_equals_m98`).
/// Wii, Super Mario 63 (beta 1.55.2): 414 bakes of 2.5 ms in 140 loops, 7.4 ms of a 71 ms loop.
pub static M156_GRAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static M156_GRAD_BAKES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `(v * 255.0).round().clamp(0.0, 255.0) as u8` for any v that is not NaN.
#[inline(always)]
fn to_byte(v: f32) -> u8 {
    let x = v * 255.0;
    if x <= 0.0 {
        return 0;
    }
    if x >= 255.0 {
        return 255;
    }
    let i = x as i32;
    (i + (x - i as f32 >= 0.5) as i32) as u8
}

impl GradStops {
    /// The stops ascend and are interpolated as they are: `walk` may be used.
    fn plain(&self) -> bool {
        !self.empty && !self.linear && self.ratios.windows(2).all(|w| w[0] <= w[1])
    }
    /// `color(t)` for `plain` stops; `seg` = the stop found for the last t (tried first).
    #[inline(always)]
    fn walk(&self, t: f32, seg: &mut usize) -> [u8; 4] {
        let (r, c) = (&self.ratios, &self.cols);
        if t <= r[0] {
            return c[0].map(to_byte);
        }
        let mut i = *seg;
        if !(r[i - 1] < t && t <= r[i]) {
            i = 1;
            while i < MAX_GRADIENT_COLORS && t > r[i] {
                i += 1;
            }
            if i == MAX_GRADIENT_COLORS {
                return c[MAX_GRADIENT_COLORS - 1].map(to_byte);
            }
            *seg = i;
        }
        let f = (t - r[i - 1]) / (r[i] - r[i - 1]);
        [0, 1, 2, 3].map(|k| to_byte(c[i - 1][k] + (c[i][k] - c[i - 1][k]) * f))
    }
}

/// The distances of the texels of a RADIAL_DIM x RADIAL_DIM texture over the unit square: each different one once, in
/// ascending order, and for the first quadrant (the others mirror it) which one each texel has. 13 KiB, made at the first
/// radial bake; refused = the bake of M98 is used.
struct RadialGrid {
    t: Vec<f32>,
    rank: Vec<u16>,
}
const HALF: usize = RADIAL_DIM as usize / 2;
fn radial_grid() -> Option<&'static RadialGrid> {
    static G: std::sync::OnceLock<RadialGrid> = std::sync::OnceLock::new();
    if let Some(g) = G.get() {
        return Some(g);
    }
    // u and v are odd multiples of 1/128: the sum of their squares is exact, so equal integers mean equal distances
    let odd = |x: usize| (RADIAL_DIM as usize - 1 - 2 * x) as u32;
    let mut sums: Vec<u32> = Vec::new();
    sums.try_reserve_exact(HALF * (HALF + 1) / 2).ok()?;
    for y in 0..HALF {
        sums.extend((0..=y).map(|x| odd(x) * odd(x) + odd(y) * odd(y)));
    }
    sums.sort_unstable();
    sums.dedup();
    let (mut t, mut rank): (Vec<f32>, Vec<u16>) = (Vec::new(), Vec::new());
    t.try_reserve_exact(sums.len()).ok()?;
    rank.try_reserve_exact(HALF * HALF).ok()?;
    t.resize(sums.len(), 0.0);
    let n = RADIAL_DIM;
    for y in 0..HALF {
        for x in 0..HALF {
            let k = sums.binary_search(&(odd(x) * odd(x) + odd(y) * odd(y))).ok()?;
            rank.push(k as u16);
            // the expressions of the bake
            let u = (0.0 + (x as f32 + 0.5) / n as f32 * (1.0 - 0.0)) * 2.0 - 1.0;
            let v = (0.0 + (y as f32 + 0.5) / n as f32 * (1.0 - 0.0)) * 2.0 - 1.0;
            t[k] = (u * u + v * v).sqrt();
        }
    }
    Some(G.get_or_init(|| RadialGrid { t, rank }))
}

/// The whole bake of a 128x128 radial gradient over the unit square; None = not possible here (use the general bake).
fn radial_from_grid(gc: &GradStops, spread: GradientSpread) -> Option<TexImage> {
    let grid = radial_grid()?;
    // colours as they stand in the texture: [alpha red, green blue]
    let mut cols: Vec<[[u8; 2]; 2]> = Vec::new();
    cols.try_reserve_exact(grid.t.len()).ok()?;
    let (plain, mut seg) = (gc.plain(), 1);
    cols.extend(grid.t.iter().map(|&t| {
        let t = apply_spread(t, spread);
        let c = if plain { gc.walk(t, &mut seg) } else { gc.color(t) };
        [[c[3], c[0]], [c[1], c[2]]]
    }));
    let mut img = TexImage::zeroed(RADIAL_DIM, RADIAL_DIM)?;
    crate::backend::m136g::add(crate::backend::m136g::DIRECT, 1);
    const TILES: usize = RADIAL_DIM as usize / 4;
    let side = |x: usize| if x < HALF { x } else { RADIAL_DIM as usize - 1 - x };
    for (b, block) in img.data.as_mut_slice().chunks_exact_mut(64).take(TILES * TILES).enumerate() {
        let (bx, by) = (b % TILES * 4, b / TILES * 4);
        let (ar, gb) = block.split_at_mut(32);
        for y in 0..4 {
            let row = &grid.rank[side(by + y) * HALF..][..HALF];
            for x in 0..4 {
                let c = &cols[row[side(bx + x)] as usize];
                let i = (y * 4 + x) * 2;
                ar[i..i + 2].copy_from_slice(&c[0]);
                gb[i..i + 2].copy_from_slice(&c[1]);
            }
        }
    }
    M156_GRAD_BAKES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(img)
}

/// Mission 97: the colour function a bake uses (stop table once, or M96 per texel).
enum GradColor<'a> {
    Stops(GradStops),
    PerTexel(&'a Gradient),
}

impl GradColor<'_> {
    fn new(g: &Gradient) -> GradColor<'_> {
        if M97_GRAD_STOPS.load(std::sync::atomic::Ordering::Relaxed) {
            crate::backend::m97g::add(crate::backend::m97g::BAKES_FAST, 1);
            GradColor::Stops(GradStops::new(g))
        } else {
            GradColor::PerTexel(g)
        }
    }
    #[inline]
    fn color(&self, t: f32) -> [u8; 4] {
        match self {
            GradColor::Stops(s) => s.color(t),
            GradColor::PerTexel(g) => gradient_color(g, t),
        }
    }
}

fn apply_spread(t: f32, s: GradientSpread) -> f32 {
    match s {
        GradientSpread::Pad => t.clamp(0.0, 1.0),
        GradientSpread::Repeat => t.rem_euclid(1.0),
        GradientSpread::Reflect => {
            let t = t.abs().rem_euclid(2.0);
            if t > 1.0 { 2.0 - t } else { t }
        }
    }
}

pub struct BakedGradient {
    pub image: TexImage,
    pub wrap_s: u8,
    pub wrap_t: u8,
    /// True when the baked texture is too coarse for the shape (repeat/reflect
    /// radial spanning more than 16 gradient periods) or the
    /// gradient has more than 15 records (Ruffle's reference renderers also
    /// evaluate only the first 15).
    pub approximate: bool,
}

pub const LINEAR_W: u32 = 256;
pub const RADIAL_DIM: u32 = 128;

/// Bake a gradient into a GX texture sampled at s,t = Ruffle's gradient uv.
/// Linear: 256x4, t = u, spread done by GX wrap (CLAMP/REPEAT/MIRROR are exactly
/// Flash's pad/repeat/reflect). Radial/focal: 128x128 over uv in [0,1]^2 with
/// t = |2uv-1| (or the focal formula), spread baked, CLAMP wrap.
pub fn bake_gradient(g: &Gradient) -> Option<BakedGradient> {
    bake_gradient_over(g, [0.0, 1.0, 0.0, 1.0]).map(|(b, _)| b)
}

/// Like `bake_gradient`, but a radial/focal gradient with repeat/reflect spread
/// is baked over `domain` = [u0, u1, v0, v1] of gradient space (the shape's
/// extent), so the spread is reproduced wherever the shape is drawn. Returns the
/// domain actually used (texture s,t = (u-u0)/(u1-u0), (v-v0)/(v1-v0)).
pub fn bake_gradient_over(g: &Gradient, domain: [f32; 4]) -> Option<(BakedGradient, [f32; 4])> {
    let (d, dim, coarse) = bake_params(g, domain);
    let b = bake_impl(g, d, dim, coarse)?;
    Some((b, d))
}

/// (domain actually baked, texture dimension, too-coarse flag) for `bake_gradient_over`.
fn bake_params(g: &Gradient, domain: [f32; 4]) -> ([f32; 4], u32, bool) {
    let unit = [0.0, 1.0, 0.0, 1.0];
    let use_domain = g.gradient_type != GradientType::Linear && g.repeat_mode != GradientSpread::Pad;
    let d = if use_domain { domain } else { unit };
    let span = (d[1] - d[0]).max(d[3] - d[2]);
    let dim = if use_domain { (RADIAL_DIM as f32 * span.clamp(1.0, 2.0)).round() as u32 } else { RADIAL_DIM };
    (d, dim, use_domain && span > 16.0)
}

/// Mission 136 (A5): what `bake_gradient_over(g, domain)` would return besides the texels, without baking:
/// (domain used, texture w, h, wrap_s, wrap_t, approximate). Lets the renderer register a gradient draw whose first bake
/// was refused (memory) and bake it at draw time instead of dropping the draw from the shape for good.
pub fn gradient_meta(g: &Gradient, domain: [f32; 4]) -> ([f32; 4], u32, u32, u8, u8, bool) {
    use crate::device::wrap;
    let (d, dim, coarse) = bake_params(g, domain);
    let many = g.records.len() > MAX_GRADIENT_COLORS;
    match g.gradient_type {
        GradientType::Linear => {
            let w = match g.repeat_mode {
                GradientSpread::Pad => wrap::CLAMP,
                GradientSpread::Repeat => wrap::REPEAT,
                GradientSpread::Reflect => wrap::MIRROR,
            };
            (d, LINEAR_W, 4, w, wrap::CLAMP, many)
        }
        GradientType::Radial | GradientType::Focal => (d, dim, dim, wrap::CLAMP, wrap::CLAMP, many || coarse),
    }
}

/// Mission #7: a key that is equal for two (gradient, domain) pairs exactly when
/// `bake_gradient_over` would produce identical texels for them (every input of
/// the bake is in the key; the gradient matrix is not an input of the bake).
pub fn gradient_bake_key(g: &Gradient, domain: [f32; 4]) -> Vec<u8> {
    let (d, dim, coarse) = bake_params(g, domain);
    let mut k = Vec::with_capacity(32 + g.records.len() * 5);
    k.push(match g.gradient_type {
        GradientType::Linear => 0,
        GradientType::Radial => 1,
        GradientType::Focal => 2,
    });
    k.push(g.repeat_mode as u8);
    k.push(g.interpolation as u8);
    k.push(coarse as u8);
    k.extend_from_slice(&g.focal_point.to_f32().to_bits().to_le_bytes());
    k.extend_from_slice(&dim.to_le_bytes());
    for x in d {
        k.extend_from_slice(&x.to_bits().to_le_bytes());
    }
    for r in &g.records {
        k.extend_from_slice(&[r.ratio, r.color.r, r.color.g, r.color.b, r.color.a]);
    }
    k
}

/// Mission 136 (A1, switch m136-gradient-off.txt): on (default) = gradients are baked straight into the final GX RGBA8
/// texture (tile order, `put_tiled`): no linear RGBA image. Before, a radial/focal bake first built a dim x dim x 4
/// linear image with an INFALLIBLE `vec![0u8; ..]` (align 1: on the Wii that goes to newlib's heap, not the DMA region)
/// and then tiled it into the texture: 64 KiB more for every 128x128 bake (up to 256 KiB for domain bakes), and the
/// physical-Wii Super Mario 63 fatal (beta 1.33: 65,536-byte zeroed request at texels.rs:744 while newlib's largest
/// free block was ~63 KiB). Off = the linear image again, but allocated fallibly (a refused image fails the bake, which
/// the renderer handles, instead of aborting). Both paths write exactly the same texture bytes (m136_tests).
pub static M136_GRAD_DIRECT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 136: one RGBA texel written at (x, y) of a GX RGBA8 tiled texture of width `w` (the layout of `tile_rgba8`:
/// 4x4 blocks of 64 bytes, AR pairs then GB pairs).
#[inline(always)]
pub fn put_tiled(data: &mut [u8], w: u32, x: u32, y: u32, c: &[u8; 4]) {
    let bw = w.next_multiple_of(4) / 4;
    let block = (((y / 4) * bw + x / 4) * 64) as usize;
    let i = (((y % 4) * 4 + x % 4) * 2) as usize;
    data[block + i] = c[3];
    data[block + i + 1] = c[0];
    data[block + 32 + i] = c[1];
    data[block + 32 + i + 1] = c[2];
}

/// Mission 136: a w x h texel target: the final tiled texture (A1) or the old linear image (switch off).
enum BakeTarget {
    Tiled(TexImage),
    Linear(Vec<u8>, u32, u32),
}
impl BakeTarget {
    fn new(w: u32, h: u32) -> Option<Self> {
        use crate::backend::m136g;
        if M136_GRAD_DIRECT.load(std::sync::atomic::Ordering::Relaxed) {
            let t = TexImage::zeroed(w, h)?;
            m136g::add(m136g::DIRECT, 1);
            Some(BakeTarget::Tiled(t))
        } else {
            let n = (w * h * 4) as usize;
            let mut v = Vec::new();
            if v.try_reserve_exact(n).is_err() {
                m136g::add(m136g::TEMP_REFUSED, 1);
                return None;
            }
            v.resize(n, 0);
            m136g::add(m136g::TEMP_BAKES, 1);
            m136g::add(m136g::TEMP_KIB, (n >> 10) as u32);
            Some(BakeTarget::Linear(v, w, h))
        }
    }
    #[inline(always)]
    fn put(&mut self, x: u32, y: u32, c: &[u8; 4]) {
        match self {
            BakeTarget::Tiled(t) => put_tiled(t.data.as_mut_slice(), t.w, x, y, c),
            BakeTarget::Linear(v, w, _) => {
                let i = ((y * *w + x) * 4) as usize;
                v[i..i + 4].copy_from_slice(c);
            }
        }
    }
    fn finish(self) -> Option<TexImage> {
        match self {
            BakeTarget::Tiled(t) => Some(t),
            BakeTarget::Linear(v, w, h) => TexImage::from_rgba(&v, w, h),
        }
    }
}

fn bake_impl(g: &Gradient, d: [f32; 4], dim: u32, too_coarse: bool) -> Option<BakedGradient> {
    use crate::device::wrap;
    let t0 = std::time::Instant::now();
    let r = bake_impl_inner(g, d, dim, too_coarse);
    crate::backend::m97g::add(crate::backend::m97g::BAKES, 1);
    crate::backend::m97g::add(crate::backend::m97g::BAKE_US, t0.elapsed().as_micros() as u32);
    let _ = wrap::CLAMP;
    r
}

fn bake_impl_inner(g: &Gradient, d: [f32; 4], dim: u32, too_coarse: bool) -> Option<BakedGradient> {
    use crate::device::wrap;
    let gc = GradColor::new(g);
    let mut approximate = g.records.len() > MAX_GRADIENT_COLORS;
    match g.gradient_type {
        GradientType::Linear => {
            let mut px = BakeTarget::new(LINEAR_W, 4)?;
            let mut seg = 1;
            for x in 0..LINEAR_W {
                let t = (x as f32 + 0.5) / LINEAR_W as f32;
                let col = match &gc {
                    // Mission 156 (I1)
                    GradColor::Stops(s) if x == 0 && !M156_GRAD.load(std::sync::atomic::Ordering::Relaxed) => {
                        seg = 0;
                        s.color(t)
                    }
                    GradColor::Stops(s) if seg > 0 && s.plain() => s.walk(t, &mut seg),
                    _ => gc.color(t),
                };
                for y in 0..4 {
                    px.put(x, y, &col);
                }
            }
            let w = match g.repeat_mode {
                GradientSpread::Pad => wrap::CLAMP,
                GradientSpread::Repeat => wrap::REPEAT,
                GradientSpread::Reflect => wrap::MIRROR,
            };
            Some(BakedGradient { image: px.finish()?, wrap_s: w, wrap_t: wrap::CLAMP, approximate })
        }
        GradientType::Radial | GradientType::Focal => {
            let focal = if g.gradient_type == GradientType::Focal { g.focal_point.to_f32().clamp(-0.98, 0.98) } else { 0.0 };
            if too_coarse {
                approximate = true;
            }
            let n = dim;
            // Mission 156 (I1): the ordinary case from the table of distances
            if focal == 0.0
                && d == [0.0, 1.0, 0.0, 1.0]
                && n == RADIAL_DIM
                && M156_GRAD.load(std::sync::atomic::Ordering::Relaxed)
                && M136_GRAD_DIRECT.load(std::sync::atomic::Ordering::Relaxed)
                && let GradColor::Stops(stops) = &gc
                && let Some(image) = radial_from_grid(stops, g.repeat_mode)
            {
                return Some(BakedGradient { image, wrap_s: wrap::CLAMP, wrap_t: wrap::CLAMP, approximate });
            }
            let mut px = BakeTarget::new(n, n)?;
            // Mission 98: one octant, mirrored (same floats at the 8 positions; see M98_GRAD_SYMMETRY).
            if focal == 0.0
                && d == [0.0, 1.0, 0.0, 1.0]
                && n % 2 == 0
                && n.is_power_of_two()
                && M98_GRAD_SYMMETRY.load(std::sync::atomic::Ordering::Relaxed)
            {
                M98_GRAD_SYM_BAKES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let h = n / 2;
                let m = n - 1;
                let mut put = |x: u32, y: u32, col: &[u8; 4]| px.put(x, y, col);
                for y in 0..h {
                    for x in 0..=y {
                        // the expressions of the full loop below, unchanged
                        let u = (d[0] + (x as f32 + 0.5) / n as f32 * (d[1] - d[0])) * 2.0 - 1.0;
                        let v = (d[2] + (y as f32 + 0.5) / n as f32 * (d[3] - d[2])) * 2.0 - 1.0;
                        let t = (u * u + v * v).sqrt();
                        let col = gc.color(apply_spread(t, g.repeat_mode));
                        for (a, b) in [(x, y), (y, x)] {
                            put(a, b, &col);
                            put(m - a, b, &col);
                            put(a, m - b, &col);
                            put(m - a, m - b, &col);
                        }
                    }
                }
                return Some(BakedGradient { image: px.finish()?, wrap_s: wrap::CLAMP, wrap_t: wrap::CLAMP, approximate });
            }
            for y in 0..n {
                for x in 0..n {
                    let u = (d[0] + (x as f32 + 0.5) / n as f32 * (d[1] - d[0])) * 2.0 - 1.0;
                    let v = (d[2] + (y as f32 + 0.5) / n as f32 * (d[3] - d[2])) * 2.0 - 1.0;
                    let t = if focal == 0.0 {
                        (u * u + v * v).sqrt()
                    } else {
                        let (dx, dy) = (focal - u, -v);
                        let l = (dx * dx + dy * dy).sqrt();
                        if l == 0.0 {
                            0.0
                        } else {
                            let (nx, ny) = (dx / l, dy / l);
                            l / ((1.0 - focal * focal * ny * ny).sqrt() + focal * nx)
                        }
                    };
                    let col = gc.color(apply_spread(t, g.repeat_mode));
                    px.put(x, y, &col);
                }
            }
            Some(BakedGradient { image: px.finish()?, wrap_s: wrap::CLAMP, wrap_t: wrap::CLAMP, approximate })
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn m141_downscaled_tex_equals_downscale_then_tile() {
        for &(w, h) in &[(1025u32, 3u32), (2048, 1200), (2653, 584), (1030, 1031), (3000, 7)] {
            let rgba: Vec<u8> = (0..w * h * 4).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
            let (v, nw, nh) = downscale_to_fit(&rgba, w, h);
            let a = TexImage::from_rgba(&v, nw, nh).unwrap();
            let b = m141_downscaled_tex(&rgba, w, h).unwrap();
            assert_eq!((a.w, a.h), (b.w, b.h));
            assert!(a.data.as_slice() == b.data.as_slice(), "{w}x{h}");
        }
    }

    use super::*;

    /// Mission 61: the block-wise in-place conversions give exactly the bytes of the M53/M60 ones (whole buffer,
    /// including padding texels and the bytes after the image), for every w 1..=37 and h 1..=13 and a 452 x 466 image.
    #[test]
    fn m61_tiling_matches_m60_bytes() {
        let mut seed = 0x9E37_79B9u32;
        let mut band = Vec::new();
        let mut sizes: Vec<(u32, u32)> = (1..=37).flat_map(|w| (1..=13).map(move |h| (w, h))).collect();
        sizes.push((452, 466));
        sizes.push((641, 343));
        for (w, h) in sizes {
            let n = tiled_size(w, h) + 64;
            let src: Vec<u8> = (0..n).map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; (seed >> 11) as u8 }).collect();
            let (mut a, mut b) = (src.clone(), src.clone());
            tile_rgba8_in_place(&mut a, w, h, &mut band);
            m61_tile_rgba8_in_place(&mut b, w, h, &mut band);
            assert_eq!(a, b, "tile {w}x{h}");
            let (mut a, mut b) = (src.clone(), src.clone());
            untile_rgba8_in_place(&mut a, w, h, &mut band);
            m61_untile_rgba8_in_place(&mut b, w, h, &mut band);
            assert_eq!(a, b, "untile {w}x{h}");
        }
    }

    /// Mission 53: tiling in place gives exactly tile_rgba8's bytes (padding included) for every edge case of w, h
    /// mod 4, also when the buffer is longer than the texture (a recycled cache buffer) and starts with garbage.
    #[test]
    fn m53_in_place_tiling_matches_tile_rgba8() {
        let mut seed = 0x9e37_79b9u32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; (seed >> 24) as u8 };
        let mut band = Vec::new();
        for w in 1..=13u32 {
            for h in 1..=13u32 {
                for extra in [0usize, 7, 4096] {
                    let img: Vec<u8> = (0..w * h * 4).map(|_| rnd()).collect();
                    let mut want = vec![0xA5u8; tiled_size(w, h)];
                    tile_rgba8(&img, w, h, w as usize * 4, &mut want);
                    let mut buf: Vec<u8> = (0..tiled_size(w, h) + extra).map(|_| rnd()).collect();
                    buf[..img.len()].copy_from_slice(&img);
                    tile_rgba8_in_place(&mut buf, w, h, &mut band);
                    assert_eq!(&buf[..tiled_size(w, h)], &want[..], "{w}x{h} +{extra}");
                }
            }
        }
        for (w, h) in [(436, 457), (452, 466), (640, 512), (1, 1024), (1024, 1), (333, 327)] {
            let img: Vec<u8> = (0..w * h * 4).map(|_| rnd()).collect();
            let mut want = vec![0u8; tiled_size(w, h)];
            tile_rgba8(&img, w, h, w as usize * 4, &mut want);
            let mut buf = vec![0x5Au8; tiled_size(w, h)];
            buf[..img.len()].copy_from_slice(&img);
            tile_rgba8_in_place(&mut buf, w, h, &mut band);
            assert!(buf == want, "{w}x{h}");
        }
    }

    /// Mission 45: the zero texture shortcut gives exactly the bytes of tiling an all-zero image.
    #[test]
    fn zeroed_texture_matches_tiled_zero_image() {
        for (w, h) in [(1, 1), (3, 5), (4, 4), (513, 628), (640, 512), (1024, 1), (7, 1024)] {
            let a = TexImage::from_rgba(&vec![0u8; (w * h * 4) as usize], w, h).unwrap();
            let b = TexImage::zeroed(w, h).unwrap();
            assert_eq!((a.w, a.h, a.data.len()), (b.w, b.h, b.data.len()), "{w}x{h}");
            assert_eq!(a.data.as_slice(), b.data.as_slice(), "{w}x{h}");
            assert!(b.data.as_slice().iter().all(|&x| x == 0));
        }
    }

    fn grad(stops: &[(u8, [u8; 4])], linear: bool) -> Gradient {
        Gradient {
            gradient_type: GradientType::Linear,
            repeat_mode: GradientSpread::Pad,
            focal_point: swf::Fixed8::ZERO,
            interpolation: if linear { swf::GradientInterpolation::LinearRgb } else { swf::GradientInterpolation::Rgb },
            records: stops
                .iter()
                .map(|(r, c)| swf::GradientRecord { ratio: *r, color: swf::Color::from_rgba(u32::from_be_bytes([c[3], c[0], c[1], c[2]])) })
                .collect(),
        }
    }

    #[test]
    fn gradient_bake_key_equal_iff_bake_inputs_equal() {
        let a = grad(&[(0, [255, 0, 0, 255]), (255, [0, 0, 255, 255])], false);
        let b = grad(&[(0, [255, 0, 0, 255]), (255, [0, 0, 254, 255])], false);
        let mut r = a.clone();
        r.gradient_type = GradientType::Radial;
        let mut rr = r.clone();
        rr.repeat_mode = GradientSpread::Repeat;
        let dom1 = [0.0, 1.0, 0.0, 1.0];
        let dom2 = [-3.0, 2.0, -1.0, 4.0];
        // pad gradients ignore the domain -> same texels, same key
        assert_eq!(gradient_bake_key(&a, dom1), gradient_bake_key(&a, dom2));
        assert_eq!(bake_gradient_over(&a, dom1).unwrap().0.image.data.as_slice(), bake_gradient_over(&a, dom2).unwrap().0.image.data.as_slice());
        assert_ne!(gradient_bake_key(&a, dom1), gradient_bake_key(&b, dom1));
        assert_ne!(gradient_bake_key(&a, dom1), gradient_bake_key(&r, dom1));
        // repeating radial gradients are baked over the domain -> domain is part of the key
        assert_ne!(gradient_bake_key(&rr, dom1), gradient_bake_key(&rr, dom2));
        assert_ne!(gradient_bake_key(&r, dom1), gradient_bake_key(&rr, dom1));
    }

    #[test]
    fn gradient_stop_walk_matches_ruffle_shader() {
        // ratios 0,0,255,255 (seen in real content): the last record is never reached.
        let g = grad(&[(0, [255, 0, 0, 255]), (0, [0, 0, 255, 255]), (255, [0, 255, 0, 255]), (255, [9, 9, 9, 255])], false);
        assert_eq!(gradient_color(&g, 1.0), [0, 255, 0, 255]);
        assert_eq!(gradient_color(&g, 0.0), [255, 0, 0, 255]);
        // non-sequential: 0, 255, 128 -> c0..c1 over the whole range, c2 unused
        let g = grad(&[(0, [0, 0, 0, 255]), (255, [255, 255, 255, 255]), (128, [255, 0, 0, 255])], false);
        assert_eq!(gradient_color(&g, 0.75), [191, 191, 191, 255]);
        // linear-RGB midpoint of black..white is sRGB ~188, not 128
        let g = grad(&[(0, [0, 0, 0, 255]), (255, [255, 255, 255, 255])], true);
        assert_eq!(gradient_color(&g, 0.5)[0], 188);
    }

    #[test]
    fn tiling_roundtrip_odd_sizes() {
        for (w, h) in [(1, 1), (3, 5), (4, 4), (7, 9), (64, 33)] {
            let rgba: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect();
            let t = TexImage::from_rgba(&rgba, w, h).unwrap();
            assert_eq!(t.data.len(), tiled_size(w, h));
            for y in 0..h {
                for x in 0..w {
                    let s = ((y * w + x) * 4) as usize;
                    assert_eq!(tiled_texel(t.data.as_slice(), w, x, y), [rgba[s], rgba[s + 1], rgba[s + 2], rgba[s + 3]]);
                }
            }
        }
    }

    #[test]
    fn tile_block_layout_matches_gx_spec() {
        // 4x4 image: pixel i has r=i, g=16+i, b=32+i, a=48+i.
        let rgba: Vec<u8> = (0..16u8).flat_map(|i| [i, 16 + i, 32 + i, 48 + i]).collect();
        let t = TexImage::from_rgba(&rgba, 4, 4).unwrap();
        let d = t.data.as_slice();
        for i in 0..16 {
            assert_eq!((d[i * 2], d[i * 2 + 1]), (48 + i as u8, i as u8), "AR pair {i}");
            assert_eq!((d[32 + i * 2], d[33 + i * 2]), (16 + i as u8, 32 + i as u8), "GB pair {i}");
        }
    }

    #[test]
    fn aligned_buf_is_32_byte_aligned() {
        for n in [1, 31, 32, 33, 4096] {
            let b = AlignedBuf::new(n).unwrap();
            assert_eq!(b.as_ptr() as usize % 32, 0);
            assert!(b.as_slice().iter().all(|&x| x == 0));
        }
    }

    #[test]
    fn color_transform_quantization() {
        use crate::device::quantize_color_transform as q;
        assert_eq!(q([1.0; 4], [0.0; 4]), ([255; 4], [0; 4], false));
        assert_eq!(q([0.5, 0.0, 1.0, 0.25], [-1.0, 0.5, 0.0, 0.0]), ([128, 0, 255, 64], [-255, 128, 0, 0], false));
        assert!(q([2.0, 1.0, 1.0, 1.0], [0.0; 4]).2, "mult > 1 must be reported as approximated");
    }

    /// Mission 60: untile_rgba8_in_place restores exactly the rows tile_rgba8_in_place tiled, for every size class
    /// (widths and heights not multiples of 4 included), and equals untile_rgba8.
    #[test]
    fn m60_untile_in_place_roundtrip() {
        let mut band = Vec::new();
        let mut seed = 0x1234_5678u32;
        for w in 1..=19u32 {
            for h in 1..=11u32 {
                let n = (w * h * 4) as usize;
                let img: Vec<u8> = (0..n).map(|_| { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 24) as u8 }).collect();
                let mut buf = vec![0xAAu8; tiled_size(w, h)];
                buf[..n].copy_from_slice(&img);
                tile_rgba8_in_place(&mut buf, w, h, &mut band);
                let mut want = vec![0u8; n];
                untile_rgba8(&buf, w, h, &mut want);
                assert_eq!(want, img, "{w}x{h} untile_rgba8");
                untile_rgba8_in_place(&mut buf, w, h, &mut band);
                assert_eq!(&buf[..n], &img[..], "{w}x{h} in place");
            }
        }
    }
    /// Mission 60: splitting a texture into EFB-sized regions (as the backend does) and copying each with the
    /// wgx_rtt_end plan gives exactly tile_rgba8 of the whole image, for sizes that are and are not multiples of 4.
    #[test]
    fn m60_region_copies_tile_the_whole_texture() {
        let mut seed = 7u32;
        for (tw, th, mw, mh) in [(736, 435, 640, 528), (644, 343, 640, 528), (13, 11, 8, 4), (17, 9, 4, 8), (8, 8, 4, 4), (5, 7, 640, 528)] {
            let img: Vec<u8> = (0..tw * th * 4).map(|_| { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 24) as u8 }).collect();
            let mut want = vec![0u8; tiled_size(tw, th)];
            tile_rgba8(&img, tw, th, tw as usize * 4, &mut want);
            let mut got = vec![0u8; tiled_size(tw, th)];
            let mut y0 = 0;
            while y0 < th {
                let mut x0 = 0;
                while x0 < tw {
                    let (w, h) = ((tw - x0).min(mw), (th - y0).min(mh));
                    assert!(gx_region_copy(&img, tw as usize * 4, &mut got, tw, th, x0, y0, w, h));
                    x0 += mw;
                }
                y0 += mh;
            }
            // Only real texels are compared (padding texels are never sampled).
            for y in 0..th {
                for x in 0..tw {
                    assert_eq!(tiled_texel(&got, tw, x, y), tiled_texel(&want, tw, x, y), "{tw}x{th} region {mw}x{mh} at {x},{y}");
                }
            }
        }
        // A region that is not the last one must be a multiple of 4 wide/high.
        let img = vec![0u8; 16 * 16 * 4];
        let mut out = vec![0u8; tiled_size(16, 16)];
        assert!(!gx_region_copy(&img, 64, &mut out, 16, 16, 0, 0, 6, 16));
        assert!(!gx_region_copy(&img, 64, &mut out, 16, 16, 2, 0, 4, 16));
    }
    #[test]
    fn downscale_fits() {
        let (_, w, h) = downscale_to_fit(&vec![255u8; 2050 * 10 * 4], 2050, 10);
        assert!(w <= MAX_TEX_DIM && h >= 1, "{w}x{h}");
    }
}

#[cfg(test)]
mod m90_region_tests {
    use super::*;

    #[test]
    fn region_tile_and_untile_match_whole_image() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for case in 0..200 {
            let (w, h) = (1 + rnd() % 37, 1 + rnd() % 29);
            let img: Vec<u8> = (0..w * h * 4).map(|_| (rnd() >> 9) as u8).collect();
            let mut tiled = vec![0u8; tiled_size(w, h)];
            tile_rgba8(&img, w, h, w as usize * 4, &mut tiled);
            let (rx, ry) = (rnd() % w, rnd() % h);
            let r = [rx, ry, 1 + rnd() % (w - rx), 1 + rnd() % (h - ry)];
            // untile of the region = crop of the whole untile
            let mut reg = vec![0u8; (r[2] * r[3] * 4) as usize];
            untile_rgba8_region(&tiled, w, r, &mut reg);
            for y in 0..r[3] {
                let a = (((r[1] + y) * w + r[0]) * 4) as usize;
                assert_eq!(&reg[(y * r[2] * 4) as usize..((y + 1) * r[2] * 4) as usize], &img[a..a + (r[2] * 4) as usize], "case {case}");
            }
            // writing new pixels into the region = tiling the whole image with those pixels pasted in
            let newpx: Vec<u8> = (0..r[2] * r[3] * 4).map(|_| (rnd() >> 3) as u8).collect();
            let mut pasted = img.clone();
            for y in 0..r[3] {
                let a = (((r[1] + y) * w + r[0]) * 4) as usize;
                pasted[a..a + (r[2] * 4) as usize].copy_from_slice(&newpx[(y * r[2] * 4) as usize..((y + 1) * r[2] * 4) as usize]);
            }
            let mut expect = vec![0u8; tiled_size(w, h)];
            tile_rgba8(&pasted, w, h, w as usize * 4, &mut expect);
            tile_rgba8_region(&newpx, r[2] as usize * 4, w, h, r, &mut tiled);
            assert_eq!(tiled, expect, "case {case}");
        }
    }
}

#[cfg(test)]
mod m95_band_tests {
    use super::*;
    /// Mission 95: banded tiling into a zero texture == tile_rgba8 of the whole image, for odd and even sizes.
    #[test]
    fn m95_band_tiling_equals_whole_image_tiling() {
        let mut seed = 0x9e37_79b9u32;
        for &(w, h) in &[(1u32, 1u32), (3, 5), (4, 4), (5, 3), (7, 9), (8, 1), (17, 13), (64, 63), (917, 9), (33, 130)] {
            let rgba: Vec<u8> = (0..w * h * 4).map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as u8 }).collect();
            let mut want = vec![0u8; tiled_size(w, h)];
            tile_rgba8(&rgba, w, h, w as usize * 4, &mut want);
            let mut got = vec![0u8; tiled_size(w, h)];
            let mut y0 = 0;
            while y0 < h {
                let n = (h - y0).min(4);
                tile_rgba8_band(&rgba[(y0 * w * 4) as usize..((y0 + n) * w * 4) as usize], w, y0, n, &mut got);
                y0 += 4;
            }
            assert_eq!(got, want, "{w}x{h}");
        }
    }
}

#[cfg(test)]
mod m144_g5_tests {
    use super::*;
    // The pre-M144 per-texel implementations, kept verbatim as the reference.
    fn ref_tile_rgba8(rgba: &[u8], w: u32, h: u32, stride: usize, out: &mut [u8]) {
        let bw = w.next_multiple_of(4) / 4;
        let bh = h.next_multiple_of(4) / 4;
        assert!(out.len() >= tiled_size(w, h));
        for by in 0..bh {
            for bx in 0..bw {
                let block = ((by * bw + bx) * 64) as usize;
                for py in 0..4 {
                    for px in 0..4 {
                        let (x, y) = (bx * 4 + px, by * 4 + py);
                        let i = (py * 4 + px) as usize;
                        let (r, g, b, a) = if x < w && y < h {
                            let s = y as usize * stride + x as usize * 4;
                            (rgba[s], rgba[s + 1], rgba[s + 2], rgba[s + 3])
                        } else {
                            (0, 0, 0, 0)
                        };
                        out[block + i * 2] = a;
                        out[block + i * 2 + 1] = r;
                        out[block + 32 + i * 2] = g;
                        out[block + 32 + i * 2 + 1] = b;
                    }
                }
            }
        }
    }
    
    fn ref_tile_rgb8(rgb: &[u8], w: u32, h: u32, out: &mut [u8]) {
        let bw = w.next_multiple_of(4) / 4;
        let bh = h.next_multiple_of(4) / 4;
        assert!(out.len() >= tiled_size(w, h));
        assert!(rgb.len() >= w as usize * h as usize * 3);
        let stride = w as usize * 3;
        for by in 0..bh {
            for bx in 0..bw {
                let block = ((by * bw + bx) * 64) as usize;
                for py in 0..4 {
                    for px in 0..4 {
                        let (x, y) = (bx * 4 + px, by * 4 + py);
                        let i = (py * 4 + px) as usize;
                        let (r, g, b, a) = if x < w && y < h {
                            let s = y as usize * stride + x as usize * 3;
                            (rgb[s], rgb[s + 1], rgb[s + 2], 255)
                        } else {
                            (0, 0, 0, 0)
                        };
                        out[block + i * 2] = a;
                        out[block + i * 2 + 1] = r;
                        out[block + 32 + i * 2] = g;
                        out[block + 32 + i * 2 + 1] = b;
                    }
                }
            }
        }
    }
    
    fn rnd(seed: &mut u32, n: usize) -> Vec<u8> {
        (0..n).map(|_| { *seed ^= *seed << 13; *seed ^= *seed >> 17; *seed ^= *seed << 5; *seed as u8 }).collect()
    }
    /// Mission 144 (G5): new tilers write exactly the reference bytes, including padding, over NON-zero outputs.
    #[test]
    fn m144_g5_tiling_equals_reference() {
        let mut seed = 0x1234_5679u32;
        for &(w, h) in &[(1u32, 1u32), (2, 3), (3, 5), (4, 4), (5, 3), (6, 7), (7, 9), (8, 1), (17, 13), (64, 63), (917, 9), (33, 130), (1024, 6)] {
            for extra in [0usize, 12] {
                let stride = w as usize * 4 + extra;
                let rgba = rnd(&mut seed, stride * h as usize);
                let junk = rnd(&mut seed, tiled_size(w, h));
                let (mut want, mut got) = (junk.clone(), junk.clone());
                ref_tile_rgba8(&rgba, w, h, stride, &mut want);
                tile_rgba8(&rgba, w, h, stride, &mut got);
                assert_eq!(got, want, "rgba {w}x{h} stride {stride}");
            }
            let rgb = rnd(&mut seed, (w * h * 3) as usize);
            let junk = rnd(&mut seed, tiled_size(w, h));
            let (mut want, mut got) = (junk.clone(), junk);
            ref_tile_rgb8(&rgb, w, h, &mut want);
            tile_rgb8(&rgb, w, h, &mut got);
            assert_eq!(got, want, "rgb {w}x{h}");
        }
    }
}
