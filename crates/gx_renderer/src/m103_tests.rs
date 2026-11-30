//! Mission 103 tests (child of `backend`): crop footprint (texgen box, margin, 4x4 alignment, repeat fills, non-finite),
//! crop growth (padding, whole-image share, >1024 images: union / slide / whole), texgen rebase (same texel positions),
//! crop texture bytes = the same texels of the whole-image texture, bounded reused crop scratch, the obtainable-memory
//! gate (no attempt, no probe), the retry gate after a failure, and M103 off = M102 gates. The switches are global:
//! every test holds the M97 test lock.
use super::*;
use ruffle_render::utils::M95LosslessRows;
use std::sync::atomic::Ordering::Relaxed as R;
use swf::{BitmapFormat, DefineBitsLossless};

fn lock() -> std::sync::MutexGuard<'static, ()> {
    super::m97_tests::LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

type B = GxRenderBackend<SoftDevice>;

fn defaults() {
    m102s::ON.store(true, R);
    m102s::AGE_ON.store(true, R);
    m102s::AGE_FRAMES.store(m102s::DEFAULT_AGE_FRAMES, R);
    m102s::HEADROOM.store(m102s::DEFAULT_HEADROOM, R);
    m102s::DEMAND.store(0, R);
    m102s::AVAIL_KIB.store(u32::MAX, R);
    m102s::FLOOR_KIB.store(m102s::DEFAULT_FLOOR_KIB, R);
    m103s::ON.store(true, R);
    m103s::CULL_ON.store(true, R);
    m103s::SCRATCH_ON.store(true, R);
    m103s::CROP_ON.store(true, R);
    m103s::BIG_ON.store(true, R);
    crate::device::M99_SIM_FAIL.store(false, R);
}

#[test]
fn m103_footprint_box_margin_alignment_and_limits() {
    let _l = lock();
    defaults();
    // object 0..10 -> u 20..30 of 100, v 5..15 of 50; +-2 texels, 4-aligned, inside the image
    let tm = [0.01f32, 0.0, 0.2, 0.0, 0.02, 0.1];
    // (f32 texgen: u1 = 30.000001 rounds up, so the right edge lands on 36)
    assert_eq!(B::m103_footprint_box([0.0, 0.0, 10.0, 10.0], &tm, 100, 50, wrap::CLAMP), Some([16, 0, 20, 20]));
    // clamped fill reaching outside: clipped to the image; repeating fill reaching outside: whole image (None)
    let out = [0.01f32, 0.0, -0.1, 0.0, 0.02, 0.1];
    assert_eq!(B::m103_footprint_box([0.0, 0.0, 10.0, 10.0], &out, 100, 50, wrap::CLAMP), Some([0, 0, 4, 20]));
    assert_eq!(B::m103_footprint_box([0.0, 0.0, 10.0, 10.0], &out, 100, 50, wrap::REPEAT), None);
    // repeating fill inside the image: cropped like any other
    assert!(B::m103_footprint_box([0.0, 0.0, 10.0, 10.0], &tm, 100, 50, wrap::REPEAT).is_some());
    // non-finite or absurd texgen: None
    let nan = [f32::NAN, 0.0, 0.0, 0.0, 1.0, 0.0];
    assert_eq!(B::m103_footprint_box([0.0, 0.0, 10.0, 10.0], &nan, 100, 50, wrap::CLAMP), None);
    let huge = [1.0e9f32, 0.0, 0.0, 0.0, 1.0, 0.0];
    assert_eq!(B::m103_footprint_box([0.0, 0.0, 10.0, 10.0], &huge, 100, 50, wrap::CLAMP), None);
    // rotated texgen: the four transformed corners bound the footprint
    let rot = [0.0f32, 0.01, 0.5, -0.02, 0.0, 0.5];
    let f = B::m103_footprint_box([0.0, 0.0, 10.0, 10.0], &rot, 100, 50, wrap::CLAMP).unwrap();
    assert!(f[0] <= 48 && f[0] + f[2] >= 62 && f[1] <= 13 && f[1] + f[3] >= 27, "{f:?}");
}

