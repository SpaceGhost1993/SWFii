//! Mission 102 tests (child of `backend`): victim order, eligibility (drawn this frame, no source, keep lists = GX
//! fence), age pass with the bounded protection and per-pass bounds, freed-bytes accounting, deferred handles
//! (texture identical to a normal registration), the headroom gate with its demand pass, and the M99 backoff reset
//! after a free. The switches are global: every test holds the M97 test lock.
use super::*;
use ruffle_render::bitmap::{Bitmap, BitmapFormat};
use std::sync::atomic::Ordering::Relaxed as R;

fn lock() -> std::sync::MutexGuard<'static, ()> {
    super::m97_tests::LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn img(w: u32, h: u32, seed: u32) -> Bitmap<'static> {
    let mut s = seed | 1;
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..w * h {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        let a = (s >> 24) as u8;
        v.extend_from_slice(&[(s as u8).min(a), ((s >> 8) as u8).min(a), ((s >> 16) as u8).min(a), a]);
    }
    Bitmap::new(w, h, BitmapFormat::Rgba, v)
}

/// A registered bitmap with an exact rebuild source (as core gives SWF bitmaps).
fn reg(be: &mut GxRenderBackend<SoftDevice>, w: u32, h: u32, seed: u32) -> BitmapHandle {
    let hnd = be.register_bitmap(img(w, h, seed)).unwrap();
    be.wiiflash_set_bitmap_source(&hnd, Box::new(move || Some(img(w, h, seed))));
    hnd
}

fn tex(h: &BitmapHandle) -> (u32, u32, Vec<u8>) {
    let g = as_gx_bitmap(h).unwrap();
    let t = g.tex.borrow();
    (t.w, t.h, t.buf.0.as_slice()[..texels::tiled_size(t.w, t.h)].to_vec())
}

fn evicted(h: &BitmapHandle) -> bool {
    as_gx_bitmap(h).unwrap().m94.evicted.get()
}

fn set_last(h: &BitmapHandle, f: u64) {
    as_gx_bitmap(h).unwrap().m94.last.set(f);
}

fn defaults() {
    m102s::ON.store(true, R);
    m102s::AGE_ON.store(true, R);
    m102s::AGE_FRAMES.store(m102s::DEFAULT_AGE_FRAMES, R);
    m102s::HEADROOM.store(m102s::DEFAULT_HEADROOM, R);
    m102s::DEMAND.store(0, R);
    m102s::AVAIL_KIB.store(u32::MAX, R);
    m102s::FLOOR_KIB.store(m102s::DEFAULT_FLOOR_KIB, R);
    crate::device::M99_SIM_FAIL.store(false, R);
    // Mission 103: these tests check M102 behaviour (= m103-off; the M103 critical floor is wider, see m103_tests)
    m103s::ON.store(false, R);
    m102s::AVAIL_KIB.store(u32::MAX, R);
    // Mission 108: these tests check M102's age policy (= m108-evict-off; see m108_age_keeps_small_rebuilt_while_ample)
    m108e::ON.store(false, R);
}

/// Mission 108: while memory is ample an age pass keeps small textures that were rebuilt before (bounded by KEEP_MAX
/// per pass); first-time textures, large ones, and every pass while memory is not ample are evicted as in M102.
#[test]
fn m108_age_keeps_small_rebuilt_while_ample() {
    let _l = lock();
    defaults();
    m108e::ON.store(true, R);
    m102s::AGE_FRAMES.store(100, R);
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let fresh = reg(&mut be, 64, 64, 21); // never rebuilt: evicted
    let small = reg(&mut be, 64, 64, 22); // rebuilt once, 16 KiB: kept
    let big = reg(&mut be, 512, 512, 23); // rebuilt once, 1 MiB: evicted
    for h in [&small, &big] {
        as_gx_bitmap(h).unwrap().m94.rebuilds.set(1);
    }
    be.stats.frames = 10_000;
    for h in [&fresh, &small, &big] {
        set_last(h, 0);
    }
    let k0 = m108e::KEPT.load(R);
    be.m102_age_pass();
    assert!(evicted(&fresh) && evicted(&big) && !evicted(&small));
    assert_eq!(m108e::KEPT.load(R) - k0, 1);
    // not ample (last reading below 9 MiB): M102 policy, the small one goes too
    m102s::AVAIL_KIB.store(m108e::AMPLE_KIB - 1, R);
    be.m102_age_pass();
    assert!(evicted(&small));
    // pressure passes never keep (age == false)
    m102s::AVAIL_KIB.store(u32::MAX, R);
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let s2 = reg(&mut be, 64, 64, 24);
    as_gx_bitmap(&s2).unwrap().m94.rebuilds.set(1);
    be.stats.frames = 10_000;
    set_last(&s2, 0);
    be.m94_reclaim(1 << 20, 2);
    assert!(evicted(&s2));
    // the per-pass bound
    assert!(m108e::keep(1, m108e::SMALL, m108e::KEEP_MAX - m108e::SMALL));
    assert!(!m108e::keep(1, m108e::SMALL, m108e::KEEP_MAX - m108e::SMALL + 1));
    assert!(!m108e::keep(0, 1024, 0) && !m108e::keep(1, m108e::SMALL + 1, 0));
    defaults();
}

