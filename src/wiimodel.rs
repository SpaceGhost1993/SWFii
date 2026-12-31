//! Mission 115 (O1.a): the PC harness's Wii memory model (WIIFLASH_M115_MODEL; PC only).
//!
//! Before M115 the PC "Wii model" was a byte counter (WIIFLASH_M94_HEAP_LIMIT_KIB) on top of the PC's own allocator, so
//! a run could pass on the PC and fail on the Wii for lack of ONE large free block (FPA2, M114). This model replaces the
//! allocator under CountingAlloc with what the Wii has:
//!  - newlib's malloc: a dlmalloc (crates/dlmalloc-model, the dlmalloc 0.2.14 algorithm, best fit, coalescing, top
//!    chunk, trim above 128 KiB, 4 KiB sbrk steps) over
//!  - libogc's sbrk: MEM1's arena first (13,071 KiB, newlib region 1 of the Wii heap walk), then MEM2 for good
//!    (once a request does not fit MEM1, MEM1's remainder is never used again);
//!  - MEM2's arena (53,011 KiB = newlib's MEM2 span + MEM2 left + GX region span in the M114 exports) shared with the
//!    GX DMA region (src/dmaregion.rs), which grows down from Arena2Hi while sbrk grows up from Arena2Lo (same code,
//!    the hooks read this model's Arena2Lo/Hi);
//!  - boot: C allocations made before the player (pin1, MEM1 bottom) and the three libogc thread stacks + control
//!    blocks (1,347 KiB in the exports), allocated through the model first;
//!  - the M100 Rust budget (61,574 KiB) stays the CountingAlloc limit.
//! MEM1 and MEM2 are one reservation, MEM1 first, so every newlib block lies below the GX region (as 0x80.. < 0x90..),
//! which src/dmaregion.rs's ownership test relies on. PC-harness-only buffers (m102_harness_alloc scopes) stay in the
//! PC allocator; frees are routed by address.
//! Readings for the M94 pressure controller and the reports: newlib free inside the heap + MEM2 left + region free,
//! largest free block (trial allocations, as host.c's largest_block_trials), refusals.
#![cfg(not(target_os = "rvl-ios"))]
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};

pub static ON: AtomicBool = AtomicBool::new(false);
static BASE1: AtomicUsize = AtomicUsize::new(0);
static SIZE1: AtomicUsize = AtomicUsize::new(0);
static BRK1: AtomicUsize = AtomicUsize::new(0);
static BASE2: AtomicUsize = AtomicUsize::new(0);
static SIZE2: AtomicUsize = AtomicUsize::new(0);
static BRK2: AtomicUsize = AtomicUsize::new(0);
static HI2: AtomicUsize = AtomicUsize::new(0);
static IN_MEM2: AtomicBool = AtomicBool::new(false);
/// MEM1 handed to malloc at boot (host.c mem1_claim).
pub static CLAIMED1: AtomicUsize = AtomicUsize::new(0);
/// Counters: sbrk calls, sbrk failures, malloc refusals (null), bytes in use (chunk sizes), smallest largest-free seen.
pub static SBRK_N: AtomicUsize = AtomicUsize::new(0);
pub static SBRK_FAIL: AtomicUsize = AtomicUsize::new(0);
pub static REFUSED: AtomicUsize = AtomicUsize::new(0);
pub static REFUSED_MAX: AtomicUsize = AtomicUsize::new(0);
pub static IN_USE: AtomicUsize = AtomicUsize::new(0);
pub static MIN_LARGEST: AtomicUsize = AtomicUsize::new(usize::MAX);

/// libogc's sbrk / the GX region's critical section (interrupts off on the Wii).
static RLOCK: AtomicBool = AtomicBool::new(false);
fn rlock() -> u32 {
    while RLOCK.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
        std::hint::spin_loop();
    }
    0
}
fn runlock(_: u32) {
    RLOCK.store(false, Release);
}

