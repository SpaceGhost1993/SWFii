//! Mission 115: switches and the Measure Gameplay / Record Performance "M115" line.
use std::sync::atomic::Ordering::Relaxed;

/// Wii: m115-off.txt = every M115 change off; m115-read-off.txt = M108 memory readings (no O(1) in-use count); m115-watch-off.txt = M114 watchdog; m115-glyph-off.txt = glyph coverage from every triangle edge (M114); m115-mem-off.txt = the Mission 114 memory paths (DefineShape records in
/// the M62 doubling list; never-written BitmapData registered from a whole temporary image); m115-tick-off.txt = the
/// Mission 114 script/tick paths. PC: WIIFLASH_M115_OFF / _MEM_OFF / _TICK_OFF.
pub fn set_switches(all_on: bool, on: &dyn Fn(&str) -> bool) {
    let mem = all_on && on("MEM");
    swf::read::WIIFLASH_M115_SHAPE_COUNT.store(mem, Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M115_UNIFORM_ROWS.store(mem, Relaxed);
    TICK.store(all_on && on("TICK"), Relaxed);
    // O2.c: profile scopes inlined, no atomic swap when profiling is off (m115-tick-off.txt = Mission 114)
    ruffle_core::wiiflash_profile::M115_SCOPE.store(all_on && on("TICK"), Relaxed);
    READ.store(all_on && on("READ"), Relaxed);
    WATCH.store(all_on && on("WATCH"), Relaxed);
    // O2.a: glyph coverage accumulates only the outline (m115-glyph-off.txt = every triangle edge, Mission 114)
    wiiflash_gx::m113::OUTLINE.store(all_on && on("GLYPH"), Relaxed);
    wiiflash_gx::m113::FLOOR_REG.store(all_on && on("GLYPH"), Relaxed);
}

/// Tick changes (Phase E) on.
pub static TICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn mem_on() -> bool {
    swf::read::WIIFLASH_M115_SHAPE_COUNT.load(Relaxed)
}

/// The M115 line (whole session counters).
pub fn line() -> String {
    let r: [u32; 4] = std::array::from_fn(|i| ruffle_core::bitmap::bitmap_data::WIIFLASH_M115_ROWS_STATS[i].load(Relaxed));
    format!(
        "glyph coverage ({}): edges accumulated {}, interior edges cancelled {} | memory ({}): large shapes read count-first {} | never-written BitmapData by rows: registered {} ({} KiB not allocated), updated {} ({} KiB; GX in place {}, downscaled rebuilt {}) | tick ({})",
        if wiiflash_gx::m113::OUTLINE.load(Relaxed) { "M115 outline only" } else { "m115-glyph-off = M114" },
        wiiflash_gx::m113::OUTLINE_EDGES.load(Relaxed), wiiflash_gx::m113::OUTLINE_CANCELLED.load(Relaxed),
        if mem_on() { "M115" } else { "m115-mem-off = M114" },
        swf::read::M115_COUNTED.load(Relaxed), r[0], r[1], r[2], r[3],
        wiiflash_gx::backend::m115u::get(wiiflash_gx::backend::m115u::SAME), wiiflash_gx::backend::m115u::get(wiiflash_gx::backend::m115u::BIG),
        if TICK.load(Relaxed) { "M115" } else { "m115-tick-off = M114" }
    ) + " | " + &read_line()
}

/// O2.b: the O(1) in-use count of newlib's allocator (host.c wraps; m115-read-off.txt = Mission 114's M108 reading).
pub static READ: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Fencepost / alignment bytes the tracked figure may count as free while mallinfo does not.
pub const SLACK: usize = 64 << 10;
/// Self-check against each mallinfo reading: checks, largest |tracked - mallinfo| (bytes), disabled (deviation > SLACK).
pub static CHECKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static DEV_MAX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static DISABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static FAST_BY_TRACK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Tracked newlib free (heap obtained - in use), or None when not usable. `t` = wiiflash_host_mem_tracked output.
pub fn tracked_free(t: [u32; 4]) -> Option<usize> {
    if !READ.load(Relaxed) || DISABLED.load(Relaxed) || t[2] != 0 || t[1] > t[0] {
        return None;
    }
    Some((t[0] - t[1]) as usize)
}

/// One reading (Mission 108's rule with one more O(1) term). The M108 lower bound is unused MEM2 + region free; M115
/// adds the tracked newlib free minus SLACK, also a lower bound of mallinfo's fordblks while the self-check holds.
/// When that bound is >= m94::HIGH every consumer decides as with the exact reading (src/m108.rs); otherwise mallinfo
/// is read exactly as before and the tracked figure is checked against it. Returns (reading, used mallinfo).
pub fn reading(m108_on: bool, budget: Option<usize>, arena2: usize, region: usize, tracked: Option<usize>, newlib_free: impl FnOnce() -> usize) -> (usize, bool) {
    let cap = |x: usize| budget.map_or(x, |b| b.min(x));
    if m108_on {
        if let Some(tf) = tracked {
            let lb = cap(arena2.saturating_add(region).saturating_add(tf.saturating_sub(SLACK)));
            if lb >= crate::m94::HIGH {
                if cap(arena2.saturating_add(region)) < crate::m94::HIGH {
                    FAST_BY_TRACK.fetch_add(1, Relaxed); // M108 alone would have read mallinfo here
                }
                return (lb, false);
            }
        }
    }
    let (v, slow) = crate::m108::reading(m108_on, budget, arena2, region, || {
        let nf = newlib_free();
        if let Some(tf) = tracked {
            check(tf, nf);
        }
        nf
    });
    (v, slow)
}

/// Compares the tracked figure with mallinfo's; a deviation beyond SLACK switches the tracked term off for good.
pub fn check(tracked: usize, mallinfo: usize) {
    let d = tracked.abs_diff(mallinfo);
    CHECKS.fetch_add(1, Relaxed);
    DEV_MAX.fetch_max(d.min(u32::MAX as usize) as u32, Relaxed);
    // tracked counting MORE free than mallinfo by more than the slack would break the lower-bound argument
    if tracked > mallinfo.saturating_add(SLACK) {
        DISABLED.store(true, Relaxed);
    }
}

pub fn read_line() -> String {
    format!("O(1) newlib in-use count ({}): readings it made O(1) {}, checks against mallinfo {} (largest difference {} KiB){}",
        if READ.load(Relaxed) { "M115" } else { "m115-read-off" }, FAST_BY_TRACK.load(Relaxed), CHECKS.load(Relaxed),
        DEV_MAX.load(Relaxed) / 1024, if DISABLED.load(Relaxed) { ", DISABLED (difference over 64 KiB)" } else { "" }) + &format!(" | watchdog ({}): 'still loading' notices {}", if WATCH.load(Relaxed) { "M115" } else { "m115-watch-off" }, WD_NOTICES.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::m94::HIGH;
    /// With a correct tracked figure the reading is a lower bound that decides like the exact one, or the exact one.
    #[test]
    fn m115_tracked_reading_is_a_safe_lower_bound() {
        let mut seed = 0x9e37_79b9u64;
        let mut rnd = |m: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % m as u64) as usize };
        for _ in 0..20_000 {
            let budget = if rnd(4) == 0 { None } else { Some(rnd(40 << 20)) };
            let (a2, rg, nf) = (rnd(16 << 20), rnd(8 << 20), rnd(8 << 20));
            // tracked within the slack of the real free (fenceposts), never far above it
            let tf = nf + rnd(SLACK);
            let exact = budget.map_or(nf + a2 + rg, |b| b.min(nf + a2 + rg));
            let (got, slow) = reading(true, budget, a2, rg, Some(tf), || nf);
            if slow {
                assert_eq!(got, exact);
            } else {
                assert!(got >= HIGH && got <= exact, "got {got} exact {exact}");
            }
        }
        assert!(!DISABLED.load(Relaxed));
    }
    #[test]
    fn m115_bad_track_disables() {
        check(10 << 20, 1 << 20);
        assert!(DISABLED.load(Relaxed));
        DISABLED.store(false, Relaxed);
    }
}

