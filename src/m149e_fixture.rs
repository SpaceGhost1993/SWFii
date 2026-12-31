//! Mission 149 (E1): floodFill on a 2880 x 1501 never-written bitmap (lazy bands) under the Wii memory model with too
//! little memory for the bands the fill needs: the fill is REFUSED, every pixel keeps its colour, the bands the fill
//! made are given back (newlib free equal before and after), no panic. With the memory available the same fill
//! succeeds and every pixel has the new colour; a fill bounded by a wall stops at the wall (same pixels as the
//! per-pixel model).
//! Compiled only into the `region-tests` binary, run ALONE (`tools/run_tests_m149.py TAG --m149efixture`).
#![cfg(all(test, feature = "region-tests"))]
use crate::wiimodel;
use ruffle_core::bitmap::bitmap_data::{BitmapRawData, Color, WIIFLASH_M149_FILL_REFUSED};
use std::alloc::Layout;
use std::sync::atomic::Ordering::Relaxed;

#[test]
fn m149e_fixture_flood_fill_refused_and_restored() {
    const W: u32 = 2880;
    const H: u32 = 1501;
    let say = |l: String| println!("M149E FIXTURE | {l}");
    assert!(wiimodel::install(wiimodel::Config { mem1_kib: 2048, mem2_kib: 20480, pin1_kib: 0, stacks_kib: 0 }));
    let fill = Color::from(0xFF102030u32);
    let new = Color::from(0xFFA0B0C0u32);
    let wall = Color::from(0xFF000000u32);
    // 1) not enough memory for the whole fill (16.5 MiB of bands; ~10 MiB left): refused, unchanged, given back
    let lb = Layout::from_size_align(1 << 20, 8).unwrap();
    let mut hold = Vec::with_capacity(64);
    for _ in 0..12 {
        let p = unsafe { wiimodel::alloc(lb, false) };
        assert!(!p.is_null());
        hold.push(p);
    }
    let free0 = wiimodel::newlib_free();
    say(format!("before: newlib free {} KiB, largest {} KiB", free0 >> 10, wiimodel::largest_free() >> 10));
    let r0 = WIIFLASH_M149_FILL_REFUSED.load(Relaxed);
    let mut lazy: BitmapRawData<'static> = BitmapRawData::new(W, H, false, fill.into());
    let free1 = wiimodel::newlib_free();
    say(format!("lazy bitmap: newlib free {} KiB", free1 >> 10));
    let r = lazy.m149_flood_fill(5, 5, fill, new);
    let refused = r.is_none();
    say(format!("fill of a lazy 2880x1501 with {} KiB free: {}", free1 >> 10, if refused { "REFUSED" } else { "filled" }));
    assert!(refused, "the fill needs more than the free memory");
    assert_eq!(WIIFLASH_M149_FILL_REFUSED.load(Relaxed), r0 + 1);
    for y in (0..H).step_by(7).chain([H - 1]) {
        for x in [0, 1, 999, 2000, W - 1] {
            assert_eq!(lazy.get_pixel32_raw(x, y), fill, "pixel {x},{y} changed by a refused fill");
        }
    }
    let free2 = wiimodel::newlib_free();
    say(format!("after the refusal: newlib free {} KiB (before {} KiB), bitmap bands {} KiB", free2 >> 10, free1 >> 10, lazy.m123_band_bytes() >> 10));
    assert!(free2 + (64 << 10) >= free1, "the refused fill gave its bands back");
    // 2) memory given back: the same fill succeeds
    for p in hold.drain(..) {
        unsafe { wiimodel::dealloc(p, lb) };
    }
    let r = lazy.m149_flood_fill(5, 5, fill, new);
    assert!(r.is_some());
    for y in (0..H).step_by(7).chain([H - 1]) {
        for x in [0, 1, 999, 2000, W - 1] {
            assert_eq!(lazy.get_pixel32_raw(x, y), new);
        }
    }
    say(format!("with the memory back: filled, bands {} KiB", lazy.m123_band_bytes() >> 10));
    drop(lazy);
    // 3) a wall with one gap: pixels on both sides filled through the gap, the wall unchanged
    let mut bm: BitmapRawData<'static> = BitmapRawData::new(400, 300, false, fill.into());
    for y in 0..300 {
        if y != 150 {
            bm.set_pixel32_raw(200, y, wall);
        }
    }
    let r = bm.m149_flood_fill(10, 10, fill, new).expect("small fill");
    for y in 0..300 {
        assert_eq!(bm.get_pixel32_raw(200, y), if y == 150 { new } else { wall });
        assert_eq!(bm.get_pixel32_raw(399, y), new);
        assert_eq!(bm.get_pixel32_raw(0, y), new);
    }
    say(format!("wall with a gap: filled through the gap, dirty region {r:?}"));
}