struct Sys;
unsafe impl dlmalloc::Allocator for Sys {
    fn alloc(&self, size: usize) -> (*mut u8, usize, u32) {
        let k = rlock();
        let r = sbrk(size);
        runlock(k);
        r
    }
    fn remap(&self, _ptr: *mut u8, _old: usize, _new: usize, _can_move: bool) -> *mut u8 {
        std::ptr::null_mut()
    }
    fn free_part(&self, ptr: *mut u8, old: usize, new: usize) -> bool {
        let k = rlock();
        let r = unsbrk(ptr as usize, old, new);
        runlock(k);
        r
    }
    fn free(&self, ptr: *mut u8, size: usize) -> bool {
        let k = rlock();
        let r = unsbrk(ptr as usize, size, 0);
        runlock(k);
        r
    }
    fn can_release_part(&self, _flags: u32) -> bool {
        true
    }
    fn allocates_zeros(&self) -> bool {
        false
    }
    fn page_size(&self) -> usize {
        4096
    }
}

/// libogc sbrk(+size): MEM1 while it fits, then MEM2 for good; MEM2 up to Arena2Hi (the GX region below it lowers it).
fn sbrk(size: usize) -> (*mut u8, usize, u32) {
    SBRK_N.fetch_add(1, Relaxed);
    if !IN_MEM2.load(Relaxed) {
        let b = BRK1.load(Relaxed);
        if b + size <= SIZE1.load(Relaxed) {
            BRK1.store(b + size, Relaxed);
            return ((BASE1.load(Relaxed) + b) as *mut u8, size, 0);
        }
        IN_MEM2.store(true, Relaxed);
    }
    let b = BRK2.load(Relaxed);
    if b + size <= HI2.load(Relaxed) {
        BRK2.store(b + size, Relaxed);
        return ((BASE2.load(Relaxed) + b) as *mut u8, size, 0);
    }
    SBRK_FAIL.fetch_add(1, Relaxed);
    (std::ptr::null_mut(), 0, 0)
}

/// sbrk(-n) from free_part/free: only the end of the current arena moves back (MEM1 never, once in MEM2).
fn unsbrk(p: usize, old: usize, new: usize) -> bool {
    let end = p + old;
    if IN_MEM2.load(Relaxed) {
        let b2 = BASE2.load(Relaxed);
        if end == b2 + BRK2.load(Relaxed) && p >= b2 {
            BRK2.store(BRK2.load(Relaxed) - (old - new), Relaxed);
            return true;
        }
        return false;
    }
    let b1 = BASE1.load(Relaxed);
    if end == b1 + BRK1.load(Relaxed) && p >= b1 {
        BRK1.store(BRK1.load(Relaxed) - (old - new), Relaxed);
        return true;
    }
    false
}

struct Heap(UnsafeCell<Option<dlmalloc::Dlmalloc<Sys>>>);
// SAFETY: only touched under HLOCK.
unsafe impl Sync for Heap {}
static HEAP: Heap = Heap(UnsafeCell::new(None));
static HLOCK: AtomicBool = AtomicBool::new(false);
fn with_heap<R>(f: impl FnOnce(&mut dlmalloc::Dlmalloc<Sys>) -> R) -> R {
    while HLOCK.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
        std::hint::spin_loop();
    }
    // SAFETY: HLOCK held; installed before ON is set.
    let r = f(unsafe { (*HEAP.0.get()).as_mut().expect("Mission 115 model heap") });
    HLOCK.store(false, Release);
    r
}

/// Model configuration (KiB). Defaults from the M114 Wii exports (see the module comment).
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub mem1_kib: usize,
    pub mem2_kib: usize,
    pub pin1_kib: usize,
    pub stacks_kib: usize,
}
impl Default for Config {
    fn default() -> Self {
        Config { mem1_kib: 13_071, mem2_kib: 53_011, pin1_kib: 2_139, stacks_kib: 1_347 }
    }
}
impl Config {
    /// "mem1=..,mem2=..,pin1=..,stacks=.." (KiB; any subset; "1" = defaults).
    pub fn parse(s: &str) -> Config {
        let mut c = Config::default();
        for kv in s.split(',') {
            let mut it = kv.splitn(2, '=');
            let (k, v) = (it.next().unwrap_or("").trim(), it.next().and_then(|v| v.trim().parse::<usize>().ok()));
            if let Some(v) = v {
                match k {
                    "mem1" => c.mem1_kib = v,
                    "mem2" => c.mem2_kib = v,
                    "pin1" => c.pin1_kib = v,
                    "stacks" => c.stacks_kib = v,
                    _ => {}
                }
            }
        }
        c
    }
}

