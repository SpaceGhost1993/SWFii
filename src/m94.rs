//! Mission 94: memory pressure controller (Wii main loop and PC harness, same logic).
//!
//! Recovery runs only at a safe point: right after a frame was rendered (end_frame waited for the GPU and the GX keep
//! lists are empty), on the player thread, never from inside the allocator. Two signals:
//! - hard: newlib refused an allocation since the last check (whether or not the M92/M94 overflow then held it, and
//!   including fallible reservations). The next refusal could be the fatal one.
//! - soft: the memory the program can still get (free inside newlib's heap + MEM2 arena not yet handed out + free
//!   inside the GX region; on the PC: budget minus use when a budget is set) is below LOW.
//! Actions, in order: drop reconstructible GPU textures nobody has drawn for a while (gradients, zero-copy SWF bitmap
//! fills: rebuilt exactly at their next draw), and on hard pressure trim the parsed-shape cache (re-parsed exactly from
//! the tag on next use). The shape cache gets its budget back after memory has stayed above HIGH for a while. Nothing
//! is suppressed permanently: every decision uses this loop's numbers.

/// Soft pressure below this much obtainable memory; calm again above HIGH.
pub const LOW: usize = 6 << 20;
pub const HIGH: usize = 9 << 20;
/// Most texture bytes one pass asks for (soft) and on a refusal (hard).
pub const WANT_SOFT_MAX: u64 = 2 << 20;
pub const WANT_HARD: u64 = 4 << 20;
/// Rendered frames a texture must have been idle (doubled per previous rebuild of that texture by the backend).
pub const IDLE_SOFT: u64 = 120;
pub const IDLE_HARD: u64 = 30;
/// Mission 102: idle frames for a hard pass (2 = not drawn in the last rendered frame; GX is finished with it).
pub const IDLE_HARD_M102: u64 = 2;
/// Parsed-shape cache: on hard pressure halve it, never below this.
pub const SHAPE_FLOOR: usize = 1 << 20;
/// Consecutive calm checks before the shape cache budget is restored.
pub const CALM_CHECKS: u32 = 8;
/// Loops between free-memory reads (a refusal is noticed on the next loop regardless).
pub const CHECK_EVERY: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Action {
    /// texture bytes to release (0 = none) and the idle frames required
    pub want: u64,
    pub min_idle: u64,
    /// new parsed-shape cache budget (trim to it), or restore the original budget
    pub shape_budget: Option<usize>,
    pub restore_shape_budget: bool,
    /// Mission 144 (H1): QUIET_CHECKS readings without a refusal after a release: AVM1 caches may build again (under the
    /// reduced stream cap), although memory has not reached the calm level
    pub resume_avm1: bool,
}
/// Mission 144 (H1): readings without a new refusal before the AVM1 caches build again after a release.
pub const QUIET_CHECKS: u32 = 8;
/// Mission 144 (H1): m144-avm1hold-off.txt = M143 (held until calm).
pub static M144_RESUME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Counters (cumulative): checks, hard events, soft events, texture passes, shape trims, shape restores.
pub const C_CHECKS: usize = 0;
pub const C_HARD: usize = 1;
pub const C_SOFT: usize = 2;
pub const C_PASSES: usize = 3;
pub const C_TRIMS: usize = 4;
pub const C_RESTORES: usize = 5;
pub const NC: usize = 6;

#[derive(Debug, Default)]
pub struct Pressure {
    seen: Option<u32>,
    calm: u32,
    /// the shape cache budget before the first trim (Some while trimmed)
    pub shape_original: Option<usize>,
    /// Mission 144 (H1): readings since the last refusal; AVM1 caches released and not resumed
    quiet: u32,
    avm1_held: bool,
    pub counters: [u32; NC],
    /// lowest obtainable memory seen (bytes)
    pub min_avail: Option<usize>,
    /// Mission 102: loop counter for the age pass
    pub m102_age_tick: u32,
    /// Mission 116 (G10): loops until the next pressure GC may run; Rust heap after the last one (or its lowest since)
    pub m116_gc_wait: u32,
    pub m116_gc_after: usize,
    /// Mission 155 (F2): loops since the last forced cycle; cycles in a row that freed little
    pub m155_since: u32,
    pub m155_little: u32,
    /// Mission 155 (F3): the last memory reading was low; what the last whole collection cost (us, 0 = not known)
    pub m155_low: bool,
    pub m1552_limit: usize,
    pub m155_cost: u32,
    pub m155_us0: u32,
    /// Mission 124 (K): loops spent in the current bounded pressure collection (0 = none running), and the Rust heap
    /// when it started.
    pub m124_loops: u32,
    pub m124_heap0: usize,
    /// PC test tick (WIIFLASH_M124_GC_TEST_EVERY)
    pub m124_test_tick: u32,
}

/// Mission 124 (K): what the memory step's pressure GC does this loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum M124Gc {
    None,
    /// a bounded slice of the current cycle (M124_SLICE_NS)
    Slice,
    /// the whole cycle now (Mission 116 behaviour)
    Full,
}
/// Time budget of one slice. The M116 forced cycle took ~82 ms per loop in Dolphin's Run 3 and 267 ms on the owner's
/// Wii (memory step of the slowest loop).
pub const M124_SLICE_NS: u64 = 20_000_000;
/// Slices of one pressure collection before the rest is finished at once (a cycle must end in bounded time).
pub const M124_MAX_LOOPS: u32 = 24;
/// Mission 128 (L): run-time slice length (ms) and slice-loop limit of the opt-in sliced pressure collection; the M124
/// values unless SD:/wiiflash/m128-gcslice-on.txt ("slice_ms=<n> loops=<n>") or WIIFLASH_M128_GCSLICE chose others.
pub static L_SLICE_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new((M124_SLICE_NS / 1_000_000) as u32);
pub static L_LOOPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(M124_MAX_LOOPS);
/// Obtainable memory below which the collection is finished at once (critical: the next requests may fail).
pub const M124_CRIT: usize = LOW / 4;

