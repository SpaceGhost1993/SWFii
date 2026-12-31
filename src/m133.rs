//! Mission 133: community compatibility fixes (beta 1.33). Runtime switches (empty files in SD:/wiiflash/; PC harness:
//! environment variables WIIFLASH_M133_OFF / WIIFLASH_M133_<NAME>_OFF):
//!   m133-off.txt          every M133 runtime change off
//!   m133-pageref-off.txt  S1 (navigator.rs): a path-less relative URL ("", "?...", "#...") is resolved against the
//!                         movie's own URL again (1.32 behaviour) instead of failing as a reference to the host web page
//!   m133-shapeest-off.txt M1 (ruffle core shape_cache.rs): the parsed-shape cache counts element bytes only again (1.32)
//!   m133-jpegrows-off.txt M5 (ruffle render utils.rs + core character.rs + jpeg-decoder-wii): JPEG textures from the whole image again
//!   m133-decodeguard-off.txt M4 (crates/gx_renderer backend.rs): no memory check / idle-texture release before a whole-image decode
//!   m133-morphlazy-off.txt M3 (ruffle core morph_shape.rs): morph shapes keep parsed start/end records again (1.32)
//!   m133-morph-off.txt    M2 (ruffle core morph_shape.rs): morph-shape frames keep their interpolated records again (1.32)
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static PAGEREF: AtomicBool = AtomicBool::new(true);

pub fn pageref_on() -> bool {
    PAGEREF.load(Relaxed)
}

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    PAGEREF.store(all && !off("pageref"), Relaxed);
    ruffle_core::shape_cache::M133_EXACT_ESTIMATE.store(all && !off("shapeest"), Relaxed);
    ruffle_core::WIIFLASH_M133_MORPH_DROP.store(all && !off("morph"), Relaxed);
    ruffle_core::WIIFLASH_M133_MORPH_LAZY.store(all && !off("morphlazy"), Relaxed);
    wiiflash_gx::backend::m133d::ON.store(all && !off("decodeguard"), Relaxed);
    ruffle_render::utils::WIIFLASH_M133_JPEG_ROWS.store(all && !off("jpegrows"), Relaxed);
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| {
        let f = if n.is_empty() { "m133-off.txt".to_string() } else { format!("m133-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &format!("{f}"))
    });
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    apply(&|n| {
        let v = if n.is_empty() { "WIIFLASH_M133_OFF".to_string() } else { format!("WIIFLASH_M133_{}_OFF", n.to_ascii_uppercase()) };
        std::env::var_os(v).is_some()
    });
}

/// The M133 line for diagnostics exports.
pub fn line() -> String {
    let (bytes, n, budget, _, re) = ruffle_core::shape_cache::stats();
    format!("m133: pageref {} morph {} morphlazy {} shapeest {} (shape cache {} KiB in {} of {} KiB budget, re-parses {}) decodeguard {} (refused {}, released {} tex {} KiB, skipped {}) jpegrows {} (sources {}, refused {})", PAGEREF.load(Relaxed) as u8,
        ruffle_core::WIIFLASH_M133_MORPH_DROP.load(Relaxed) as u8, ruffle_core::WIIFLASH_M133_MORPH_LAZY.load(Relaxed) as u8, ruffle_core::shape_cache::M133_EXACT_ESTIMATE.load(Relaxed) as u8, bytes / 1024, n, budget / 1024, re,
        wiiflash_gx::backend::m133d::ON.load(Relaxed) as u8, wiiflash_gx::backend::m133d::REFUSED.load(Relaxed), wiiflash_gx::backend::m133d::EVICTED.load(Relaxed),
        wiiflash_gx::backend::m133d::EVICTED_KIB.load(Relaxed), wiiflash_gx::backend::m133d::SKIPPED.load(Relaxed),
        ruffle_render::utils::WIIFLASH_M133_JPEG_ROWS.load(Relaxed) as u8, ruffle_render::utils::m133_jpeg_rows_stats::SOURCES.load(Relaxed),
        ruffle_render::utils::m133_jpeg_rows_stats::REFUSED.load(Relaxed))
}