/// Install the model (once, at the start of the process, before the player allocates).
pub fn install(cfg: Config) -> bool {
    if ON.load(Acquire) {
        return true;
    }
    let (s1, s2) = ((cfg.mem1_kib << 10) & !4095, (cfg.mem2_kib << 10) & !4095);
    let Ok(l) = Layout::from_size_align(s1 + s2, 4096) else { return false };
    let p = unsafe { System.alloc(l) };
    if p.is_null() {
        return false;
    }
    BASE1.store(p as usize, Relaxed);
    SIZE1.store(s1, Relaxed);
    BASE2.store(p as usize + s1, Relaxed);
    SIZE2.store(s2, Relaxed);
    HI2.store(s2, Relaxed);
    let mut d = dlmalloc::Dlmalloc::new_with_allocator(Sys);
    d.set_granularity(4096);
    d.set_max_release_check_rate(0); // no periodic segment release (newlib has none)
    unsafe { *HEAP.0.get() = Some(d) };
    ON.store(true, Release);
    // boot: C allocations at MEM1's bottom before the claim (Wii FATAL lines: MEM1 13,071 - claimed 10,868 - 64 margin)
    for kib in [cfg.pin1_kib] {
        if kib != 0 {
            let q = with_heap(|h| unsafe { h.malloc(kib << 10, 32) });
            if !q.is_null() {
                IN_USE.fetch_add(unsafe { dlmalloc::Dlmalloc::<Sys>::m115_chunk_size(q) }, Relaxed);
            }
        }
    }
    // host.c mem1_claim (M46/M47): MEM1's remainder minus 64 KiB malloc'd once and freed, trimming off, so all of MEM1
    // stays in newlib's free lists when the heap later moves to MEM2.
    let left1 = SIZE1.load(Relaxed) - BRK1.load(Relaxed);
    if left1 > 128 << 10 {
        let n = left1 - (64 << 10);
        with_heap(|h| unsafe {
            let q = h.malloc(n, 8);
            if !q.is_null() {
                h.free(q, n, 8);
            }
        });
        CLAIMED1.store(left1 - (SIZE1.load(Relaxed) - BRK1.load(Relaxed)), Relaxed);
    }
    // then the libogc thread stacks + control blocks of the player/audio/flip threads (never freed while the app runs)
    if cfg.stacks_kib != 0 {
        let q = with_heap(|h| unsafe { h.malloc(cfg.stacks_kib << 10, 32) });
        if !q.is_null() {
            IN_USE.fetch_add(unsafe { dlmalloc::Dlmalloc::<Sys>::m115_chunk_size(q) }, Relaxed);
        }
    }
    true
}

/// GX DMA region over the model's MEM2 (Arena2Lo = newlib's MEM2 end, Arena2Hi lowered by the region).
pub fn install_region() {
    let hooks = crate::dmaregion::Hooks {
        arena_lo: || BRK2.load(Relaxed) as u32,
        arena_hi: || HI2.load(Relaxed) as u32,
        set_arena_hi: |v| HI2.store(v as usize, Relaxed),
        enter: rlock,
        exit: runlock,
    };
    unsafe { crate::dmaregion::install(hooks, BASE2.load(Relaxed)) };
}

#[inline]
fn in_harness() -> bool {
    // Mission 155.2: nor the PC stand-in for the GPU's own memory (EFB, depth), which no console heap holds
    crate::m102_in_harness() || wiiflash_gx::soft::PC_DEVICE.load(Relaxed) != 0
}

/// True if `p` came from the model's arenas (region blocks are filtered out before this is asked).
#[inline]
pub fn owns(p: *mut u8) -> bool {
    let a = p as usize;
    let b = BASE1.load(Relaxed);
    a >= b && a < b + SIZE1.load(Relaxed) + SIZE2.load(Relaxed)
}

