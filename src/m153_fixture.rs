//! Mission 153 (A2/C4): the state of the physical FATAL of beta 1.52 (FPAW2, bonus room) rebuilt on the PC Wii memory
//! model, then the real shapes through the production converter and tessellator. `region-tests` binary, run ALONE
//! (`tools/run_tests_m153.py TAG --m153fixture`). SYNTHETIC / PC MODEL: the numbers of the crash report are matched
//! (free pieces and their size, region occupancy and gaps, small tier at its cap, nothing left of MEM2), the addresses and
//! the order in which they came about are not.
#![cfg(all(test, feature = "region-tests"))]
use crate::{dmaregion, m147_fixture::{digest, GAME, IDS}, wiimodel};
use std::alloc::{alloc, dealloc, Layout};
use std::sync::atomic::Ordering::Relaxed;

fn l(n: usize, a: usize) -> Layout {
    Layout::from_size_align(n, a).unwrap()
}
fn state(tag: &str) -> String {
    let s = dmaregion::stats();
    format!("{tag}: newlib free {} KiB, largest {} B, MEM2 left {} KiB | region live {} KiB in {} blocks, free {} KiB in {} gaps, largest {} KiB | {}",
        wiimodel::newlib_free() >> 10, wiimodel::largest_free(), wiimodel::arena_left().0 >> 10, s[1] >> 10, s[2], s[3] >> 10, s[4], s[5] >> 10, crate::m153::line())
}

