//! Mission 98 tests (child of `backend`): the octant bake of plain radial gradients gives exactly the texels of the
//! full M97 loop (every texel evaluated), for random gradients (1..18 records, sorted and unsorted ratios, RGB and
//! linear-RGB, transparent stops) and for pad / repeat / reflect, focal and linear gradients (which keep the M97 path).
use super::m97_tests::{random_gradient, Rng, LOCK};
use crate::texels::{bake_gradient, bake_gradient_over, M156_GRAD, M156_GRAD_BAKES, M98_GRAD_SYMMETRY, M98_GRAD_SYM_BAKES};
use std::sync::atomic::Ordering::Relaxed as Rlx;

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        M98_GRAD_SYMMETRY.store(true, Rlx);
        M156_GRAD.store(true, Rlx);
    }
}

#[test]
fn m98_octant_bake_equals_full_bake() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _r = Restore;
    let mut rng = Rng(0x9800_5eed);
    M156_GRAD.store(false, Rlx); // (Mission 156 bakes the same cases another way: the test below)
    let mut octant = 0u32;
    for case in 0..600 {
        let mut g = random_gradient(&mut rng);
        if case % 2 == 0 {
            // half of the cases forced to the octant path's inputs
            g.gradient_type = ruffle_render::shape_utils::GradientType::Radial;
            g.repeat_mode = swf::GradientSpread::Pad;
        }
        let dom = [-((rng.next() % 3) as f32) * 0.7, 1.0 + (rng.next() % 3) as f32 * 0.6, -0.3, 1.4];
        for which in 0..2 {
            M98_GRAD_SYMMETRY.store(false, Rlx);
            let a = if which == 0 { bake_gradient(&g).map(|b| (b, [0.0; 4])) } else { bake_gradient_over(&g, dom) };
            M98_GRAD_SYMMETRY.store(true, Rlx);
            let before = M98_GRAD_SYM_BAKES.load(Rlx);
            let b = if which == 0 { bake_gradient(&g).map(|b| (b, [0.0; 4])) } else { bake_gradient_over(&g, dom) };
            octant += M98_GRAD_SYM_BAKES.load(Rlx).wrapping_sub(before);
            let (a, b) = (a.unwrap(), b.unwrap());
            assert_eq!((a.1, a.0.wrap_s, a.0.wrap_t, a.0.approximate), (b.1, b.0.wrap_s, b.0.wrap_t, b.0.approximate));
            assert_eq!((a.0.image.w, a.0.image.h), (b.0.image.w, b.0.image.h));
            assert!(a.0.image.data.as_slice() == b.0.image.data.as_slice(), "case {case} {which}: baked texels differ");
        }
    }
    assert!(octant >= 300, "octant path used {octant} times");
}

/// Mission 156 (I1): bakes from the table of distances, and linear ones with the walked stops, give exactly the bytes of
/// the full loop (M97, itself equal to `gradient_color` per texel).
#[test]
fn m156_radial_grid_equals_m98() {
    use ruffle_render::shape_utils::GradientType;
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _r = Restore;
    let mut rng = Rng(0x1560_5eed);
    let before = M156_GRAD_BAKES.load(Rlx);
    for case in 0..900 {
        let mut g = random_gradient(&mut rng);
        g.gradient_type = if case % 3 == 0 { GradientType::Linear } else { GradientType::Radial };
        if case % 4 == 0 {
            // equal neighbouring ratios and few stops
            g.records.truncate(3);
            let first = g.records[0].ratio;
            g.records.last_mut().unwrap().ratio = first;
        }
        M156_GRAD.store(false, Rlx);
        M98_GRAD_SYMMETRY.store(false, Rlx);
        let a = bake_gradient(&g).unwrap();
        M156_GRAD.store(true, Rlx);
        M98_GRAD_SYMMETRY.store(true, Rlx);
        let b = bake_gradient(&g).unwrap();
        assert_eq!((a.wrap_s, a.wrap_t, a.approximate, a.image.w, a.image.h), (b.wrap_s, b.wrap_t, b.approximate, b.image.w, b.image.h));
        assert!(a.image.data.as_slice() == b.image.data.as_slice(), "case {case}: baked texels differ");
    }
    assert_eq!(M156_GRAD_BAKES.load(Rlx).wrapping_sub(before), 600, "every radial case used the table");
}