/// Mission 124 (K): `running` loops already spent (0 = none), `trigger` = the M116 condition (pressure, gap passed),
/// `critical` = obtainable memory below M124_CRIT.
pub fn m124_gc_plan(running: u32, trigger: bool, critical: bool) -> M124Gc {
    if running == 0 && !trigger {
        return M124Gc::None;
    }
    if critical || running >= L_LOOPS.load(std::sync::atomic::Ordering::Relaxed) {
        M124Gc::Full
    } else {
        M124Gc::Slice
    }
}

/// Mission 124 (K) counters: bounded pressure collections started, finished by slices, finished at once.
/// Mission 124 (K): forced full cycles by trigger: [a refusal, heap grown with no room left, low obtainable reading].
pub static M124_WHY: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];
pub static M124_STARTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static M124_BY_SLICES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static M124_AT_ONCE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

impl Pressure {
    pub fn new() -> Self {
        Self::default()
    }

    /// `refusals`: cumulative newlib refusals (wrapping); `avail`: obtainable bytes when read this loop (None = not
    /// read); `shape_budget`: the parsed-shape cache's current budget.
    pub fn decide(&mut self, refusals: u32, avail: Option<usize>, shape_budget: usize) -> Action {
        let hard = match self.seen {
            None => false,
            Some(s) => s != refusals,
        };
        self.seen = Some(refusals);
        if avail.is_some() {
            self.counters[C_CHECKS] = self.counters[C_CHECKS].wrapping_add(1);
            self.min_avail = Some(self.min_avail.map_or(avail.unwrap(), |m| m.min(avail.unwrap())));
        }
        let mut a = Action::default();
        if hard {
            self.counters[C_HARD] = self.counters[C_HARD].wrapping_add(1);
            self.calm = 0;
            a.want = WANT_HARD;
            a.min_idle = IDLE_HARD;
            let target = (shape_budget / 2).max(SHAPE_FLOOR);
            self.quiet = 0;
            if target < shape_budget {
                self.shape_original.get_or_insert(shape_budget);
                a.shape_budget = Some(target);
                self.counters[C_TRIMS] = self.counters[C_TRIMS].wrapping_add(1);
                self.avm1_held = true;
            }
        } else if let Some(av) = avail {
            self.quiet += 1;
            if self.avm1_held && self.quiet >= QUIET_CHECKS && M144_RESUME.load(std::sync::atomic::Ordering::Relaxed) {
                a.resume_avm1 = true;
                self.avm1_held = false;
            }
            if av < LOW {
                self.counters[C_SOFT] = self.counters[C_SOFT].wrapping_add(1);
                self.calm = 0;
                a.want = ((HIGH - av) as u64).min(WANT_SOFT_MAX);
                a.min_idle = IDLE_SOFT;
            } else if av >= HIGH {
                self.calm += 1;
                if self.calm >= CALM_CHECKS && self.shape_original.is_some() {
                    a.restore_shape_budget = true;
                    self.avm1_held = false;
                    self.counters[C_RESTORES] = self.counters[C_RESTORES].wrapping_add(1);
                }
            } else {
                self.calm = 0;
            }
        }
        if a.want > 0 {
            self.counters[C_PASSES] = self.counters[C_PASSES].wrapping_add(1);
        }
        a
    }

    /// The original shape budget to restore (and forget it).
    pub fn take_original(&mut self) -> Option<usize> {
        self.calm = 0;
        self.shape_original.take()
    }
}

/// Cumulative newlib refusals seen by the allocator: final failures (m45) plus every overflow attempt (each one follows a
/// newlib refusal, held or not). Double counting a refusal that also failed is harmless: only changes matter.
pub fn refusals() -> u32 {
    use std::sync::atomic::Ordering::Relaxed;
    let o = crate::dmaregion::overflow_stats();
    let s = crate::dmaregion::small_stats();
    // Mission 153 (B6): a small request the region held with plenty left is no refusal the game has to pay for
    let held = if crate::dmaregion::M153_SHARE.load(Relaxed) { crate::dmaregion::m153_hard() } else { s.0 };
    (crate::m45::FAILS.load(Relaxed) as u32)
        .wrapping_add(o.0)
        .wrapping_add(o.3)
        .wrapping_add(held)
        .wrapping_add(s.4.iter().fold(0u32, |a, &b| a.wrapping_add(b)))
}

/// Obtainable memory under the Rust heap budget alone (PC harness; also bounds the Wii figure): None without a budget.
pub fn budget_avail() -> Option<usize> {
    let lim = crate::heap_limit();
    (lim != 0).then(|| lim.saturating_sub(crate::heap_current_for_limit()))
}