#[test]
fn m103_next_want_growth_share_slide() {
    let _l = lock();
    defaults();
    // first draw: the footprint itself
    assert_eq!(B::m103_next_want([0; 4], [16, 0, 16, 20], 400, 300), [16, 0, 16, 20]);
    // growth: union + CROP_GROW_PAD (4-aligned start, clipped to the image)
    let g = B::m103_next_want([16, 0, 16, 20], [100, 40, 8, 8], 400, 300);
    assert_eq!(g, [0, 0, 140, 80]);
    // above CROP_MAX_SHARE of the image: the whole image
    assert_eq!(B::m103_next_want([0, 0, 90, 40], [96, 0, 4, 4], 100, 50), [0, 0, 100, 50]);
    // footprint unknown (whole) stays whole
    assert_eq!(B::m103_next_want([16, 0, 16, 20], [0, 0, 400, 300], 400, 300), [0, 0, 400, 300]);
    // > MAX_TEX_DIM image (Knuckles' 203 x 3688 sheet): union while it fits a GX texture, then slide, else whole
    let (w, h) = (203, 3688);
    let a = B::m103_next_want([0; 4], [0, 100, 60, 64], w, h);
    assert_eq!(a, [0, 100, 60, 64]);
    let b = B::m103_next_want(a, [60, 300, 60, 64], w, h);
    assert!(b[2] <= MAX_TEX_DIM && b[3] <= MAX_TEX_DIM && B::m103_contains(b, a) && B::m103_contains(b, [60, 300, 60, 64]));
    let s0 = m103s::snapshot()[m103s::CROP_SLIDE];
    let c = B::m103_next_want(b, [0, 3000, 60, 64], w, h);
    assert_eq!(c, [0, 3000, 60, 64], "union taller than MAX_TEX_DIM: slides to the new footprint");
    assert_eq!(m103s::snapshot()[m103s::CROP_SLIDE].wrapping_sub(s0), 1);
    assert_eq!(B::m103_next_want(c, [0, 0, 60, 2000], w, h), [0, 0, w, h], "footprint itself too tall: whole (M97 downscale)");
}

#[test]
fn m103_rebase_keeps_texel_positions() {
    let _l = lock();
    let mut s = 0x1031_0001u32;
    let mut f = || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        (s % 20001) as f64 / 10000.0 - 1.0
    };
    for _ in 0..2000 {
        let (w, h) = (1 + (f().abs() * 3000.0) as u32, 1 + (f().abs() * 3000.0) as u32);
        let tm = [f() as f32 / 50.0, f() as f32 / 50.0, f() as f32, f() as f32 / 50.0, f() as f32 / 50.0, f() as f32];
        let c = [((f().abs() * w as f64) as u32) / 4 * 4, ((f().abs() * h as f64) as u32) / 4 * 4, 1 + (f().abs() * 900.0) as u32, 1 + (f().abs() * 900.0) as u32];
        let r = B::m103_rebase(&tm, w, h, c);
        let (x, y) = (f() * 300.0, f() * 300.0);
        let s0 = (tm[0] as f64 * x + tm[1] as f64 * y + tm[2] as f64) * w as f64 - c[0] as f64;
        let t0 = (tm[3] as f64 * x + tm[4] as f64 * y + tm[5] as f64) * h as f64 - c[1] as f64;
        let s1 = (r[0] as f64 * x + r[1] as f64 * y + r[2] as f64) * c[2] as f64;
        let t1 = (r[3] as f64 * x + r[4] as f64 * y + r[5] as f64) * c[3] as f64;
        // f32 storage of the rebased matrix: a small fraction of a texel at these magnitudes
        let tol = 1.0e-4 * (1.0 + s0.abs().max(t0.abs()));
        assert!((s0 - s1).abs() <= tol && (t0 - t1).abs() <= tol, "{w}x{h} {c:?}: {s0} vs {s1}, {t0} vs {t1}");
    }
}

