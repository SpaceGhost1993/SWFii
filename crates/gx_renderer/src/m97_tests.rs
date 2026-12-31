//! Mission 97 tests (child of `backend`): bitmaps larger than MAX_TEX_DIM made from rows with the streamed box
//! downscale give exactly the texture of the whole-image path (`m92_decode_lossless`, `register_bitmap` -> `upload` ->
//! `downscale_to_fit` -> tile), at first registration and after eviction + rebuild; the switch restores the M96 path.
use super::*;
use crate::texels::{downscale_to_fit, m97_box_row, m97_fit};
use ruffle_render::utils::{m92_decode_lossless, M95LosslessRows};
use std::borrow::Cow;
use swf::{BitmapFormat, DefineBitsLossless};

pub(super) fn zlib_stored(data: &[u8]) -> Vec<u8> {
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

pub(super) struct Rng(pub(super) u32);
impl Rng {
    pub(super) fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

/// Raw ColorMap8 (with alpha when version 2) or RGB32 data of a w x h image.
fn raw(rng: &mut Rng, version: u8, format: BitmapFormat, w: usize, h: usize) -> Vec<u8> {
    match format {
        BitmapFormat::ColorMap8 { num_colors } => {
            let es = if version == 2 { 4 } else { 3 };
            let mut v = Vec::new();
            for _ in 0..=num_colors {
                let a = rng.next() as u8;
                let px = [(rng.next() as u8).min(a), (rng.next() as u8).min(a), (rng.next() as u8).min(a), a];
                v.extend_from_slice(&px[..es]);
            }
            let pw = (w + 3) & !3;
            for _ in 0..h {
                for x in 0..pw {
                    v.push(if x < w { (rng.next() % (num_colors as u32 + 3)) as u8 } else { 0 });
                }
            }
            v
        }
        BitmapFormat::Rgb15 => (0..((w + 1) & !1) * 2 * h).map(|_| rng.next() as u8).collect(),
        BitmapFormat::Rgb32 => (0..w * h * 4).map(|_| rng.next() as u8).collect(),
    }
}

fn tag(version: u8, format: BitmapFormat, w: u16, h: u16, raw: &[u8]) -> DefineBitsLossless<'static> {
    DefineBitsLossless { version, id: 81, format, width: w, height: h, data: Cow::Owned(zlib_stored(raw)) }
}

#[test]
fn m97_box_rows_equal_downscale_to_fit() {
    let mut rng = Rng(0x9700_0001);
    let sizes = [(1025u32, 1u32), (1, 1025), (1025, 3), (2049, 5), (3000, 7), (203, 1100), (1100, 203), (1500, 1033), (5, 4100)];
    for &(w, h) in &sizes {
        let img: Vec<u8> = (0..w * h * 4).map(|_| rng.next() as u8).collect();
        let (want, ww, wh) = downscale_to_fit(&img, w, h);
        let (nw, nh, f) = m97_fit(w, h);
        assert_eq!((nw, nh), (ww, wh));
        let mut acc = vec![0u32; nw as usize * 4];
        let mut got = vec![0u8; (nw * nh * 4) as usize];
        for oy in 0..nh {
            let n = (h - oy * f).min(f);
            let src = &img[(oy * f * w * 4) as usize..((oy * f + n) * w * 4) as usize];
            m97_box_row(src, w, n, f, nw, &mut acc, &mut got[(oy * nw * 4) as usize..((oy + 1) * nw * 4) as usize]);
        }
        assert_eq!(got, want, "{w}x{h}");
    }
    assert_eq!(m97_fit(1024, 1024), (1024, 1024, 1));
    assert_eq!(m97_fit(203, 3688), (51, 922, 4)); // the M96 Super Smash Flash bitmap 81
}

/// The switch test turns m97b off for a moment: the backend tests hold this lock.
pub(super) static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn tex_bytes(h: &BitmapHandle) -> (u32, u32, Vec<u8>) {
    let g = as_gx_bitmap(h).unwrap();
    let t = g.tex.borrow();
    (t.w, t.h, t.buf.0.as_slice()[..texels::tiled_size(t.w, t.h)].to_vec())
}

#[test]
fn m97_streamed_downscale_equals_whole_image_path_and_rebuild() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng(0x9700_0002);
    let cases = [
        (2u8, BitmapFormat::ColorMap8 { num_colors: 255 }, 203u16, 2100u16),
        (1, BitmapFormat::ColorMap8 { num_colors: 30 }, 1301, 77),
        (2, BitmapFormat::Rgb32, 1027, 9),
        (1, BitmapFormat::Rgb15, 9, 2051),
        // over the 2 MiB CPU-backing budget (taken even with bitmap-backing, as on the Wii)
        (2, BitmapFormat::ColorMap8 { num_colors: 200 }, 203, 3688), // the M96 Super Smash Flash bitmap 81 size
        (2, BitmapFormat::Rgb32, 2100, 300),
        (1, BitmapFormat::Rgb15, 1100, 600),
    ];
    let mut taken = 0;
    for &(v, f, w, h) in &cases {
        let r = raw(&mut rng, v, f, w as usize, h as usize);
        let t = tag(v, f, w, h, &r);
        let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
        // M96 path: whole image, then register_bitmap (upload downscales)
        let old = be.register_bitmap(m92_decode_lossless(&t).unwrap()).unwrap();
        // M97 path: rows
        let mut rows = M95LosslessRows::new(t.version, t.format, t.width, t.height, &t.data[..]).unwrap();
        let d0 = m97b::snapshot();
        if be.backing_would_fit(w as u32, h as u32) {
            // bitmap-backing keeps a CPU copy of images up to 2 MiB: the whole-image path stays (M96 behaviour)
            assert!(be.wiiflash_register_rows(&mut rows).is_none(), "{w}x{h}: backing fits, rows path must decline");
            continue;
        }
        taken += 1;
        let new = be.wiiflash_register_rows(&mut rows).expect("taken").unwrap();
        assert_eq!(m97b::snapshot()[m97b::DIRECT].wrapping_sub(d0[m97b::DIRECT]), 1);
        let (a, b) = (tex_bytes(&old), tex_bytes(&new));
        assert_eq!((a.0, a.1), (b.0, b.1), "{w}x{h} size");
        assert!(a.2 == b.2, "{w}x{h} v{v} {f:?}: texture bytes differ");
        let gn = as_gx_bitmap(&new).unwrap();
        assert_eq!((gn.width, gn.height), (w as u32, h as u32));
        // eviction + rebuild from rows
        let tc = t.clone();
        be.wiiflash_set_bitmap_source(&new, Box::new(move || m92_decode_lossless(&tc).ok()));
        let tr = t.clone();
        be.wiiflash_set_bitmap_rows_source(&new, Box::new(move || {
            let d: Vec<u8> = tr.data.to_vec();
            M95LosslessRows::new(tr.version, tr.format, tr.width, tr.height, std::io::Cursor::new(d))
                .map(|r| Box::new(r) as Box<dyn ruffle_render::bitmap::WiiflashRows>)
        }));
        assert!(gn.m94.rows.borrow().is_some(), "downscaled texture got a row source");
        be.stats.frames += 10_000;
        let (n, _) = be.m94_reclaim(u64::MAX, 1);
        assert!(n >= 1 && gn.m94.evicted.get(), "evicted");
        let r0 = m97b::snapshot()[m97b::REBUILD];
        assert!(be.m94_bitmap_resident(&new));
        assert_eq!(m97b::snapshot()[m97b::REBUILD].wrapping_sub(r0), 1, "rebuilt from rows");
        assert!(tex_bytes(&new).2 == a.2, "{w}x{h}: rebuilt texture differs");
    }
    assert!(taken >= 3, "the over-budget cases always take the rows path");
}

