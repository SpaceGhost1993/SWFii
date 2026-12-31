//! Mission 119 (G3): GX texture formats for Stage3D textures, chosen per texture from its content at upload.
//!
//! Written from the public descriptions of the GameCube/Wii texture formats (big-endian texels in tiles, tiles in
//! row-major order; no emulator or SDK source used):
//!
//! | fmt | GX format | tile | bytes/texel | used for | exact? |
//! |---|---|---|---|---|---|
//! | 0 | RGBA8  | 4x4, AR plane (32 B) then GB plane (32 B) | 4   | everything else; any texture the CPU writes partially | exact |
//! | 1 | CMPR   | 8x8 = four 4x4 S3TC/DXT1 blocks (TL, TR, BL, BR), 8 B each | 0.5 | opaque colour textures | LOSSY |
//! | 2 | IA8    | 4x4, [A, I] per texel | 2 | grey textures (r = g = b), any alpha | exact |
//! | 3 | RGB5A3 | 4x4, u16: 1rrrrrgggggbbbbb (opaque) / 0aaarrrrggggbbbb | 2 | colour with alpha only 0 or 255 | LOSSY colour (5 bits), exact alpha |
//!
//! CMPR block (8 bytes): colour0, colour1 as RGB565 big-endian; then 4 row bytes, each 4 texels x 2 bits, the
//! leftmost texel in the top bits. colour0 > colour1: 4 colours (c0, c1, (2c0+c1)/3, (c0+2c1)/3). The encoder only
//! makes opaque 4-colour blocks (a block whose two end colours are equal uses index 0 everywhere).
//!
//! Switches: `LOSSY` (m119-texcompress-off.txt clears it and `EXACT`) = CMPR / RGB5A3 allowed; `EXACT` = IA8 allowed.
//! Lossy formats only for textures of at least `LOSSY_MIN_TEXELS` texels (small textures save little).
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub const RGBA8: u8 = 0;
pub const CMPR: u8 = 1;
pub const IA8: u8 = 2;
pub const RGB5A3: u8 = 3;
pub const NAMES: [&str; 4] = ["RGBA8", "CMPR", "IA8", "RGB5A3"];

pub static LOSSY: AtomicBool = AtomicBool::new(true);
pub static EXACT: AtomicBool = AtomicBool::new(true);
pub const LOSSY_MIN_TEXELS: u32 = 128 * 128;
/// Mission 155.2 (B): RGB5A3 (rounded) also for colour textures with soft edges, when they are large (1 MiB and more as
/// RGBA8) and at most 1 texel in `SOFT_SHARE` has an alpha between 0 and 255. Run 3's 1024 x 1024 picture: 4 -> 2 MiB,
/// mean error below 1 of 255, largest 18 (soft edges), 4 in opaque texels. LOSSY. m1552-off.txt clears it.
pub static SOFT: AtomicBool = AtomicBool::new(true);
pub const SOFT_MIN_TEXELS: u32 = 512 * 512;
pub const SOFT_SHARE: u32 = 10;
/// textures uploaded per format, and their bytes saved against RGBA8 (KiB)
pub static COUNT: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
pub static SAVED_KIB: AtomicU32 = AtomicU32::new(0);
/// compressed textures turned back into RGBA8 (a partial write or render-to-texture)
pub static EXPANDED: AtomicU32 = AtomicU32::new(0);
/// PC harness diagnosis (WIIFLASH_M119_TEXLOG): one stderr line per whole-texture upload.
pub static LOG: AtomicBool = AtomicBool::new(false);

pub fn line() -> String {
    format!(
        "M119 Stage3D texture formats (lossy {}, exact {}): RGBA8 {}, CMPR {}, IA8 {}, RGB5A3 {} | saved {} KiB vs RGBA8 | expanded back to RGBA8 {}",
        if LOSSY.load(Relaxed) { "on" } else { "off" },
        if EXACT.load(Relaxed) { "on" } else { "off" },
        COUNT[0].load(Relaxed), COUNT[1].load(Relaxed), COUNT[2].load(Relaxed), COUNT[3].load(Relaxed),
        SAVED_KIB.load(Relaxed), EXPANDED.load(Relaxed)
    )
}

