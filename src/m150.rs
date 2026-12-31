//! Mission 150: switches (one empty file in SD:/wiiflash/ or Developer Settings; PC harness env vars) and export lines.
//!   m150-off.txt           every M150 change off at once (= beta 1.49); PC: WIIFLASH_M150_OFF
//!   m150-drawsync-off.txt  A3: a translate-only BitmapData.draw onto/from a bitmap with a pending GPU result renders
//!                          through the soft rasteriser (1.49) instead of sync + exact CPU blit; PC:
//!                          WIIFLASH_M150_DRAWSYNC_OFF
//!   m150-warm-off.txt      E: the Nellymoser MDCT plan is built at a game's first Nellymoser sound (1.49) instead of at
//!                          start-up; PC: WIIFLASH_M150_WARM_OFF
//!   m150-flat-off.txt      C: flat-colour triangles take the general per-pixel path (divisions + interpolation) of the
//!                          CPU rasteriser (BitmapData.draw); PC: WIIFLASH_M150_FLAT_OFF
use std::sync::atomic::Ordering::Relaxed;

fn env_off(name: &str) -> bool {
    std::env::var_os(name).is_some() || std::env::var_os("WIIFLASH_M150_OFF").is_some()
}

pub fn read_env() {
    ruffle_core::wiiflash_m150::DRAW_SYNC.store(!env_off("WIIFLASH_M150_DRAWSYNC_OFF"), Relaxed);
    ruffle_core::wiiflash_m150::WARM_NELLY.store(!env_off("WIIFLASH_M150_WARM_OFF"), Relaxed);
    wiiflash_gx::soft::M150_FLAT.store(!env_off("WIIFLASH_M150_FLAT_OFF"), Relaxed);
}

pub fn read_switches_in(dir: &str) {
    let all = crate::devcfg::marker_in(dir, "m150-off.txt");
    ruffle_core::wiiflash_m150::DRAW_SYNC.store(!all && !crate::devcfg::marker_in(dir, "m150-drawsync-off.txt"), Relaxed);
    ruffle_core::wiiflash_m150::WARM_NELLY.store(!all && !crate::devcfg::marker_in(dir, "m150-warm-off.txt"), Relaxed);
    wiiflash_gx::soft::M150_FLAT.store(!all && !crate::devcfg::marker_in(dir, "m150-flat-off.txt"), Relaxed);
}

/// The export / harness line.
pub fn line() -> String {
    format!("{} | warn/error texts cut at 512 B {} | {} | flat triangles {} (fast {}, general {})", ruffle_core::wiiflash_m150::line(), crate::diag::MSG_CUT.load(Relaxed), wiiflash_gx::backend::m150_stream_line(), wiiflash_gx::soft::M150_FLAT.load(Relaxed) as u8, wiiflash_gx::soft::M150_FLAT_N[0].load(Relaxed), wiiflash_gx::soft::M150_FLAT_N[1].load(Relaxed))
}
