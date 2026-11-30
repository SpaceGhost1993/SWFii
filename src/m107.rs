//! Mission 107: Wii main-loop changes that are plain policy (unit-tested on the PC).
//!
//! * Memory check interval (m107-mem-off.txt; O3e). The M94 memory step asks newlib for the free memory (`mallinfo`)
//!   every `m94::CHECK_EVERY` (8) loops. `mallinfo` walks every free piece of the heap: with 21,184 pieces (SM63 after
//!   SSF in the same boot, export_5) one call took 4.2-4.7 ms on the Wii (0.60 ms per loop on average, and the
//!   slowest loops). The answer only matters near the pressure thresholds, so when the last reading was calm (at least
//!   `m94::HIGH` available), nothing was refused since, and the Rust heap has not grown by `CALM_GROWTH` since that
//!   reading, the next reading comes after `CALM_EVERY` loops instead of 8. Refusals (the hard trigger) are still
//!   seen every loop (they do not need `mallinfo`); any refusal or growth forces a reading at once.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Group switch: adaptive memory check interval (off = M106: every 8 loops).
pub static MEM: AtomicBool = AtomicBool::new(true);
/// Loops between memory readings while calm.
pub const CALM_EVERY: u32 = 32;
/// Rust heap growth since the last reading that forces a new reading (bytes).
pub const CALM_GROWTH: usize = 1 << 20;
/// Readings taken / readings skipped because calm (since boot; Measure Gameplay shows the window difference).
pub static READS: AtomicU32 = AtomicU32::new(0);
pub static SKIPPED: AtomicU32 = AtomicU32::new(0);
/// Time spent in readings (us, since boot) and the worst reading (us).
pub static READ_US: AtomicU32 = AtomicU32::new(0);
pub static READ_WORST_US: AtomicU32 = AtomicU32::new(0);

/// State of the interval decision (one per game).
#[derive(Default, Clone, Copy, Debug)]
pub struct MemCheck {
    /// the group switch at game start (`MemCheck::new(MEM.load(..))`)
    pub on: bool,
    /// loops left until the next reading (0 = read in this loop)
    pub left: u32,
    /// last reading's available bytes, the Rust heap and the refusal count at that reading
    pub last_avail: Option<usize>,
    pub heap_at: usize,
    pub refusals_at: u32,
}

impl MemCheck {
    pub fn new(on: bool) -> Self {
        Self { on, ..Self::default() }
    }
    /// True when this loop must take a reading. `heap` = Rust heap now, `refusals` = refusals since boot.
    pub fn due(&mut self, heap: usize, refusals: u32) -> bool {
        if self.left == 0 {
            return true;
        }
        if self.on && (refusals != self.refusals_at || heap > self.heap_at.saturating_add(CALM_GROWTH)) {
            return true; // something changed since the calm reading: read now
        }
        self.left -= 1;
        false
    }
    /// Records a reading and sets the interval to the next one (`every` = the M94 interval, 8).
    pub fn read(&mut self, avail: usize, heap: usize, refusals: u32, every: u32) {
        let calm = self.on && avail >= crate::m94::HIGH;
        self.last_avail = Some(avail);
        self.heap_at = heap;
        self.refusals_at = refusals;
        // `left` counts the loops WITHOUT a reading before the next one (M106: 7 of every 8 loops)
        self.left = if calm { CALM_EVERY } else { every }.saturating_sub(1);
        if calm {
            SKIPPED.fetch_add(CALM_EVERY.saturating_sub(every), Relaxed);
        }
    }
}

pub fn note_read_us(us: u32) {
    READS.fetch_add(1, Relaxed);
    READ_US.fetch_add(us, Relaxed);
    READ_WORST_US.fetch_max(us, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    const E: u32 = crate::m94::CHECK_EVERY;

    fn run(mc: &mut MemCheck, loops: u32, heap: usize, refusals: u32, avail: usize) -> u32 {
        let mut reads = 0;
        for _ in 0..loops {
            if mc.due(heap, refusals) {
                mc.read(avail, heap, refusals, E);
                reads += 1;
            }
        }
        reads
    }

    #[test]
    fn m107_pressure_keeps_the_m106_interval() {
        let mut mc = MemCheck::new(true);
        // below HIGH: one reading every 8 loops exactly as M106
        assert_eq!(run(&mut mc, 800, 10 << 20, 0, crate::m94::HIGH - 1), 100);
    }

    #[test]
    fn m107_calm_reads_every_32_loops() {
        let mut mc = MemCheck::new(true);
        assert_eq!(run(&mut mc, 3200, 10 << 20, 0, crate::m94::HIGH), 100);
    }

    #[test]
    fn m107_refusal_or_growth_forces_a_reading_at_once() {
        let mut mc = MemCheck::new(true);
        assert!(mc.due(10 << 20, 0));
        mc.read(32 << 20, 10 << 20, 0, E);
        assert!(!mc.due(10 << 20, 0));
        assert!(mc.due(10 << 20, 1), "a new refusal must force a reading");
        mc.read(32 << 20, 10 << 20, 1, E);
        assert!(!mc.due((10 << 20) + CALM_GROWTH, 1), "growth up to CALM_GROWTH is allowed");
        assert!(mc.due((10 << 20) + CALM_GROWTH + 1, 1), "more growth forces a reading");
    }

    #[test]
    fn m107_switch_off_is_m106() {
        let mut mc = MemCheck::new(false);
        let n = run(&mut mc, 800, 10 << 20, 0, 64 << 20);
        let mut m = MemCheck::new(false);
        let g = run(&mut m, 800, 10 << 20, 5, 64 << 20); // refusal count changes do not matter when off
        assert_eq!((n, g), (100, 100));
    }
}