#[test]
fn m102_victims_least_recently_drawn_then_larger() {
    let _l = lock();
    defaults();
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let small_old = reg(&mut be, 64, 64, 1);
    let big_old = reg(&mut be, 256, 256, 2);
    let newer = reg(&mut be, 512, 512, 3);
    be.stats.frames = 1000;
    set_last(&small_old, 100);
    set_last(&big_old, 100);
    set_last(&newer, 500);
    // one texture's worth: same age -> the larger goes first (M94 would take the first registered)
    let (n, _) = be.m94_reclaim(1, 2);
    assert_eq!(n, 1);
    assert!(evicted(&big_old) && !evicted(&small_old) && !evicted(&newer));
    let (n, _) = be.m94_reclaim(1, 2);
    assert_eq!(n, 1);
    assert!(evicted(&small_old) && !evicted(&newer), "older before newer, whatever the size");
    // M102 off: M94 order (age, then kind and index)
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let a = reg(&mut be, 64, 64, 4);
    let b = reg(&mut be, 256, 256, 5);
    be.stats.frames = 1000;
    set_last(&a, 100);
    set_last(&b, 100);
    m102s::ON.store(false, R);
    let (n, _) = be.m94_reclaim(1, 2);
    m102s::ON.store(true, R);
    assert_eq!(n, 1);
    assert!(evicted(&a) && !evicted(&b));
}

#[test]
fn m102_never_evicts_drawn_this_frame_unsourced_or_while_gx_holds_textures() {
    let _l = lock();
    defaults();
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let drawn = reg(&mut be, 128, 128, 7);
    let no_src = be.register_bitmap(img(128, 128, 8)).unwrap();
    be.stats.frames = 50;
    set_last(&drawn, 49); // drawn in the frame that just ended (idle 1)
    set_last(&no_src, 0);
    let (n, f) = be.m94_reclaim(u64::MAX, 2);
    assert_eq!((n, f), (0, 0));
    assert!(!evicted(&drawn) && !evicted(&no_src));
    // GX fence: while the frame's keep lists hold textures, nothing is released
    set_last(&drawn, 0);
    be.keep_bitmaps.push(no_src.clone());
    let (n, _) = be.m94_reclaim(u64::MAX, 2);
    assert_eq!(n, 0);
    assert!(!evicted(&drawn));
    be.keep_bitmaps.clear();
    let (n, _) = be.m94_reclaim(u64::MAX, 2);
    assert_eq!(n, 1);
    assert!(evicted(&drawn));
}

#[test]
fn m102_freed_bytes_are_returned_and_counted() {
    let _l = lock();
    defaults();
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let a = reg(&mut be, 200, 100, 9);
    let cap = as_gx_bitmap(&a).unwrap().tex.borrow().buf.0.capacity() as u64;
    be.stats.frames = 400;
    set_last(&a, 0);
    let live0 = TEX_LIVE.load(R) as u64;
    let freed0 = crate::device::M99_FREED_KIB.load(R);
    let c0 = m102s::snapshot();
    let (n, f) = be.m94_reclaim(u64::MAX, 2);
    assert_eq!((n, f), (1, cap));
    assert_eq!(live0 - TEX_LIVE.load(R) as u64, cap, "texture accounting dropped by exactly the bytes reported");
    assert_eq!(crate::device::M99_FREED_KIB.load(R).wrapping_sub(freed0) as u64, cap >> 10, "the allocator got the block back");
    let c1 = m102s::snapshot();
    assert_eq!(c1[m102s::PRESS_EVICT].wrapping_sub(c0[m102s::PRESS_EVICT]), 1);
    assert_eq!(c1[m102s::PRESS_EVICT_KIB].wrapping_sub(c0[m102s::PRESS_EVICT_KIB]) as u64, cap / 1024);
    assert!(as_gx_bitmap(&a).unwrap().tex.borrow().buf.0.is_stand_in());
}

