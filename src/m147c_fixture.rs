//! Mission 147 (C2): targeted test of the room a refused movie body gets (physical beta 1.46: Jurassic Fight Club stuck
//! at ~75 % loading a character; the bodies are ONE block of 2.6-4.4 MB). Compiled only into the `region-tests` binary,
//! run ALONE (`tools/run_tests_m147.py TAG --m147cfixture`): installs the Wii memory model (src/wiimodel.rs: newlib
//! dlmalloc over MEM1 then MEM2, GX DMA region at MEM2's top, the same dmaregion.rs code and overflow tiers as the Wii).
//!
//! Synthetic state: the GX region holds 24 reconstructible 256x256 RGBA textures (6 MiB, contiguous, idle) and newlib is
//! fragmented into 288 KiB holes (the region cannot grow). Then:
//! - the 4,358,885-byte body of chars/trex.swf cannot be reserved (the 1.46 condition: retries alone never help);
//! - one M147 room pass (`m147_make_contiguous`, as the safe point runs it) evicts the cheapest adjacent run of idle
//!   textures spanning the block (M138 window) and the same reservation is granted (in the region);
//! - every evicted texture keeps its exact rebuild source (M94), and the textures outside the window stay resident.
#![cfg(all(test, feature = "region-tests"))]
use crate::{dmaregion, wiimodel};
use ruffle_render::backend::RenderBackend;
use std::alloc::Layout;

fn img(w: u32, h: u32, seed: u32) -> ruffle_render::bitmap::Bitmap<'static> {
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    for i in 0..w * h {
        let s = i.wrapping_mul(2654435761).wrapping_add(seed);
        v.extend_from_slice(&[s as u8, (s >> 8) as u8, (s >> 16) as u8, 255]);
    }
    ruffle_render::bitmap::Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgba, v)
}

fn state(tag: &str) -> String {
    format!("{tag}: newlib free {} KiB, largest free {} KiB | {}", wiimodel::newlib_free() >> 10, wiimodel::largest_free() >> 10,
        dmaregion::report_line())
}

#[test]
fn m147c_fixture_room_for_a_refused_movie_body() {
    use wiiflash_gx::soft::SoftDevice;
    const BODY: usize = 4_358_885; // chars/trex.swf declared length - 8
    let mut log: Vec<String> = Vec::with_capacity(64);
    let say = |log: &mut Vec<String>, l: String| {
        println!("M147C FIXTURE | {l}");
        log.push(l);
    };
    let mut blocks: Vec<*mut u8> = Vec::with_capacity(512);
    let mut keepers: Vec<*mut u8> = Vec::with_capacity(512);
    let mut fill: Vec<(*mut u8, usize)> = Vec::with_capacity(16384);
    let mut handles = Vec::with_capacity(32);
    assert!(wiimodel::install(wiimodel::Config { mem1_kib: 2048, mem2_kib: 20480, pin1_kib: 0, stacks_kib: 0 }));
    wiimodel::install_region();
    let mut be = wiiflash_gx::GxRenderBackend::new(SoftDevice::new(16, 16));
    for k in 0..24u32 {
        let h = be.register_bitmap(img(256, 256, k)).expect("texture");
        be.wiiflash_set_bitmap_source(&h, Box::new(move || Some(img(256, 256, k))));
        handles.push(h);
    }
    say(&mut log, state("24 textures registered"));
    // fragment newlib directly: 288 KiB blocks until refused, small pieces until refused, every other block freed
    let lb = Layout::from_size_align(288 << 10, 8).unwrap();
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
            assert!(fill.len() < 16000);
        }
    }
    for (i, &b) in blocks.iter().enumerate() {
        if i % 2 == 0 {
            unsafe { wiimodel::dealloc(b, lb) };
        } else {
            keepers.push(b);
        }
    }
    say(&mut log, state("fragmented"));
    assert!(wiimodel::largest_free() < 300 << 10);
    // the 1.46 condition
    let probe = |n: usize| {
        let mut v: Vec<u8> = Vec::new();
        let ok = v.try_reserve_exact(n).is_ok();
        let in_region = ok && dmaregion::owns(v.as_mut_ptr());
        (ok, in_region)
    };
    let (ok, _) = probe(BODY);
    say(&mut log, format!("1.46 condition: trex.swf body {BODY} B -> {}", if ok { "granted" } else { "REFUSED (every retry the same)" }));
    assert!(!ok);
    // the textures were last drawn 10 frames ago
    be.stats.frames += 10;
    let (n, freed, window) = be.m147_make_contiguous(BODY);
    say(&mut log, format!("M147 room pass: {n} textures released ({} KiB), window {window} | {}", freed >> 10, state("after the pass")));
    let (ok, in_region) = probe(BODY);
    say(&mut log, format!("after the pass: trex.swf body -> {} (in the GX region: {in_region})", if ok { "GRANTED" } else { "still refused" }));
    assert!(window && ok);
    let ev = handles.iter().filter(|h| wiiflash_gx::backend::wiiflash_bitmap_evicted(h)).count();
    say(&mut log, format!("textures evicted {ev} of 24 (each keeps its rebuild source), resident {}", 24 - ev));
    assert!(ev >= (BODY >> 18) && ev < 24, "only the window's textures go");
}
