//! Mission 110: switches and the Measure Gameplay "M110" line.
//! O1 (CPU/GPU overlap) lives in crates/gx_renderer (m110.rs, backend m110_sync, c/wiigx.c wgx_end_frame/ov_main);
//! O2 (non-script tick) changes live in the Ruffle overlay (core/src/wiiflash_m110.rs).
use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wgx_overlap_stats(out: *mut u32);
    fn wgx_set_overlap(on: i32) -> i32;
}

/// Wii: m110-off.txt = every M110 change off (M109 behaviour); m110-overlap-off.txt; m110-overlap-check.txt (check
/// mode); one file per O2 change. PC: the harness passes the WIIFLASH_M110_* environment equivalents.
pub fn set_switches(all_on: bool, on: &dyn Fn(&str) -> bool) {
    let _ = all_on;
    ruffle_core::wiiflash_m110::set(on);
}

/// Wii: apply the overlap switch to the GX layer (starts the flip thread once). Returns whether overlap is on.
#[cfg(target_os = "rvl-ios")]
pub fn apply_overlap() -> bool {
    let want = wiiflash_gx::m110::OVERLAP.load(Relaxed);
    let ok = unsafe { wgx_set_overlap(want as i32) } != 0;
    if want && !ok {
        wiiflash_gx::m110::OVERLAP.store(false, Relaxed);
    }
    want && ok
}

pub(crate) static PREV: Mutex<([u64; 12], [u32; 8], u32)> = Mutex::new(([0; 12], [0; 8], 0));

/// One Measure Gameplay line for this measurement window (differences since the previous call).
pub fn line() -> String {
    let c = wiiflash_gx::m110::counters();
    #[allow(unused_mut)]
    let mut g = [0u32; 8];
    #[cfg(target_os = "rvl-ios")]
    unsafe {
        wgx_overlap_stats(g.as_mut_ptr())
    };
    let mut prev = PREV.lock().unwrap_or_else(|e| e.into_inner());
    let d = |i: usize| (c[i] as u32).wrapping_sub(prev.0[i] as u32) as u64;
    let dg = |i: usize| g[i].wrapping_sub(prev.1[i]);
    let frames = d(0);
    let waits = d(2);
    let wait_us = d(3);
    // Wii: GPU tail per in-flight frame (end_frame -> flip, measured by the flip thread) minus the CPU's wait = time
    // the CPU worked instead of waiting (estimate of the time saved per loop).
    let gpu_us = dg(6) as u64;
    let saved = gpu_us.saturating_sub(wait_us) as f64 / frames.max(1) as f64 / 1e3;
    let s = format!("overlap {} (check {}) | frames in flight {} | waited for the previous frame {} times, avg {:.2} ms, worst {:.2} ms | GPU tail avg {:.2} ms, worst {:.2} ms | est. saved {:.2} ms/frame | held max {} handles, {} KiB retired | pressure drains {} | overlap violations {} ({} checks, read-set overflow {})",
        if wiiflash_gx::m110::OVERLAP.load(Relaxed) { "on" } else { "off" },
        if wiiflash_gx::m110::checking() { "on" } else { "off" },
        frames, waits, wait_us as f64 / waits.max(1) as f64 / 1e3, c[4] as f64 / 1e3,
        gpu_us as f64 / frames.max(1) as f64 / 1e3, g[5] as f64 / 1e3, saved, c[6], c[7], d(5), c[8], d(9), c[11]);
    prev.0 = c;
    prev.1 = g;
    s
}