/// Run one decision's actions on the player (safe point: after render). Returns (textures evicted, bytes freed).
pub fn apply<D: wiiflash_gx::device::GxDevice + 'static>(p: &mut ruffle_core::Player, pr: &mut Pressure, a: Action) -> (u32, u64) {
    use ruffle_core::shape_cache;
    if let Some(b) = a.shape_budget {
        shape_cache::set_budget(b);
        let released = shape_cache::trim_to(b);
        SHAPE_RELEASED.fetch_add((released >> 10) as u32, std::sync::atomic::Ordering::Relaxed);
        // Mission 112: hard pressure also frees the AVM1 lookup-cache table (lookups take the uncached path until calm).
        let t = ruffle_core::wiiflash_m112::release();
        RECLAIMED_KIB.fetch_add((t >> 10) as u32, std::sync::atomic::Ordering::Relaxed);
        // Mission 143 (A2): and the predecoded AVM1 streams (freed at the next AVM1 run, no builds until calm).
        let t = ruffle_core::wiiflash_m143_pcode::release();
        RECLAIMED_KIB.fetch_add((t >> 10) as u32, std::sync::atomic::Ordering::Relaxed);
        // Mission 143 (B3): and every kept exact texture code
        let t = crate::backend::<D>(p).map_or(0, |b| b.m143_release_codes());
        RECLAIMED_KIB.fetch_add((t >> 10) as u32, std::sync::atomic::Ordering::Relaxed);
        // Mission 153: and the tessellation's kept slot pages
        ruffle_render::tessellator::wiiflash_m153_scratch::release();
        // Mission 148 (C2): and idle shape geometry (rebuilt exactly at its next draw), below the M54 budget
        let t = crate::backend::<D>(p).map_or((0, 0), |b| b.m148_pressure_evict(WANT_HARD));
        RECLAIMED_KIB.fetch_add((t.1 >> 10) as u32, std::sync::atomic::Ordering::Relaxed);
    }
    if a.restore_shape_budget {
        if let Some(o) = pr.take_original() {
            shape_cache::set_budget(o);
        }
        ruffle_core::wiiflash_m112::allow();
        ruffle_core::wiiflash_m143_pcode::allow();
    }
    if a.resume_avm1 {
        // Mission 144 (H1): the M112 lookup table and the M143 streams (under the halved cap) may build again
        ruffle_core::wiiflash_m112::allow();
        ruffle_core::wiiflash_m143_pcode::resume();
    }
    if a.want == 0 {
        return (0, 0);
    }
    let r = crate::backend::<D>(p).map_or((0, 0), |b| b.m94_reclaim(a.want, a.min_idle));
    RECLAIMED_KIB.fetch_add((r.1 >> 10) as u32, std::sync::atomic::Ordering::Relaxed);
    r
}

