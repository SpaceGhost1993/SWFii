//! Mission 130: memory and execution architecture (see notes/M130_ARCHITECTURE.md).
//!
//! A1/A2 census (DIAGNOSTIC builds with feature `census` only; WIIFLASH_VARIANT=census): a plan file
//! SD:/wiiflash/m130-census.txt (PC: WIIFLASH_M130_CENSUS=<file>) with lines
//!   census N        object census after update N -> m130-census-N.txt (full GC first: diagnostic runs only)
//!   census_every K  a census every K updates (at most 40)
//!   allocs A B      Wii allocation sites from update A to update B -> m130-allocs-A-B.txt (return-address chains)
//! Updates are counted by this module (one per player update the frontend runs: replayed updates during a replay).
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

#[cfg(feature = "census")]
use std::sync::Mutex;

/// Runtime switches (every build). Wii: SD:/wiiflash/m130-off.txt = every M130 runtime change off; m130-<name>-off.txt
/// one of them. PC harness: WIIFLASH_M130_OFF, WIIFLASH_M130_<NAME>_OFF. Names: recycle (D1 Stage3D frame storage reuse).
/// (Packed slots/vectors are opt-in build features since M131: build.py --compact-slots / --compact-vectors.)
fn apply(all: bool, off: &dyn Fn(&str) -> bool) {
    use std::sync::atomic::Ordering::Relaxed;
    wiiflash_gx::s3d::M130_RECYCLE.store(all && !off("recycle"), Relaxed);
    m131_apply(off);
}
/// Mission 131 switches (m131-<name>-off.txt; PC WIIFLASH_M131_<NAME>_OFF): cow (D1 copy-on-write BitmapData bands),
/// call (F1a lean calls from a per-method plan).
fn m131_apply(off: &dyn Fn(&str) -> bool) {
    use std::sync::atomic::Ordering::Relaxed;
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M131_COW.store(!off("m131-cow"), Relaxed);
    ruffle_core::wiiflash_m129::M131_CALL.store(!off("m131-call"), Relaxed);
    ruffle_core::wiiflash_m128_jit::M131_NUMINLINE.store(!off("m131-numinline"), Relaxed);
    ruffle_core::wiiflash_m128_jit::M131_VECINLINE.store(!off("m131-vecinline"), Relaxed);
    crate::dmaregion::m131_reserve_set(!off("m131-reserve"));
}
pub fn read_switches_in(dir: &str) {
    let at = |n: &str| crate::devcfg::marker_in(dir, &format!("{n}"));
    apply(!at("m130-off.txt"), &|n| match n.strip_prefix("m131-") {
        Some(m) => at(&format!("m131-{m}-off.txt")),
        None => at(&format!("m130-{n}-off.txt")),
    });
}
#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    apply(std::env::var_os("WIIFLASH_M130_OFF").is_none(), &|n| {
        match n.strip_prefix("m131-") {
            Some(m) => std::env::var_os(format!("WIIFLASH_M131_{}_OFF", m.to_ascii_uppercase())).is_some(),
            None => std::env::var_os(format!("WIIFLASH_M130_{}_OFF", n.to_ascii_uppercase())).is_some(),
        }
    });
}
/// The M130 line for Measure Gameplay / Record Performance / the timing log / the PC harness.
pub fn line() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    format!(
        "m130: slots {} vectors {} recycle {} (frames recycled {}); m131 cow {} (clones {} shared {} KiB, copies {} = {} KiB, copyPixels bands shared {} = {} KiB); m131 call {} (plan calls {}, other {}, method data {} B); m131 numinline {} (sites {}); m131 vecinline {} (state {}, sites {}, fail {} why {}); m131 reserve {} (held {}, taken {}, released {}, refill refused {}, served {})",
        if cfg!(feature = "compact-slots") { "packed" } else { "16B" },
        if cfg!(feature = "compact-vectors") { "packed" } else { "16B" },
        wiiflash_gx::s3d::M130_RECYCLE.load(Relaxed) as u8,
        wiiflash_gx::s3d::M130_RECYCLED.load(Relaxed),
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M131_COW.load(Relaxed) as u8,
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M131_COW_STATS[0].load(Relaxed),
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M131_COW_STATS[1].load(Relaxed),
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M131_COW_STATS[2].load(Relaxed),
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M131_COW_STATS[3].load(Relaxed),
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M131_COW_STATS[4].load(Relaxed),
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M131_COW_STATS[5].load(Relaxed),
        ruffle_core::wiiflash_m129::M131_CALL.load(Relaxed) as u8,
        ruffle_core::wiiflash_m129::M131_CALL_STATS[0].load(Relaxed),
        ruffle_core::wiiflash_m129::M131_CALL_STATS[1].load(Relaxed),
        ruffle_core::wiiflash_m129::m131_method_size(),
        ruffle_core::wiiflash_m128_jit::M131_NUMINLINE.load(Relaxed) as u8,
        ruffle_core::wiiflash_m128_jit::M131_NUMINLINE_SITES.load(Relaxed),
        ruffle_core::wiiflash_m128_jit::M131_VECINLINE.load(Relaxed) as u8,
        ruffle_core::wiiflash_m128_jit::m131_vec_state(),
        ruffle_core::wiiflash_m128_jit::M131_VEC_SITES.load(Relaxed),
        ruffle_core::wiiflash_m128_jit::M131_VEC_FAIL.load(Relaxed),
        ruffle_core::wiiflash_m128_jit::M131_VEC_WHY.load(Relaxed),
        crate::dmaregion::m131_reserve_on() as u8,
        crate::dmaregion::m131_reserve_held() as u8,
        crate::dmaregion::RES_STATS[0].load(Relaxed),
        crate::dmaregion::RES_STATS[1].load(Relaxed),
        crate::dmaregion::RES_STATS[2].load(Relaxed),
        crate::dmaregion::RES_STATS[3].load(Relaxed)
    )
}