fn note_refusal(size: usize) {
    REFUSED.fetch_add(1, Relaxed);
    REFUSED_MAX.fetch_max(size, Relaxed);
    // one allocation-free stderr line per refusal (the model's state at that moment)
    struct Buf([u8; 320], usize);
    impl std::fmt::Write for Buf {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            let n = s.len().min(self.0.len() - self.1);
            self.0[self.1..self.1 + n].copy_from_slice(&s.as_bytes()[..n]);
            self.1 += n;
            Ok(())
        }
    }
    let mut b = Buf([0; 320], 0);
    let (big, nfree, _) = with_heap(|h| h.m115_walk());
    let (fp, top) = with_heap(|h| (h.m115_footprint(), h.m115_topsize()));
    let (m2, m1) = arena_left();
    let _ = std::fmt::Write::write_fmt(&mut b, format_args!(
        "M115 model REFUSED {} B: heap {} KiB in use {} KiB, largest free chunk {} KiB ({} pieces), top {} KiB, MEM1 left {} KiB, MEM2 left {} KiB (Arena2Hi {} KiB), heap in {}
",
        size, fp >> 10, IN_USE.load(Relaxed) >> 10, big >> 10, nfree, top >> 10, m1 >> 10, m2 >> 10, HI2.load(Relaxed) >> 10,
        if IN_MEM2.load(Relaxed) { "MEM2" } else { "MEM1" }));
    let _ = std::io::Write::write_all(&mut std::io::stderr(), &b.0[..b.1]);
    // Mission 151R (PC model only, diagnostic): WIIFLASH_M151R_BT_KIB=<n> prints who asked, for refusals >= n KiB
    // (the backtrace's own memory comes from the host allocator, outside the model)
    let min = BT_MIN.load(Relaxed);
    if min != 0 && size >= min && !in_harness() {
        crate::m151r_host_scope(|| eprintln!("M151R refusal backtrace ({size} B):\n{}", std::backtrace::Backtrace::force_capture()));
    }
}

/// Mission 151R: the WIIFLASH_M151R_BT_KIB threshold in bytes (0 = off).
pub static BT_MIN: AtomicUsize = AtomicUsize::new(0);

/// newlib malloc / memalign.
/// # Safety
/// As GlobalAlloc::alloc.
pub unsafe fn alloc(l: Layout, zero: bool) -> *mut u8 {
    if !ON.load(Relaxed) || in_harness() {
        return unsafe { if zero { System.alloc_zeroed(l) } else { System.alloc(l) } };
    }
    let p = with_heap(|h| unsafe { if zero { h.calloc(l.size(), l.align()) } else { h.malloc(l.size(), l.align()) } });
    if p.is_null() {
        note_refusal(l.size());
    } else {
        IN_USE.fetch_add(unsafe { dlmalloc::Dlmalloc::<Sys>::m115_chunk_size(p) }, Relaxed);
    }
    p
}

/// # Safety
/// As GlobalAlloc::dealloc.
pub unsafe fn dealloc(p: *mut u8, l: Layout) {
    if !ON.load(Relaxed) || !owns(p) {
        return unsafe { System.dealloc(p, l) };
    }
    IN_USE.fetch_sub(unsafe { dlmalloc::Dlmalloc::<Sys>::m115_chunk_size(p) }, Relaxed);
    with_heap(|h| unsafe { h.free(p, l.size(), l.align()) });
}

/// newlib realloc (in place into the next free chunk or the top when possible, else malloc + copy + free).
/// # Safety
/// As GlobalAlloc::realloc.
pub unsafe fn realloc(p: *mut u8, l: Layout, new: usize) -> *mut u8 {
    if !ON.load(Relaxed) || !owns(p) {
        return unsafe { System.realloc(p, l, new) };
    }
    let old = unsafe { dlmalloc::Dlmalloc::<Sys>::m115_chunk_size(p) };
    let q = with_heap(|h| unsafe { h.realloc(p, l.size(), l.align(), new) });
    if q.is_null() {
        note_refusal(new);
    } else {
        IN_USE.fetch_sub(old, Relaxed);
        IN_USE.fetch_add(unsafe { dlmalloc::Dlmalloc::<Sys>::m115_chunk_size(q) }, Relaxed);
    }
    q
}

/// newlib's free bytes inside its heap (mallinfo fordblks): footprint minus chunks in use.
pub fn newlib_free() -> usize {
    if !ON.load(Relaxed) {
        return 0;
    }
    with_heap(|h| h.m115_footprint()).saturating_sub(IN_USE.load(Relaxed))
}