/// Bytes of a `w` x `h` texture in `fmt`.
pub fn size(fmt: u8, w: u32, h: u32) -> usize {
    match fmt {
        CMPR => (w.next_multiple_of(8) as usize) * (h.next_multiple_of(8) as usize) / 2,
        IA8 | RGB5A3 => (w.next_multiple_of(4) as usize) * (h.next_multiple_of(4) as usize) * 2,
        _ => crate::texels::tiled_size(w, h),
    }
}

#[inline]
fn px(src: &[u8], bpp: usize, sw: usize, x: usize, y: usize) -> [u8; 4] {
    let o = (y * sw + x) * bpp;
    match src.get(o..o + bpp) {
        Some(p) if bpp == 4 => [p[0], p[1], p[2], p[3]],
        Some(p) => [p[0], p[1], p[2], 255],
        None => [0; 4],
    }
}

/// The format for a full upload of `src` (`bpp` 3 = RGB, 4 = RGBA rows of `sw` texels) into a `w` x `h` texture.
pub fn choose(src: &[u8], bpp: usize, sw: usize, w: u32, h: u32) -> u8 {
    choose_by(|x, y| px(src, bpp, sw, x, y), w, h)
}

/// `choose` from any texel source (Mission 155.2: read row by row, top to bottom).
#[inline]
pub fn choose_by(mut get: impl FnMut(usize, usize) -> [u8; 4], w: u32, h: u32) -> u8 {
    let (exact, lossy) = (EXACT.load(Relaxed), LOSSY.load(Relaxed));
    if !exact && !lossy {
        return RGBA8;
    }
    let (mut grey, mut opaque, mut binary) = (true, true, true);
    let soft_max = if lossy && SOFT.load(Relaxed) && w * h >= SOFT_MIN_TEXELS { w * h / SOFT_SHARE } else { 0 };
    let mut soft = 0u32;
    for y in 0..h as usize {
        for x in 0..w as usize {
            let p = get(x, y);
            grey &= p[0] == p[1] && p[1] == p[2];
            opaque &= p[3] == 255;
            let b = p[3] == 255 || p == [0, 0, 0, 0];
            binary &= b;
            soft += !b as u32;
        }
        if !grey && !opaque && !binary && soft > soft_max {
            return RGBA8;
        }
    }
    if grey && exact {
        return IA8;
    }
    if !lossy || w * h < LOSSY_MIN_TEXELS {
        return RGBA8;
    }
    if opaque {
        CMPR
    } else if binary || soft <= soft_max {
        RGB5A3
    } else {
        RGBA8
    }
}

/// Writes `src` (see `choose`) as a `w` x `h` texture in `fmt` into `out` (`size(fmt, w, h)` bytes, zeroed).
pub fn encode(fmt: u8, src: &[u8], bpp: usize, sw: usize, w: u32, h: u32, out: &mut [u8]) {
    encode_by(fmt, |x, y| px(src, bpp, sw, x, y), w, h, out)
}