/// Cumulative KiB released by the pressure controller (textures) and from the parsed-shape cache's account.
pub static RECLAIMED_KIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static SHAPE_RELEASED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Pressure counters mirrored for Measure Gameplay (hard, soft events).
pub static HARD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static SOFT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Master switch for the controller (m94-off.txt / m94-residency-off.txt: never act).
/// Mission 116 (G10): pressure GC switch (sd:/wiiflash/m116-gc-off.txt / m116-off.txt; PC WIIFLASH_M116_GC_OFF), its
/// minimum distance in loops, and its counters (forced cycles, KiB the heap shrank by over them).
pub static M116_GC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub const M116_GC_GAP: u32 = 30;
pub const M116_GC_GROWTH: usize = 2 << 20;
/// Mission 127 (C4): heap growth needed before a low reading (above M124_CRIT, no refusal) forces another full cycle.
pub const M127_LOW_GROWTH: usize = 1 << 20;
pub static M127_GCGROW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 127 (C4): checks where a low reading alone would have forced a cycle before (counted once per check).
pub static M127_LOW_SKIPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 116 (G10): room the heap can still grow into (Wii: MEM2 arena not handed out + GX region free, bytes), set at
/// each memory reading; usize::MAX = unknown (PC harness).
pub static M116_ROOM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
pub static M116_GC_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 155 (F2): a forced full cycle that freed little (heap + textures below M155_LITTLE) says that the memory is
/// in use, not garbage: the next one waits for M155_GROWTH of new heap, or for 60, then 120, then 240 loops (bounded:
/// objects can also die without growth). One that freed more returns to the ordinary rule. Owner's Wii, beta 1.54,
/// Run 3: 5 cycles of ~257 ms in 49 loops with 1.7 MiB of the heap free.
pub static M155_YIELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static M155_PUT_OFF: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 155.2 (C, diagnostics): [growth limit now (KiB), least memory left at a pressure check since SWFii started (KiB)]
pub static M1552_ROOM: [std::sync::atomic::AtomicU32; 2] = [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(u32::MAX)];
pub const M155_LITTLE: usize = 384 << 10;
pub const M155_GROWTH: usize = 512 << 10;
/// Mission 155 (F3): while memory is low, the next pressure collection starts at half the heap growth that would force it
/// and runs in short slices, so that it has normally ended (and freed) before a forced one is due. Mission 124's slices
/// began only when the forced cycle was due, so memory came back later. The forced cycle stays as it was: it finishes an
/// open collection at once. sd:/wiiflash/m155-gcearly-off.txt.
pub static M155_EARLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// PC tests: start one every N loops (0 = off), with short slices, whatever the memory says.
pub static M155_EARLY_TEST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub const M155_EARLY_LOOPS: u32 = 24;
pub fn m155_start_early(low: bool, wait: u32, since: u32, little: u32, grown: usize, cost_us: u32, limit: usize) -> bool {
    low && wait == 0 && grown >= m1551_start_at(grown, since, cost_us, limit) && m155_may_collect(since, little, grown)
}
/// Mission 155.2 (C): the heap growth that forces a collection while memory is low. Fixed at 1 MiB, a game with 5.9 MiB
/// left collected as often as one with 2 MiB left (owner's Wii, beta 1.55.1, after export 6: 140 collections, 39 s of
/// slices). Now half of what is left above the critical reading: 2.25 MiB just below LOW, 1 MiB (as before) from 3.5 MiB
/// down. m1552-off.txt = always 1 MiB.
pub const M1552_GROWTH_MAX: usize = 9 << 18;
pub static M1552_GC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub fn m1552_growth(avail: usize) -> usize {
    if !M1552_GC.load(std::sync::atomic::Ordering::Relaxed) {
        return M127_LOW_GROWTH;
    }
    (avail.saturating_sub(M124_CRIT) / 2).clamp(M127_LOW_GROWTH, M1552_GROWTH_MAX)
}
/// Mission 155.1 (G1): the heap growth at which the early collection starts. A fixed half made Run 3 collect 48 times
/// instead of 30 (Dolphin, 4,509 updates). Now as late as it can still end before the forced one is due: the growth
/// expected during twice the loops its slices need, from the measured growth per loop and the cost of the last one; never
/// before half (beta 1.55) and never after 7/8. Unknown cost = half. m1551-gcadapt-off.txt = always half.
pub static M1551_ADAPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub fn m1551_start_at(grown: usize, since: u32, cost_us: u32, limit: usize) -> usize {
    let half = limit / 2;
    if cost_us == 0 || since == 0 || !M1551_ADAPT.load(std::sync::atomic::Ordering::Relaxed) {
        return half;
    }
    let loops = (cost_us as u64 * 1000).div_ceil(m155_slice_ns(cost_us)) + 1;
    let during = (grown as u64 / since as u64).saturating_mul(loops * 2).min(half as u64) as usize;
    (limit - during).clamp(half, limit / 8 * 7)
}
/// Length of one slice (ns): the last collection spread over M155_EARLY_LOOPS loops, 4 to 12 ms.
pub fn m155_slice_ns(cost_us: u32) -> u64 {
    if cost_us == 0 { 8_000_000 } else { (cost_us as u64 * 1000 / M155_EARLY_LOOPS as u64).clamp(4_000_000, 12_000_000) }
}
/// Loops since the last forced cycle, how many in a row freed little, heap growth since: may the next one run?
pub fn m155_may_collect(since: u32, little: u32, grown: usize) -> bool {
    little == 0 || grown >= M155_GROWTH || since >= (M116_GC_GAP << little.min(3))
}
pub static M116_GC_FREED_KIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// One loop of the controller: decide from this loop's numbers and act. `avail` None = not read this loop.
pub fn step<D: wiiflash_gx::device::GxDevice + 'static>(p: &mut ruffle_core::Player, pr: &mut Pressure, avail: Option<usize>) -> (u32, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    if !ON.load(Relaxed) {
        return (0, 0);
    }
    // Mission 156 (H1/I1): first the gradient textures an animation piles up, before anything is refused or collected
    let avail = match avail {
        Some(av) if av < HIGH => {
            let (_, b) = crate::backend::<D>(p).map_or((0, 0), |r| r.m156_gradient_trim(wiiflash_gx::backend::m156g::KEEP));
            if b > 0 {
                RECLAIMED_KIB.fetch_add((b >> 10) as u32, Relaxed);
                let room = M116_ROOM.load(Relaxed);
                M116_ROOM.store(room.saturating_add(b as usize), Relaxed); // (until the next reading)
            }
            Some(av + b as usize)
        }
        a => a,
    };
    let (h0, s0) = (pr.counters[C_HARD], pr.counters[C_SOFT]);
    let mut a = pr.decide(refusals(), avail, ruffle_core::shape_cache::budget());
    // Mission 102: after a refusal, any texture not drawn in the last rendered frame may go (least recently drawn first,
    // WANT_HARD bytes at most): M94's 30 frames kept the previous screen's textures while the next screen was refused.
    if a.min_idle == IDLE_HARD && wiiflash_gx::backend::m102s::on() {
        a.min_idle = IDLE_HARD_M102;
    }
    let hard_now = pr.counters[C_HARD] != h0;
    HARD.fetch_add(pr.counters[C_HARD].wrapping_sub(h0), Relaxed);
    SOFT.fetch_add(pr.counters[C_SOFT].wrapping_sub(s0), Relaxed);
    // Mission 116 (G10): under pressure, finish the GC cycle now (same collector, only the timing differs: everything
    // unreachable is freed before the next frame instead of over the next frames). SM63's attract demo ran out of memory
    // with ~6 MB of collectable AVM1 garbage outstanding (Dolphin memprof: AVM1 GC tag 7.4 MB at the OOM; PC: 1.6 MB after
    // a full cycle). At most once per M116_GC_GAP loops; never while memory is calm.
    // Attempt 2: the heap can no longer grow (MEM2 not handed out + GX region free < LOW; newlib's own free pieces do not
    // count, they were 10 MB in ~30k fragments when SM63 failed a 168-byte request) and the Rust heap has grown by
    // M116_GC_GROWTH since the last forced cycle, so each forced cycle has garbage to free.
    pr.m116_gc_wait = pr.m116_gc_wait.saturating_sub(1);
    let heap = crate::heap_current();
    let tight = M116_ROOM.load(Relaxed) < LOW && heap >= pr.m116_gc_after.saturating_add(M116_GC_GROWTH);
    let test_every = crate::m124::GC_TEST_EVERY.load(Relaxed);
    if test_every != 0 {
        pr.m124_test_tick = pr.m124_test_tick.wrapping_add(1);
    }
    let test = test_every != 0 && pr.m124_test_tick % test_every == 0;
    // Mission 127 (C4, m127-gcgrow-off.txt): a low reading alone no longer forces a full cycle every M116_GC_GAP loops:
    // the Rust heap must also have grown by M127_LOW_GROWTH since the last forced cycle, unless the reading is critical
    // (< M124_CRIT) or an allocation was refused (hard_now). Run 3 (Dolphin, w5): 118 of 122 cycles came from the low
    // reading, each freeing ~330 KiB while tracing the whole live heap (10.5 s of the route).
    let low = avail.is_some_and(|av| av < LOW)
        && (!M127_GCGROW.load(Relaxed) || avail.is_some_and(|av| av < M124_CRIT) || heap >= pr.m116_gc_after.saturating_add(avail.map_or(M127_LOW_GROWTH, m1552_growth)));
    if avail.is_some_and(|av| av < LOW) && !low && pr.m116_gc_wait == 0 {
        M127_LOW_SKIPPED.fetch_add(1, Relaxed);
    }
    // Mission 151 (A): a BitmapData texture refused since the last step: the gap is M151_GC_GAP loops, not M116_GC_GAP
    let m151_early = crate::m151::bitmap_refused_since_last()
        && pr.m116_gc_wait > 0
        && M116_GC_GAP - pr.m116_gc_wait.min(M116_GC_GAP) >= crate::m151::M151_GC_GAP;
    let trigger = M116_GC.load(Relaxed) && (test || (pr.m116_gc_wait == 0 || m151_early) && (hard_now || tight || low || m151_early));
    // Mission 155 (F2)
    pr.m155_since = pr.m155_since.saturating_add(1);
    let trigger = if trigger && !test && M155_YIELD.load(Relaxed)
        && !m155_may_collect(pr.m155_since, pr.m155_little, heap.saturating_sub(pr.m116_gc_after)) {
        M155_PUT_OFF.fetch_add(1, Relaxed);
        false
    } else {
        trigger
    };
    crate::m1552::session::step(heap, avail);
    // Mission 155 (F3)
    if let Some(av) = avail {
        pr.m155_low = av < LOW;
        pr.m1552_limit = m1552_growth(av);
        M1552_ROOM[0].store((pr.m1552_limit >> 10) as u32, Relaxed);
        M1552_ROOM[1].fetch_min((av >> 10) as u32, Relaxed);
    }
    let early_test = M155_EARLY_TEST.load(Relaxed);
    let early = !trigger && M155_EARLY.load(Relaxed) && M116_GC.load(Relaxed) && !crate::m124::GC_SLICES_OPT_IN.load(Relaxed)
        && (pr.m124_loops > 0
            || early_test != 0 && pr.m155_since >= early_test
            || m155_start_early(pr.m155_low || M116_ROOM.load(Relaxed) < LOW, pr.m116_gc_wait, pr.m155_since, pr.m155_little, heap.saturating_sub(pr.m116_gc_after), pr.m155_cost,
                if pr.m1552_limit == 0 { M127_LOW_GROWTH } else { pr.m1552_limit }));
    if trigger && m151_early {
        crate::m151::GC_N[0].fetch_add(1, Relaxed);
    }
    // Mission 124 (K): APPROACH FAILED in Dolphin (Run 3 Measure, c3): slices kept a cycle open over ~10 loops, frees came
    // later, refusals rose (1 -> 15) and ticks ran ~190-230 ms instead of ~30 ms (p95 192/227 ms vs 32/33 ms with the
    // full cycle). Off by default; opt-in only for diagnosis (sd:/wiiflash/m124-gc-slices-on.txt, PC WIIFLASH_M124_GC_SLICES).
    if crate::m124::GC_SLICES_OPT_IN.load(Relaxed) && crate::m124::on(crate::m124::MEMSTEP) && M116_GC.load(Relaxed) {
        // Mission 124 (K): the same pressure collection in bounded slices over the next loops (the whole cycle at once
        // only when memory is critical or after M124_MAX_LOOPS slices)
        let critical = avail.is_some_and(|av| av < M124_CRIT);
        let plan = m124_gc_plan(pr.m124_loops, trigger, critical);
        if plan != M124Gc::None {
            if pr.m124_loops == 0 {
                pr.m124_heap0 = heap;
                M124_STARTED.fetch_add(1, Relaxed);
            }
            pr.m124_loops += 1;
            let done = if plan == M124Gc::Full {
                p.wiiflash_finish_gc_cycle();
                M124_AT_ONCE.fetch_add(1, Relaxed);
                true
            } else {
                let d = p.wiiflash_gc_slice(L_SLICE_MS.load(Relaxed) as u64 * 1_000_000);
                if d {
                    M124_BY_SLICES.fetch_add(1, Relaxed);
                }
                d
            };
            if done {
                pr.m124_loops = 0;
                pr.m116_gc_wait = M116_GC_GAP;
                let after = crate::heap_current();
                pr.m116_gc_after = after;
                M116_GC_COUNT.fetch_add(1, Relaxed);
                M116_GC_FREED_KIB.fetch_add((pr.m124_heap0.saturating_sub(after) >> 10) as u32, Relaxed);
            }
        } else if heap < pr.m116_gc_after {
            pr.m116_gc_after = heap;
        }
    } else if early {
        use ruffle_core::wiiflash_profile::m106_gc::M124_SLICE_US;
        if pr.m124_loops == 0 {
            pr.m124_heap0 = heap;
            pr.m155_us0 = M124_SLICE_US.load(Relaxed);
            M124_STARTED.fetch_add(1, Relaxed);
        }
        pr.m124_loops += 1;
        if p.wiiflash_gc_slice(if early_test != 0 { 100_000 } else { m155_slice_ns(pr.m155_cost) }) {
            M124_BY_SLICES.fetch_add(1, Relaxed);
            let after = crate::heap_current();
            pr.m155_cost = M124_SLICE_US.load(Relaxed).wrapping_sub(pr.m155_us0);
            // what it freed, including what was allocated meanwhile and died; growth is measured from here
            pr.m155_little = if pr.m124_heap0.saturating_sub(after) < M155_LITTLE { pr.m155_little.saturating_add(1) } else { 0 };
            pr.m124_loops = 0;
            pr.m155_since = 0;
            pr.m116_gc_wait = M116_GC_GAP;
            pr.m116_gc_after = after;
            M116_GC_COUNT.fetch_add(1, Relaxed);
            M116_GC_FREED_KIB.fetch_add((pr.m124_heap0.saturating_sub(after) >> 10) as u32, Relaxed);
        }
    } else if trigger {
        if pr.m124_loops > 0 {
            pr.m124_loops = 0; // the open collection is finished below
            M124_AT_ONCE.fetch_add(1, Relaxed);
        }
        // Mission 124 (K): why this forced cycle ran (a refusal since the last step, heap grown with no room, low reading)
        let why = if hard_now { 0 } else if tight { 1 } else { 2 };
        M124_WHY[why].fetch_add(1, Relaxed);
        pr.m116_gc_wait = M116_GC_GAP;
        let tex0 = wiiflash_gx::device::M99_FREED_KIB.load(Relaxed);
        p.wiiflash_finish_gc_cycle();
        let after = crate::heap_current();
        let tex = (wiiflash_gx::device::M99_FREED_KIB.load(Relaxed).wrapping_sub(tex0) as usize) << 10;
        pr.m155_since = 0;
        pr.m155_little = if heap.saturating_sub(after).saturating_add(tex) < M155_LITTLE { pr.m155_little.saturating_add(1) } else { 0 };
        pr.m116_gc_after = after;
        M116_GC_COUNT.fetch_add(1, Relaxed);
        M116_GC_FREED_KIB.fetch_add((heap.saturating_sub(after) >> 10) as u32, Relaxed);
    } else if heap < pr.m116_gc_after {
        pr.m116_gc_after = heap; // the heap shrank by itself: measure growth from the new low
    }
    let r = apply::<D>(p, pr, a);
    if hard_now {
        // Mission 121 (I1, opt-in): an allocation was refused since the last check
        crate::m121::diag(|| format!("memory pressure: an allocation was refused (obtainable {} KiB, Rust heap {} KiB)",
            avail.map(|v| v >> 10).unwrap_or(0), crate::heap_current() >> 10));
    }
    // Mission 102: critical floor (see wiiflash_gx::backend::m102s::FLOOR_KIB). The PC model's large-allocation reserve
    // (WIIFLASH_M102_LARGE_RESERVE_KIB, 0 on the Wii) is added, so the floor sits the same distance above the point
    // where the engine's own allocations start to fail.
    {
        use wiiflash_gx::backend::m102s;
        if let Some(av) = avail {
            // Mission 103: higher floor (wiiflash_gx::backend::m103s::FLOOR_KIB) and the critical pass may release any
            // idle texture; frees after this reading count as obtainable for the rebuild gate.
            use wiiflash_gx::backend::m103s;
            let base = if m103s::on() { m103s::FLOOR_KIB } else { DEFAULT_CRIT_FLOOR_KIB };
            let floor = base + (crate::m102_large_reserve() >> 10) as u32;
            m102s::FLOOR_KIB.store(floor, Relaxed);
            let av_kib = (av >> 10).min(u32::MAX as usize - 1) as u32;
            m102s::AVAIL_KIB.store(av_kib, Relaxed);
            wiiflash_gx::backend::m151r_reading_reset(); // Mission 151R: tile charges are against this reading
            m103s::AVAIL_FREED_BASE.store(wiiflash_gx::device::M99_FREED_KIB.load(Relaxed), Relaxed);
            if m102s::on() && av_kib < floor {
                if let Some(b) = crate::backend::<D>(p) {
                    let want = ((floor + m102s::MARGIN_KIB - av_kib) as u64) << 10;
                    // Mission 142 (B2): tiles not used in the last frame become their exact code first
                    let (_, c) = b.m142_tile_pass(1, u32::MAX);
                    let want = want.saturating_sub(c);
                    let (_, f) = b.m102_critical_pass(want);
                    let f = f + c;
                    RECLAIMED_KIB.fetch_add((f >> 10) as u32, Relaxed);
                    m102s::AVAIL_KIB.store(av_kib.saturating_add((f >> 10) as u32), Relaxed);
                    m103s::AVAIL_FREED_BASE.store(wiiflash_gx::device::M99_FREED_KIB.load(Relaxed), Relaxed);
                }
            }
        }
    }
    // Mission 102: idle textures make room for textures that draws could not build (demand from refused rebuilds).
    if wiiflash_gx::backend::m102s::DEMAND.load(Relaxed) > 0 {
        if let Some(b) = crate::backend::<D>(p) {
            let (_, f) = b.m102_demand_pass(DEMAND_IDLE);
            RECLAIMED_KIB.fetch_add((f >> 10) as u32, Relaxed);
        }
    }
    // Mission 102: texture census for Measure Gameplay every CENSUS_EVERY loops (walks the live bitmap handles; no file).
    if pr.m102_age_tick % CENSUS_EVERY == 1 {
        if let Some(b) = crate::backend::<D>(p) {
            let (c, _) = b.m102_census(2, false);
            let k = |v: u64| (v >> 10).min(u32::MAX as u64) as u32;
            M102_CENSUS[0].store(k(c.resident()), Relaxed);
            M102_CENSUS[1].store(c.count.iter().sum::<u32>(), Relaxed);
            M102_CENSUS[2].store(k(c.idle_bytes), Relaxed);
            for r in 0..wiiflash_gx::backend::m102c::NR {
                M102_CENSUS[3 + r].store(k(c.bytes[r]), Relaxed);
            }
        }
    }
    // Mission 142 (B2, PC tests only): compress every tile not used this frame, every loop (restore exactness stress)
    if wiiflash_gx::m142tile::STRESS.load(Relaxed) {
        if let Some(b) = crate::backend::<D>(p) {
            b.m142_tile_pass(0, u32::MAX);
        }
    }
    let es = wiiflash_gx::m142tile::EVICT_STRESS.load(Relaxed);
    if es != 0 {
        if let Some(b) = crate::backend::<D>(p) {
            b.m142_evict_stress(es as u64);
        }
    }
    // Mission 102: age pass every AGE_EVERY loops (bounded: AGE_MAX_TEX textures / AGE_MAX_BYTES per pass).
    pr.m102_age_tick = pr.m102_age_tick.wrapping_add(1);
    if pr.m102_age_tick % AGE_EVERY == 0 && wiiflash_gx::backend::m102s::age_on() {
        if let Some(b) = crate::backend::<D>(p) {
            let (_, f) = b.m102_age_pass();
            RECLAIMED_KIB.fetch_add((f >> 10) as u32, Relaxed);
            // Mission 142 (B2): idle full-resolution tiles become their exact code (bounded per pass)
            let (_, f) = b.m142_tile_pass(wiiflash_gx::m142tile::IDLE_FRAMES, wiiflash_gx::m142tile::IDLE_MAX);
            RECLAIMED_KIB.fetch_add((f >> 10) as u32, Relaxed);
        }
    }
    r
}

