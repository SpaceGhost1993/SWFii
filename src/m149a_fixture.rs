//! Mission 149 (A5): real SWF bodies (JFC trex 4.2 MB, FPAW2 10.6 MB, Raze 3 25.1 MB; read only from the owner's
//! library, skipped when absent) decompressed on the Wii memory model (src/wiimodel.rs: newlib dlmalloc over MEM1 then
//! MEM2) fragmented so that the largest free block is about H KiB (H = 128, 256, 512, 2048): blocks of H KiB fill the
//! heap, the rest is filled with 4 KiB / 256 B blocks, every other H block is freed.
//! For each body and H: the 1.48 contiguous decompression (one body block) and the M149 segmented one with pool sizes
//! 32/64/128/256 KiB. A segmented build must either give back the exact original bytes (SHA-256 over the logical
//! stream = SHA-256 of the contiguous body made before the model was installed) or fail as a load error (no panic) with
//! every byte it took given back (newlib free equal before and after). Printed: result, core, segments, largest
//! segment, memory used, pools halved, time.
//! Compiled only into the `region-tests` binary, run ALONE (`tools/run_tests_m149.py TAG --m149afixture`).
#![cfg(all(test, feature = "region-tests"))]
use crate::wiimodel;
use std::alloc::Layout;
use std::sync::atomic::Ordering::Relaxed;

const BODIES: &[&str] = &["jurrasic fight club/chars/trex.swf", "fancy_pants_adventure_world_2.swf", "raze-3-15979abf4.swf"];

struct Frag {
    keep: Vec<(*mut u8, Layout)>,
    big: Vec<*mut u8>,
}

/// The vectors are made before the heap is filled (no growth afterwards).
fn fragment(h_kib: usize) -> Frag {
    let lb = Layout::from_size_align(h_kib << 10, 8).unwrap();
    let mut big = Vec::with_capacity(4096);
    let mut keep = Vec::with_capacity(70000);
    loop {
        let b = unsafe { wiimodel::alloc(lb, false) };
        if b.is_null() {
            break;
        }
        big.push(b);
        assert!(big.len() < 4000);
    }
    for sz in [4usize << 10, 256] {
        let l = Layout::from_size_align(sz, 8).unwrap();
        loop {
            let p = unsafe { wiimodel::alloc(l, false) };
            if p.is_null() {
                break;
            }
            keep.push((p, l));
            assert!(keep.len() < 65000);
        }
    }
    for (i, &b) in big.iter().enumerate() {
        if i % 2 == 0 {
            unsafe { wiimodel::dealloc(b, lb) };
        } else {
            keep.push((b, lb));
        }
    }
    Frag { keep, big }
}

fn unfragment(f: Frag) {
    for &(p, l) in &f.keep {
        unsafe { wiimodel::dealloc(p, l) };
    }
    drop(f);
}

fn logical_sha(core: &[u8], segs: Option<&swf::wiiflash_seg::Segments>) -> String {
    let mut h = crate::profile_id::Sha256::new();
    swf::wiiflash_seg::for_each_logical(core, segs, &mut |b| { h.update(b); Ok(()) }, &mut |_, _| Ok(None)).unwrap();
    h.finish()
}

