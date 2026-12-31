//! Mission 144: physical-Wii recovery (JFC fatal, session memory, restart, tiles, residency, AVM1). Runtime switches
//! (empty files in SD:/wiiflash/ or Developer Settings "Mission 144 changes"; PC harness: WIIFLASH_M144_OFF /
//! WIIFLASH_M144_<NAME>_OFF) are listed where they are added.
//!   m144-off.txt               every M144 runtime switch off (= beta 1.43)
//!   m144-alphastream-off.txt   E3: a JPEG3 alpha channel is inflated as a whole plane, infallibly-sized (M143)
//!   m144-sessionreserve-off.txt A4: the emergency reserve/pieces stay held across the unload (M143)
//!   m144-tilestream-off.txt   C: tiled draws make every touched tile a texture first (M143 Automatic rule)
//!   m144-texbudget-off.txt     G1: fixed 4 MiB texture-code budget (M143) instead of 1/6 of the obtainable memory
//!   m144-avm1hold-off.txt      H1/H2: AVM1 caches held after a release until 9 MiB is obtainable (M143); no reset
//!                              between games
//!   m144-restartwatch-off.txt  B4/B5: M116.1 restart watchdog rule for direct launches (stall after 20 s without a
//!                              frame, recovery repeats the launch)
//!   m144-vbcompact-off.txt     F2: every shape draw keeps 12-byte vertices (position + colour), also one-colour draws
//!   m144-loadretry-off.txt     J: a movie load refused for memory fails at once instead of retrying (M143)
//!   m144-swfzlib-off.txt       J: compressed SWFs use flate2's infallible 43 KiB zlib state (M143)
//!   m144-menureveal-off.txt    B: an interactive text screen stays behind the black silent-restart frame (M143)
//!   m144-tilebudget-off.txt    C12: no shown-tile budget/cooling pass, 512-px tiles (M144 w1; Dolphin FPA2 OOM)
//!   m144-rowtiles-off.txt      C19: CPU writes by rows leave full-resolution tiles stale (M144 w4)
//!   m144-cpufilter-off.txt     C20: applyFilter on bitmaps larger than a texture is a silent no-op (M143)
//!   m144-difference-off.txt    I1: BlendMode.DIFFERENCE drawn as Normal (M143)
//!   m144-eqfast-off.txt        H5: no Equals2 number fast path / Push+Equals2 fusion (M143)
//!   m144-settle-off.txt        A4: no settled trim/reading after play() returns (M144 w4)
//!   m144-filtersync-off.txt    C20: GX applyFilter read-back = written bounds only (M143: misplaced in the CPU copy)
//!   m144-scrollbounds-off.txt  C18: render/cache bounds of a scrollRect object = all its content (filters dropped over the cache limit)
//!   m144-textdump.txt          I3 (dev diagnostic, opt-in): checkpoints list the visible text fields
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU32};