#[cfg(feature = "census")]
#[derive(Default)]
pub(crate) struct Plan {
    census: Vec<u32>,
    every: u32,
    every_done: u32,
    allocs: Vec<(u32, u32)>,
    dir: String,
    n: u32,
}
#[cfg(feature = "census")]
pub(crate) static PLAN: Mutex<Option<Plan>> = Mutex::new(None);

/// Reads the census plan (no file = no census).
#[cfg(feature = "census")]
pub fn read_plan(path: &str, dir: &str) {
    let Ok(t) = std::fs::read_to_string(path) else { return };
    let mut p = Plan { dir: dir.to_string(), ..Default::default() };
    for l in t.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w.as_slice() {
            ["census", n] => {
                if let Ok(n) = n.parse() {
                    p.census.push(n)
                }
            }
            ["census_every", k] => {
                if let Ok(k) = k.parse() {
                    p.every = k
                }
            }
            ["allocs", a, b] => {
                if let (Ok(a), Ok(b)) = (a.parse(), b.parse()) {
                    p.allocs.push((a, b))
                }
            }
            _ => {}
        }
    }
    *PLAN.lock().unwrap() = Some(p);
}
#[cfg(not(feature = "census"))]
pub fn read_plan(_path: &str, _dir: &str) {}

/// Call once after every player update.
#[cfg(feature = "census")]
pub fn after_update(player: &mut ruffle_core::Player) {
    let mut g = PLAN.lock().unwrap();
    let Some(p) = g.as_mut() else { return };
    p.n += 1;
    let n = p.n;
    for &(a, b) in p.allocs.iter() {
        if n == a {
            atrace::start();
        }
        if n == b {
            let text = atrace::stop_text(a, b);
            let _ = std::fs::write(format!("{}/m130-allocs-{a}-{b}.txt", p.dir), text);
        }
    }
    let every = p.every > 0 && n % p.every == 0 && p.every_done < 40;
    if every {
        p.every_done += 1;
    }
    if every || p.census.contains(&n) {
        let t0 = std::time::Instant::now();
        let heap0 = crate::heap_current();
        let mut text = player.wiiflash_m130_census(&format!("update {n}"));
        text += &format!(
            "heap: Rust heap in use before the census GC {} KiB, after {} KiB, peak {} KiB; census took {} ms\n{}\n{}\n",
            heap0 / 1024,
            crate::heap_current() / 1024,
            crate::heap_peak() / 1024,
            t0.elapsed().as_millis(),
            crate::m124pool::line(),
            crate::m124pool::m130_classes()
        );
        let _ = std::fs::write(format!("{}/m130-census-{n}.txt", p.dir), text);
    }
}
#[cfg(not(feature = "census"))]
#[inline(always)]
pub fn after_update(_player: &mut ruffle_core::Player) {}

