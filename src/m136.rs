//! Mission 136: physical Wii memory stability, texture reconstruction and rendering performance. Runtime switches (empty
//! files in SD:/wiiflash/; PC harness: environment variables WIIFLASH_M136_OFF / WIIFLASH_M136_<NAME>_OFF):
//!   m136-off.txt           every M136 runtime change off
//!   m136-gradient-off.txt  A1 + A5 (crates/gx_renderer texels.rs M136_GRAD_DIRECT, backend.rs m136g): gradients are
//!                          baked through a linear RGBA image again (M134 bytes, but allocated fallibly), a refused first
//!                          bake drops the gradient draw again and a refused re-bake is not retried
//!   m136-gpu-off.txt       E (crates/gx_renderer/c/wiigx.c): wgx_flush writes its GX cache invalidations into the FIFO
//!                          again while a frame is in flight, and no persistent GX state is re-issued after a GP
//!                          recovery (1.34)
//!   m136-residency-on.txt  C1 + A4 (backend.rs m136c), OPT-IN since Mission 136.1 (TRIED - NO GAIN in Dolphin, so not a
//!                          default): with this file, bitmaps and gradient textures that came back soon after their last
//!                          eviction are kept for last in an eviction pass. Without it (default) the 1.34 order is used
//!                          (oldest drawn first, then larger). m136-off.txt or m136-residency-off.txt keep it off even
//!                          when m136-residency-on.txt exists. PC harness: WIIFLASH_M136_RESIDENCY_ON.
//! B5 (no switch): bitmap rebuild reuse-distance histogram (m136t) in the export line.
use std::sync::atomic::Ordering::Relaxed;

fn apply(off: &dyn Fn(&str) -> bool, residency_on: bool) {
    let all = !off("");
    let grad = all && !off("gradient");
    wiiflash_gx::texels::M136_GRAD_DIRECT.store(grad, Relaxed);
    wiiflash_gx::backend::m136g::LAZY.store(grad, Relaxed);
    wiiflash_gx::backend::m136c::ON.store(all && residency_on && !off("residency"), Relaxed); // M136.1: opt-in
    #[cfg(target_os = "rvl-ios")]
    unsafe { wgx_m136_set_gpu((all && !off("gpu")) as i32) };
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wgx_m136_set_gpu(on: i32);
    fn wgx_m136_stats(out: *mut u32);
}

/// (FIFO invalidations skipped while a frame was in flight, persistent-state re-issues after a GP recovery, switch on)
pub fn gpu_stats() -> [u32; 4] {
    let mut o = [0u32; 4];
    #[cfg(target_os = "rvl-ios")]
    unsafe { wgx_m136_stats(o.as_mut_ptr()) };
    o
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| {
        let f = if n.is_empty() { "m136-off.txt".to_string() } else { format!("m136-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &format!("{f}"))
    }, crate::devcfg::marker_in(dir, &format!("m136-residency-on.txt")));
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    apply(&|n| {
        let v = if n.is_empty() { "WIIFLASH_M136_OFF".to_string() } else { format!("WIIFLASH_M136_{}_OFF", n.to_ascii_uppercase()) };
        std::env::var_os(v).is_some()
    }, std::env::var_os("WIIFLASH_M136_RESIDENCY_ON").is_some());
}

/// The M136 line for diagnostics exports.
pub fn line() -> String {
    let g = gpu_stats();
    format!("m136: {} | gpu {} (in-flight invalidations skipped {}, state re-issued after GP recovery {}) | {} | {}",
        wiiflash_gx::backend::m136g::line(), g[2], g[0], g[1], wiiflash_gx::backend::m136c::line(), wiiflash_gx::backend::m136t::line())
}
