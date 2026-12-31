//! Mission 136 (§9): controlled reproduction of the Super Mario 63 gradient allocation failure class on the PC Wii memory
//! model (src/wiimodel.rs: newlib dlmalloc over MEM1 then MEM2, GX DMA region at MEM2's top, the same dmaregion.rs code
//! and overflow tiers as the Wii). Compiled only into the separate `region-tests` binary and run ALONE in its own process
//! (`tools/run_tests_m136.py TAG --m136fixture`): it installs the model as the process's allocator.
//!
//! Synthetic fragmentation (differs from the physical Wii heap: regular 48 KiB holes kept apart by 64-byte keepers, not
//! the ~20,000 mixed pieces of export 19), then for each condition:
//!   Y "no 64 KiB anywhere": newlib's largest free < 64 KiB, the region cannot grow.
//!      M134: the 65,536-byte align-1 zeroed request (texels.rs:744 vec![0u8; ..]) is refused by every tier ->
//!      handle_alloc_error = the physical FATAL. M136: the bake returns None (draw skipped, retried later), no abort.
//!   X "one 64 KiB gap in the region only": M134 order (linear image first) puts the image in the gap and the texture is
//!      refused -> gradient missing. M136 direct bake: the texture takes the gap -> exact gradient drawn.
#![cfg(all(test, feature = "region-tests"))]
use crate::{dmaregion, wiimodel};
use std::alloc::Layout;

fn radial() -> ruffle_render::tessellator::Gradient {
    use swf::{Color, GradientRecord};
    ruffle_render::tessellator::Gradient {
        gradient_type: ruffle_render::shape_utils::GradientType::Radial,
        repeat_mode: swf::GradientSpread::Pad,
        focal_point: swf::Fixed8::from_bits(0),
        interpolation: swf::GradientInterpolation::Rgb,
        records: vec![
            GradientRecord { ratio: 0, color: Color { r: 255, g: 240, b: 120, a: 255 } },
            GradientRecord { ratio: 160, color: Color { r: 250, g: 140, b: 20, a: 200 } },
            GradientRecord { ratio: 255, color: Color { r: 120, g: 30, b: 0, a: 0 } },
        ],
    }
}

struct Log(Vec<String>);
impl Log {
    fn push(&mut self, l: String) {
        println!("M136 FIXTURE | {l}");
        self.0.push(l);
    }
    fn last(&self) -> Option<&String> {
        self.0.last()
    }
}
impl std::fmt::Debug for Log {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} lines", self.0.len())
    }
}

fn state(tag: &str) -> String {
    format!("{tag}: newlib free {} KiB, largest free {} KiB | {} | {}", wiimodel::newlib_free() >> 10, wiimodel::largest_free() >> 10,
        wiimodel::line(), dmaregion::report_line())
}

