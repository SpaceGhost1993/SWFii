//! Mission 148 (A4): a 2880 x 1501 BitmapData (16.49 MiB as one buffer, the FPAW2 level bitmap of the beta 1.46 FATAL)
//! written under synthetic fragmentation on the Wii memory model (src/wiimodel.rs: newlib dlmalloc over MEM1 then MEM2).
//! Compiled only into the `region-tests` binary, run ALONE (`tools/run_tests_m148.py TAG --m148afixture`).
//!
//! newlib is fragmented into 288 KiB holes (largest free block < 300 KiB, the 1.46 FATAL's largest free block). Then:
//! - the 1.47 path's single block (17,291,520 B) is refused (the 1.46/1.47 condition: one write = FATAL);
//! - with M148 the bitmap takes sparse pixel writes, row fills and in-place row transforms across its whole height,
//!   each prepared fallibly (band rows of 2 x 2880 pixels = 23,040 B), and every pixel equals a reference model;
//! - a write that needs more rows than the heap holds is REFUSED before anything is written (prepare returns false):
//!   the bitmap's pixels stay exactly as they were, no panic, no partial write; after the heap is given back, the
//!   same write succeeds;
//! - the largest block any of this asked for is one band.
#![cfg(all(test, feature = "region-tests"))]
use crate::wiimodel;
use ruffle_core::bitmap::bitmap_data::{BitmapRawData, Color, WIIFLASH_M148_BANDS};
use std::alloc::Layout;
use std::sync::atomic::Ordering::Relaxed;

fn state(tag: &str) -> String {
    format!("{tag}: newlib free {} KiB, largest free {} KiB", wiimodel::newlib_free() >> 10, wiimodel::largest_free() >> 10)
}

#[test]
fn m148a_fixture_big_bitmap_under_fragmentation() {
    const W: u32 = 2880;
    const H: u32 = 1501;
    let say = |l: String| println!("M148A FIXTURE | {l}");
    let mut blocks: Vec<*mut u8> = Vec::with_capacity(512);
    let mut keepers: Vec<*mut u8> = Vec::with_capacity(512);
    let mut fill: Vec<(*mut u8, usize)> = Vec::with_capacity(16384);
    let mut model: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(4096); // (y, x0, x1, kind/colour) writes, replayed below
    assert!(wiimodel::install(wiimodel::Config { mem1_kib: 2048, mem2_kib: 20480, pin1_kib: 0, stacks_kib: 0 }));
    assert!(WIIFLASH_M148_BANDS.load(Relaxed));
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
    say(state("fragmented"));
    assert!(wiimodel::largest_free() < 300 << 10);
    let whole = W as usize * H as usize * 4;
    let mut v: Vec<u8> = Vec::new();
    let ok = v.try_reserve_exact(whole).is_ok();
    say(format!("1.47 condition: one {whole}-byte pixel buffer -> {}", if ok { "granted" } else { "REFUSED (a 1.47 write = FATAL)" }));
    assert!(!ok);
    drop(v);

    let mut bm: BitmapRawData<'static> = BitmapRawData::new(W, H, true, 0);
    let mut seed = 0x1480_0001u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    // sparse writes over the whole height (every other band) + row fills + in-place row transforms
    let t0 = std::time::Instant::now();
    for k in 0..1200u32 {
        let y = (k * 613 + 7) % H;
        let y = y - (y & 2); // every other 2-row band across the whole height (~8.4 MiB of bands: the heap holds ~10.7 MiB)
        let x0 = rnd() % W;
        let x1 = (x0 + 1 + rnd() % 700).min(W);
        let c = rnd() | 0xFF00_0000;
        assert!(bm.m148_prepare_rows(y, y + 1), "write {k} refused at {}", state("refusal"));
        match k % 3 {
            0 => bm.set_pixel32_raw(x0, y, Color::from(c)),
            1 => bm.set_pixel32_row_raw(x0, x1, y, Color::from(c)),
            _ => {
                for p in bm.m148_row_mut(y, x0, x1) {
                    *p = Color::from(u32::from(*p) ^ 0x00FF_00FF);
                }
            }
        }
        model.push((y, x0, x1, (k % 3) << 30 | (c & 0x3FFF_FFFF)));
    }
    let band_kib = bm.m123_band_bytes() >> 10;
    say(format!("1200 writes on rows across the whole bitmap: done in {} ms, band memory {band_kib} KiB, contiguous buffer made: {} | {}",
        t0.elapsed().as_millis(), bm.m148_has_buffer(), state("after")));
    assert!(!bm.m148_has_buffer());
    let check = |bm: &BitmapRawData<'static>, model: &[(u32, u32, u32, u32)]| {
        // replay the writes on one row at a time (a reference row, 11.5 KiB) and compare every row
        let mut rows: Vec<Vec<usize>> = vec![Vec::new(); H as usize];
        for (i, m) in model.iter().enumerate() {
            rows[m.0 as usize].push(i);
        }
        let mut want = vec![Color::from(0u32); W as usize];
        for y in 0..H {
            want.fill(Color::from(0u32));
            for &i in &rows[y as usize] {
                let (_, x0, x1, kc) = model[i];
                let colour = Color::from((kc & 0x3FFF_FFFF) | 0xC000_0000); // the written colour had alpha 0xFF
                match kc >> 30 {
                    0 => want[x0 as usize] = colour,
                    1 => want[x0 as usize..x1 as usize].fill(colour),
                    _ => {
                        for p in &mut want[x0 as usize..x1 as usize] {
                            *p = Color::from(u32::from(*p) ^ 0x00FF_00FF);
                        }
                    }
                }
            }
            assert!(bm.m123_row(y) == &want[..], "row {y} differs");
        }
    };
    check(&bm, &model);
    say("every row equals the reference model".to_string());

    // a write wider than the heap: whole-height fill. Prepare must refuse it BEFORE anything is written.
    let free_before = wiimodel::newlib_free();
    let refused = !bm.m148_prepare_rows(0, H);
    say(format!("whole-height write needing {} KiB of new bands with {} KiB free: {}", (whole >> 10) - band_kib, free_before >> 10,
        if refused { "REFUSED before writing (controlled)" } else { "granted" }));
    assert!(refused);
    let free_after = wiimodel::newlib_free();
    say(format!("after the refusal: newlib free {} KiB (before {} KiB): the refused write's unwritten bands were given back", free_after >> 10, free_before >> 10));
    assert!(free_after + (32 << 10) >= free_before, "a refused write kept {} KiB", (free_before - free_after) >> 10);
    check(&bm, &model);
    say("after the refusal: every row still equals the model (nothing written, no partial write)".to_string());

    // give the heap back: the same write is granted and done by rows
    for &b in &keepers {
        unsafe { wiimodel::dealloc(b, lb) };
    }
    keepers.clear();
    for &(p, sz) in &fill {
        unsafe { wiimodel::dealloc(p, Layout::from_size_align(sz, 8).unwrap()) };
    }
    fill.clear();
    say(state("heap given back (still no 16.49 MiB block needed)"));
    assert!(bm.m148_prepare_rows(0, H));
    for y in 0..H {
        bm.set_pixel32_row_raw(0, W, y, Color::from(0xFF10_2030u32));
    }
    assert!(!bm.m148_has_buffer());
    for y in [0, 1, 750, 1499, 1500] {
        assert!(bm.m123_row(y).iter().all(|&c| c == Color::from(0xFF10_2030u32)));
    }
    say(format!("whole-height fill granted after the release: done by bands, band memory {} KiB, contiguous buffer made: {}",
        bm.m123_band_bytes() >> 10, bm.m148_has_buffer()));
}

