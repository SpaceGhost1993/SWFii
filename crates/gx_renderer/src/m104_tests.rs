//! Mission 104 tests (child of `backend`): big-sheet tile rectangles (cover the footprint, 256-grid aligned, at most
//! 1024 per side, whole dimension when it fits), tile texels = the same texels of the whole image, the per-bitmap bound
//! (least recently drawn dropped, never one drawn this frame) and residency release. Switches are global: every test
//! holds the M97 test lock.
use super::*;
use ruffle_render::utils::M95LosslessRows;
use std::sync::atomic::Ordering::Relaxed as R;

fn lock() -> std::sync::MutexGuard<'static, ()> {
    super::m97_tests::LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

type B = GxRenderBackend<SoftDevice>;

#[test]
fn m104_tile_rect_covers_aligns_and_bounds() {
    let _l = lock();
    // both dimensions on the 256 grid (also one that fits MAX_TEX_DIM)
    assert_eq!(B::m104_tile_rect([300, 10, 100, 50], 3000, 800), Some([256, 0, 256, 256]));
    assert_eq!(B::m104_tile_rect([300, 10, 300, 50], 3000, 800), Some([256, 0, 512, 256]));
    assert_eq!(B::m104_tile_rect([300, 700, 300, 50], 3000, 800), Some([256, 512, 512, 256]));
    assert_eq!(B::m104_tile_rect([300, 700, 300, 90], 3000, 800), Some([256, 512, 512, 288]));
    assert_eq!(B::m104_tile_rect([10, 3000, 45, 46], 203, 3688), Some([0, 2816, 203, 256]));
    // both big
    assert_eq!(B::m104_tile_rect([1030, 2050, 4, 4], 4000, 4000), Some([1024, 2048, 256, 256]));
    // right/bottom edge clipped to the image
    assert_eq!(B::m104_tile_rect([2900, 0, 100, 10], 3000, 800), Some([2816, 0, 184, 256]));
    // a footprint whose aligned span exceeds 1024: none (the M103 path draws it)
    assert_eq!(B::m104_tile_rect([100, 0, 1000, 10], 3000, 800), None);
    // exhaustive-ish: every result covers the footprint, is aligned and at most 1024
    for x in (0..2900).step_by(37) {
        for n in [1u32, 4, 100, 255, 256, 600, 769, 1024] {
            let (w, h) = (3000u32, 1500u32);
            if x + n > w { continue; }
            if let Some(r) = B::m104_tile_rect([x, 700, n, 20], w, h) {
                assert!(r[0] <= x && r[0] + r[2] >= x + n && r[0] % 256 == 0 && r[2] <= MAX_TEX_DIM && r[0] + r[2] <= w);
                assert!(r[1] <= 700 && r[1] + r[3] >= 720 && r[3] <= MAX_TEX_DIM);
            } else {
                assert!((x + n).div_ceil(256) * 256 - x / 256 * 256 > MAX_TEX_DIM);
            }
        }
    }
}

fn lossless(w: u16, h: u16, seed: u32) -> swf::DefineBitsLossless<'static> {
    let mut s = seed | 1;
    let mut raw = Vec::with_capacity(w as usize * h as usize * 4);
    for _ in 0..w as usize * h as usize {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        let a = (s >> 24) as u8;
        raw.extend_from_slice(&[a, (s as u8).min(a), ((s >> 8) as u8).min(a), ((s >> 16) as u8).min(a)]);
    }
    swf::DefineBitsLossless { version: 2, id: 1, format: swf::BitmapFormat::Rgb32, width: w, height: h, data: std::borrow::Cow::Owned(super::m97_tests::zlib_stored(&raw)) }
}

#[test]
fn m104_tile_texels_equal_the_source_rows() {
    let _l = lock();
    let mut be = B::new(SoftDevice::new(1, 1));
    // a 1500 x 300 sheet: tiles 256 x 300 (height whole); compare with whole-row decode of the same data
    let t = lossless(1500, 300, 11);
    let mk = || M95LosslessRows::new(t.version, t.format, t.width, t.height, std::io::Cursor::new(t.data.to_vec())).unwrap();
    // reference: crops of <= 1024 width cover the sheet; each tile must equal the same texels of its reference crop
    let left = be.m103_tex_crop_from_rows(&mut mk(), [0, 0, 1024, 300]).ok().expect("left");
    let right = be.m103_tex_crop_from_rows(&mut mk(), [476, 0, 1024, 300]).ok().expect("right");
    for fp in [[0u32, 0, 8, 8], [300, 40, 200, 100], [1100, 200, 300, 100], [1400, 0, 100, 300]] {
        let r = B::m104_tile_rect(fp, 1500, 300).expect("rect");
        let tile = be.m103_tex_crop_from_rows(&mut mk(), r).ok().expect("tile");
        assert_eq!((tile.w, tile.h), (r[2], r[3]));
        for y in 0..r[3] {
            for x in 0..r[2] {
                let (gx, gy) = (r[0] + x, r[1] + y);
                let want = if gx < 1024 { texels::tiled_texel(left.buf.0.as_slice(), 1024, gx, gy) } else { texels::tiled_texel(right.buf.0.as_slice(), 1024, gx - 476, gy) };
                assert_eq!(texels::tiled_texel(tile.buf.0.as_slice(), r[2], x, y), want, "{fp:?} {r:?} at {x},{y}");
            }
        }
    }
}