#[test]
fn m136_fixture_gradient_rebake_under_fragmentation() {
    use wiiflash_gx::texels::{bake_gradient_over, M136_GRAD_DIRECT};
    use std::sync::atomic::Ordering::Relaxed;
    let unit = [0.0, 1.0, 0.0, 1.0];
    // reference texels (PC allocator, before the model)
    M136_GRAD_DIRECT.store(true, Relaxed);
    let reference: Vec<u8> = bake_gradient_over(&radial(), unit).unwrap().0.image.data.as_slice().to_vec();
    let mut log = Log(Vec::with_capacity(64));
    // every bookkeeping vector is allocated BEFORE the model is installed (the model is exhausted on purpose below)
    let mut blocks: Vec<*mut u8> = Vec::with_capacity(512);
    let mut keepers: Vec<*mut u8> = Vec::with_capacity(512);
    let mut fill: Vec<(*mut u8, usize)> = Vec::with_capacity(8192);
    assert!(wiimodel::install(wiimodel::Config { mem1_kib: 2048, mem2_kib: 4096, pin1_kib: 0, stacks_kib: 0 }));
    wiimodel::install_region();
    let l32 = |n: usize| Layout::from_size_align(n, 32).unwrap();
    // a 64 KiB region block made now, while the region can still grow (freed later for condition X)
    // three 64 KiB region blocks (top, middle, bottom) made while the region can still grow; the middle one is freed for
    // condition X (an interior gap: a block freed at the region's low end would go back to the arena instead)
    let (top, gap, bottom) = unsafe { (dmaregion::alloc(l32(64 << 10), false), dmaregion::alloc(l32(64 << 10), false), dmaregion::alloc(l32(64 << 10), false)) };
    assert!(dmaregion::owns(top) && dmaregion::owns(gap) && dmaregion::owns(bottom));
    // fragment newlib directly (no overflow tiers): 48 KiB blocks until refused (contiguous: MEM1's free remainder, then
    // MEM2's top), then 4 KiB and 256 B pieces until refused (nothing large left anywhere), then every other 48 KiB block
    // freed: holes of exactly 48 KiB between blocks still in use.
    let lb = Layout::from_size_align(48 << 10, 8).unwrap();
    loop {
        let b = unsafe { wiimodel::alloc(lb, false) };
        if b.is_null() {
            break;
        }
        blocks.push(b);
        assert!(blocks.len() < 500);
    }
    for sz in [4usize << 10, 256] {
        let l = Layout::from_size_align(sz, 8).unwrap();
        loop {
            let p = unsafe { wiimodel::alloc(l, false) };
            if p.is_null() {
                break;
            }
            fill.push((p, sz));
            assert!(fill.len() < 8000);
        }
    }
    let mut holes = 0;
    for (i, &b) in blocks.iter().enumerate() {
        if i % 2 == 0 {
            unsafe { wiimodel::dealloc(b, lb) };
            holes += 1;
        } else {
            keepers.push(b);
        }
    }
    log.push(state(&format!("fragmented ({holes} holes of 48 KiB between {} blocks in use, {} small pieces)", keepers.len(), fill.len())));
    assert!(wiimodel::largest_free() < 64 << 10, "{}", log.last().unwrap());
    assert!(wiimodel::newlib_free() >= (holes * 40) << 10, "{}", log.last().unwrap());

    // ---- condition Y: no 64 KiB anywhere (the region's 64 KiB block is still in use)
    let m134 = Layout::from_size_align(65_536, 1).unwrap();
    let p = unsafe { std::alloc::alloc_zeroed(m134) };
    log.push(format!("Y: M134 linear-image request 65,536 B align 1 zeroed -> {} (at {:x}; model owns {}, region owns {})", if p.is_null() { "REFUSED (M134: handle_alloc_error = FATAL)" } else { "granted" },
        p as usize, wiimodel::owns(p), dmaregion::owns(p)));
    log.push(state("Y after the request"));
    assert!(p.is_null(), "{log:?}");
    for direct in [true, false] {
        M136_GRAD_DIRECT.store(direct, Relaxed);
        let b = bake_gradient_over(&radial(), unit);
        log.push(format!("Y: M136 bake (direct {direct}) -> {}", if b.is_some() { "baked" } else { "None (draw skipped, retried later; no abort)" }));
        assert!(b.is_none());
    }

    // ---- condition X: one 64 KiB gap, in the region only
    unsafe { dmaregion::dealloc(gap, l32(64 << 10)) };
    log.push(state("X: interior region gap of 64 KiB freed"));
    // M134 order: the linear image first (it takes the gap through the large overflow tier), then the texture
    let img = unsafe { std::alloc::alloc_zeroed(m134) };
    let tex_after = wiiflash_gx::device::AlignedBuf::new(65_536);
    log.push(format!("X: image at {:x} (region {}) texture at {:x} (region {}); gap {:x} top {:x} bottom {:x}", img as usize, dmaregion::owns(img),
        tex_after.as_ref().map_or(0, |t| t.as_ptr() as usize), tex_after.as_ref().is_some_and(|t| dmaregion::owns(t.as_ptr() as *mut u8)), gap as usize, top as usize, bottom as usize));
    log.push(state("X: after image + texture"));
    log.push(format!("X: M134 order: image {} then texture {}", if img.is_null() { "refused" } else { "granted (region gap)" },
        if tex_after.is_some() { "granted" } else { "REFUSED (gradient missing)" }));
    assert!(!img.is_null() && tex_after.is_none(), "{log:?}");
    unsafe { std::alloc::dealloc(img, m134) };
    // M136 switch off (linear image, fallible): same order, so the gradient is missing but nothing aborts
    M136_GRAD_DIRECT.store(false, Relaxed);
    assert!(bake_gradient_over(&radial(), unit).is_none());
    log.push("X: M136 switch off (fallible linear image) -> None".into());
    // M136 direct: the texture takes the gap; texels exactly the reference
    M136_GRAD_DIRECT.store(true, Relaxed);
    let b = bake_gradient_over(&radial(), unit);
    if b.is_none() {
        log.push(state("X: direct bake refused"));
    }
    let b = b.expect("direct bake in the 64 KiB gap");
    assert!(b.0.image.data.as_slice() == &reference[..]);
    log.push("X: M136 direct bake -> baked, texels identical to the unfragmented reference".into());
    drop(b);
    // repeated reconstruction in the same gap (evict + rebake x20)
    for _ in 0..20 {
        let b = bake_gradient_over(&radial(), unit).expect("rebake");
        assert!(b.0.image.data.as_slice() == &reference[..]);
    }
    log.push(state("X: 20 further rebakes exact; after"));
}
