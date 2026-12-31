//! Mission 136 tests (child of `backend`): A1 direct tiled gradient bakes give exactly the texture bytes of the linear
//! RGBA image + tiling path (M134 algorithm, now fallible), for random gradients (linear / radial / focal, pad / repeat /
//! reflect, RGB and linear-RGB, 1..18 records, transparent stops) over random domains (including texture sizes that are
//! not multiples of 4, so the padding texels are compared too); `gradient_meta` matches what a bake returns; a refused
//! texture allocation fails the bake (None) on both paths instead of aborting.
use super::m97_tests::{random_gradient, Rng, LOCK};
use crate::texels::{bake_gradient_over, gradient_meta, put_tiled, tile_rgba8, tiled_size, M136_GRAD_DIRECT};
use std::sync::atomic::Ordering::Relaxed as Rlx;

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        M136_GRAD_DIRECT.store(true, Rlx);
        crate::device::M99_SIM_FAIL.store(false, Rlx);
        crate::device::M99_IN_REBUILD.store(false, Rlx);
    }
}

#[test]
fn m136_put_tiled_equals_tile_rgba8() {
    let mut rng = Rng(0x1360_0001);
    for (w, h) in [(1, 1), (3, 5), (4, 4), (7, 9), (128, 128), (166, 166), (256, 4), (37, 13)] {
        let img: Vec<u8> = (0..w * h * 4).map(|_| rng.next() as u8).collect();
        let mut want = vec![0u8; tiled_size(w, h)];
        tile_rgba8(&img, w, h, w as usize * 4, &mut want);
        let mut got = vec![0u8; tiled_size(w, h)];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                put_tiled(&mut got, w, x, y, &[img[i], img[i + 1], img[i + 2], img[i + 3]]);
            }
        }
        assert!(want == got, "{w}x{h}");
    }
}

#[test]
fn m136_direct_bake_equals_linear_image_bake() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _r = Restore;
    let mut rng = Rng(0x1360_5eed);
    let mut odd = 0;
    for case in 0..700 {
        let mut g = random_gradient(&mut rng);
        match case % 5 {
            0 => g.gradient_type = ruffle_render::shape_utils::GradientType::Radial,
            1 => g.gradient_type = ruffle_render::shape_utils::GradientType::Focal,
            _ => {}
        }
        // spans 0.4 .. 2.6 (dims 128 .. 256, many not multiples of 4) and the unit square
        let dom = if case % 7 == 0 {
            [0.0, 1.0, 0.0, 1.0]
        } else {
            let u0 = -((rng.next() % 100) as f32) / 50.0;
            let v0 = -((rng.next() % 100) as f32) / 60.0;
            [u0, u0 + 0.4 + (rng.next() % 220) as f32 / 100.0, v0, v0 + 0.4 + (rng.next() % 220) as f32 / 100.0]
        };
        M136_GRAD_DIRECT.store(false, Rlx);
        let a = bake_gradient_over(&g, dom).expect("linear-image bake");
        M136_GRAD_DIRECT.store(true, Rlx);
        let b = bake_gradient_over(&g, dom).expect("direct bake");
        assert_eq!((a.1, a.0.wrap_s, a.0.wrap_t, a.0.approximate), (b.1, b.0.wrap_s, b.0.wrap_t, b.0.approximate));
        assert_eq!((a.0.image.w, a.0.image.h), (b.0.image.w, b.0.image.h));
        assert!(a.0.image.data.as_slice() == b.0.image.data.as_slice(), "case {case}: texels differ");
        let m = gradient_meta(&g, dom);
        assert_eq!(m, (b.1, b.0.image.w, b.0.image.h, b.0.wrap_s, b.0.wrap_t, b.0.approximate), "case {case}: meta");
        if b.0.image.w % 4 != 0 {
            odd += 1;
        }
    }
    assert!(odd >= 20, "sizes not a multiple of 4 tested {odd} times");
}

#[test]
fn m136_refused_texture_fails_the_bake_on_both_paths() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _r = Restore;
    let mut rng = Rng(0x1360_0bad);
    let mut g = random_gradient(&mut rng);
    g.gradient_type = ruffle_render::shape_utils::GradientType::Radial;
    crate::device::M99_SIM_FAIL.store(true, Rlx);
    crate::device::M99_IN_REBUILD.store(true, Rlx);
    for direct in [true, false] {
        M136_GRAD_DIRECT.store(direct, Rlx);
        // 128x128 RGBA8 = 64 KiB texture: refused by the simulated allocator
        assert!(bake_gradient_over(&g, [0.0, 1.0, 0.0, 1.0]).is_none(), "direct {direct}");
    }
}

/// Mission 136 (C1/A4): the hot rule: never back (gap 0) = cold; idle < 2 x gap = hot; switch off = always cold.
#[test]
fn m136_hot_rule() {
    use crate::backend::m136c;
    use std::sync::atomic::Ordering::Relaxed;
    let was = m136c::ON.load(Relaxed);
    m136c::ON.store(true, Relaxed);
    assert!(!m136c::hot(0, 0));
    assert!(m136c::hot(10, 0));
    assert!(m136c::hot(10, 19));
    assert!(!m136c::hot(10, 20));
    assert!(!m136c::hot(1, 2));
    m136c::ON.store(false, Relaxed);
    assert!(!m136c::hot(10, 0));
    m136c::ON.store(was, Relaxed);
    // the hot key sorts after any real frame number (frames stay far below 2^48)
    assert!(m136c::HOT_KEY > 60 * 60 * 24 * 365 * 100);
}