#[test]
fn m149a_fixture_segmented_bodies_under_fragmentation() {
    use swf::wiiflash_seg as g;
    let say = |l: String| println!("M149A FIXTURE | {l}");
    // the files and the reference hashes, before the model is installed (PC heap)
    let mut inputs = Vec::new();
    for name in BODIES {
        let Ok(raw) = std::fs::read(format!("{}/{name}", crate::m149_tests::LIB)) else { continue };
        let body = swf::decompress_swf(&raw[..]).expect("reference");
        let sha = crate::profile_id::sha256(&body.data);
        let len = body.data.len();
        // largest single tag of the root stream or of a sprite (the one block segmentation cannot split)
        let mut big = (0usize, 0u16);
        let mut scan = |s: &[u8], big: &mut (usize, u16)| {
            let mut p = 0;
            while p + 2 <= s.len() {
                let h = u16::from_le_bytes([s[p], s[p + 1]]);
                let (mut l, mut hl) = ((h & 0x3F) as usize, 2);
                if l == 0x3F && p + 6 <= s.len() { l = u32::from_le_bytes(s[p + 2..p + 6].try_into().unwrap()) as usize; hl = 6; }
                if (h >> 6) != 39 && l > big.0 { *big = (l, h >> 6); }
                if h >> 6 == 0 { break; }
                p += hl + l;
            }
        };
        // SwfBuf::data starts at the tag stream (the rect / frame rate / count are parsed into the header)
        scan(&body.data[..], &mut big);
        say(format!("{name}: largest tag {} KiB (code {})", big.0 >> 10, big.1));
        drop(body);
        inputs.push((name.rsplit('/').next().unwrap().to_string(), raw, sha, len));
    }
    if inputs.is_empty() {
        say("no game files: skipped".into());
        return;
    }
    assert!(wiimodel::install(wiimodel::Config { mem1_kib: 2048, mem2_kib: 61_440, pin1_kib: 0, stacks_kib: 0 }));
    let old_min = g::MIN_BODY.swap(0, Relaxed);
    let old_pool = g::POOL.load(Relaxed);
    let mut fails_ok = 0;
    for h in [128usize, 256, 512, 1280, 2048] {
        let f = fragment(h);
        say(format!("H {h} KiB: newlib free {} KiB, largest free {} KiB", wiimodel::newlib_free() >> 10, wiimodel::largest_free() >> 10));
        for (name, raw, sha, len) in &inputs {
            let free0 = wiimodel::newlib_free();
            let c = swf::decompress_swf(&raw[..]);
            say(format!("  {name} ({} KiB body) contiguous (1.48): {}", len >> 10,
                match &c { Ok(_) => "loaded".to_string(), Err(e) => format!("refused ({e})") }));
            drop(c);
            assert_eq!(wiimodel::newlib_free(), free0, "contiguous attempt gave everything back");
            for pool in [32usize << 10, 64 << 10, 128 << 10, 256 << 10] {
                g::POOL.store(pool, Relaxed);
                let halved0 = g::STATS[2].load(Relaxed);
                let t = std::time::Instant::now();
                let r = swf::read::wiiflash_decompress_swf_segmented(&raw[..]);
                let ms = t.elapsed().as_secs_f64() * 1e3;
                match r {
                    Ok((buf, Some(segs))) => {
                        let used = free0.saturating_sub(wiimodel::newlib_free());
                        let ok = logical_sha(&buf.data, Some(&segs)) == *sha;
                        say(format!("    pool {:3} KiB: LOADED, bytes {} | core {} KiB, {} segments, largest {} KiB, used {} KiB (body {} KiB), pools halved {}, {:.0} ms",
                            pool >> 10, if ok { "identical" } else { "DIFFERENT" }, buf.data.len() >> 10, segs.len(), segs.largest() >> 10,
                            used >> 10, len >> 10, g::STATS[2].load(Relaxed) - halved0, ms));
                        assert!(ok, "{name}: logical bytes differ");
                    }
                    Ok((_, None)) => panic!("not segmented"),
                    Err(e) => {
                        fails_ok += 1;
                        say(format!("    pool {:3} KiB: refused as a load error ({e}), pools halved {}, {:.0} ms", pool >> 10,
                            g::STATS[2].load(Relaxed) - halved0, ms));
                    }
                }
                assert_eq!(wiimodel::newlib_free(), free0, "{name}: everything given back after the attempt");
            }
        }
        unfragment(f);
    }
    g::MIN_BODY.store(old_min, Relaxed);
    g::POOL.store(old_pool, Relaxed);
    say(format!("done; {fails_ok} segmented attempts refused cleanly"));
}