/// Mission 102: critical floor of obtainable memory (KiB, plus the PC model's large-allocation reserve). Measured: in the
/// PC select -> match -> select test the engine's 64 KiB allocations fail below reserve + 64 KiB; M100 ran down to
/// reserve + 208 KiB; 768 KiB keeps a 0.7 MiB cushion over the failure point.
pub const DEFAULT_CRIT_FLOOR_KIB: u32 = 768;
/// Mission 102: a texture must be idle this many rendered frames to make room for a refused draw.
pub const DEMAND_IDLE: u64 = 30;
/// Mission 102: last texture census (KiB): resident, textures (count), not drawn in the last rendered frame, then KiB by
/// reason (wiiflash_gx::backend::m102c::REASON_NAMES; "drawn within the age threshold" = drawn in the last frame).
pub static M102_CENSUS: [std::sync::atomic::AtomicU32; 3 + wiiflash_gx::backend::m102c::NR] =
    [const { std::sync::atomic::AtomicU32::new(0) }; 3 + wiiflash_gx::backend::m102c::NR];
/// Mission 102: loops between two censuses.
pub const CENSUS_EVERY: u32 = 128;
/// Mission 102: loops between age passes.
pub const AGE_EVERY: u32 = 32;

#[cfg(test)]
mod tests {
    /// Mission 155.2 (C): never more often allowed than before, 1 MiB from 3.5 MiB down, 2.25 MiB at LOW.
    #[test]
    fn m1552_growth_follows_the_room() {
        for av in [0usize, 1 << 20, 2 << 20, 7 << 19] {
            assert_eq!(m1552_growth(av), M127_LOW_GROWTH);
        }
        assert_eq!(m1552_growth(LOW), M1552_GROWTH_MAX);
        assert_eq!(m1552_growth(5 << 20), 7 << 18);
        let mut last = 0;
        for k in 0..64usize {
            let g = m1552_growth(k << 17);
            assert!(g >= last && g >= M127_LOW_GROWTH && g <= M1552_GROWTH_MAX);
            last = g;
        }
    }
    #[test]
    fn m155_collection_starts_early_only_when_memory_is_low() {
        let half = M127_LOW_GROWTH / 2;
        assert!(m155_start_early(true, 0, 40, 0, half, 0, M127_LOW_GROWTH));
        assert!(!m155_start_early(false, 0, 40, 0, 8 << 20, 0, M127_LOW_GROWTH));
        assert!(!m155_start_early(true, 1, 40, 0, half, 0, M127_LOW_GROWTH));
        assert!(!m155_start_early(true, 0, 40, 0, half - 1, 0, M127_LOW_GROWTH));
        assert_eq!(m155_slice_ns(0), 8_000_000);
        assert_eq!(m155_slice_ns(257_000), 10_708_333);
        assert_eq!(m155_slice_ns(10_000), 4_000_000);
        assert_eq!(m155_slice_ns(2_000_000), 12_000_000);
    }
    /// Mission 155.1 (G1): slow growth starts late, fast growth or an unknown cost at half.
    #[test]
    fn m1551_early_start_follows_growth_and_cost() {
        let (g, half) = (M127_LOW_GROWTH, M127_LOW_GROWTH / 2);
        assert_eq!(m1551_start_at(half, 100, 0, M127_LOW_GROWTH), half);
        assert_eq!(m1551_start_at(half, 2000, 120_000, M127_LOW_GROWTH), g / 8 * 7);
        assert_eq!(m1551_start_at(half, 20, 120_000, M127_LOW_GROWTH), half);
        let mid = m1551_start_at(half, 100, 120_000, M127_LOW_GROWTH);
        assert!(mid > half && mid < g / 8 * 7, "{mid}");
        // at that rate the collection ends before the forced one is due
        for since in [10u32, 30, 60, 100, 200, 500] {
            let rate = half / since as usize;
            let at = m1551_start_at(half, since, 120_000, M127_LOW_GROWTH);
            assert!(at == half || at + rate * 26 <= g);
        }
    }