#[test]
fn m102_age_pass_threshold_protection_and_bounds() {
    let _l = lock();
    defaults();
    m102s::AGE_FRAMES.store(100, R);
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let young = reg(&mut be, 64, 64, 10);
    let old = reg(&mut be, 64, 64, 11);
    let rebuilt = reg(&mut be, 64, 64, 12);
    be.stats.frames = 1000;
    set_last(&young, 990); // idle 10, then 60 < 100
    set_last(&old, 850); // idle 150
    set_last(&rebuilt, 650); // idle 350: rebuilt 3 times -> needs 100 * 4 (cap 4x; M94 would need 800)
    as_gx_bitmap(&rebuilt).unwrap().m94.rebuilds.set(3);
    let c0 = m102s::snapshot();
    let (n, _) = be.m102_age_pass();
    assert_eq!(n, 1);
    assert!(evicted(&old) && !evicted(&young) && !evicted(&rebuilt));
    be.stats.frames = 1050; // rebuilt: idle 400 = 4x
    let (n, _) = be.m102_age_pass();
    assert_eq!(n, 1);
    assert!(evicted(&rebuilt) && !evicted(&young));
    let c1 = m102s::snapshot();
    assert_eq!(c1[m102s::AGE_EVICT].wrapping_sub(c0[m102s::AGE_EVICT]), 2);
    assert_eq!(c1[m102s::AGE_PASSES].wrapping_sub(c0[m102s::AGE_PASSES]), 2);
    // rebuilt at the next draw: identical texels, counted as a rebuild after an age eviction
    let ref_tex = {
        let mut b2 = GxRenderBackend::new(SoftDevice::new(1, 1));
        let h = b2.register_bitmap(img(64, 64, 11)).unwrap();
        tex(&h)
    };
    assert!(be.m94_bitmap_resident(&old));
    assert!(tex(&old) == ref_tex, "rebuilt texture identical");
    assert_eq!(m102s::snapshot()[m102s::REBUILD_AFTER_AGE].wrapping_sub(c1[m102s::REBUILD_AFTER_AGE]), 1);
    // bounded: at most AGE_MAX_TEX textures per pass
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let hs: Vec<_> = (0..m102s::AGE_MAX_TEX + 5).map(|i| reg(&mut be, 8, 8, 100 + i)).collect();
    be.stats.frames = 10_000;
    for h in &hs {
        set_last(h, 0);
    }
    let (n, _) = be.m102_age_pass();
    assert_eq!(n, m102s::AGE_MAX_TEX);
    // switches: age off, or every M102 change off -> no age eviction
    m102s::AGE_ON.store(false, R);
    assert_eq!(be.m102_age_pass(), (0, 0));
    m102s::AGE_ON.store(true, R);
    m102s::ON.store(false, R);
    assert_eq!(be.m102_age_pass(), (0, 0));
    defaults();
}

#[test]
fn m102_deferred_handle_builds_the_same_texture_later() {
    let _l = lock();
    defaults();
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let live0 = TEX_LIVE.load(R);
    let d = be.wiiflash_register_deferred(300, 70).expect("deferred handle");
    assert_eq!(TEX_LIVE.load(R), live0, "no texture memory until built");
    assert!(evicted(&d));
    be.wiiflash_set_bitmap_source(&d, Box::new(|| Some(img(300, 70, 42))));
    let c0 = m102s::snapshot();
    assert!(be.m94_bitmap_resident(&d));
    let normal = {
        let mut b2 = GxRenderBackend::new(SoftDevice::new(1, 1));
        let h = b2.register_bitmap(img(300, 70, 42)).unwrap();
        tex(&h)
    };
    assert!(tex(&d) == normal, "deferred texture = normal registration");
    assert_eq!(m102s::snapshot()[m102s::DEFERRED_BUILT].wrapping_sub(c0[m102s::DEFERRED_BUILT]), 1);
    // off: no deferred handles (M100: the registration error stands)
    m102s::ON.store(false, R);
    assert!(be.wiiflash_register_deferred(300, 70).is_none());
    defaults();
}

