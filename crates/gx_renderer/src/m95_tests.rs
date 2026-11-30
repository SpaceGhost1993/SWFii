//! Mission 95 tests: direct (row-by-row) lossless textures are byte-identical to the M94 path (whole-image decode with
//! `m92_decode_lossless`, then `tile_rgba8`), and every input the row decoder gives up on is one the whole-image path
//! decodes or rejects by itself (so the fallback keeps M94 results and errors).
use crate::texels::{tile_rgba8, tile_rgba8_band, tiled_size};
use ruffle_render::bitmap::WiiflashRows;
use ruffle_render::utils::{m92_decode_lossless, M95LosslessRows};
use std::borrow::Cow;
use swf::{BitmapFormat, DefineBitsLossless};

/// zlib with stored (uncompressed) blocks: header, blocks of <= 65535 bytes, Adler-32.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut o = vec![0x78, 0x01];
    let mut chunks: Vec<&[u8]> = data.chunks(65535).collect();
    if chunks.is_empty() {
        chunks.push(&[]);
    }
    let n = chunks.len();
    for (i, c) in chunks.into_iter().enumerate() {
        o.push(if i + 1 == n { 1 } else { 0 });
        let l = c.len() as u16;
        o.extend_from_slice(&l.to_le_bytes());
        o.extend_from_slice(&(!l).to_le_bytes());
        o.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    o.extend_from_slice(&((b << 16) | a).to_be_bytes());
    o
}

struct Rng(u32);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

/// The M94 texture: whole-image decode, then tile. None = the whole-image decoder returned an error.
fn m94_texture(tag: &DefineBitsLossless) -> Option<Vec<u8>> {
    let b = m92_decode_lossless(tag).ok()?;
    let (w, h) = (b.width(), b.height());
    let rgba = b.to_rgba();
    if rgba.data().len() < (w * h * 4) as usize {
        return None; // short RGB32 data: M94 could not tile it either (not a direct candidate)
    }
    let mut t = vec![0u8; tiled_size(w, h)];
    tile_rgba8(rgba.data(), w, h, w as usize * 4, &mut t);
    Some(t)
}

/// The M95 texture: rows into a zero texture, band by band. None = the row decoder gave up.
fn m95_texture(tag: &DefineBitsLossless) -> Option<Vec<u8>> {
    let mut r = M95LosslessRows::new(tag.version, tag.format, tag.width, tag.height, &tag.data[..])?;
    let (w, h) = (r.width(), r.height());
    let mut t = vec![0u8; tiled_size(w, h)];
    let mut band = vec![0u8; w as usize * 16];
    let mut y0 = 0;
    while y0 < h {
        let n = (h - y0).min(4);
        r.next_rows(&mut band[..(n * w * 4) as usize]).ok()?;
        tile_rgba8_band(&band, w, y0, n, &mut t);
        y0 += 4;
    }
    Some(t)
}

fn tag(version: u8, format: BitmapFormat, w: u16, h: u16, raw: &[u8]) -> DefineBitsLossless<'static> {
    DefineBitsLossless { version, id: 1, format, width: w, height: h, data: Cow::Owned(zlib_stored(raw)) }
}

/// Raw (uncompressed) pixel data of a valid image of each format.
fn raw_image(rng: &mut Rng, version: u8, format: BitmapFormat, w: usize, h: usize) -> Vec<u8> {
    match format {
        BitmapFormat::ColorMap8 { num_colors } => {
            let es = if version == 2 { 4 } else { 3 };
            let mut v = Vec::new();
            for _ in 0..=num_colors {
                let a = (rng.next() % 256) as u8;
                let px = [(rng.next() as u8).min(a), (rng.next() as u8).min(a), (rng.next() as u8).min(a), a];
                v.extend_from_slice(&px[..es]);
            }
            let pw = (w + 3) & !3;
            for _ in 0..h {
                for x in 0..pw {
                    // indices beyond the palette too (the "missing" colour)
                    v.push(if x < w { (rng.next() % (num_colors as u32 + 9)) as u8 } else { rng.next() as u8 });
                }
            }
            v
        }
        BitmapFormat::Rgb15 => rng.bytes(((w + 1) & !1) * 2 * h),
        BitmapFormat::Rgb32 => rng.bytes(w * h * 4),
    }
}