/// Unused MEM2 arena (Arena2Hi - Arena2Lo) and unused MEM1 arena.
pub fn arena_left() -> (usize, usize) {
    let m2 = HI2.load(Relaxed).saturating_sub(BRK2.load(Relaxed));
    let m1 = if IN_MEM2.load(Relaxed) { 0 } else { SIZE1.load(Relaxed) - BRK1.load(Relaxed) };
    (m2, m1)
}

/// The Wii's memory reading (src/wii.rs, M108 exact form): newlib free + unused MEM2 + region free, capped by the budget.
pub fn reading() -> Option<usize> {
    if !ON.load(Relaxed) {
        return None;
    }
    let region = crate::dmaregion::stats()[3] as usize;
    let v = newlib_free() + arena_left().0 + region;
    Some(crate::m94::budget_avail().map_or(v, |b| b.min(v)))
}

/// Largest block malloc can give now (heap walk, no allocation): the best of a free chunk inside the heap and the top
/// chunk plus the unused arena after it (MEM1's until the switch, then MEM2's). Records the smallest seen.
pub fn largest_free() -> usize {
    if !ON.load(Relaxed) {
        return 0;
    }
    let (big, _, _) = with_heap(|h| h.m115_walk());
    let (m2, m1) = arena_left();
    let top = with_heap(|h| h.m115_topsize());
    // newlib asks sbrk for the whole request (top is not counted toward it), so top and the unused arena are
    // separate candidates; before the switch a request too big for MEM1 opens a new segment in MEM2
    let grow = top.max(if IN_MEM2.load(Relaxed) { m2 } else { m1.max(m2) });
    // usable bytes of a chunk = size - 8 (header), as a malloc of that size would get
    let r = big.saturating_sub(8).max(grow.saturating_sub(8));
    MIN_LARGEST.fetch_min(r, Relaxed);
    r
}

/// malloc_trim (M98 at unload).
pub fn trim(pad: usize) -> bool {
    ON.load(Relaxed) && with_heap(|h| unsafe { h.trim(pad) })
}

/// One report line.
pub fn line() -> String {
    if !ON.load(Relaxed) {
        return "M115 model off".into();
    }
    let (m2, m1) = arena_left();
    let lf = largest_free();
    let fp = with_heap(|h| h.m115_footprint());
    let (_, nfree, _) = with_heap(|h| h.m115_walk());
    format!(
        "M115 model (MEM1 claimed at boot {} KiB): newlib heap {} KiB (in use {} KiB, free inside {} KiB in {} pieces, top {} KiB) | MEM1 left {} KiB, MEM2 left {} KiB, heap in {} | GX region {} | largest free block {} KiB (smallest seen {} KiB) | sbrk {} (failed {}) | malloc refusals {} (largest {} KiB)",
        CLAIMED1.load(Relaxed) >> 10, fp >> 10, IN_USE.load(Relaxed) >> 10, newlib_free() >> 10, nfree, with_heap(|h| h.m115_topsize()) >> 10, m1 >> 10, m2 >> 10,
        if IN_MEM2.load(Relaxed) { "MEM2" } else { "MEM1" }, crate::dmaregion::report_line(), lf >> 10,
        MIN_LARGEST.load(Relaxed).min(lf) >> 10, SBRK_N.load(Relaxed), SBRK_FAIL.load(Relaxed), REFUSED.load(Relaxed),
        REFUSED_MAX.load(Relaxed) >> 10
    )
}

