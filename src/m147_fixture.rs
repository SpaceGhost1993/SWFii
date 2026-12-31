//! Mission 147 (A3): targeted fragmentation test of the real failing path (physical beta 1.46 FATAL, Fancy Pants World 2
//! level 2: 596,428 B = the exact-size Vec<DrawCommand> of one 21,301-command fill path of shape 1022, on a heap with
//! 9.5 MiB free but no block above 288 KiB). Compiled only into the `region-tests` binary and run ALONE in its own process
//! (`tools/run_tests_m147.py TAG --m147fixture`): it installs the Wii memory model (src/wiimodel.rs: newlib dlmalloc over
//! MEM1 then MEM2, GX DMA region at MEM2's top, the same dmaregion.rs code and overflow tiers as the Wii) as the
//! process's allocator.
//!
//! Synthetic fragmentation (differs from the physical heap: regular 288 KiB holes between 288 KiB blocks in use, nothing
//! else free; the physical heap had ~20,000 mixed pieces): newlib's largest free block is 288 KiB, about 10 MiB free in
//! all, the GX region cannot grow. Then, with the game's own shapes (read from the owner's library, read-only):
//! - the 1.46 failure condition holds: the 596,428-byte list cannot be allocated (every tier refuses);
//! - M147 on: the five FPAW2 shapes with the largest single paths are converted and tessellated with no path left out,
//!   every draw within the M114/M147 piece size, and the triangles (by value) identical to an unfragmented reference
//!   tessellation made before the model was installed (digests: no large allocation inside the model).
#![cfg(all(test, feature = "region-tests"))]
use crate::{dmaregion, wiimodel};
use std::alloc::Layout;

/// The tester's own copy of the games (not in the repository); tests that need one cannot run without it.
pub(crate) const GAME: &str = "games/fancy_pants_adventure_world_2.swf";
pub(crate) const IDS: [u16; 5] = [1022, 1313, 1315, 4716, 1228];

/// FNV-1a over each triangle's three vertices (x, y bits, colour) and its draw kind; second digest over mask triangles.
/// Also the largest draw (vertex bytes, index bytes). Allocation-free.
pub(crate) fn digest(m: &ruffle_render::tessellator::Mesh) -> (u64, u64, usize, usize, usize) {
    let (mut h, mut hm) = (0xcbf29ce484222325u64, 0xcbf29ce484222325u64);
    let mix = |h: &mut u64, v: u32| {
        for b in v.to_le_bytes() {
            *h ^= b as u64;
            *h = h.wrapping_mul(0x100000001b3);
        }
    };
    let (mut tris, mut vmax, mut imax) = (0usize, 0usize, 0usize);
    for d in &m.draws {
        let k = match d.draw_type {
            ruffle_render::tessellator::DrawType::Color => 0u32,
            ruffle_render::tessellator::DrawType::Gradient { gradient, .. } => 1 + 4 * gradient as u32,
            ruffle_render::tessellator::DrawType::Bitmap(ref b) => 2 + 4 * b.bitmap_id as u32,
        };
        vmax = vmax.max(d.vertices.len() * std::mem::size_of::<ruffle_render::tessellator::Vertex>());
        imax = imax.max(d.indices.len() * 4);
        for (n, t) in d.indices.chunks(3).enumerate() {
            tris += 1;
            mix(&mut h, k);
            for &i in t {
                let v = &d.vertices[i as usize];
                for w in [v.x.to_bits(), v.y.to_bits(), u32::from_le_bytes([v.color.r, v.color.g, v.color.b, v.color.a])] {
                    mix(&mut h, w);
                    if n * 3 < d.mask_index_count as usize {
                        mix(&mut hm, w);
                    }
                }
            }
        }
    }
    (h, hm, tris, vmax, imax)
}

fn state(tag: &str) -> String {
    format!("{tag}: newlib free {} KiB, largest free {} KiB | {} | {}", wiimodel::newlib_free() >> 10, wiimodel::largest_free() >> 10,
        wiimodel::line(), dmaregion::report_line())
}