#[test]
fn m97_switch_off_declines_large_rows() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng(0x9700_0003);
    let f = BitmapFormat::ColorMap8 { num_colors: 7 };
    let r = raw(&mut rng, 2, f, 1100, 5);
    let t = tag(2, f, 1100, 5, &r);
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    m97b::ON.store(false, Rlx);
    let mut rows = M95LosslessRows::new(t.version, t.format, t.width, t.height, &t.data[..]).unwrap();
    let declined = be.wiiflash_register_rows(&mut rows).is_none();
    m97b::ON.store(true, Rlx);
    assert!(declined, "switch off: whole-image path (M96)");
}

pub(super) fn random_gradient(rng: &mut Rng) -> ruffle_render::tessellator::Gradient {
    use ruffle_render::shape_utils::GradientType;
    let n = 1 + (rng.next() % 18) as usize; // up to 18 records (> 15 = only the first 15 used)
    let sorted = rng.next() % 4 != 0; // a quarter with non-sequential ratios
    let mut ratios: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
    if sorted {
        ratios.sort();
    }
    let records = ratios
        .into_iter()
        .map(|r| swf::GradientRecord { ratio: r, color: swf::Color { r: rng.next() as u8, g: rng.next() as u8, b: rng.next() as u8, a: rng.next() as u8 } })
        .collect();
    let gradient_type = match rng.next() % 3 {
        0 => GradientType::Linear,
        1 => GradientType::Radial,
        _ => GradientType::Focal,
    };
    let repeat_mode = match rng.next() % 3 {
        0 => swf::GradientSpread::Pad,
        1 => swf::GradientSpread::Repeat,
        _ => swf::GradientSpread::Reflect,
    };
    let interpolation = if rng.next() % 2 == 0 { swf::GradientInterpolation::Rgb } else { swf::GradientInterpolation::LinearRgb };
    let focal_point = swf::Fixed8::from_bits((rng.next() % 512) as i16 - 256);
    ruffle_render::tessellator::Gradient { gradient_type, repeat_mode, focal_point, interpolation, records }
}