#[test]
fn m102_headroom_refusal_asks_for_room_and_backoff_resets_after_a_free() {
    let _l = lock();
    defaults();
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let a = reg(&mut be, 256, 256, 20);
    let idle = reg(&mut be, 256, 256, 21);
    be.stats.frames = 1000;
    set_last(&a, 0);
    set_last(&idle, 0);
    let cap = as_gx_bitmap(&a).unwrap().tex.borrow().buf.0.capacity() as u64;
    be.m94_reclaim(cap, 2);
    assert!(evicted(&a) && !evicted(&idle));
    // the rebuild is refused (simulated full heap): it asks the next safe point for texture + headroom
    crate::device::M99_SIM_FAIL.store(true, R);
    let c0 = m102s::snapshot();
    assert!(!be.m94_bitmap_resident(&a));
    let want = m102s::DEMAND.load(R) as u64;
    assert!(want >= m102s::DEFAULT_HEADROOM as u64 + (256 * 256 * 4) as u64);
    assert_eq!(m102s::snapshot()[m102s::HEADROOM_REFUSED].wrapping_sub(c0[m102s::HEADROOM_REFUSED]), 1);
    // backing off: the next draw does not try again yet
    be.stats.frames += 1;
    let s0 = m99g::snapshot()[m99g::SKIPPED];
    assert!(!be.m94_bitmap_resident(&a));
    assert_eq!(m99g::snapshot()[m99g::SKIPPED].wrapping_sub(s0), 1);
    // the demand pass between frames evicts the idle texture: memory came back, so the retry is immediate
    // (same frame: still inside the 2-frame backoff of the first failure)
    let (n, _) = be.m102_demand_pass(2);
    assert_eq!(n, 1);
    assert!(evicted(&idle));
    assert_eq!(m102s::DEMAND.load(R), 0);
    crate::device::M99_SIM_FAIL.store(false, R);
    let e0 = m99g::snapshot()[m99g::RETRY_FREED];
    assert!(be.m94_bitmap_resident(&a), "retried early after the free and built");
    assert_eq!(m99g::snapshot()[m99g::RETRY_FREED].wrapping_sub(e0), 1);
    defaults();
}

#[test]
fn m102_critical_pass_releases_only_rebuilt_textures_and_the_margin_holds_their_rebuild() {
    let _l = lock();
    defaults();
    let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
    let first = reg(&mut be, 256, 256, 60); // first build, drawn last frame: never released by the critical pass
    let rebuilt = reg(&mut be, 256, 256, 61); // rebuilt once, drawn last frame
    let rebuilt_small = reg(&mut be, 64, 64, 62); // rebuilt once, drawn last frame, smaller
    be.stats.frames = 500;
    for h in [&first, &rebuilt, &rebuilt_small] {
        set_last(h, 499); // idle 1
    }
    as_gx_bitmap(&rebuilt).unwrap().m94.rebuilds.set(1);
    as_gx_bitmap(&rebuilt_small).unwrap().m94.rebuilds.set(1);
    // a normal hard pass (idle >= 2) finds nothing: everything was drawn in the last frame
    assert_eq!(be.m94_reclaim(u64::MAX, 2).0, 0);
    let c0 = m102s::snapshot();
    // drawn in the CURRENT frame (idle 0): untouchable even for the critical pass
    set_last(&rebuilt, 500);
    assert_eq!(be.m102_critical_pass(1).0, 1);
    assert!(evicted(&rebuilt_small) && !evicted(&rebuilt) && !evicted(&first));
    set_last(&rebuilt, 499);
    let (n, f) = be.m102_critical_pass(u64::MAX);
    assert_eq!(n, 1, "only the rebuilt texture; the first build stays");
    assert!(evicted(&rebuilt) && !evicted(&first));
    assert_eq!(f, texels::tiled_size(256, 256) as u64);
    let c1 = m102s::snapshot();
    assert_eq!(c1[m102s::CRIT_PASSES].wrapping_sub(c0[m102s::CRIT_PASSES]), 2);
    assert_eq!(c1[m102s::CRIT_EVICT].wrapping_sub(c0[m102s::CRIT_EVICT]), 2);
    // margin: with FLOOR + MARGIN + texture not obtainable, the rebuild is held back (no probe, no decode)
    let need = (texels::tiled_size(256, 256) >> 10) as u32 + 1 + m102s::FLOOR_KIB.load(R) + m102s::MARGIN_KIB;
    m102s::AVAIL_KIB.store(need - 1, R);
    assert!(!be.m94_bitmap_resident(&rebuilt));
    assert_eq!(m102s::snapshot()[m102s::CRIT_GATE].wrapping_sub(c1[m102s::CRIT_GATE]), 1);
    // enough room: rebuilt (identical texels), and the room estimate drops by its size
    be.stats.frames = 10_000; // past the M99 backoff
    m102s::AVAIL_KIB.store(need + 100, R);
    assert!(be.m94_bitmap_resident(&rebuilt));
    assert_eq!(m102s::AVAIL_KIB.load(R), need + 100 - ((texels::tiled_size(256, 256) >> 10) as u32 + 1));
    let ref_tex = {
        let mut b2 = GxRenderBackend::new(SoftDevice::new(1, 1));
        let h = b2.register_bitmap(img(256, 256, 61)).unwrap();
        tex(&h)
    };
    assert!(tex(&rebuilt) == ref_tex);
    // a deferred first build is never held back by the margin
    let d = be.wiiflash_register_deferred(128, 128).unwrap();
    be.wiiflash_set_bitmap_source(&d, Box::new(|| Some(img(128, 128, 63))));
    m102s::AVAIL_KIB.store(0, R);
    assert!(be.m94_bitmap_resident(&d));
    // off: no critical pass
    m102s::ON.store(false, R);
    set_last(&rebuilt, 1);
    assert_eq!(be.m102_critical_pass(u64::MAX), (0, 0));
    defaults();
}

