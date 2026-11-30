//! Mission 106 tests (child of `backend`): the selective-tile decision (`m106_decide`): only images whose one M103 crop
//! would slide, keep growing, or fall back to the whole downscaled image switch to tiles; the decision has no counters.
use super::*;
use std::sync::atomic::Ordering::Relaxed as R;

fn lock() -> std::sync::MutexGuard<'static, ()> {
    super::m97_tests::LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
type B = GxRenderBackend<SoftDevice>;

#[test]
fn m106_tall_sheet_slide_switches_to_tiles() {
    let _l = lock();
    // Knuckles-like 203 x 3688 sheet: the crop holds the top frames, the next frame is 3000 rows down
    let (w, h) = (203, 3688);
    let want = [0, 0, 203, 256];
    let slides = m103s::C[m103s::CROP_SLIDE].load(R);
    assert_eq!(B::m106_decide(want, [0, 3000, 203, 120], w, h, 0), Some(0), "crop would slide: tiles");
    assert_eq!(m103s::C[m103s::CROP_SLIDE].load(R), slides, "deciding does not count an M103 slide");
    // inside the crop: keep the crop
    assert_eq!(B::m106_decide(want, [0, 16, 203, 120], w, h, 0), None);
}

#[test]
fn m106_growth_only_after_the_bound() {
    let _l = lock();
    // 730 x 1100 sheet: a footprint just right of the crop grows it (fits in 1024): crop kept until GROWS crops
    let (w, h) = (730, 1100);
    let want = [0, 0, 300, 300];
    let fp = [320, 0, 100, 100];
    for g in 0..m106t::GROWS - 1 {
        assert_eq!(B::m106_decide(want, fp, w, h, g), None, "grow {g}: keep the crop");
    }
    assert_eq!(B::m106_decide(want, fp, w, h, m106t::GROWS - 1), Some(1), "after the bound: tiles");
}

#[test]
fn m106_no_tiles_without_a_crop_or_for_whole_or_oversized_footprints() {
    let _l = lock();
    let (w, h) = (203, 3688);
    assert_eq!(B::m106_decide([0, 0, 0, 0], [0, 3000, 203, 120], w, h, 9), None, "no crop yet: M103 path");
    assert_eq!(B::m106_decide([0, 0, 203, 256], [0, 0, w, h], w, h, 9), None, "whole image drawn: not tiles");
    // a footprint taller than one texture can hold cannot be a tile
    assert_eq!(B::m106_decide([0, 0, 203, 256], [0, 1000, 203, 2000], w, h, 9), None);
}

#[test]
fn m106_small_image_whole_fallback_reason() {
    let _l = lock();
    // <= 1024 image: when the grown crop would exceed the whole-image share, M103 uses the whole image (reason 2)
    let (w, h) = (512, 512);
    let want = [0, 0, 128, 128];
    let fp = [300, 300, 200, 200];
    assert_eq!(B::m106_decide(want, fp, w, h, 0), Some(2));
}