/// Mission 97: the stop table built once gives exactly `gradient_color` at every t (each ratio, its neighbours in f32,
/// random t inside and outside [0, 1]), and whole bakes (linear 256x4, radial/focal 128x128 and domain bakes) are
/// byte-identical with the switch on and off.
#[test]
fn m97_gradient_stops_equal_per_texel_colour_and_bakes() {
    use crate::texels::{bake_gradient_over, gradient_color, GradStops, M97_GRAD_STOPS};
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng(0x9700_6a0d);
    let mut empty = random_gradient(&mut rng);
    empty.records.clear();
    assert_eq!(GradStops::new(&empty).color(0.5), gradient_color(&empty, 0.5));
    for case in 0..400 {
        let g = random_gradient(&mut rng);
        let st = GradStops::new(&g);
        let mut ts: Vec<f32> = vec![0.0, 1.0, -0.0, -1.0, 2.0, f32::MIN_POSITIVE];
        for r in &g.records {
            let t = r.ratio as f32 / 255.0;
            ts.extend([t, f32::from_bits(t.to_bits().wrapping_add(1)), f32::from_bits(t.to_bits().wrapping_sub(1)).max(0.0)]);
        }
        for _ in 0..200 {
            ts.push((rng.next() % 1_000_000) as f32 / 800_000.0 - 0.1);
        }
        for &t in &ts {
            assert_eq!(st.color(t), gradient_color(&g, t), "case {case} t {t}");
        }
        if case % 4 == 0 {
            let dom = [-((rng.next() % 3) as f32) * 0.7, 1.0 + (rng.next() % 3) as f32 * 0.6, -0.3, 1.4];
            M97_GRAD_STOPS.store(false, Rlx);
            let a = bake_gradient_over(&g, dom);
            M97_GRAD_STOPS.store(true, Rlx);
            let b = bake_gradient_over(&g, dom);
            let (a, b) = (a.unwrap(), b.unwrap());
            assert_eq!((a.1, a.0.wrap_s, a.0.wrap_t, a.0.approximate), (b.1, b.0.wrap_s, b.0.wrap_t, b.0.approximate));
            assert_eq!((a.0.image.w, a.0.image.h), (b.0.image.w, b.0.image.h));
            assert!(a.0.image.data.as_slice() == b.0.image.data.as_slice(), "case {case}: baked texels differ");
        }
    }
}