/// Heap map for reports (PC): free pieces of >= 256 KiB and the in-use chunks between them, as offsets from MEM1/MEM2.
pub fn map_line() -> String {
    if !ON.load(Relaxed) {
        return String::new();
    }
    // collect without allocating inside the walk (fixed array), format afterwards
    let mut v = [(0usize, 0usize, false); 256];
    let mut n = 0usize;
    let mut run_used = (0usize, 0usize); // in-use chunks/bytes since the last listed free piece
    let mut used_runs = [(0usize, 0usize); 256];
    let mut last = (0usize, 0usize);
    with_heap(|h| h.m115_each(&mut |a, sz, used| {
        last = (a, sz); // the walk ends with top
        if used {
            run_used.0 += 1;
            run_used.1 += sz;
        } else if sz >= 256 << 10 && n < 256 {
            v[n] = (a, sz, false);
            used_runs[n] = run_used;
            run_used = (0, 0);
            n += 1;
        }
    }));
    let (b1, s1, b2) = (BASE1.load(Relaxed), SIZE1.load(Relaxed), BASE2.load(Relaxed));
    let mut out = String::from("M115 heap map (free >= 256 KiB, with the in-use chunks before each):");
    for i in 0..n {
        let (a, sz, _) = v[i];
        let (arena, off) = if a < b1 + s1 { ("MEM1", a - b1) } else { ("MEM2", a - b2) };
        out += &format!(" [{} used {} KiB] free {} KiB @{arena}+{} KiB |", used_runs[i].0, used_runs[i].1 >> 10, sz >> 10, off >> 10);
    }
    let at = |a: usize| if a < b1 + s1 { format!("MEM1+{} KiB", (a - b1) >> 10) } else { format!("MEM2+{} KiB", (a - b2) >> 10) };
    out += &format!(" then {} used chunks {} KiB | top {} KiB @{} | MEM1 brk +{} KiB, MEM2 brk +{} KiB", run_used.0, run_used.1 >> 10,
                    last.1 >> 10, at(last.0), BRK1.load(Relaxed) >> 10, BRK2.load(Relaxed) >> 10);
    out
}

/// Mission 140 (A1): ownership census after an unload (PC, diagnostics only). Lists the in-use chunks that lie after
/// the first free piece of >= 256 KiB (the ones that split the heap or pin its top), tells pool pages (M124, with the
/// session generation of the page and sample live blocks) from other chunks, and shows the first bytes of each, so the
/// owner of a surviving allocation can be identified. Also a per-generation summary of all live pool pages.
pub fn census_line() -> String {
    if !ON.load(Relaxed) {
        return String::new();
    }
    const HDR: usize = 2 * std::mem::size_of::<usize>();
    let mut v = [(0usize, 0usize); 512];
    let mut n = 0usize;
    let mut seen_big = false;
    let mut last_used = (0usize, 0usize);
    with_heap(|h| h.m115_each(&mut |a, sz, used| {
        if !used && sz >= 256 << 10 {
            seen_big = true;
        }
        if used {
            last_used = (a, sz);
            if seen_big && n < v.len() {
                v[n] = (a, sz);
                n += 1;
            }
        }
    }));
    let mut pages = vec![crate::m124pool::CensusPage::default(); 2048];
    let np = crate::m124pool::census(&mut pages);
    pages.truncate(np);
    let (b1, s1, b2) = (BASE1.load(Relaxed), SIZE1.load(Relaxed), BASE2.load(Relaxed));
    let at = |a: usize| if a < b1 + s1 { format!("MEM1+{}", (a - b1) >> 10) } else { format!("MEM2+{}", (a - b2) >> 10) };
    let show = |p: usize, len: usize| -> String {
        // SAFETY: a live chunk/block of the model heap (single-threaded at unload; diagnostics only)
        let b = unsafe { std::slice::from_raw_parts(p as *const u8, len) };
        let asc: String = b.iter().map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '.' }).collect();
        let hex: String = b.iter().take(16).map(|c| format!("{c:02x}")).collect();
        format!("{hex} |{asc}|")
    };
    let mut gens = std::collections::BTreeMap::<u16, (usize, usize)>::new();
    for p in pages.iter().filter(|p| p.live != 0) {
        let e = gens.entry(p.sgen).or_default();
        e.0 += 1;
        e.1 += p.live as usize;
    }
    let mut out = format!("M140 census: {} isolated used chunks after the first free piece >= 256 KiB ({} KiB); last used chunk @{} KiB {} B | live pool pages by generation (pages/blocks):",
                          n, v[..n].iter().map(|x| x.1).sum::<usize>() >> 10, at(last_used.0), last_used.1);
    for (g, (pg, bl)) in &gens {
        out += &format!(" g{g} {pg}/{bl}");
    }
    // Mission 144 (A2/A4): EVERY live pool page with its samples and recorded sites (WIIFLASH_M144_CENSUS_ALL), wherever
    // it lies: on the PC model the survivors sit below the first big free piece (not isolated), on the Wii they pinned
    // MEM2 (Dolphin w4); the owner is the same allocation site either way.
    if std::env::var_os("WIIFLASH_M144_CENSUS_ALL").is_some() {
        for p in pages.iter().filter(|p| p.live != 0).take(64) {
            out += &format!("\n  all: pool page @{} block {} live {} gen {}:", at(p.start), p.block, p.live, p.sgen);
            for k in 0..p.nsamp as usize {
                out += &format!("\n      {}", show(p.start + p.samples[k] as usize, (p.block as usize).min(32)));
                if let Some(s) = crate::m140::bt::site(p.start + p.samples[k] as usize) {
                    out += &format!("\n        site: {s}");
                }
            }
        }
    }
    for &(a, sz) in &v[..n.min(80)] {
        let mem = a + HDR;
        if let Some(p) = pages.iter().find(|p| p.start == mem) {
            out += &format!("\n  @{} KiB {} B = pool page block {} live {} gen {}{}:", at(a), sz, p.block, p.live, p.sgen, if p.live == 0 { " (EMPTY: kept spare)" } else { "" });
            for k in 0..p.nsamp as usize {
                out += &format!("\n      {}", show(p.start + p.samples[k] as usize, (p.block as usize).min(32)));
                if let Some(s) = crate::m140::bt::site(p.start + p.samples[k] as usize) {
                    out += &format!("\n        site: {s}");
                }
            }
        } else {
            out += &format!("\n  @{} KiB {} B: {}", at(a), sz, show(mem, (sz - HDR).min(32)));
            if let Some(s) = crate::m140::bt::site(mem) {
                out += &format!("\n      site: {s}");
            }
        }
    }
    out
}