#[test]
fn m153_fixture_physical_fatal_state() {
    use ruffle_render::shape_utils::DistilledShape;
    use ruffle_render::tessellator::{wiiflash_m153_scratch as scratch, ShapeTessellator, WiiflashM152Small};
    let Ok(data) = std::fs::read(GAME) else {
        println!("M153 FIXTURE | SKIPPED: {GAME} not found");
        return;
    };
    let body = swf::decompress_swf(&data[..]).expect("decompress");
    let parsed = swf::parse_swf(&body).expect("parse");
    let shapes: Vec<&swf::Shape> = IDS.iter().map(|id| parsed.tags.iter().find_map(|t| match t {
        swf::Tag::DefineShape(s) if s.id == *id => Some(&**s),
        _ => None,
    }).expect("shape id")).collect();
    let null = ruffle_render::backend::null::NullBitmapSource;
    let mut refs = Vec::with_capacity(8);
    for s in &shapes {
        let mut t = ShapeTessellator::new();
        let m = t.tessellate_shape(DistilledShape::from(*s), &null);
        refs.push(digest(&m));
    }
    scratch::release();
    let mut dma: Vec<(*mut u8, usize)> = Vec::with_capacity(1024);
    let mut small: Vec<(*mut u8, usize)> = Vec::with_capacity(60000);
    let mut pieces: Vec<(*mut u8, usize)> = Vec::with_capacity(200000);
    assert!(wiimodel::install(wiimodel::Config { mem1_kib: 8192, mem2_kib: 49152, pin1_kib: 0, stacks_kib: 0 }));
    wiimodel::install_region();
    // --- the region: 24 MiB span, about 155 blocks / 8.2 MiB live, 25 gaps, one of about 10 MiB
    for _ in 0..154 {
        let p = unsafe { alloc(l(54 << 10, 32)) };
        assert!(!p.is_null());
        dma.push((p, 54 << 10));
    }
    let mut holes: Vec<(*mut u8, usize)> = Vec::with_capacity(64);
    for i in 0..24 {
        let p = unsafe { alloc(l(241 << 10, 32)) };
        assert!(!p.is_null());
        holes.push((p, 241 << 10));
        let _ = i;
        let k = unsafe { alloc(l(32 << 10, 32)) };
        assert!(!k.is_null());
        dma.push((k, 32 << 10));
    }
    let big = unsafe { alloc(l(9_600 << 10, 32)) };
    assert!(!big.is_null());
    holes.push((big, 9_600 << 10));
    let low = unsafe { alloc(l(40 << 10, 32)) }; // the lowest block stays: the region cannot give anything back
    assert!(!low.is_null());
    dma.push((low, 40 << 10));
    for (p, n) in holes.drain(..) {
        unsafe { dealloc(p, l(n, 32)) };
    }
    // --- newlib: filled with pieces of 200..4000 bytes, every seventh freed: thousands of free pieces, none of 4 KiB
    let mut x = 12345u32;
    let mut full = 0;
    while full < 40 {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        let n = if full == 0 { 200 + (x >> 16) as usize % 3800 } else { 24 + (x >> 16) as usize % 200 };
        let p = unsafe { wiimodel::alloc(l(n, 8), false) };
        if p.is_null() {
            full += 1;
        } else {
            pieces.push((p, n));
        }
        assert!(pieces.len() < 199_000);
    }
    let mut kept = 0;
    let mut freed = 0;
    for (i, &(p, n)) in pieces.iter().enumerate() {
        if i % 7 == 3 && freed < 3_300 << 10 {
            unsafe { wiimodel::dealloc(p, l(n, 8)) };
            freed += n;
        } else {
            kept += 1;
        }
    }
    println!("M153 FIXTURE | {} ({} pieces stay)", state("built"), kept);
    assert!(wiimodel::largest_free() < 4096 && wiimodel::newlib_free() > 2 << 20);
    assert!(dmaregion::stats()[3] > 13 << 20 && dmaregion::stats()[5] > 9 << 20);

    // --- beta 1.52's tiers: the small tier filled to its cap, then the request of the FATAL
    dmaregion::M153_SHARE.store(false, Relaxed);
    scratch::ON.store(false, Relaxed);
    loop {
        let n = 800 + small.len() % 7 * 700;
        let p = unsafe { alloc(l(n, 4)) };
        if p.is_null() {
            break;
        }
        small.push((p, n));
        assert!(small.len() < 59_000);
    }
    loop {
        let p = unsafe { alloc(l(4096, 4)) }; // the last bytes under the cap
        if p.is_null() {
            break;
        }
        small.push((p, 4096));
    }
    let q = std::hint::black_box(unsafe { alloc(l(4096, 4)) });
    println!("M153 FIXTURE | 1.52 tiers: {} blocks in, then 4,096 bytes -> {} | {}", small.len(), if q.is_null() { "REFUSED (1.52: infallible = the FATAL)" } else { "granted" }, dmaregion::report_line());
    assert!(q.is_null());
    // the production path in that state: refused as a whole, nothing passed off as complete, no abort
    {
        let _s = WiiflashM152Small::when(true);
        let r = DistilledShape::wiiflash_try_from(shapes[0]);
        println!("M153 FIXTURE | 1.52 tiers: shape {} conversion {}", IDS[0], match &r { Ok(_) => "done".to_string(), Err(b) => format!("refused at {b} bytes") });
        if let Ok(d) = r {
            let mut t = ShapeTessellator::new();
            let m = t.tessellate_shape(d, &null);
            let left = t.wiiflash_m139_take().0;
            println!("M153 FIXTURE | 1.52 tiers: tessellation left out {left}, {} draws", m.draws.len());
            assert!(left > 0, "incomplete work must be reported");
        }
    }
    // --- the candidate, same heap, same blocks still held
    dmaregion::M153_SHARE.store(true, Relaxed);
    scratch::ON.store(true, Relaxed);
    let q = std::hint::black_box(unsafe { alloc(l(4096, 4)) });
    assert!(!q.is_null(), "4,096 bytes with {} KiB free in the region", dmaregion::stats()[3] >> 10);
    unsafe { dealloc(q, l(4096, 4)) };
    let before = dmaregion::m153_live()[0];
    for round in 0..3 {
        for (s, r) in shapes.iter().zip(&refs) {
            let _s = WiiflashM152Small::when(true);
            let d = DistilledShape::wiiflash_try_from(s).expect("conversion");
            let largest = d.paths.iter().map(|p| match p {
                ruffle_render::shape_utils::DrawPath::Fill { commands, .. } | ruffle_render::shape_utils::DrawPath::Stroke { commands, .. } => commands.largest_block(),
            }).max().unwrap();
            let mut t = ShapeTessellator::new();
            let m = t.tessellate_shape(d, &null);
            let left = t.wiiflash_m139_take().0;
            let g = digest(&m);
            if round == 0 {
                println!("M153 FIXTURE | candidate: shape {}: {} triangles of {}, left out {left}, largest outline block {largest} B | {}", s.id, g.2, r.2, state("built mesh held"));
            }
            assert_eq!(left, 0);
            assert_eq!((g.0, g.1, g.2), (r.0, r.1, r.2), "shape {}", s.id);
            assert!(largest <= 16 << 10);
        }
    }
    scratch::release();
    println!("M153 FIXTURE | {}", state("after three rounds"));
    assert!(dmaregion::m153_live()[0] <= before + (128 << 10), "lent memory came back");

    // --- C4: every position of the path refused once: nothing aborts, nothing incomplete passes as complete, no leak
    let live0 = wiimodel::IN_USE.load(Relaxed);
    let (mut refused, mut complete) = (0u32, 0u32);
    let mut k = 1u32;
    while k < 4000 {
        let mut t = ShapeTessellator::new();
        let d = DistilledShape::wiiflash_try_from(shapes[1]).expect("conversion");
        scratch::TEST_REFUSE.store(k, Relaxed);
        let m = t.tessellate_shape(d, &null);
        let fired = scratch::TEST_REFUSE.swap(0, Relaxed) == 0;
        let left = t.wiiflash_m139_take().0;
        let g = digest(&m);
        if left == 0 {
            assert_eq!((g.0, g.1, g.2), (refs[1].0, refs[1].1, refs[1].2), "slot {k}: incomplete but reported complete");
            complete += 1;
        } else {
            refused += 1;
        }
        if !fired {
            break;
        }
        k += 1 + k / 8;
    }
    scratch::release();
    println!("M153 FIXTURE | slot refusals: up to position {k}: {refused} reported incomplete, {complete} complete and identical");
    assert!(refused > 0);
    assert!(wiimodel::IN_USE.load(Relaxed) <= live0 + 4096, "a refused tessellation kept memory");

    // --- everything given back: the region ends as it began
    for (p, n) in small.drain(..) {
        unsafe { dealloc(p, l(n, 4)) };
    }
    println!("M153 FIXTURE | {}", state("small blocks freed"));
    assert_eq!(dmaregion::m153_live()[0], 0, "a slab, page or gap block was not returned");
    for (p, n) in dma.drain(..) {
        unsafe { dealloc(p, l(n, 32)) };
    }
    assert_eq!(dmaregion::stats()[2], 0);
}