#[test]
fn m95_direct_lossless_equals_m94_texture() {
    let mut rng = Rng(0x1357_9bdf);
    let sizes = [(1usize, 1usize), (2, 3), (3, 2), (5, 7), (8, 8), (13, 4), (31, 17), (64, 1), (1, 64), (917, 10)];
    let formats = [
        (1u8, BitmapFormat::ColorMap8 { num_colors: 0 }),
        (1, BitmapFormat::ColorMap8 { num_colors: 15 }),
        (2, BitmapFormat::ColorMap8 { num_colors: 255 }),
        (2, BitmapFormat::ColorMap8 { num_colors: 40 }),
        (1, BitmapFormat::Rgb15),
        (2, BitmapFormat::Rgb15),
        (1, BitmapFormat::Rgb32),
        (2, BitmapFormat::Rgb32),
    ];
    let mut n = 0;
    for &(w, h) in &sizes {
        for &(v, f) in &formats {
            let raw = raw_image(&mut rng, v, f, w, h);
            // valid; with trailing bytes after the image (both decoders ignore them)
            for extra in [0usize, 5] {
                let mut r = raw.clone();
                r.extend(rng.bytes(extra));
                let t = tag(v, f, w as u16, h as u16, &r);
                let want = m94_texture(&t).expect("valid image decodes");
                let got = m95_texture(&t).expect("row decoder accepts a valid image");
                assert_eq!(got, want, "{w}x{h} v{v} {f:?} extra {extra}");
                n += 1;
            }
        }
    }
    assert_eq!(n, sizes.len() * formats.len() * 2);
}

#[test]
fn m95_direct_lossless_gives_up_only_where_m94_path_decides() {
    let mut rng = Rng(0x2468_ace1);
    let formats = [(2u8, BitmapFormat::ColorMap8 { num_colors: 20 }), (1, BitmapFormat::Rgb15), (2, BitmapFormat::Rgb32)];
    for &(v, f) in &formats {
        let (w, h) = (9usize, 6usize);
        let raw = raw_image(&mut rng, v, f, w, h);
        // short data (whole palette only / one byte short / half): the row decoder gives up
        for cut in [1usize, raw.len() / 2, 3] {
            let t = tag(v, f, w as u16, h as u16, &raw[..raw.len() - cut]);
            assert!(m95_texture(&t).is_none(), "short {f:?} cut {cut}");
        }
        // damaged checksum: the whole-image decoder fails, the row decoder gives up (fallback gives that error)
        let mut t = tag(v, f, w as u16, h as u16, &raw);
        if let Cow::Owned(d) = &mut t.data {
            let k = d.len() - 1;
            d[k] ^= 0x55;
        }
        assert!(m92_decode_lossless(&t).is_err(), "bad checksum {f:?}");
        assert!(m95_texture(&t).is_none(), "bad checksum {f:?}");
        // not zlib at all
        let t = DefineBitsLossless { version: v, id: 1, format: f, width: w as u16, height: h as u16, data: Cow::Owned(vec![1, 2, 3, 4]) };
        assert!(m95_texture(&t).is_none());
        // zero size: not a direct candidate
        let t = tag(v, f, 0, 4, &raw);
        assert!(M95LosslessRows::new(t.version, t.format, t.width, t.height, &t.data[..]).is_none());
    }
}

/// The SSF case at its real size: a 917 x 910 palette image (the M94 FATAL: 3,337,880 B whole RGBA image). The row
/// path's scratch is one band (917 * 16 B) and one source row; the texture is the only w*h-sized allocation.
#[test]
fn m95_direct_large_palette_image() {
    let mut rng = Rng(0xdead_beef);
    let f = BitmapFormat::ColorMap8 { num_colors: 255 };
    let raw = raw_image(&mut rng, 2, f, 917, 910);
    let t = tag(2, f, 917, 910, &raw);
    let got = m95_texture(&t).unwrap();
    assert_eq!(got, m94_texture(&t).unwrap());
    assert_eq!(917 * 910 * 4, 3_337_880);
    assert_eq!(got.len(), tiled_size(917, 910));
}