fn lossless(w: u16, h: u16, seed: u32) -> DefineBitsLossless<'static> {
    // version 2 (alpha), 32-bit ARGB, premultiplied-valid texels
    let mut s = seed | 1;
    let mut raw = Vec::with_capacity(w as usize * h as usize * 4);
    for _ in 0..w as usize * h as usize {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        let a = (s >> 24) as u8;
        raw.extend_from_slice(&[a, (s as u8).min(a), ((s >> 8) as u8).min(a), ((s >> 16) as u8).min(a)]);
    }
    DefineBitsLossless { version: 2, id: 1, format: BitmapFormat::Rgb32, width: w, height: h, data: std::borrow::Cow::Owned(super::m97_tests::zlib_stored(&raw)) }
}

fn rows(t: &DefineBitsLossless<'static>) -> M95LosslessRows<std::io::Cursor<Vec<u8>>> {
    M95LosslessRows::new(t.version, t.format, t.width, t.height, std::io::Cursor::new(t.data.to_vec())).unwrap()
}

#[test]
fn m103_crop_texels_equal_whole_texture_and_scratch_is_bounded() {
    let _l = lock();
    defaults();
    let mut be = B::new(SoftDevice::new(1, 1));
    let mut seed = 7;
    for (w, h) in [(37u16, 29u16), (300, 200), (1000, 41), (64, 1000)] {
        seed += 1;
        let t = lossless(w, h, seed);
        let whole = be.m95_tex_from_rows(&mut rows(&t), false).ok().expect("whole");
        let (w, h) = (w as u32, h as u32);
        for c in [[0, 0, w.min(8), h.min(8)], [4, 4, (w - 4).min(21), (h - 4).min(13)], [w / 4 * 4 / 2 / 4 * 4, h / 2 / 4 * 4, w - w / 4 * 4 / 2 / 4 * 4, h - h / 2 / 4 * 4]] {
            let crop = be.m103_tex_crop_from_rows(&mut rows(&t), c).ok().expect("crop");
            assert_eq!((crop.w, crop.h), (c[2], c[3]));
            let (cb, wb) = (crop.buf.0.as_slice(), whole.buf.0.as_slice());
            for y in 0..c[3] {
                for x in 0..c[2] {
                    assert_eq!(texels::tiled_texel(cb, c[2], x, y), texels::tiled_texel(wb, w, c[0] + x, c[1] + y), "{w}x{h} {c:?} at {x},{y}");
                }
            }
            // scratch kept, bounded by 2 x 16 rows x MAX_TEX_DIM x 4 B
            let (a, b) = (&be.m103_band.0, &be.m103_band.1);
            assert!(a.capacity() <= 16 * MAX_TEX_DIM as usize * 4 && b.capacity() <= 16 * MAX_TEX_DIM as usize * 4);
            assert!(a.capacity() >= w as usize * 16, "full-row band kept for reuse");
        }
    }
    // a misaligned or out-of-image crop is declined (caller falls back), never built
    let t = lossless(40, 40, 3);
    assert!(matches!(be.m103_tex_crop_from_rows(&mut rows(&t), [2, 0, 8, 8]), Err(None)));
    assert!(matches!(be.m103_tex_crop_from_rows(&mut rows(&t), [36, 0, 8, 8]), Err(None)));
    // scratch off: nothing kept
    m103s::SCRATCH_ON.store(false, R);
    be.m103_band = (Vec::new(), Vec::new());
    let _ = be.m103_tex_crop_from_rows(&mut rows(&t), [0, 0, 8, 8]);
    assert_eq!(be.m103_band.0.capacity() + be.m103_band.1.capacity(), 0);
    m103s::SCRATCH_ON.store(true, R);
}

fn img(w: u32, h: u32, seed: u32) -> ruffle_render::bitmap::Bitmap<'static> {
    let mut s = seed | 1;
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..w * h {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        let a = (s >> 24) as u8;
        v.extend_from_slice(&[(s as u8).min(a), ((s >> 8) as u8).min(a), ((s >> 16) as u8).min(a), a]);
    }
    ruffle_render::bitmap::Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgba, v)
}

fn reg(be: &mut B, w: u32, h: u32, seed: u32) -> BitmapHandle {
    let hnd = be.register_bitmap(img(w, h, seed)).unwrap();
    be.wiiflash_set_bitmap_source(&hnd, Box::new(move || Some(img(w, h, seed))));
    hnd
}