/// Mission 149 (E3): the ABC of a real game (Bloons TD5, read only; skipped when absent) parsed on the Wii memory
/// model fragmented into 64 KiB holes (its largest tables need more than one hole): M149 ends the parse with
/// OutOfMemory (no panic, no infallible doubling request), the heap given back; with the heap whole, the same parse
/// succeeds with the same table sizes as on the PC heap.
#[test]
fn m149e_fixture_abc_table_refused() {
    let say = |l: String| println!("M149E FIXTURE | {l}");
    let Ok(raw) = std::fs::read(format!("{}/bloons-td-5-178395d58.swf", crate::m149_tests::LIB)) else {
        say("no game file: skipped".into());
        return;
    };
    // the DoAbc payloads, on the PC heap
    let buf = swf::decompress_swf(&raw[..]).expect("swf");
    let parsed = swf::parse_swf(&buf).expect("parse");
    let mut abcs: Vec<Vec<u8>> = Vec::new();
    for t in &parsed.tags {
        match t {
            swf::Tag::DoAbc(d) => abcs.push(d.to_vec()),
            swf::Tag::DoAbc2(d) => abcs.push(d.data.to_vec()),
            _ => {}
        }
    }
    drop(parsed);
    drop(buf);
    drop(raw);
    let abc = abcs.into_iter().max_by_key(|a| a.len()).expect("an ABC");
    let reference = swf::avm2::read::Reader::new(&abc).read().expect("reference parse");
    let sizes = (reference.method_bodies.len(), reference.methods.len(), reference.constant_pool.strings.len());
    drop(reference);
    say(format!("ABC {} KiB: method bodies {}, methods {}, strings {}", abc.len() >> 10, sizes.0, sizes.1, sizes.2));
    assert!(swf::avm2::read::WIIFLASH_M149_ABC_FAIL.load(Relaxed));
    assert!(wiimodel::install(wiimodel::Config { mem1_kib: 2048, mem2_kib: 20480, pin1_kib: 0, stacks_kib: 0 }));
    let lb = Layout::from_size_align(64 << 10, 8).unwrap();
    let mut big: Vec<*mut u8> = Vec::with_capacity(1024);
    let mut small: Vec<(*mut u8, Layout)> = Vec::with_capacity(70000);
    loop {
        let b = unsafe { wiimodel::alloc(lb, false) };
        if b.is_null() {
            break;
        }
        big.push(b);
        assert!(big.len() < 1000);
    }
    for sz in [4usize << 10, 256] {
        let l = Layout::from_size_align(sz, 8).unwrap();
        loop {
            let p = unsafe { wiimodel::alloc(l, false) };
            if p.is_null() {
                break;
            }
            small.push((p, l));
            assert!(small.len() < 65000);
        }
    }
    for (i, &b) in big.iter().enumerate() {
        if i % 2 == 0 {
            unsafe { wiimodel::dealloc(b, lb) };
        }
    }
    let free0 = wiimodel::newlib_free();
    let s0 = swf::avm2::read::WIIFLASH_M148_ABC_STATS[0].load(Relaxed);
    say(format!("fragmented: newlib free {} KiB, largest {} KiB", free0 >> 10, wiimodel::largest_free() >> 10));
    let r = swf::avm2::read::Reader::new(&abc).read();
    match &r {
        Err(e) => say(format!("parse under fragmentation: {e} (controlled; tables refused {})",
            swf::avm2::read::WIIFLASH_M148_ABC_STATS[0].load(Relaxed) - s0)),
        Ok(_) => say("parse under fragmentation: succeeded".into()),
    }
    assert!(matches!(r, Err(swf::error::AbcParseError::OutOfMemory { .. })), "expected OutOfMemory");
    drop(r);
    assert_eq!(wiimodel::newlib_free(), free0, "the refused parse gave everything back");
    for (i, &b) in big.iter().enumerate() {
        if i % 2 == 1 {
            unsafe { wiimodel::dealloc(b, lb) };
        }
    }
    for &(p, l) in &small {
        unsafe { wiimodel::dealloc(p, l) };
    }
    let ok = swf::avm2::read::Reader::new(&abc).read().expect("parse with the heap whole");
    assert_eq!((ok.method_bodies.len(), ok.methods.len(), ok.constant_pool.strings.len()), sizes);
    say("heap whole again: parse succeeded, same table sizes".into());
}