/// Mission 144 (A4): settled trim + reading after play() returns (wii.rs m144_settle).
pub static SETTLE: AtomicBool = AtomicBool::new(true);
/// [settled readings, last trim KiB, last settled obtainable KiB]
pub static SETTLE_STATS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
/// Mission 144 (A5): late settle readings on the game list: taken / KiB trimmed by them / last largest obtainable KiB.
pub static LATE_STATS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
pub fn settle_line() -> String {
    format!("settled session end {} (readings {}, last trim {} KiB, last settled largest obtainable {} KiB)", SETTLE.load(Relaxed) as u8,
        SETTLE_STATS[0].load(Relaxed), SETTLE_STATS[1].load(Relaxed), SETTLE_STATS[2].load(Relaxed))
        + &format!(" | late settle readings {} (trimmed {} KiB, last largest obtainable {} KiB)", LATE_STATS[0].load(Relaxed),
            LATE_STATS[1].load(Relaxed), LATE_STATS[2].load(Relaxed))
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wgx_m144_set_menu_reveal(on: i32);
    static wgx_m144_menu_reveals: u32;
    fn wgx_m144_diff_stats(out: *mut u32);
}
/// Mission 144 (I1): the export text of the Difference blend.
pub fn difference_line() -> String {
    #[allow(unused_mut)]
    let mut c = [0u32; 6]; // wiigx.c writes 6 counters
    #[cfg(target_os = "rvl-ios")]
    unsafe { wgx_m144_diff_stats(c.as_mut_ptr()) };
    format!("Difference blend {} (backdrops copied {} (of them in hardware-AA halves {}), refused {} (render-to-texture {}, buffer {}), draws {}, groups requested offscreen {})",
        wiiflash_gx::backend::M144_DIFFERENCE.load(Relaxed) as u8, c[0], c[5], c[1], c[3], c[4], c[2],
        wiiflash_gx::backend::M144_DIFF_OFFSCREEN.load(Relaxed))
}
/// Mission 144 (B): text screens that revealed the console during a silent-restart hold.
pub fn menu_reveals() -> u32 {
    #[cfg(target_os = "rvl-ios")]
    return unsafe { std::ptr::read_volatile(&raw const wgx_m144_menu_reveals) };
    #[cfg(not(target_os = "rvl-ios"))]
    0
}

/// Mission 144 (L2): the switch names in `apply` order; bit i of SWITCH_OFF = switch i turned off by its file/variable.
const SWITCH_NAMES: [&str; 19] = ["alphastream", "sessionreserve", "restartwatch", "tilestream", "texbudget", "vbcompact",
    "tilebudget", "rowtiles", "cpufilter", "difference", "filtersync", "settle", "swfzlib", "loadretry", "menureveal",
    "avm1hold", "eqfast", "scrollbounds", "(all)"];
static SWITCH_OFF: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Mission 144 (L2): every M144 switch with its state, for the export (all on = the shipped configuration).
pub fn switches_line() -> String {
    let m = SWITCH_OFF.load(Relaxed);
    if m == 0 { return "all 18 on (default)".into(); }
    let off: Vec<&str> = SWITCH_NAMES.iter().enumerate().filter(|(i, _)| m & (1 << i) != 0).map(|(_, n)| *n).collect();
    format!("CHANGED, off: {} (the other {} on)", off.join(", "), 18usize.saturating_sub(off.len()))
}

fn apply(off: &dyn Fn(&str) -> bool) {
    let mut mask = 0u32;
    for (i, n) in SWITCH_NAMES.iter().enumerate() {
        if off(if *n == "(all)" { "" } else { n }) { mask |= 1 << i; }
    }
    SWITCH_OFF.store(mask, Relaxed);
    let all = !off("");
    ruffle_render::utils::WIIFLASH_M144_ALPHA_STREAM.store(all && !off("alphastream"), Relaxed);
    crate::dmaregion::M144_SESSION_RELEASE.store(all && !off("sessionreserve"), Relaxed);
    crate::m1161::GO_AWARE.store(all && !off("restartwatch"), Relaxed);
    wiiflash_gx::backend::M144_TILE_STREAM.store(all && !off("tilestream"), Relaxed);
    wiiflash_gx::m143tex::DYNAMIC.store(all && !off("texbudget"), Relaxed);
    wiiflash_gx::backend::M144_VB_COMPACT.store(all && !off("vbcompact"), Relaxed);
    wiiflash_gx::backend::M144_TILE_BUDGET.store(all && !off("tilebudget"), Relaxed);
    wiiflash_gx::backend::M144_ROW_TILES.store(all && !off("rowtiles"), Relaxed);
    ruffle_core::bitmap::operations::WIIFLASH_M144_CPU_FILTER.store(all && !off("cpufilter"), Relaxed);
    wiiflash_gx::backend::M144_DIFFERENCE.store(all && !off("difference"), Relaxed);
    wiiflash_gx::backend::M144_FILTER_SYNC.store(all && !off("filtersync"), Relaxed);
    SETTLE.store(all && !off("settle"), Relaxed);
    swf::read::WIIFLASH_M144_SWF_ZLIB.store(all && !off("swfzlib"), Relaxed);
    ruffle_core::loader::wiiflash_m144_retry::ON.store(all && !off("loadretry"), Relaxed);
    #[cfg(target_os = "rvl-ios")]
    unsafe { wgx_m144_set_menu_reveal((all && !off("menureveal")) as i32) };
    let hold = all && !off("avm1hold");
    ruffle_core::wiiflash_m143_pcode::M144_BOUNDED.store(hold, Relaxed);
    ruffle_core::wiiflash_m143_pcode::M144_EQ.store(all && !off("eqfast"), Relaxed); // H5
    ruffle_core::wiiflash_m143_pcode::M144_SCROLL_BOUNDS.store(all && !off("scrollbounds"), Relaxed); // C18
    crate::m94::M144_RESUME.store(hold, Relaxed);
}