/// Mission 156 (H1/I1): the load of the owner's export (Super Mario 63, beta 1.55.2): an animation of 300 pictures, each
/// with its own radial gradient, three new ones per frame. The pressure rule in force until then (idle 120 frames) frees
/// nothing: every texture was drawn within 100 frames. The trim bounds them, never takes one drawn in the last frame, and
/// a texture that comes back has the same bytes.
#[test]
fn m156_gradient_animation_stays_bounded() {
    let _l = lock();
    defaults();
    let mut rng = super::m97_tests::Rng(0x1560_9ad);
    let run = |rng: &mut super::m97_tests::Rng, trim: bool| {
        let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
        let slots: Vec<Rc<GradSlot>> = (0..300u32).map(|i| {
            let mut g = super::m97_tests::random_gradient(rng);
            g.gradient_type = ruffle_render::shape_utils::GradientType::Radial;
            g.repeat_mode = swf::GradientSpread::Pad;
            let s = Rc::new(GradSlot {
                tex: RefCell::new(None), gradient: g, domain: [0.0, 1.0, 0.0, 1.0], key: i.to_be_bytes().to_vec(), w: 128, h: 128,
                last: Cell::new(0), rebuilds: Cell::new(0), m102_age: Cell::new(false), m136_evict_at: Cell::new(0), m136_gap: Cell::new(0),
            });
            be.grad_cache.insert(s.key.clone(), (Rc::downgrade(&s), 0, 0, false, [0.0, 1.0, 0.0, 1.0]));
            s
        }).collect();
        let (mut most, mut bytes) = (0u64, Vec::new());
        for f in 1..=250usize {
            be.stats.frames = f as u64 + 1000;
            let now: Vec<usize> = (0..3).map(|k| (f * 3 + k) % 300).collect();
            for &i in &now {
                let t = be.m94_grad_tex(&slots[i]).unwrap();
                slots[i].last.set(be.stats.frames);
                if f > 200 {
                    bytes.push(t.buf.0.as_slice().to_vec());
                }
            }
            most = most.max(be.m94_census()[1]);
            if f % 8 == 0 {
                if trim {
                    be.m156_gradient_trim(m156g::KEEP);
                    assert!(be.m94_census()[1] <= m156g::KEEP >> 10);
                    assert!(now.iter().all(|&i| slots[i].tex.borrow().is_some()), "drawn in this frame: kept");
                } else {
                    be.m94_reclaim(2 << 20, 120);
                }
            }
        }
        (most, bytes)
    };
    let seed = rng.0;
    let (old_kib, a) = run(&mut rng, false);
    rng.0 = seed;
    let (new_kib, b) = run(&mut rng, true);
    assert!(a == b, "a texture that came back differs");
    assert!(old_kib >= 300 * 64, "the old rule kept {old_kib} KiB");
    assert!(new_kib <= (m156g::KEEP >> 10) + 8 * 3 * 65, "the trim let {new_kib} KiB pile up");
    defaults();
}