/// Mission 149 (E4): ByteArray.compress of 3 MiB under the Wii memory model whose largest free block is below the
/// output bound: REFUSED with the original bytes returned unchanged (1.48: the ByteArray was cleared), the heap given
/// back; with the memory available the same call compresses, and the result inflates to the original bytes.
#[test]
fn m149e_fixture_compress_refused_keeps_bytes() {
    use std::io::Read;
    let say = |l: String| println!("M149E FIXTURE | {l}");
    assert!(wiimodel::install(wiimodel::Config { mem1_kib: 2048, mem2_kib: 20480, pin1_kib: 0, stacks_kib: 0 }));
    let n = 3usize << 20;
    let mut data: Vec<u8> = Vec::with_capacity(n);
    let mut x = 0x1234_5678u32;
    for i in 0..n {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        data.push(if i % 3 == 0 { (x >> 24) as u8 } else { (i >> 6) as u8 });
    }
    let reference = data.clone();
    // fill the rest of the heap with 1 MiB blocks: the largest free block is then < 1 MiB + slack
    let lb = Layout::from_size_align(1 << 20, 8).unwrap();
    let mut hold = Vec::with_capacity(64);
    loop {
        let p = unsafe { wiimodel::alloc(lb, false) };
        if p.is_null() {
            break;
        }
        hold.push(p);
        assert!(hold.len() < 60);
    }
    let free0 = wiimodel::newlib_free();
    let r0 = ruffle_core::WIIFLASH_M149_ZLIB_REFUSED.load(Relaxed);
    say(format!("3 MiB ByteArray, heap filled: newlib free {} KiB, largest {} KiB", free0 >> 10, wiimodel::largest_free() >> 10));
    let back = match ruffle_core::wiiflash_m149_compress(data, false) {
        Err(b) => b,
        Ok(_) => panic!("compress should be refused"),
    };
    assert_eq!(ruffle_core::WIIFLASH_M149_ZLIB_REFUSED.load(Relaxed), r0 + 1);
    assert!(back == reference, "the refused compress changed the bytes");
    assert_eq!(wiimodel::newlib_free(), free0, "the refused compress gave everything back");
    say("compress refused: bytes unchanged, heap given back (1.48: ByteArray cleared)".into());
    for p in hold.drain(..) {
        unsafe { wiimodel::dealloc(p, lb) };
    }
    let z = ruffle_core::wiiflash_m149_compress(back, false).expect("compress with memory");
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(&z[..]).read_to_end(&mut out).expect("inflate");
    assert!(out == reference);
    say(format!("memory back: compressed to {} KiB, inflates to the original bytes", z.len() >> 10));
}
