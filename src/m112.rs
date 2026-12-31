//! Mission 112: switches and the Measure Gameplay "M112" line (AVM1 execution speed; the work is in the Ruffle overlay,
//! core/src/wiiflash_m112.rs).
use std::sync::Mutex;

/// Wii: m112-off.txt = every M112 change off (M111 behaviour); one m112-<name>-off.txt per change; `opt_in` = the
/// opt-in experiments (m112-var-on.txt: GetVariable own values through the lookup cache, default off because it measured
/// 2-4% slower on PC and its Wii effect is unmeasured). PC: the harness passes the WIIFLASH_M112_* environment equivalents.
pub fn set_switches(all_on: bool, on: &dyn Fn(&str) -> bool, opt_in: &dyn Fn(&str) -> bool) {
    use std::sync::atomic::Ordering::Relaxed;
    ruffle_core::wiiflash_m112::IC.store(all_on && on("IC"), Relaxed);
    ruffle_core::wiiflash_m112::FRAME.store(all_on && on("FRAME"), Relaxed);
    ruffle_core::wiiflash_m112::VAR.store(all_on && opt_in("VAR"), Relaxed);
}

pub(crate) static PREV: Mutex<[u32; ruffle_core::wiiflash_m112::C_N]> = Mutex::new([0; ruffle_core::wiiflash_m112::C_N]);

/// One Measure Gameplay line for this measurement window (differences since the previous call).
pub fn line() -> String {
    use ruffle_core::wiiflash_m112 as ic;
    let c = ic::peek();
    let mut prev = PREV.lock().unwrap_or_else(|e| e.into_inner());
    let d = |i: usize| c[i].wrapping_sub(prev[i]) as u64;
    let hits = d(ic::HIT_CHILD) + d(ic::HIT_DISPLAY) + d(ic::HIT_PROTO) + d(ic::HIT_ABSENT);
    let lookups = hits + d(ic::MISS_EMPTY) + d(ic::MISS_STALE);
    let s = format!(
        "lookup cache {}: lookups {}, hits {} ({}%: child {}, display {}, proto {}, absent {}), misses {} + stale {}, fills {}, not cacheable {}, epochs GC {} display {} | table {} KiB {}, pressure releases {} | variables: own hits {}, misses {}, fills {} | Wii frame changes {}",
        if ic::ic_on() { "on" } else { "off" }, lookups, hits, hits * 100 / lookups.max(1),
        d(ic::HIT_CHILD), d(ic::HIT_DISPLAY), d(ic::HIT_PROTO), d(ic::HIT_ABSENT), d(ic::MISS_EMPTY), d(ic::MISS_STALE),
        d(ic::FILLS), d(ic::NOT_CACHEABLE), d(ic::GC_EPOCHS), d(ic::DL_EPOCHS),
        ic::table_bytes() / 1024, if ic::table_live() { "allocated" } else { "free" }, d(ic::RELEASES),
        d(ic::VAR_HIT), d(ic::VAR_MISS), d(ic::VAR_FILL),
        if ic::frame_on() { "on" } else { "off" },
    );
    *prev = c;
    s
}
