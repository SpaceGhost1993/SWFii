//! Mission 140: session-owned memory (A), AVM1 acceleration (B), full-resolution tiled BitmapData (C).
//! Runtime switches (empty files in SD:/wiiflash/; PC harness: WIIFLASH_M140_OFF / WIIFLASH_M140_<NAME>_OFF) are listed
//! where they are added.
//!   m140-off.txt            every M140 runtime change off
//!   m140-spare-off.txt      A: empty small-object pool pages are kept as spares between games too (M124 behaviour)
//!   m140-warm-off.txt       A: lazily built library statics (XML entity regexes) are built at first use (in a game)
//!   m140-avm1-off.txt      B: AVM1 set of an existing plain key takes the general path (four lookups)
//!   m140-tiles-on.txt       C (EXPERIMENTAL, off by default): BitmapData larger than 1024 drawn into at full resolution
//!                           in tiles (else M139: downscaled); m140-tile-256.txt / m140-tile-1024.txt: tile size
//!                           (default 512)
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// A: pool spare pages only inside a session (src/m124pool.rs KEEP_SPARE).
pub static SPARE_FIX: AtomicBool = AtomicBool::new(true);
/// A: library statics built at start-up (`warm_up`).
pub static WARM: AtomicBool = AtomicBool::new(true);

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    SPARE_FIX.store(all && !off("spare"), Relaxed);
    WARM.store(all && !off("warm"), Relaxed);
    ruffle_core::wiiflash_m140::B_SET.store(all && !off("avm1"), Relaxed);
    if !all {
        wiiflash_gx::backend::M140_TILES_ON.store(false, Relaxed);
    }
}

/// C: opt-in switches (not part of `apply`: these are off unless asked for).
fn apply_c(on: &dyn Fn(&str) -> Option<String>) {
    use wiiflash_gx::backend as b;
    // Mission 141: stored either way (Developer Settings can switch back to the defaults without a restart)
    b::M140_TILES_ON.store(on("tiles").is_some(), Relaxed);
    let s = on("tile").and_then(|v| v.parse::<u32>().ok());
    b::M140_TILE_SIZE_SET.store(s.is_some(), Relaxed); // Mission 144 (C12)
    let s = s.unwrap_or(512);
    b::M140_TILE_SIZE.store(s.clamp(64, 1024) & !3, Relaxed);
    if let Some(k) = on("cap").and_then(|v| v.parse::<usize>().ok()) {
        b::M140_TILE_CAP.store(k << 10, Relaxed);
    }
}

/// PC harness: WIIFLASH_M140_OFF / WIIFLASH_M140_<NAME>_OFF.
pub fn read_env() {
    apply_c(&|n| match n {
        "tiles" => std::env::var("WIIFLASH_M140_TILES").ok(),
        "tile" => std::env::var("WIIFLASH_M140_TILE").ok(),
        "cap" => std::env::var("WIIFLASH_M140_TILE_CAP_KIB").ok(),
        _ => None,
    });
    if std::env::var_os("WIIFLASH_M140_TILE_FORCE").is_some() {
        wiiflash_gx::backend::M140_TILE_FORCE.store(true, Relaxed); // PC tests only
    }
    apply(&|n| {
        let k = if n.is_empty() { "WIIFLASH_M140_OFF".to_string() } else { format!("WIIFLASH_M140_{}_OFF", n.to_uppercase()) };
        std::env::var_os(k).is_some()
    });
}