    #[test]
    fn m155_cycles_that_free_nothing_come_later() {
        assert!(m155_may_collect(1, 0, 0), "after a useful cycle: the ordinary rule decides");
        assert!(!m155_may_collect(59, 1, 0) && m155_may_collect(60, 1, 0));
        assert!(!m155_may_collect(119, 2, 0) && m155_may_collect(120, 2, 0));
        assert!(!m155_may_collect(239, 9, M155_GROWTH - 1) && m155_may_collect(240, 9, 0), "never later than 240 loops");
        assert!(m155_may_collect(1, 9, M155_GROWTH), "new heap: at once");
    }

    #[test]
    fn m124_gc_plan_rules() {
        use super::{m124_gc_plan, M124Gc, M124_MAX_LOOPS};
        assert_eq!(m124_gc_plan(0, false, false), M124Gc::None);
        assert_eq!(m124_gc_plan(0, false, true), M124Gc::None);
        assert_eq!(m124_gc_plan(0, true, false), M124Gc::Slice);
        assert_eq!(m124_gc_plan(0, true, true), M124Gc::Full);
        assert_eq!(m124_gc_plan(3, false, false), M124Gc::Slice);
        assert_eq!(m124_gc_plan(3, false, true), M124Gc::Full);
        assert_eq!(m124_gc_plan(M124_MAX_LOOPS, false, false), M124Gc::Full);
    }