/// `encode` from any texel source (Mission 155.2: every format reads 8-row groups top to bottom).
#[inline]
pub fn encode_by(fmt: u8, mut src: impl FnMut(usize, usize) -> [u8; 4], w: u32, h: u32, out: &mut [u8]) {
    let (w, h) = (w as usize, h as usize);
    let mut get = |x: usize, y: usize| if x < w && y < h { src(x, y) } else { [0, 0, 0, 0] };
    match fmt {
        CMPR => {
            let tw = w.next_multiple_of(8) / 8;
            for ty in 0..h.next_multiple_of(8) / 8 {
                for tx in 0..tw {
                    for sb in 0..4 {
                        let (bx, by) = (tx * 8 + (sb & 1) * 4, ty * 8 + (sb >> 1) * 4);
                        let mut blk = [[0u8; 4]; 16];
                        for (i, b) in blk.iter_mut().enumerate() {
                            // texels outside the texture repeat the block's edge (never sampled; keeps endpoints tight)
                            let (x, y) = ((bx + i % 4).min(w - 1), (by + i / 4).min(h - 1));
                            *b = get(x, y);
                        }
                        let o = ((ty * tw + tx) * 4 + sb) * 8;
                        out[o..o + 8].copy_from_slice(&cmpr_block(&blk));
                    }
                }
            }
        }
        IA8 | RGB5A3 => {
            let tw = w.next_multiple_of(4) / 4;
            let round = SOFT.load(Relaxed);
            for y in 0..h {
                for x in 0..w {
                    let p = get(x, y);
                    let o = (((y / 4) * tw + x / 4) * 16 + (y % 4) * 4 + x % 4) * 2;
                    let v: [u8; 2] = if fmt == IA8 {
                        [p[3], p[0]]
                    } else if round {
                        let q = |v: u8, m: u16| (v as u16 * m + 127) / 255;
                        if p[3] == 255 {
                            0x8000u16 | (q(p[0], 31) << 10) | (q(p[1], 31) << 5) | q(p[2], 31)
                        } else {
                            (q(p[3], 7) << 12) | (q(p[0], 15) << 8) | (q(p[1], 15) << 4) | q(p[2], 15)
                        }
                        .to_be_bytes()
                    } else if p[3] == 255 {
                        (0x8000u16 | ((p[0] as u16 >> 3) << 10) | ((p[1] as u16 >> 3) << 5) | (p[2] as u16 >> 3)).to_be_bytes()
                    } else {
                        // alpha 0 (binary alpha only): A3 = 0, colour of a premultiplied transparent texel
                        let a3 = (p[3] >> 5) as u16;
                        ((a3 << 12) | ((p[0] as u16 >> 4) << 8) | ((p[1] as u16 >> 4) << 4) | (p[2] as u16 >> 4)).to_be_bytes()
                    };
                    out[o..o + 2].copy_from_slice(&v);
                }
            }
        }
        _ => {
            for y in 0..h {
                for x in 0..w {
                    crate::s3dgx::tiled_put(out, w as u32, x as u32, y as u32, get(x, y));
                }
            }
        }
    }
}

#[inline]
fn to565(p: [u8; 4]) -> u16 {
    ((p[0] as u16 >> 3) << 11) | ((p[1] as u16 >> 2) << 5) | (p[2] as u16 >> 3)
}
#[inline]
fn from565(c: u16) -> [u8; 4] {
    let (r, g, b) = ((c >> 11) as u8 & 31, (c >> 5) as u8 & 63, c as u8 & 31);
    [(r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2), 255]
}
fn palette(c0: u16, c1: u16) -> [[u8; 4]; 4] {
    let (a, b) = (from565(c0), from565(c1));
    let mix = |p: u16, q: u16, i: usize| ((a[i] as u16 * p + b[i] as u16 * q) / 3) as u8;
    if c0 > c1 {
        [a, b, [mix(2, 1, 0), mix(2, 1, 1), mix(2, 1, 2), 255], [mix(1, 2, 0), mix(1, 2, 1), mix(1, 2, 2), 255]]
    } else {
        let half = |i: usize| ((a[i] as u16 + b[i] as u16) / 2) as u8;
        [a, b, [half(0), half(1), half(2), 255], [0, 0, 0, 0]]
    }
}

/// One opaque 4x4 block: end points = the two block colours farthest apart (exact for two-colour blocks; any axis
/// direction, unlike a bounding-box diagonal), then each texel takes the nearest of the 4 palette colours.
fn cmpr_block(blk: &[[u8; 4]; 16]) -> [u8; 8] {
    let d2 = |a: &[u8; 4], b: &[u8; 4]| -> u32 { (0..3).map(|j| (a[j] as i32 - b[j] as i32).pow(2) as u32).sum() };
    let (mut e0, mut e1, mut far) = (blk[0], blk[0], 0u32);
    for i in 0..16 {
        for j in i + 1..16 {
            let d = d2(&blk[i], &blk[j]);
            if d > far {
                (far, e0, e1) = (d, blk[i], blk[j]);
            }
        }
    }
    let (mut c0, mut c1) = (to565(e0), to565(e1));
    if c0 < c1 {
        std::mem::swap(&mut c0, &mut c1);
    }
    let mut out = [0u8; 8];
    out[0..2].copy_from_slice(&c0.to_be_bytes());
    out[2..4].copy_from_slice(&c1.to_be_bytes());
    if c0 == c1 {
        return out; // one colour: index 0 everywhere
    }
    let pal = palette(c0, c1);
    for (i, p) in blk.iter().enumerate() {
        let mut best = (u32::MAX, 0u8);
        for (k, q) in pal.iter().enumerate() {
            let d: u32 = (0..3).map(|j| (p[j] as i32 - q[j] as i32).pow(2) as u32).sum();
            if d < best.0 {
                best = (d, k as u8);
            }
        }
        out[4 + i / 4] |= best.1 << (6 - 2 * (i % 4));
    }
    out
}