/// O3.a: the freeze watchdog tells a long working tick (Run 3's frame 1: ~1,500 BitmapData.draw calls, 6.7 s on the PC,
/// minutes on the Wii) from a stuck one. Work = newlib allocations (host.c O(1) counter, O2.b) or Rust heap changes
/// in the last 6 s. Working -> a "still loading" notice; nothing for 6 s -> the Mission 11 diagnostic screen. When the
/// play loop resumes, the play loop takes the console down again (Mission 114 left it up for good).
/// m115-watch-off.txt = the Mission 114 watchdog.
pub static WATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Set by the watchdog when it showed the console; the play loop hides it when it sees HIDE.
pub static WD_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static WD_HIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Notices shown (working ticks longer than 6 s) since boot.
pub static WD_NOTICES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Watch {
    /// nothing to show (the loop moves, or a stall shorter than 6 s, or between refreshes)
    Quiet,
    /// a long tick that is still working
    Loading,
    /// no loop progress and no work for 6 s: the diagnostic screen
    Stuck,
}

/// One watchdog step (every 0.5 s while the loop is stalled). `stalled` = half-seconds without a new loop,
/// `idle` = half-seconds without work. Shows at 6 s and refreshes every 2 s, as Mission 11.
pub fn watch_step(watch_on: bool, stalled: u32, idle: u32) -> Watch {
    if stalled < 12 || (stalled - 12) % 4 != 0 {
        return Watch::Quiet;
    }
    if watch_on && idle < 12 { Watch::Loading } else { Watch::Stuck }
}

#[cfg(test)]
mod watch_tests {
    use super::*;
    #[test]
    fn m115_watch_working_tick_is_loading_and_idle_is_stuck() {
        assert_eq!(watch_step(true, 11, 0), Watch::Quiet);
        assert_eq!(watch_step(true, 12, 0), Watch::Loading);
        assert_eq!(watch_step(true, 13, 0), Watch::Quiet);
        assert_eq!(watch_step(true, 16, 11), Watch::Loading);
        assert_eq!(watch_step(true, 16, 12), Watch::Stuck);
        assert_eq!(watch_step(false, 12, 0), Watch::Stuck, "switch off = Mission 114 (always the diagnostic)");
        // a 3-minute working tick never shows the diagnostic
        for s in 12..360 { assert_ne!(watch_step(true, s, (s % 7).min(3)), Watch::Stuck); }
    }
}