/// Mission 137 (A1): a character bitmap larger than MAX_TEX_DIM that fits the 2 MiB CPU-backing budget (the SM63 1.36
/// FATAL: character 9797, 1100x400 Lossless2) is taken by the rows path without a CPU copy; its texture bytes equal the
/// whole-image path's (which also keeps the 1.76 MB backing). Mutable (BitmapData) registration keeps the M96 rule.
/// The switch off restores the 1.36 decline. A deferred handle is allowed for it (A1) and refused with the switch off.
#[test]
fn m137_character_rows_without_backing_equal_whole_image_texture() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use ruffle_render::utils::WIIFLASH_M137_CHARBACK as CB;
    let mut rng = Rng(0x1370_0001);
    let cases = [
        (2u8, BitmapFormat::ColorMap8 { num_colors: 255 }, 1100u16, 400u16), // SM63 character 9797 size
        (2, BitmapFormat::Rgb32, 1025, 500),
        (1, BitmapFormat::Rgb15, 300, 1700),
        (1, BitmapFormat::ColorMap8 { num_colors: 7 }, 1300, 9),
    ];
    for &(v, f, w, h) in &cases {
        let r = raw(&mut rng, v, f, w as usize, h as usize);
        let t = tag(v, f, w, h, &r);
        let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
        assert!(be.backing_would_fit(w as u32, h as u32), "{w}x{h}: case must fit the backing budget");
        CB.store(true, std::sync::atomic::Ordering::Relaxed);
        // mutable registration: unchanged (declines, the caller keeps the whole image + backing)
        let mut rows = M95LosslessRows::new(t.version, t.format, t.width, t.height, &t.data[..]).unwrap();
        assert!(be.wiiflash_register_rows(&mut rows).is_none(), "{w}x{h}: BitmapData rows must still decline");
        // 1.36 path: whole image (keeps a backing), on its own backend (its backing fills most of the 2 MiB budget)
        let mut be_old = GxRenderBackend::new(SoftDevice::new(1, 1));
        let old = be_old.register_bitmap(m92_decode_lossless(&t).unwrap()).unwrap();
        assert_eq!(be_old.backing_live.load(Rlx), w as usize * h as usize * 4);
        let live_old = be.backing_live.load(Rlx);
        // M137 path: immutable rows, no backing (the backing would fit: 1.36 declined here)
        assert!(be.backing_would_fit(w as u32, h as u32));
        let c0 = ruffle_render::utils::m137_stats::CHAR_ROWS.load(Rlx);
        let mut rows = M95LosslessRows::new(t.version, t.format, t.width, t.height, &t.data[..]).unwrap();
        let new = be.wiiflash_register_rows_immutable(&mut rows).expect("taken").unwrap();
        assert_eq!(ruffle_render::utils::m137_stats::CHAR_ROWS.load(Rlx).wrapping_sub(c0), 1);
        let (a, b) = (tex_bytes(&old), tex_bytes(&new));
        assert_eq!((a.0, a.1), (b.0, b.1), "{w}x{h} size");
        assert!(a.2 == b.2, "{w}x{h} v{v} {f:?}: texture bytes differ");
        let gn = as_gx_bitmap(&new).unwrap();
        assert!(gn.backing.borrow().is_none());
        assert_eq!((gn.width, gn.height), (w as u32, h as u32));
        assert_eq!(be.backing_live.load(Rlx), live_old, "no new backing bytes");
        assert!(be.wiiflash_register_deferred(w as u32, h as u32).is_some(), "{w}x{h}: deferred allowed (A1)");
        // switch off: 1.36 behaviour
        CB.store(false, std::sync::atomic::Ordering::Relaxed);
        let mut rows = M95LosslessRows::new(t.version, t.format, t.width, t.height, &t.data[..]).unwrap();
        assert!(be.wiiflash_register_rows_immutable(&mut rows).is_none(), "{w}x{h}: switch off must decline");
        assert!(be.wiiflash_register_deferred(w as u32, h as u32).is_none(), "{w}x{h}: switch off: no deferred");
        CB.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