/// Random sizes through every tier against a shadow: contents intact, no overlap, all memory back (C4, use-after-free and
/// ownership check of the slab, gap, pool-page and critical paths).
#[test]
fn m153_fixture_random_blocks_keep_their_bytes() {
    if !wiimodel::ON.load(Relaxed) {
        assert!(wiimodel::install(wiimodel::Config { mem1_kib: 2048, mem2_kib: 16384, pin1_kib: 0, stacks_kib: 0 }));
        wiimodel::install_region();
    }
    dmaregion::M153_SHARE.store(true, Relaxed);
    let mut v: Vec<(*mut u8, usize, usize, u8)> = crate::m151r_host_scope(|| Vec::with_capacity(100_000));
    let mut x = 99u64;
    let mut rnd = move || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as usize };
    let (mut nulls, mut grown) = (0u32, 0u32);
    for step in 0..600_000usize {
        let filling = (step / 60_000) % 2 == 0;
        if v.is_empty() || (rnd() % 100 < if filling { 65 } else { 38 } && v.len() < 99_000) {
            let n = match rnd() % 16 { 0..=8 => 1 + rnd() % 256, 9..=12 => 257 + rnd() % 4000, 13 | 14 => 4096 + rnd() % 12000, _ => 16384 + rnd() % 60000 };
            let a = if n >= 32768 && rnd() % 2 == 0 { 32 } else { [4, 8, 8, 32][rnd() % 4] };
            let p = unsafe { alloc(l(n, a)) };
            if p.is_null() {
                nulls += 1;
                continue;
            }
            assert_eq!(p as usize % a, 0);
            let b = rnd() as u8;
            unsafe { std::ptr::write_bytes(p, b, n) };
            v.push((p, n, a, b));
        } else {
            let i = rnd() % v.len();
            let (p, n, a, b) = v[i];
            let ok = |p: *mut u8, n: usize| unsafe { std::slice::from_raw_parts(p, n) }.iter().all(|&c| c == b);
            assert!(ok(p, n), "step {step}: block of {n} bytes overwritten");
            if rnd() % 4 == 0 {
                let m = 1 + rnd() % (n * 2);
                let q = unsafe { std::alloc::realloc(p, l(n, a), m) };
                if q.is_null() {
                    assert!(ok(p, n));
                    continue;
                }
                assert!(ok(q, n.min(m)));
                unsafe { std::ptr::write_bytes(q, b, m) };
                v[i] = (q, m, a, b);
                grown += 1;
            } else {
                unsafe { dealloc(p, l(n, a)) };
                v.swap_remove(i);
            }
        }
    }
    println!("M153 FIXTURE | random: {} blocks live, {nulls} refused, {grown} resized | {}", v.len(), state("end"));
    for (p, n, a, b) in v.drain(..) {
        assert!(unsafe { std::slice::from_raw_parts(p, n) }.iter().all(|&c| c == b));
        unsafe { dealloc(p, l(n, a)) };
    }
    dmaregion::pool_release_spare();
    println!("M153 FIXTURE | {}", state("all freed"));
    assert_eq!(dmaregion::stats()[14], 0, "freed memory was lost (free table full)");
    assert!(dmaregion::stats()[4] <= 1 + dmaregion::stats()[17]);
    assert_eq!(dmaregion::m153_live()[0], 0);
}
