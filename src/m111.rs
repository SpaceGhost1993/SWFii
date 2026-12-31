//! Mission 111: switches and the Measure Gameplay "M111" line.
//! O1 (UI assets from the app folder) lives in src/appdir.rs; O2 (pointer highlight rules) in src/browser.rs and
//! src/osk.rs; O3 speed changes in the Ruffle overlay (core/src/wiiflash_m111.rs).
use std::sync::Mutex;

/// Wii: m111-off.txt = every M111 speed change off (M110 behaviour; the UI fixes stay on); one m111-<name>-off.txt per
/// change. PC: the harness passes the WIIFLASH_M111_* environment equivalents.
pub fn set_switches(all_on: bool, on: &dyn Fn(&str) -> bool) {
    let _ = all_on;
    ruffle_core::wiiflash_m111::set(on);
    // FIFO32 (m111-fifo32-off.txt): one 32-bit GX FIFO write per index (c/wiigx.c wgx_draw_indexed).
    #[cfg(target_os = "rvl-ios")]
    unsafe {
        wgx_set_m111(on("FIFO32") as i32)
    };
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wgx_set_m111(fifo32: i32);
    fn wgx_m111_fifo32() -> i32;
}

fn fifo32() -> &'static str {
    #[cfg(target_os = "rvl-ios")]
    if unsafe { wgx_m111_fifo32() } != 0 {
        return "on";
    }
    #[cfg(target_os = "rvl-ios")]
    return "off";
    #[cfg(not(target_os = "rvl-ios"))]
    "n/a (PC)"
}

pub(crate) static PREV: Mutex<[u32; 4]> = Mutex::new([0; 4]);

/// One Measure Gameplay line for this measurement window (differences since the previous call).
pub fn line() -> String {
    let c = ruffle_core::wiiflash_m111::counters();
    let mut prev = PREV.lock().unwrap_or_else(|e| e.into_inner());
    let d = |i: usize| c[i].wrapping_sub(prev[i]);
    let (h, m) = (d(0), d(1));
    let (ok, failed) = crate::appdir::ui_counts();
    let s = format!("UI assets loaded {ok}, failed {failed} (since boot; app folder {}) | hitTest bounds cache {} (init skip {}): hits {h}, misses {m} ({:.0}% hits), verified {} (differences {}) | scope invalidation {} | GX FIFO 32-bit index writes {}",
        crate::appdir::app_dirs().first().map(String::as_str).unwrap_or("?"),
        if ruffle_core::wiiflash_m111::on(ruffle_core::wiiflash_m111::HITCACHE) { "on" } else { "off" },
        if ruffle_core::wiiflash_m111::on(ruffle_core::wiiflash_m111::HITINIT) { "on" } else { "off" },
        h as f64 * 100.0 / (h + m).max(1) as f64, d(2), d(3),
        if ruffle_core::wiiflash_m111::on(ruffle_core::wiiflash_m111::HITSCOPE) { "on" } else { "off" }, fifo32());
    *prev = c;
    s
}