    use super::*;

    #[test]
    fn m144_avm1_resume_after_quiet_readings() {
        let mut p = Pressure::new();
        p.decide(0, Some(1 << 20), 4 << 20); // baseline
        let a = p.decide(1, None, 4 << 20); // refusal: trim + release
        assert!(a.shape_budget.is_some() && !a.resume_avm1);
        for k in 1..QUIET_CHECKS {
            assert!(!p.decide(1, Some(200 << 10), 2 << 20).resume_avm1, "{k}"); // low memory but no new refusal
        }
        assert!(p.decide(1, Some(200 << 10), 2 << 20).resume_avm1);
        assert!(!p.decide(1, Some(200 << 10), 2 << 20).resume_avm1); // once
        // a new refusal restarts the quiet count
        assert!(p.decide(2, None, 2 << 20).shape_budget.is_some());
        assert!(!p.decide(2, None, 1 << 20).resume_avm1); // no reading: not counted
    }

    #[test]
    fn m94_no_pressure_no_action() {
        let mut p = Pressure::new();
        assert_eq!(p.decide(0, Some(20 << 20), 4 << 20), Action::default());
        assert_eq!(p.decide(0, None, 4 << 20), Action::default());
        assert_eq!(p.counters[C_HARD] + p.counters[C_SOFT], 0);
    }