#[test]
fn m147_fixture_fpaw2_shapes_under_fragmentation() {
    use ruffle_render::shape_utils::{DistilledShape, WIIFLASH_M147_SHAPE};
    use ruffle_render::tessellator::ShapeTessellator;
    use std::sync::atomic::Ordering::Relaxed;
    let Ok(data) = std::fs::read(GAME) else {
        println!("M147 FIXTURE | SKIPPED: {GAME} not found");
        return;
    };
    let body = swf::decompress_swf(&data[..]).expect("decompress");
    let parsed = swf::parse_swf(&body).expect("parse");
    let shapes: Vec<&swf::Shape> = IDS
        .iter()
        .map(|id| {
            parsed.tags.iter().find_map(|t| match t {
                swf::Tag::DefineShape(s) if s.id == *id => Some(&**s),
                _ => None,
            }).expect("shape id")
        })
        .collect();
    // raw DefineShape bodies (A3c: conversion straight from the tag)
    let mut raw: Vec<(u16, &[u8], u8)> = Vec::with_capacity(8192);
    {
        let mut r = swf::read::Reader::new(&body.data[..], body.header.version());
        while let Ok((code, len)) = r.read_tag_code_and_length() {
            let rest: &[u8] = *r.get_mut();
            if len > rest.len() {
                break;
            }
            let b = &rest[..len];
            *r.get_mut() = &rest[len..];
            let ver = match code { 2 => 1, 22 => 2, 32 => 3, 83 => 4, 0 => break, _ => continue };
            if b.len() >= 2 {
                raw.push((u16::from_le_bytes([b[0], b[1]]), b, ver));
            }
        }
    }
    let tag_of = |id: u16| raw.iter().find(|r| r.0 == id).map(|r| (r.1, r.2)).expect("raw tag");
    let swf_version = body.header.version();
    WIIFLASH_M147_SHAPE.store(true, Relaxed);
    // reference tessellations (PC allocator, before the model)
    let mut refs: Vec<(u64, u64, usize, usize, usize)> = Vec::with_capacity(IDS.len());
    for s in &shapes {
        let mut t = ShapeTessellator::new();
        let m = t.tessellate_shape(DistilledShape::from(*s), &ruffle_render::backend::null::NullBitmapSource);
        assert_eq!(t.wiiflash_m139_take().0, 0);
        refs.push(digest(&m));
    }
    let mut log: Vec<String> = Vec::with_capacity(64);
    let mut say = |log: &mut Vec<String>, l: String| {
        println!("M147 FIXTURE | {l}");
        log.push(l);
    };
    // every bookkeeping vector is allocated BEFORE the model is installed
    let mut blocks: Vec<*mut u8> = Vec::with_capacity(512);
    let mut keepers: Vec<*mut u8> = Vec::with_capacity(512);
    let mut fill: Vec<(*mut u8, usize)> = Vec::with_capacity(16384);
    assert!(wiimodel::install(wiimodel::Config { mem1_kib: 2048, mem2_kib: 20480, pin1_kib: 0, stacks_kib: 0 }));
    wiimodel::install_region();
    // fragment newlib directly (no overflow tiers): 288 KiB blocks until refused (MEM1's remainder, then MEM2 up to its
    // top: nothing left for the region), then 4 KiB and 256 B pieces until refused, then every other 288 KiB block freed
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
    let mut holes = 0;
    for (i, &b) in blocks.iter().enumerate() {
        if i % 2 == 0 {
            unsafe { wiimodel::dealloc(b, lb) };
            holes += 1;
        } else {
            keepers.push(b);
        }
    }
    say(&mut log, state(&format!("fragmented ({holes} holes of 288 KiB between {} blocks in use, {} small pieces)", keepers.len(), fill.len())));
    assert!(wiimodel::largest_free() < 300 << 10);
    assert!(wiimodel::newlib_free() >= 9 << 20, "{}", log.last().unwrap());

    // the 1.46 failure condition: the M62 list of shape 1022's largest path (21,301 x 28 B) is refused by every tier
    {
        let mut v: Vec<u8> = Vec::new();
        let r = v.try_reserve_exact(596_428);
        say(&mut log, format!("1.46 condition: 596,428-byte command list -> {}", if r.is_err() { "REFUSED (M146: infallible = the FATAL)" } else { "granted" }));
        assert!(r.is_err());
    }

    // M147: the real shapes, no path left out, triangles identical to the reference, every draw within one piece
    for (s, r) in shapes.iter().zip(&refs) {
        let mut t = ShapeTessellator::new();
        let m = t.tessellate_shape(DistilledShape::from(*s), &ruffle_render::backend::null::NullBitmapSource);
        let (left, bytes, largest) = t.wiiflash_m139_take();
        let d = digest(&m);
        drop(m);
        drop(t);
        say(&mut log, format!("shape {}: {} triangles, largest draw {} B vertices / {} B indices, left out {left} ({bytes} B, largest {largest}), {} | {}",
            s.id, d.2, d.3, d.4, if (d.0, d.1, d.2) == (r.0, r.1, r.2) { "IDENTICAL to the unfragmented reference" } else { "DIFFERENT" },
            state("after")));
        assert_eq!(left, 0, "shape {} left paths out", s.id);
        assert_eq!((d.0, d.1, d.2), (r.0, r.1, r.2), "shape {} triangles differ", s.id);
        assert!(d.3 <= ruffle_render::tessellator::WIIFLASH_M114_SPLIT_BYTES && d.4 <= ruffle_render::tessellator::WIIFLASH_M114_SPLIT_BYTES);
    }

    // Mission 152 (B4): the small pieces of a rebuild after a refusal: the same triangles in the same order
    for (s, r) in shapes.iter().zip(&refs) {
        let _small = ruffle_render::tessellator::WiiflashM152Small::when(true).expect("switch on");
        let mut t = ShapeTessellator::new();
        let m = t.tessellate_shape(DistilledShape::from(*s), &ruffle_render::backend::null::NullBitmapSource);
        let left = t.wiiflash_m139_take().0;
        let d = digest(&m);
        say(&mut log, format!("shape {} in small pieces: {} draws, largest {} B vertices / {} B indices, left out {left}", s.id, m.draws.len(), d.3, d.4));
        assert_eq!(left, 0);
        assert_eq!((d.0, d.1, d.2), (r.0, r.1, r.2), "shape {}: small pieces differ", s.id);
        assert!(d.3 <= ruffle_render::tessellator::WIIFLASH_M152_SMALL_BYTES * 2 && d.4 <= ruffle_render::tessellator::WIIFLASH_M152_SMALL_BYTES * 2);
    }

    // Mission 152 (B4): the state in which FPAW2's grass stayed missing: megabytes free, but no block of 48 KiB (each shape
    // converted first; then the free memory is cut into holes of about 22 KiB)
    for (s, r) in shapes.iter().zip(&refs) {
        let d = DistilledShape::from(*s);
        let l = Layout::from_size_align(24 << 10, 8).unwrap();
        let mut hold: Vec<*mut u8> = Vec::new();
        let mut seps: Vec<*mut u8> = Vec::new();
        assert!(hold.try_reserve_exact(1024).is_ok() && seps.try_reserve_exact(19000).is_ok());
        // everything filled (24 KiB, then 512 B pieces), then each 24 KiB block split in place: 22 KiB + small pieces that stay
        let (big, sep) = (Layout::from_size_align(22 << 10, 8).unwrap(), Layout::from_size_align(512, 8).unwrap());
        for (lay, list, max) in [(l, &mut hold, 1023), (sep, &mut seps, 15000)] {
            loop {
                let p = unsafe { wiimodel::alloc(lay, false) };
                if p.is_null() {
                    break;
                }
                assert!(list.len() < max);
                list.push(p);
            }
        }
        for p in hold.iter_mut() {
            unsafe { wiimodel::dealloc(*p, l) };
            *p = unsafe { wiimodel::alloc(big, false) };
            assert!(!p.is_null());
            loop {
                let q = unsafe { wiimodel::alloc(sep, false) }; // the whole rest of this hole
                if q.is_null() {
                    break;
                }
                assert!(seps.len() < 19000);
                seps.push(q);
            }
        }
        for p in hold.drain(..) {
            unsafe { wiimodel::dealloc(p, big) };
        }
        let (free, largest) = (wiimodel::newlib_free(), wiimodel::largest_free());
        say(&mut log, state("holes of 22 KiB"));
        assert!(largest < 32 << 10 && free > 2 << 20, "largest {largest} free {free}");
        let _small = ruffle_render::tessellator::WiiflashM152Small::when(true).expect("switch on");
        let mut t = ShapeTessellator::new();
        let m = t.tessellate_shape(d, &ruffle_render::backend::null::NullBitmapSource);
        let left = t.wiiflash_m139_take().0;
        let g = digest(&m);
        say(&mut log, format!("shape {} with {} KiB free, no block above {} KiB: left out {left}, {} triangles of {}", s.id, free >> 10, largest >> 10, g.2, r.2));
        assert_eq!(left, 0);
        assert_eq!((g.0, g.1, g.2), (r.0, r.1, r.2));
        drop(m);
        for p in seps {
            unsafe { wiimodel::dealloc(p, sep) };
        }
    }

    // A3c: shape 1022 converted straight from its tag: its parsed record list (37,027 records x 20 B = 740,540 B on the
    // Wii, the 723 KiB "largest live allocation" of the physical FATAL screen) cannot be allocated here, and is not needed
    {
        let n = shapes[0].shape.len();
        let mut v: Vec<u8> = Vec::new();
        let r = v.try_reserve_exact(n * 20);
        say(&mut log, format!("shape 1022 parsed record list ({n} x 20 B) -> {}", if r.is_err() { "REFUSED" } else { "granted" }));
        assert!(r.is_err());
        drop(v);
        let (b, ver) = tag_of(1022);
        let mut rd = swf::read::Reader::new(b, swf_version);
        let (head, cursor) = rd.wiiflash_read_define_shape_head(ver).expect("head");
        let src = ruffle_render::shape_utils::WiiflashShapeSource::new(head, cursor).expect("source");
        let d = DistilledShape::wiiflash_try_from_source(&src).expect("streamed conversion");
        let mut t = ShapeTessellator::new();
        let m = t.tessellate_shape(d, &ruffle_render::backend::null::NullBitmapSource);
        let (left, ..) = t.wiiflash_m139_take();
        let dg = digest(&m);
        drop(m);
        drop(t);
        drop(src);
        say(&mut log, format!("shape 1022 streamed from its tag: {} triangles, left out {left}, {} | {}", dg.2,
            if (dg.0, dg.1, dg.2) == (refs[0].0, refs[0].1, refs[0].2) { "IDENTICAL to the reference" } else { "DIFFERENT" }, state("after")));
        assert_eq!(left, 0);
        assert_eq!((dg.0, dg.1, dg.2), (refs[0].0, refs[0].1, refs[0].2));
    }

    // A3b: memory exhausted (every hole filled, ~48 KiB left): the conversion of shape 1022 is REFUSED (Err with the
    // refused bytes), never an abort; nothing is kept; after memory is given back, the same call converts it identically
    {
        let l = Layout::from_size_align(4 << 10, 8).unwrap();
        let mark = fill.len();
        loop {
            let p = unsafe { wiimodel::alloc(l, false) };
            if p.is_null() {
                break;
            }
            fill.push((p, 4 << 10));
            assert!(fill.len() < 16300);
        }
        for _ in 0..12 {
            let (p, sz) = fill.pop().unwrap();
            unsafe { wiimodel::dealloc(p, Layout::from_size_align(sz, 8).unwrap()) };
        }
        let before = wiimodel::newlib_free();
        say(&mut log, state("exhausted"));
        let (b, ver) = tag_of(1022);
        let mut rd = swf::read::Reader::new(b, swf_version);
        let (head, cursor) = rd.wiiflash_read_define_shape_head(ver).expect("head");
        let src = ruffle_render::shape_utils::WiiflashShapeSource::new(head, cursor).expect("source");
        let r = DistilledShape::wiiflash_try_from_source(&src).map(|d| d.paths.len());
        drop(src);
        say(&mut log, format!("exhausted: shape 1022 conversion -> {:?} | free before {} KiB after {} KiB | {}", r, before >> 10,
            wiimodel::newlib_free() >> 10, ruffle_render::shape_utils::m147_convert::line()));
        assert!(r.is_err(), "conversion should be refused");
        assert!(wiimodel::newlib_free() + (4 << 10) >= before, "the refused conversion kept memory");
        while fill.len() > mark {
            let (p, sz) = fill.pop().unwrap();
            unsafe { wiimodel::dealloc(p, Layout::from_size_align(sz, 8).unwrap()) };
        }
        let mut rd = swf::read::Reader::new(b, swf_version);
        let (head, cursor) = rd.wiiflash_read_define_shape_head(ver).expect("head");
        let src = ruffle_render::shape_utils::WiiflashShapeSource::new(head, cursor).expect("source");
        let d = DistilledShape::wiiflash_try_from_source(&src).expect("conversion after memory came back");
        let mut t = ShapeTessellator::new();
        let m = t.tessellate_shape(d, &ruffle_render::backend::null::NullBitmapSource);
        let dg = digest(&m);
        drop(m);
        drop(t);
        drop(src);
        say(&mut log, format!("memory given back: shape 1022 -> {}", if (dg.0, dg.1, dg.2) == (refs[0].0, refs[0].1, refs[0].2) { "IDENTICAL" } else { "DIFFERENT" }));
        assert_eq!((dg.0, dg.1, dg.2), (refs[0].0, refs[0].1, refs[0].2));
    }
    say(&mut log, format!("model refusals during the test {} | {}", wiimodel::REFUSED.load(Relaxed), ruffle_render::tessellator::m147_stats::line()));
}
