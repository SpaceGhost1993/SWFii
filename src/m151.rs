//! Mission 151 switches and counters. Runtime switches (empty files in SD:/wiiflash/; PC: environment variables):
//!   m151-off.txt        every M151 change off (= beta 1.50); PC WIIFLASH_M151_OFF
//!   m151-gc-off.txt     A: a BitmapData whose texture was refused (after the M138 recovery + retry) no longer lets the
//!                       memory step's pressure GC run before its 30-loop gap ends; PC WIIFLASH_M151_GC_OFF
//!   m151r-nd-off.txt    (M151 continuation, B2) big never-written BitmapData get the M97 downscaled texture again
//!                       instead of the tiles-only form (= original beta 1.51 rt1); PC WIIFLASH_M151R_ND_OFF
//!   m151r-tilemem-off.txt (M151 continuation, r19) full-resolution display tiles are admitted against the memory
//!                       reading again without charging what they took since it, and keep retrying after a refused
//!                       restore (= rt2); PC WIIFLASH_M151R_TILEMEM_OFF
//!   m151r-smallcells-off.txt (r23) a BitmapData up to 1024 px a side whose texture was refused stays without a
//!                       texture again instead of becoming full-resolution cells; PC WIIFLASH_M151R_SMALLCELLS_OFF
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// A (SOURCE, FPAW2): the game replaces its 2,880 x 1,501 level bitmaps without dispose(); the old bitmaps' 1.9 MB
/// display textures (exactly the contiguous blocks the new bitmaps need) come free only when the GC finalizes them.
/// A refused BitmapData texture is a draw "not done" (AVM1 has no error; FPAW2 then removes the draw's source clip),
/// so the pressure GC (M116) may run M151_GC_GAP loops after the last one instead of M116_GC_GAP (30) when a BitmapData
/// texture was refused since the last memory step.
pub static GC_ON: AtomicBool = AtomicBool::new(true);
pub const M151_GC_GAP: u32 = 4;
/// BitmapData texture refusals seen by the last memory step (wiiflash_m138::BMP_RETRY_FAIL)
static SEEN: AtomicU32 = AtomicU32::new(0);
/// [pressure GCs started early for a refused BitmapData texture, refusal signals seen]
pub static GC_N: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// True when a BitmapData texture was refused since the last call (the memory step calls this once per loop).
pub fn bitmap_refused_since_last() -> bool {
    let now = ruffle_core::wiiflash_m138::BMP_RETRY_FAIL.load(Relaxed);
    let was = SEEN.swap(now, Relaxed);
    let r = now != was;
    if r {
        GC_N[1].fetch_add(1, Relaxed);
    }
    r && GC_ON.load(Relaxed)
}

fn env_off(name: &str) -> bool {
    std::env::var_os(name).is_some() || std::env::var_os("WIIFLASH_M151_OFF").is_some()
}

pub fn read_env() {
    GC_ON.store(!env_off("WIIFLASH_M151_GC_OFF"), Relaxed);
    wiiflash_gx::backend::M151R_ND.store(!env_off("WIIFLASH_M151R_ND_OFF"), Relaxed);
    wiiflash_gx::backend::M151R_TILE_ACCT.store(!env_off("WIIFLASH_M151R_TILEMEM_OFF"), Relaxed);
    wiiflash_gx::backend::M151R_SMALL_CELLS.store(!env_off("WIIFLASH_M151R_SMALLCELLS_OFF"), Relaxed);
}

pub fn read_switches_in(dir: &str) {
    let all = !crate::devcfg::marker_in(dir, "m151-off.txt");
    GC_ON.store(all && !crate::devcfg::marker_in(dir, "m151-gc-off.txt"), Relaxed);
    wiiflash_gx::backend::M151R_ND.store(all && !crate::devcfg::marker_in(dir, "m151r-nd-off.txt"), Relaxed);
    wiiflash_gx::backend::M151R_TILE_ACCT.store(all && !crate::devcfg::marker_in(dir, "m151r-tilemem-off.txt"), Relaxed);
    wiiflash_gx::backend::M151R_SMALL_CELLS.store(all && !crate::devcfg::marker_in(dir, "m151r-smallcells-off.txt"), Relaxed);
}

pub fn line() -> String {
    format!("m151: gc {} (pressure GCs early after a refused BitmapData texture {}, refusal signals {}) | {} | {}",
        GC_ON.load(Relaxed) as u8, GC_N[0].load(Relaxed), GC_N[1].load(Relaxed), wiiflash_gx::backend::m151r_line(),
        ruffle_core::wiiflash_m151r::line())
}