#[test]
fn m103_gates_no_attempt_without_obtainable_memory_and_after_a_failure() {
    let _l = lock();
    defaults();
    let mut be = B::new(SoftDevice::new(1, 1));
    let a = reg(&mut be, 256, 256, 30);
    be.stats.frames = 1000;
    as_gx_bitmap(&a).unwrap().m94.last.set(0);
    let cap = as_gx_bitmap(&a).unwrap().tex.borrow().buf.0.capacity() as u64;
    be.m94_reclaim(cap, 2);
    assert!(as_gx_bitmap(&a).unwrap().m94.evicted.get());
    // obtainable memory reading below the texture: refused before any attempt (no probe, no decode)
    m102s::AVAIL_KIB.store(16, R);
    m103s::AVAIL_FREED_BASE.store(crate::device::M99_FREED_KIB.load(R), R);
    let c0 = m103s::snapshot();
    assert!(!be.m94_bitmap_resident(&a));
    let c1 = m103s::snapshot();
    assert_eq!(c1[m103s::GATE_AVAIL].wrapping_sub(c0[m103s::GATE_AVAIL]), 1);
    assert_eq!(c1[m103s::ATTEMPTS].wrapping_sub(c0[m103s::ATTEMPTS]), 0, "no attempt");
    // retry gate: nothing freed, reading unchanged, inside RETRY_MAX_FRAMES: skipped without an attempt
    m102s::AVAIL_KIB.store(u32::MAX, R);
    be.stats.frames += 100;
    assert!(!be.m94_bitmap_resident(&a));
    let c2 = m103s::snapshot();
    assert_eq!(c2[m103s::GATE_RETRY].wrapping_sub(c1[m103s::GATE_RETRY]), 1);
    assert_eq!(c2[m103s::ATTEMPTS].wrapping_sub(c1[m103s::ATTEMPTS]), 0);
    // the reading now fits texture + headroom: tried and built
    m102s::AVAIL_KIB.store(64 * 1024, R);
    assert!(be.m94_bitmap_resident(&a));
    assert!(!as_gx_bitmap(&a).unwrap().m94.evicted.get());
    // after RETRY_MAX_FRAMES a retry happens even without a better reading
    m102s::AVAIL_KIB.store(u32::MAX, R);
    defaults();
}

#[test]
fn m103_off_keeps_m102_gates() {
    let _l = lock();
    defaults();
    m103s::ON.store(false, R);
    let mut be = B::new(SoftDevice::new(1, 1));
    let a = reg(&mut be, 64, 64, 31);
    be.stats.frames = 1000;
    as_gx_bitmap(&a).unwrap().m94.last.set(0);
    be.m94_reclaim(u64::MAX, 2);
    m102s::AVAIL_KIB.store(1, R);
    let c0 = m103s::snapshot();
    let _ = be.m94_bitmap_resident(&a);
    let c1 = m103s::snapshot();
    defaults();
    assert_eq!(c1[m103s::GATE_AVAIL], c0[m103s::GATE_AVAIL], "M103 off: no M103 gate (M102 behaviour)");
}

#[test]
fn m103_widened_critical_floor_releases_idle_never_rebuilt_textures() {
    let _l = lock();
    defaults();
    let mut be = B::new(SoftDevice::new(1, 1));
    let first = reg(&mut be, 128, 128, 40); // never rebuilt: M102's critical pass keeps it
    be.stats.frames = 500;
    as_gx_bitmap(&first).unwrap().m94.last.set(400);
    m103s::ON.store(false, R);
    assert_eq!(be.m102_critical_pass(u64::MAX).0, 0, "M103 off: only rebuilt textures are released");
    assert!(!as_gx_bitmap(&first).unwrap().m94.evicted.get());
    m103s::ON.store(true, R);
    let w0 = m103s::snapshot()[m103s::WIDE_EVICT];
    assert_eq!(be.m102_critical_pass(u64::MAX).0, 1, "M103: any idle texture with a rebuild source");
    assert!(as_gx_bitmap(&first).unwrap().m94.evicted.get());
    assert_eq!(m103s::snapshot()[m103s::WIDE_EVICT].wrapping_sub(w0), 1);
    // and it comes back exactly (rebuild from its source)
    assert!(be.m94_bitmap_resident(&first));
    defaults();
}
