//! Mission 108: Wii main-loop policies (unit-tested on the PC).
//!
//! * O(1) memory readings (m108-mem-off.txt; O2a). The M94/M107 reading is `min(Rust budget headroom, newlib free
//!   (mallinfo().fordblks) + unused MEM2 arena + GX region free)`. Only the newlib term needs `mallinfo`, which walks
//!   every free heap piece (SM63 after a fresh boot: ~21,900 pieces, 4.41 ms per reading, worst 10 ms on the Wii).
//!   The other terms are O(1). Their sum is a LOWER BOUND of the reading (fordblks >= 0). When that lower bound alone
//!   is at least `m94::HIGH`, every consumer makes the same decision as with the exact reading:
//!     - `m94::Pressure::decide`: any value >= HIGH takes the same branch (calm count, no soft pass);
//!     - `m107::MemCheck::read`: calm iff >= HIGH (same interval);
//!     - critical floor (`m102s/m103s::FLOOR_KIB`, ~2 MiB) and the M99/M103 rebuild gate (`AVAIL_KIB`): a smaller
//!       figure that is still >= 9 MiB never crosses the floor and can only make the gate more conservative.
//!   So the reading uses the lower bound then, and calls `mallinfo` only when the bound is below HIGH (near pressure)
//!   - exactly the M107 reading in that case. Refusals are seen every loop without any reading (unchanged).
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Group switch: O(1) readings while the lower bound proves calm (off = M107: mallinfo at every reading).
pub static MEM: AtomicBool = AtomicBool::new(true);
/// Readings served by the O(1) bound / by mallinfo (since boot), and mallinfo time (us) / worst (us).
pub static FAST_READS: AtomicU32 = AtomicU32::new(0);
pub static SLOW_READS: AtomicU32 = AtomicU32::new(0);
pub static SLOW_US: AtomicU32 = AtomicU32::new(0);
pub static SLOW_WORST_US: AtomicU32 = AtomicU32::new(0);

/// One reading. `budget`: Rust budget headroom (None = no budget); `arena2`: unused MEM2 arena; `region`: GX region
/// free bytes; `newlib_free`: the expensive term (called only when needed). Returns (reading, used mallinfo).
pub fn reading(on: bool, budget: Option<usize>, arena2: usize, region: usize, newlib_free: impl FnOnce() -> usize) -> (usize, bool) {
    let cap = |x: usize| budget.map_or(x, |b| b.min(x));
    let lb = cap(arena2.saturating_add(region));
    if on && lb >= crate::m94::HIGH {
        return (lb, false);
    }
    (cap(newlib_free().saturating_add(arena2).saturating_add(region)), true)
}

pub fn note(slow: bool, us: u32) {
    if slow {
        SLOW_READS.fetch_add(1, Relaxed);
        SLOW_US.fetch_add(us, Relaxed);
        SLOW_WORST_US.fetch_max(us, Relaxed);
    } else {
        FAST_READS.fetch_add(1, Relaxed);
    }
}

/// Mission 108 (O2f): "input/lock other" split. HEAD = player lock taken -> input start (finished measurements /
/// recordings saved, HOME menu, diagnostics chord/page, recorder poll is after it); TAIL = input done -> tick start
/// (keyboard focus, cursor, overlay labels/toasts). Worst values since the last `take_split` (us).
pub static HEAD_WORST_US: AtomicU32 = AtomicU32::new(0);
pub static TAIL_WORST_US: AtomicU32 = AtomicU32::new(0);
pub static HEAD_OVER_10MS: AtomicU32 = AtomicU32::new(0);
pub static TAIL_OVER_10MS: AtomicU32 = AtomicU32::new(0);
pub fn note_head(us: u32) {
    HEAD_WORST_US.fetch_max(us, Relaxed);
    if us >= 10_000 { HEAD_OVER_10MS.fetch_add(1, Relaxed); }
}
pub fn note_tail(us: u32) {
    TAIL_WORST_US.fetch_max(us, Relaxed);
    if us >= 10_000 { TAIL_OVER_10MS.fetch_add(1, Relaxed); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::m94::{Pressure, HIGH, LOW};

    /// The decision for every value >= HIGH is the same as for the exact (larger or equal) value.
    #[test]
    fn m108_bound_gives_the_same_pressure_decisions() {
        let mut seed = 0x1234_5678u64;
        let mut rnd = |m: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % m as u64) as usize };
        for _ in 0..20_000 {
            let budget = if rnd(4) == 0 { None } else { Some(rnd(40 << 20)) };
            let (a2, rg, nf) = (rnd(16 << 20), rnd(8 << 20), rnd(8 << 20));
            let exact = budget.map_or(nf + a2 + rg, |b| b.min(nf + a2 + rg));
            let (got, slow) = reading(true, budget, a2, rg, || nf);
            if slow {
                assert_eq!(got, exact, "mallinfo path = the M107 reading");
            } else {
                assert!(got >= HIGH && got <= exact);
            }
            // same Pressure decisions over a sequence (calm counting, restores, soft passes)
            let (mut p1, mut p2) = (Pressure::new(), Pressure::new());
            p1.shape_original = Some(1 << 20);
            p2.shape_original = Some(1 << 20);
            for i in 0..6 {
                let a1 = p1.decide(0, Some(exact), 4 << 20);
                let a2_ = p2.decide(0, Some(got), 4 << 20);
                assert_eq!((a1.want, a1.min_idle, a1.shape_budget, a1.restore_shape_budget),
                           (a2_.want, a2_.min_idle, a2_.shape_budget, a2_.restore_shape_budget), "loop {i}");
                if a1.restore_shape_budget { p1.take_original(); p2.take_original(); }
            }
            // the M107 interval decision is the same
            let (mut m1, mut m2) = (crate::m107::MemCheck::new(true), crate::m107::MemCheck::new(true));
            m1.read(exact, 0, 0, 8);
            m2.read(got, 0, 0, 8);
            assert_eq!(m1.left, m2.left);
            // never below the critical floor or LOW when the fast path is used
            if !slow {
                assert!(got >= LOW && (got >> 10) as u32 > wiiflash_gx::backend::m103s::FLOOR_KIB);
            }
        }
    }

    #[test]
    fn m108_off_always_reads_mallinfo() {
        let mut called = false;
        let (v, slow) = reading(false, None, 64 << 20, 0, || { called = true; 5 });
        assert!(slow && called && v == (64 << 20) + 5);
    }

    #[test]
    fn m108_low_bound_falls_back_to_mallinfo() {
        let (v, slow) = reading(true, Some(30 << 20), 1 << 20, 1 << 20, || 9 << 20);
        assert!(slow);
        assert_eq!(v, 11 << 20);
    }
}
