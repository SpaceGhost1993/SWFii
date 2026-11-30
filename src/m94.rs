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
}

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
    pub counters: [u32; NC],
    /// lowest obtainable memory seen (bytes)
    pub min_avail: Option<usize>,
    /// Mission 102: loop counter for the age pass
    pub m102_age_tick: u32,
    /// Mission 116 (G10): loops until the next pressure GC may run; Rust heap after the last one (or its lowest since)
    pub m116_gc_wait: u32,
    pub m116_gc_after: usize,
}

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
            if target < shape_budget {
                self.shape_original.get_or_insert(shape_budget);
                a.shape_budget = Some(target);
                self.counters[C_TRIMS] = self.counters[C_TRIMS].wrapping_add(1);
            }
        } else if let Some(av) = avail {
            if av < LOW {
                self.counters[C_SOFT] = self.counters[C_SOFT].wrapping_add(1);
                self.calm = 0;
                a.want = ((HIGH - av) as u64).min(WANT_SOFT_MAX);
                a.min_idle = IDLE_SOFT;
            } else if av >= HIGH {
                self.calm += 1;
                if self.calm >= CALM_CHECKS && self.shape_original.is_some() {
                    a.restore_shape_budget = true;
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
    (crate::m45::FAILS.load(Relaxed) as u32)
        .wrapping_add(o.0)
        .wrapping_add(o.3)
        .wrapping_add(s.0)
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
    }
    if a.restore_shape_budget {
        if let Some(o) = pr.take_original() {
            shape_cache::set_budget(o);
        }
        ruffle_core::wiiflash_m112::allow();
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
/// Mission 116 (G10): room the heap can still grow into (Wii: MEM2 arena not handed out + GX region free, bytes), set at
/// each memory reading; usize::MAX = unknown (PC harness).
pub static M116_ROOM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
pub static M116_GC_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static M116_GC_FREED_KIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// One loop of the controller: decide from this loop's numbers and act. `avail` None = not read this loop.
pub fn step<D: wiiflash_gx::device::GxDevice + 'static>(p: &mut ruffle_core::Player, pr: &mut Pressure, avail: Option<usize>) -> (u32, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    if !ON.load(Relaxed) {
        return (0, 0);
    }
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
    if M116_GC.load(Relaxed) && pr.m116_gc_wait == 0 && (hard_now || tight || avail.is_some_and(|av| av < LOW)) {
        pr.m116_gc_wait = M116_GC_GAP;
        p.wiiflash_finish_gc_cycle();
        let after = crate::heap_current();
        pr.m116_gc_after = after;
        M116_GC_COUNT.fetch_add(1, Relaxed);
        M116_GC_FREED_KIB.fetch_add((heap.saturating_sub(after) >> 10) as u32, Relaxed);
    } else if heap < pr.m116_gc_after {
        pr.m116_gc_after = heap; // the heap shrank by itself: measure growth from the new low
    }
    let r = apply::<D>(p, pr, a);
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
            m103s::AVAIL_FREED_BASE.store(wiiflash_gx::device::M99_FREED_KIB.load(Relaxed), Relaxed);
            if m102s::on() && av_kib < floor {
                if let Some(b) = crate::backend::<D>(p) {
                    let want = ((floor + m102s::MARGIN_KIB - av_kib) as u64) << 10;
                    let (_, f) = b.m102_critical_pass(want);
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
    // Mission 102: age pass every AGE_EVERY loops (bounded: AGE_MAX_TEX textures / AGE_MAX_BYTES per pass).
    pr.m102_age_tick = pr.m102_age_tick.wrapping_add(1);
    if pr.m102_age_tick % AGE_EVERY == 0 && wiiflash_gx::backend::m102s::age_on() {
        if let Some(b) = crate::backend::<D>(p) {
            let (_, f) = b.m102_age_pass();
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
    use super::*;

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
