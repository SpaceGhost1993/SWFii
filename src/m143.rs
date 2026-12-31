//! Mission 143: AVM1 execution architecture, texture reconstruction, tile sampling, blend modes. Runtime switches
//! (empty files in SD:/wiiflash/ or Developer Settings; PC harness: WIIFLASH_M143_OFF / WIIFLASH_M143_<NAME>_OFF) are
//! listed where they are added.
//!   m143-off.txt            every M143 runtime switch off (= beta 1.42)
//!   m143-pcode-off.txt      A2: AVM1 action blocks are always run by the byte interpreter (no predecoded streams)
//!   m143-fuse-off.txt       A3: predecoded streams run without fused heads (each action separately)
//!   m143-texcode-off.txt    B2: an evicted bitmap texture is dropped (M142); its rebuild decodes the source again
//!   m143-seams-off.txt      C: smoothed tiled draws clamp at tile edges (M142 seams)
//!   m143-invert-off.txt     E1: BlendMode Invert drawn as Normal (M142)
//!   m143-region-off.txt     D: BitmapData texture updates re-tile the whole bitmap (M142)
use std::sync::atomic::Ordering::Relaxed;

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    ruffle_core::wiiflash_m143_pcode::ON.store(all && !off("pcode"), Relaxed);
    ruffle_core::wiiflash_m143_pcode::FUSE.store(all && !off("fuse"), Relaxed);
    wiiflash_gx::m143tex::ON.store(all && !off("texcode"), Relaxed);
    wiiflash_gx::m143tex::SEAMS.store(all && !off("seams"), Relaxed);
    wiiflash_gx::m143tex::INVERT.store(all && !off("invert"), Relaxed);
    wiiflash_gx::m143tex::REGION.store(all && !off("region"), Relaxed);
}

/// PC harness: WIIFLASH_M143_OFF / WIIFLASH_M143_<NAME>_OFF.
pub fn read_env() {
    if std::env::var_os("WIIFLASH_M143_STATS").is_some() {
        ruffle_core::wiiflash_m143_pcode::STATS.store(true, Relaxed); // A3: PC op/pair statistics only
    }
    if let Some(k) = std::env::var("WIIFLASH_M143_BUDGET_KIB").ok().and_then(|v| v.parse::<usize>().ok()) {
        ruffle_core::wiiflash_m143_pcode::BUDGET.store(k << 10, Relaxed); // A2: PC budget experiments only
    }
    if std::env::var_os("WIIFLASH_M143_TEXCODE_VERIFY").is_some() {
        wiiflash_gx::m143tex::VERIFY.store(true, Relaxed); // B2: PC exactness check only
    }
    apply(&|n| {
        let k = if n.is_empty() { "WIIFLASH_M143_OFF".to_string() } else { format!("WIIFLASH_M143_{}_OFF", n.to_uppercase().replace('-', "_")) };
        std::env::var_os(k).is_some()
    });
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| {
        let f = if n.is_empty() { "m143-off.txt".to_string() } else { format!("m143-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &f)
    });
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// The export / harness line.
pub fn line() -> String {
    format!("{} | {}", ruffle_core::wiiflash_m143_pcode::line(), wiiflash_gx::m143tex::line())
}