/// PC harness: WIIFLASH_M144_OFF / WIIFLASH_M144_<NAME>_OFF.
pub fn read_env() {
    apply(&|n| {
        let k = if n.is_empty() { "WIIFLASH_M144_OFF".to_string() } else { format!("WIIFLASH_M144_{}_OFF", n.to_uppercase().replace('-', "_")) };
        std::env::var_os(k).is_some()
    });
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| {
        let f = if n.is_empty() { "m144-off.txt".to_string() } else { format!("m144-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &f)
    });
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// The export / harness line.
pub fn line() -> String {
    use ruffle_render::utils::m144_alpha_stats as a;
    format!(
        "alpha stream {} (streams {}, planes avoided {} KiB, size checks {}, whole planes {}, refused for memory {}, of them in whole-image decodes {}) | \
         session reserve release {} (reserve released at unload {}, pieces {}) | restart watchdog progress-aware {} \
         (direct launch {}, start-up steps: {})",
        ruffle_render::utils::WIIFLASH_M144_ALPHA_STREAM.load(Relaxed) as u8,
        a::STREAMS.load(Relaxed), a::AVOIDED_KIB.load(Relaxed), a::CHECKS.load(Relaxed), a::PLANES.load(Relaxed),
        a::REFUSED.load(Relaxed), a::DECODE_REFUSED.load(Relaxed),
        crate::dmaregion::M144_SESSION_RELEASE.load(Relaxed) as u8,
        crate::dmaregion::M144_RELEASED[0].load(Relaxed), crate::dmaregion::M144_RELEASED[1].load(Relaxed),
        crate::m1161::GO_AWARE.load(Relaxed) as u8, crate::m1161::GO.load(Relaxed) as u8, crate::m1161::rcrumbs_text()
    ) + " | " + &wiiflash_gx::backend::m144_tile_line() + " | " + &crate::m144k::line() + " | " + &wiiflash_gx::backend::m144_vb_line() + " | " + &wiiflash_gx::backend::m144_tile_budget_line() + " | " + &ruffle_core::wiiflash_m143_pcode::m144_line() + &format!(" | text screens revealed during a silent-restart hold {} | {}", menu_reveals(), ruffle_core::loader::wiiflash_m144_retry::line()) + &format!(" | font tables refused for memory {} | zlib states refused for memory {} (SWF loads {})", swf::read::WIIFLASH_M144_FONT_REFUSED.load(Relaxed),
            ruffle_render::utils::m144_alpha_stats::INFLATE_REFUSED.load(Relaxed), swf::read::WIIFLASH_M144_SWF_ZLIB_REFUSED.load(Relaxed)) + " | " + &ruffle_core::bitmap::operations::wiiflash_m144_cpu_filter_line() + " | " + &difference_line() + " | " + &settle_line()
}