/// A2: allocation sites on the Wii (census builds): every Rust heap allocation while on (GC objects included: they
/// are Rust heap allocations) is counted by its chain of DEPTH return addresses (PowerPC back chain, host.c
/// wiiflash_m130_bt) in a fixed table in .bss (no heap use). Symbolised offline from the ELF.
#[cfg(feature = "census")]
pub mod atrace {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub const DEPTH: usize = 6;
    pub const SLOTS: usize = 2048;
    struct Tab {
        key: [[u32; DEPTH]; SLOTS],
        count: [u32; SLOTS],
        bytes: [u32; SLOTS],
        sizes: [u32; 24], // allocations by size: [2^k, 2^(k+1))
    }
    struct Shared(core::cell::UnsafeCell<Tab>);
    // SAFETY: only touched while BUSY is held (try-lock; a concurrent allocation is counted as dropped).
    unsafe impl Sync for Shared {}
    static T: Shared = Shared(core::cell::UnsafeCell::new(Tab {
        key: [[0; DEPTH]; SLOTS],
        count: [0; SLOTS],
        bytes: [0; SLOTS],
        sizes: [0; 24],
    }));
    static ON: AtomicBool = AtomicBool::new(false);
    static BUSY: AtomicBool = AtomicBool::new(false);
    static TOTAL: AtomicU32 = AtomicU32::new(0);
    static TOTAL_BYTES: AtomicU32 = AtomicU32::new(0);
    static DROPPED: AtomicU32 = AtomicU32::new(0);
    static FULL: AtomicU32 = AtomicU32::new(0);
    #[cfg(target_os = "rvl-ios")]
    unsafe extern "C" {
        fn wiiflash_m130_bt(out: *mut u32, n: i32) -> i32;
    }

    pub fn start() {
        while BUSY.swap(true, Relaxed) {}
        // zeroed in place (no 56 KiB temporary on the thread stack)
        unsafe { core::ptr::write_bytes(T.0.get(), 0, 1) };
        TOTAL.store(0, Relaxed);
        TOTAL_BYTES.store(0, Relaxed);
        DROPPED.store(0, Relaxed);
        FULL.store(0, Relaxed);
        BUSY.store(false, Relaxed);
        ON.store(true, Relaxed);
    }

    #[inline]
    pub fn record(size: usize) {
        if !ON.load(Relaxed) {
            return;
        }
        record_slow(size)
    }

    #[cold]
    #[inline(never)]
    fn record_slow(size: usize) {
        if BUSY.swap(true, Relaxed) {
            DROPPED.fetch_add(1, Relaxed);
            return;
        }
        let mut k = [0u32; DEPTH];
        #[cfg(target_os = "rvl-ios")]
        unsafe {
            wiiflash_m130_bt(k.as_mut_ptr(), DEPTH as i32);
        }
        TOTAL.fetch_add(1, Relaxed);
        TOTAL_BYTES.fetch_add(size as u32, Relaxed);
        let t = unsafe { &mut *T.0.get() };
        let b = (usize::BITS - size.max(1).leading_zeros() - 1) as usize;
        t.sizes[b.min(23)] += 1;
        let mut h: u32 = 0x811c9dc5;
        for a in k {
            h = (h ^ a).wrapping_mul(0x0100_0193);
        }
        let mut i = (h as usize) & (SLOTS - 1);
        let mut placed = false;
        for _ in 0..64 {
            if t.count[i] == 0 {
                t.key[i] = k;
            }
            if t.key[i] == k {
                t.count[i] += 1;
                t.bytes[i] = t.bytes[i].wrapping_add(size as u32);
                placed = true;
                break;
            }
            i = (i + 1) & (SLOTS - 1);
        }
        if !placed {
            FULL.fetch_add(1, Relaxed);
        }
        BUSY.store(false, Relaxed);
    }

    pub fn stop_text(a: u32, b: u32) -> String {
        ON.store(false, Relaxed);
        while BUSY.swap(true, Relaxed) {}
        let t = unsafe { &*T.0.get() };
        let mut idx: Vec<usize> = (0..SLOTS).filter(|&i| t.count[i] > 0).collect();
        idx.sort_by(|&x, &y| t.count[y].cmp(&t.count[x]));
        let mut s = format!(
            "M130 allocation sites, updates {a}..{b}: allocations {} bytes {} dropped (re-entry) {} not placed (table full) {}\nsizes (2^k bytes: count):",
            TOTAL.load(Relaxed),
            TOTAL_BYTES.load(Relaxed),
            DROPPED.load(Relaxed),
            FULL.load(Relaxed)
        );
        for (k, n) in t.sizes.iter().enumerate() {
            if *n > 0 {
                s += &format!(" {}:{}", 1u32 << k, n);
            }
        }
        s.push('\n');
        for i in idx {
            s += &format!("site {} {}", t.count[i], t.bytes[i]);
            for a in t.key[i] {
                s += &format!(" {a:08x}");
            }
            s.push('\n');
        }
        BUSY.store(false, Relaxed);
        s
    }
}