pub fn read_switches_in(dir: &str) {
    let has = |f: &str| crate::devcfg::marker_in(dir, &format!("{f}"));
    apply_c(&|n| match n {
        "tiles" => has("m140-tiles-on.txt").then(String::new),
        "tile" => if has("m140-tile-256.txt") { Some("256".into()) } else if has("m140-tile-512.txt") { Some("512".into()) } else if has("m140-tile-1024.txt") { Some("1024".into()) } else { None },
        _ => None,
    });
    apply(&|n| {
        let f = if n.is_empty() { "m140-off.txt".to_string() } else { format!("m140-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &format!("{f}"))
    });
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// A: start-up, before any game (src/m96.rs warm_up): application-lifetime library statics that would otherwise be
/// built lazily in the middle of a game's heap (A1 census: ruffle_common's XML entity regex, first XML use in JFC).
pub fn warm_up() {
    if WARM.load(Relaxed) {
        ruffle_core::wiiflash_m140::warm_statics();
    }
}

/// The export / harness line.
pub fn line() -> String {
    use wiiflash_gx::backend as b;
    let u = &b::M140_OVERSIZED_USE;
    let mut s = format!(
        "on: spare {} warm {} avm1 {} tiles {} (tile {}, cap {} KiB) | oversized bitmaps (> 1024): shown {} fill {} drawn into (M139 scaled) {}",
        SPARE_FIX.load(Relaxed) as u8,
        WARM.load(Relaxed) as u8,
        ruffle_core::wiiflash_m140::B_SET.load(Relaxed) as u8,
        b::M140_TILES_ON.load(Relaxed) as u8,
        b::M140_TILE_SIZE.load(Relaxed),
        b::M140_TILE_CAP.load(Relaxed) >> 10,
        u[0].load(Relaxed),
        u[1].load(Relaxed),
        u[2].load(Relaxed)
    );
    if b::M140_TILES_ON.load(Relaxed) {
        s.push_str(&format!(" | tiles live {} KiB peak {} KiB", b::M140_TILE_LIVE.load(Relaxed) >> 10, b::M140_TILE_PEAK.load(Relaxed) >> 10));
        for (n, c) in b::M140_TILE_NAMES.iter().zip(b::M140_TILE_STATS.iter()) {
            s.push_str(&format!(", {n} {}", c.load(Relaxed)));
        }
    }
    s
}

/// A: a game session starts (its SWF is about to be allocated): empty pool pages may be kept for bursts again.
pub fn session_start() {
    crate::m1552::session::begin();
    crate::m124pool::KEEP_SPARE.store(true, Relaxed);
}

/// A: the LAST pool step of a game's unload (after every unload free, before the heap trim): no more spare pages until
/// the next game, and the ones made by the unload's own frees go back to newlib.
pub fn session_end_pool() -> usize {
    if !SPARE_FIX.load(Relaxed) {
        return 0;
    }
    crate::m124pool::KEEP_SPARE.store(false, Relaxed);
    crate::dmaregion::pool_release_spare()
}

/// A1 (PC only, diagnostics): allocation-site tracer for ONE request size (WIIFLASH_M140_BT=<bytes>). Every allocation
/// (alloc, alloc_zeroed, realloc to) of exactly that size records a backtrace (captured unresolved, kept in PC-harness
/// memory outside the Wii memory model); the M140 census prints the backtrace of each survivor of that size.
#[cfg(not(target_os = "rvl-ios"))]
pub mod bt {
    use std::backtrace::Backtrace;
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    pub static SIZE: AtomicUsize = AtomicUsize::new(0);
    /// upper end of the traced size range (inclusive; WIIFLASH_M140_BT=<lo>-<hi>)
    pub static SIZE_HI: AtomicUsize = AtomicUsize::new(0);
    #[inline]
    fn traced(size: usize) -> bool {
        let s = SIZE.load(Relaxed);
        s != 0 && size >= s && size <= SIZE_HI.load(Relaxed).max(s)
    }
    static MAP: Mutex<Option<HashMap<usize, Backtrace>>> = Mutex::new(None);
    thread_local! { static IN: Cell<bool> = const { Cell::new(false) }; }

    fn guarded(f: impl FnOnce()) {
        let busy = IN.try_with(|c| c.replace(true)).unwrap_or(true);
        if busy {
            return;
        }
        crate::m102_harness_alloc(f);
        let _ = IN.try_with(|c| c.set(false));
    }
    #[inline]
    pub fn on_alloc(p: usize, size: usize) {
        super::peak::on_alloc(p, size);
        if !traced(size) || p == 0 {
            return;
        }
        guarded(|| {
            let b = Backtrace::force_capture();
            MAP.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(p, b);
        });
    }
    #[inline]
    pub fn on_free(p: usize, size: usize) {
        super::peak::on_free(p);
        if !traced(size) {
            return;
        }
        guarded(|| {
            let old = MAP.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.remove(&p));
            drop(old);
        });
    }
    /// The recorded allocation site of a live block (frames of SWFii/Ruffle code only, at most 14 lines).
    pub fn site(p: usize) -> Option<String> {
        let mut out = None;
        guarded(|| {
            let g = MAP.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(b) = g.as_ref().and_then(|m| m.get(&p)) {
                let text = format!("{b}");
                let keep: Vec<&str> = text.lines().map(str::trim)
                    .filter(|l| !l.starts_with("at ") && l.contains("::") && !l.contains(" std::") && !l.contains(" core::")
                        && !l.contains(" alloc::") && !l.contains("m140::bt") && !l.contains("GlobalAlloc") && !l.contains("__rust"))
                    .take(14).collect();
                out = Some(keep.join(" <- "));
            }
        });
        out
    }
}

/// Mission 156 (PC only, diagnostics): what is alive at a chosen heap size INSIDE an update, added up by call stack
/// (WIIFLASH_M156_PEAK=<first>-<last update>[:<KiB>]). Without KiB it only reports each update's highest heap; with it, the
/// first allocation that brings the heap to that size prints the blocks allocated since the first update and still alive
/// then (garbage of the running script included). One backtrace is kept per distinct stack, outside the memory model.
#[cfg(windows)]
pub mod peak {
    use std::backtrace::Backtrace;
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(false);
    pub static AT: AtomicUsize = AtomicUsize::new(0);
    struct T {
        live: HashMap<usize, (usize, u64)>,
        stacks: HashMap<u64, Backtrace>,
    }
    static M: Mutex<Option<T>> = Mutex::new(None);
    thread_local! { static IN: Cell<bool> = const { Cell::new(false) }; }
    unsafe extern "system" {
        fn RtlCaptureStackBackTrace(skip: u32, n: u32, out: *mut usize, hash: *mut u32) -> u16;
    }
    fn guarded(f: impl FnOnce()) {
        if IN.try_with(|c| c.replace(true)).unwrap_or(true) {
            return;
        }
        crate::m102_harness_alloc(f);
        let _ = IN.try_with(|c| c.set(false));
    }
    #[inline]
    pub fn on_alloc(p: usize, size: usize) {
        if ON.load(Relaxed) && p != 0 {
            slow(p, size);
        }
    }
    #[cold]
    fn slow(p: usize, size: usize) {
        guarded(|| {
            let mut a = [0usize; 48];
            let n = unsafe { RtlCaptureStackBackTrace(0, 48, a.as_mut_ptr(), std::ptr::null_mut()) } as usize;
            // the callers nearest to the allocation decide (a whole stack would split one site over every script path)
            let h = a[..n.min(24)].iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3));
            let mut g = M.lock().unwrap_or_else(|e| e.into_inner());
            let t = g.get_or_insert_with(|| T { live: HashMap::new(), stacks: HashMap::new() });
            t.live.insert(p, (size, h));
            t.stacks.entry(h).or_insert_with(Backtrace::force_capture);
            let at = AT.load(Relaxed);
            if at != 0 && crate::heap_current() + size >= at {
                AT.store(0, Relaxed);
                println!("peak: heap {} KiB\n{}", (crate::heap_current() + size) / 1024, table(t));
            }
        });
    }
    #[inline]
    pub fn on_free(p: usize) {
        if ON.load(Relaxed) {
            guarded(|| {
                if let Some(t) = M.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    t.live.remove(&p);
                }
            });
        }
    }
    fn table(t: &T) -> String {
        let mut per: HashMap<u64, (usize, usize)> = HashMap::new();
        for &(z, h) in t.live.values() {
            let e = per.entry(h).or_default();
            e.0 += 1;
            e.1 += z;
        }
        let mut by: HashMap<String, (usize, usize)> = HashMap::new();
        for (h, (n, z)) in per {
            let text = t.stacks.get(&h).map(|b| b.to_string()).unwrap_or_default();
            let keep: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.starts_with("at ") && !l.contains("m140") && !l.contains("CountingAlloc") && !l.contains("raw_vec")
                && (l.contains("ruffle") || l.contains("wiiflash") || l.contains("gc_arena"))).map(|l| l.split_once(": ").map_or(l, |x| x.1)).take(6).collect();
            let e = by.entry(keep.join(" <- ")).or_default();
            e.0 += n;
            e.1 += z;
        }
        let mut v: Vec<_> = by.into_iter().collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.1.1));
        let mut out = format!("peak-total {} KiB in {} blocks\n", v.iter().map(|x| x.1.1).sum::<usize>() / 1024, v.iter().map(|x| x.1.0).sum::<usize>());
        for (s, (n, b)) in v.iter().take(60) {
            out += &format!("peak-live {:6} KiB in {n:6} | {s}\n", b / 1024);
        }
        out
    }
    pub fn finish() {
        ON.store(false, Relaxed);
        guarded(|| {
            if let Some(t) = M.lock().unwrap_or_else(|e| e.into_inner()).take() {
                println!("after the last update:\n{}", table(&t));
            }
        });
    }
}
#[cfg(not(any(windows, target_os = "rvl-ios")))]
pub mod peak {
    pub fn on_alloc(_: usize, _: usize) {}
    pub fn on_free(_: usize) {}
}