/// Mission 151R (D1, PC model fixture, development only): shape the modelled Wii heap like the physical FPAW2 evidence
/// (beta 1.49: 9,026 KiB free, largest 1,134 KiB): fill the whole model (heap + unused arenas) with `largest_kib`
/// blocks, each followed by a 64-byte pin, then smaller blocks until nothing fits, then free about `free_kib /
/// largest_kib` of the big blocks spread over the heap. The pins keep every hole separate, so afterwards the total free
/// is ~free_kib and no free chunk is larger than ~largest_kib. The pins and remaining blocks stay allocated for the run.
pub fn m151r_fragment(free_kib: usize, largest_kib: usize) -> String {
    if !ON.load(Relaxed) || in_harness() {
        return "M151R frag: model off".into();
    }
    let big = Layout::from_size_align(largest_kib.max(1) << 10, 8).unwrap();
    let pin = Layout::from_size_align(64, 8).unwrap();
    let mut bigs: Vec<*mut u8> = crate::m151r_host_scope(|| Vec::with_capacity(4096));
    let mut n_small = 0usize;
    let quiet = BT_MIN.swap(0, Relaxed);
    loop {
        let b = unsafe { alloc(big, false) };
        if b.is_null() {
            break;
        }
        if bigs.len() == bigs.capacity() {
            unsafe { dealloc(b, big) };
            break;
        }
        bigs.push(b);
        if unsafe { alloc(pin, false) }.is_null() {
            break;
        }
    }
    // fill what is left (smaller holes, top, arenas) so the planned holes are the only free space
    let mut sz = big.size() / 2;
    while sz >= 32 {
        let l = Layout::from_size_align(sz, 8).unwrap();
        while !unsafe { alloc(l, false) }.is_null() {
            n_small += 1;
        }
        sz /= 2;
    }
    let want = (free_kib + largest_kib / 2) / largest_kib.max(1);
    let k = want.min(bigs.len());
    let mut freed = 0;
    if k > 0 {
        let step = bigs.len() as f64 / k as f64;
        for j in 0..k {
            let i = ((j as f64 + 0.5) * step) as usize;
            unsafe { dealloc(bigs[i.min(bigs.len() - 1)], big) };
            freed += 1;
        }
    }
    BT_MIN.store(quiet, Relaxed);
    let (lf, nfree, _) = with_heap(|h| h.m115_walk());
    let (m2, m1) = arena_left();
    let r = format!(
        "M151R frag: {} big blocks of {} KiB (+pins), {} filler blocks, freed {} big; now free inside heap {} KiB, largest free chunk {} KiB ({} pieces), MEM1 left {} KiB, MEM2 left {} KiB",
        bigs.len(), largest_kib, n_small, freed, newlib_free() >> 10, lf >> 10, nfree, m1 >> 10, m2 >> 10);
    crate::m151r_host_scope(|| drop(bigs));
    r
}