    #[test]
    fn m94_refusal_is_hard_pressure_and_trims_shapes_once_per_event() {
        let mut p = Pressure::new();
        p.decide(5, Some(20 << 20), 4 << 20); // first reading only sets the baseline
        let a = p.decide(6, None, 4 << 20);
        assert_eq!((a.want, a.min_idle, a.shape_budget), (WANT_HARD, IDLE_HARD, Some(2 << 20)));
        // no new refusal: no new trim
        let a = p.decide(6, None, 2 << 20);
        assert_eq!(a, Action::default());
        // floor
        let a = p.decide(7, None, SHAPE_FLOOR);
        assert_eq!(a.shape_budget, None);
        assert_eq!(p.shape_original, Some(4 << 20));
    }

    #[test]
    fn m94_soft_pressure_bounded_and_restore_after_calm() {
        let mut p = Pressure::new();
        p.decide(0, None, 4 << 20);
        let a = p.decide(0, Some(5 << 20), 4 << 20);
        assert_eq!((a.want, a.min_idle), (((HIGH - (5 << 20)) as u64).min(WANT_SOFT_MAX), IDLE_SOFT));
        let a = p.decide(0, Some(100 << 10), 4 << 20);
        assert_eq!(a.want, WANT_SOFT_MAX);
        // trimmed by a refusal, then calm: restore only after CALM_CHECKS calm readings, not before
        p.decide(1, None, 4 << 20);
        for _ in 0..CALM_CHECKS - 1 {
            assert!(!p.decide(1, Some(HIGH), 2 << 20).restore_shape_budget);
        }
        assert!(p.decide(1, Some(HIGH), 2 << 20).restore_shape_budget);
        assert_eq!(p.take_original(), Some(4 << 20));
        // between LOW and HIGH: neither pressure nor calm
        assert_eq!(p.decide(1, Some(7 << 20), 4 << 20), Action::default());
    }

    #[test]
    fn m94_refusal_counter_wraps() {
        let mut p = Pressure::new();
        p.decide(u32::MAX, None, 4 << 20);
        assert_eq!(p.decide(0, None, 4 << 20).want, WANT_HARD);
    }
}