/// The texel at (`x`, `y`) of a `w`-wide texture in `fmt` (RGBA). The PC model of the GPU's texture fetch.
pub fn texel(fmt: u8, data: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let (w, x, y) = (w as usize, x as usize, y as usize);
    match fmt {
        CMPR => {
            let tw = w.next_multiple_of(8) / 8;
            let sb = ((y % 8) / 4) * 2 + (x % 8) / 4;
            let o = (((y / 8) * tw + x / 8) * 4 + sb) * 8;
            let Some(b) = data.get(o..o + 8) else { return [0; 4] };
            let (c0, c1) = (u16::from_be_bytes([b[0], b[1]]), u16::from_be_bytes([b[2], b[3]]));
            let k = (b[4 + y % 4] >> (6 - 2 * (x % 4))) & 3;
            palette(c0, c1)[k as usize]
        }
        IA8 | RGB5A3 => {
            let tw = w.next_multiple_of(4) / 4;
            let o = (((y / 4) * tw + x / 4) * 16 + (y % 4) * 4 + x % 4) * 2;
            let Some(b) = data.get(o..o + 2) else { return [0; 4] };
            if fmt == IA8 {
                return [b[1], b[1], b[1], b[0]];
            }
            let v = u16::from_be_bytes([b[0], b[1]]);
            if v & 0x8000 != 0 {
                let (r, g, bl) = ((v >> 10) as u8 & 31, (v >> 5) as u8 & 31, v as u8 & 31);
                [(r << 3) | (r >> 2), (g << 3) | (g >> 2), (bl << 3) | (bl >> 2), 255]
            } else {
                let (a, r, g, bl) = ((v >> 12) as u8 & 7, (v >> 8) as u8 & 15, (v >> 4) as u8 & 15, v as u8 & 15);
                [(r << 4) | r, (g << 4) | g, (bl << 4) | bl, (a << 5) | (a << 2) | (a >> 1)]
            }
        }
        _ => crate::texels::tiled_texel(data, w as u32, x as u32, y as u32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M155.2: a large picture with few soft texels -> RGB5A3 within the stated error; many soft texels, a small
    /// picture -> RGBA8 as before.
    #[test]
    fn m1552_soft_edges() {
        let soft = |every: usize| move |x: usize, y: usize| -> [u8; 4] {
            if (x + y * 512) % every == 0 { let a = (x % 254 + 1) as u8; [a, a / 2, a / 3, a] }
            else if x < 256 { [0; 4] } else { [x as u8, y as u8, 77, 255] }
        };
        assert_eq!(choose_by(soft(20), 512, 512), RGB5A3);
        assert_eq!(choose_by(soft(5), 512, 512), RGBA8);
        assert_eq!(choose_by(soft(20), 256, 512), RGBA8);
        let mut d = vec![0u8; size(RGB5A3, 512, 512)];
        encode_by(RGB5A3, soft(20), 512, 512, &mut d);
        for y in 0..512 {
            for x in 0..512 {
                let (p, q) = (soft(20)(x, y), texel(RGB5A3, &d, 512, x as u32, y as u32));
                let m = if p[3] == 255 { 4 } else { 19 };
                assert!((0..4).all(|i| p[i].abs_diff(q[i]) <= m), "{x},{y} {p:?} {q:?}");
            }
        }
    }

    fn img(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
        let mut v = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&f(x, y));
            }
        }
        v
    }

    #[test]
    fn m119_exact_formats_round_trip() {
        for (w, h) in [(4, 4), (13, 7), (64, 32)] {
            let grey = img(w, h, |x, y| { let v = (x * 7 + y * 13) as u8; [v, v, v, (x * 31) as u8] });
            assert_eq!(choose(&grey, 4, w, w as u32, h as u32), IA8);
            let mut out = vec![0u8; size(IA8, w as u32, h as u32)];
            encode(IA8, &grey, 4, w, w as u32, h as u32, &mut out);
            let col = img(w, h, |x, y| [(x * 9) as u8, (y * 5) as u8, (x ^ y) as u8, (x + y) as u8]);
            let mut o8 = vec![0u8; size(RGBA8, w as u32, h as u32)];
            encode(RGBA8, &col, 4, w, w as u32, h as u32, &mut o8);
            for y in 0..h {
                for x in 0..w {
                    assert_eq!(texel(IA8, &out, w as u32, x as u32, y as u32), grey[(y * w + x) * 4..][..4]);
                    assert_eq!(texel(RGBA8, &o8, w as u32, x as u32, y as u32), col[(y * w + x) * 4..][..4]);
                }
            }
        }
    }

    #[test]
    fn m119_lossy_formats_close() {
        let (w, h) = (256usize, 128usize);
        // smooth opaque colour + a few hard edges
        let opaque = img(w, h, |x, y| [(x as u8), (y * 2) as u8, if (x / 32 + y / 32) % 2 == 0 { 200 } else { 30 }, 255]);
        assert_eq!(choose(&opaque, 4, w, w as u32, h as u32), CMPR);
        let mut c = vec![0u8; size(CMPR, w as u32, h as u32)];
        encode(CMPR, &opaque, 4, w, w as u32, h as u32, &mut c);
        assert_eq!(c.len() * 8, w * h * 4);
        let mut worst = 0i32;
        let mut sum = 0i64;
        for y in 0..h {
            for x in 0..w {
                let a = texel(CMPR, &c, w as u32, x as u32, y as u32);
                let b = &opaque[(y * w + x) * 4..][..4];
                assert_eq!(a[3], 255);
                for i in 0..3 {
                    let d = (a[i] as i32 - b[i] as i32).abs();
                    worst = worst.max(d);
                    sum += d as i64;
                }
            }
        }
        let mean = sum as f64 / (w * h * 3) as f64;
        assert!(mean < 4.0 && worst <= 40, "CMPR mean {mean} worst {worst}");
        // two-colour stripes whose colours differ in opposite directions (yellow / grey): every texel keeps its colour
        // (within RGB565 steps)
        let st = img(128, 128, |x, y| if (x + y) / 6 % 2 == 0 { [204, 204, 0, 255] } else { [153, 153, 153, 255] });
        let mut sc = vec![0u8; size(CMPR, 128, 128)];
        encode(CMPR, &st, 4, 128, 128, 128, &mut sc);
        for y in 0..128u32 {
            for x in 0..128u32 {
                let a = texel(CMPR, &sc, 128, x, y);
                let b = &st[((y * 128 + x) * 4) as usize..][..4];
                for i in 0..3 {
                    assert!((a[i] as i32 - b[i] as i32).abs() <= 4, "stripe texel {x},{y}: {a:?} vs {b:?}");
                }
            }
        }
        // binary alpha: exact alpha, colour within 5-bit steps
        let cut = img(w, h, |x, y| if (x + y) % 5 == 0 { [0, 0, 0, 0] } else { [x as u8, y as u8, 77, 255] });
        assert_eq!(choose(&cut, 4, w, w as u32, h as u32), RGB5A3);
        let mut r = vec![0u8; size(RGB5A3, w as u32, h as u32)];
        encode(RGB5A3, &cut, 4, w, w as u32, h as u32, &mut r);
        for y in 0..h {
            for x in 0..w {
                let a = texel(RGB5A3, &r, w as u32, x as u32, y as u32);
                let b = &cut[(y * w + x) * 4..][..4];
                assert_eq!(a[3], b[3]);
                for i in 0..3 {
                    assert!((a[i] as i32 - b[i] as i32).abs() <= 7);
                }
            }
        }
        // RGB input (3 bytes per texel) gives the same bytes as its opaque RGBA version
        let rgb: Vec<u8> = opaque.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let mut c3 = vec![0u8; c.len()];
        encode(CMPR, &rgb, 3, w, w as u32, h as u32, &mut c3);
        assert_eq!(c3, c);
        // soft alpha stays RGBA8
        let soft = img(w, h, |x, _| [10, 20, 30, x as u8]);
        assert_eq!(choose(&soft, 4, w, w as u32, h as u32), RGBA8);
        // (the switches are global: tested by the PC game runs with WIIFLASH_M119_TEXCOMPRESS_OFF, not here, so tests
        // running in parallel never see them change)
        // small textures: no lossy format
        assert_eq!(choose(&opaque[..64 * 64 * 4], 4, 64, 64, 64), RGBA8);
    }
}
