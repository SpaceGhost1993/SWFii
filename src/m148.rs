//! Mission 148: switches (one empty file in SD:/wiiflash/ or Developer Settings; PC harness env vars) and export lines.
//!   m148-off.txt   every M148 change off at once (= beta 1.47); PC: WIIFLASH_M148_OFF
//! PC only, one change each: WIIFLASH_M148_BANDS_OFF (A2: large BitmapData pixels stay in row bands for every write,
//! read of never-written pixels, copy within one bitmap and compare; fallible row preparation before each operation;
//! scanline floodFill); WIIFLASH_M148_CHILDFILE_OFF (B3: a loaded local SWF is decompressed from its file instead of
//! being fetched whole first); WIIFLASH_M148_SHAPES_OFF (C2: reconstruction-aware shape geometry residency);
//! WIIFLASH_M148_CACHE_OFF (D2: SD media cache file handling); WIIFLASH_M148_SHAPEHEAD_OFF (E2: large shapes registered
//! from their tag header at preload); WIIFLASH_M148_ABC_OFF (E2: ABC tables in exact blocks).
use std::sync::atomic::Ordering::Relaxed;

fn env_off(name: &str) -> bool {
    std::env::var_os(name).is_some() || std::env::var_os("WIIFLASH_M148_OFF").is_some()
}

pub fn read_env() {
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M148_BANDS.store(!env_off("WIIFLASH_M148_BANDS_OFF"), Relaxed);
    ruffle_core::loader::wiiflash_m148_child::ON.store(!env_off("WIIFLASH_M148_CHILDFILE_OFF"), Relaxed);
    wiiflash_gx::backend::m148s::ON.store(!env_off("WIIFLASH_M148_SHAPES_OFF"), Relaxed);
    crate::spill::M148.store(!env_off("WIIFLASH_M148_CACHE_OFF"), Relaxed);
    ruffle_core::shape_cache::WIIFLASH_M148_SHAPE_HEAD.store(!env_off("WIIFLASH_M148_SHAPEHEAD_OFF"), Relaxed);
    swf::avm2::read::WIIFLASH_M148_ABC_EXACT.store(!env_off("WIIFLASH_M148_ABC_OFF"), Relaxed);
}

pub fn read_switches_in(dir: &str) {
    let all = crate::devcfg::marker_in(dir, "m148-off.txt");
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M148_BANDS.store(!all, Relaxed);
    ruffle_core::loader::wiiflash_m148_child::ON.store(!all, Relaxed);
    wiiflash_gx::backend::m148s::ON.store(!all, Relaxed);
    crate::spill::M148.store(!all, Relaxed);
    ruffle_core::shape_cache::WIIFLASH_M148_SHAPE_HEAD.store(!all, Relaxed);
    swf::avm2::read::WIIFLASH_M148_ABC_EXACT.store(!all, Relaxed);
}

/// The export / harness line.
pub fn line() -> String {
    format!("{} | {} | {}", ruffle_core::bitmap::bitmap_data::wiiflash_m148_line(), ruffle_core::loader::wiiflash_m148_child::line(),
        wiiflash_gx::backend::m148s::line(),
    ) + &format!(" | media cache fixes {} (same-named files of other content left alone {})",
        if crate::spill::M148.load(Relaxed) { "on" } else { "off" }, crate::spill::FOREIGN.load(Relaxed))
        + &{
            let h = &ruffle_core::shape_cache::WIIFLASH_M148_HEAD_STATS;
            format!(" | shapes from the tag header {}: large {}, after a refused record list {} ({} KiB of tags)",
                if ruffle_core::shape_cache::WIIFLASH_M148_SHAPE_HEAD.load(Relaxed) { "on" } else { "off" },
                h[0].load(Relaxed), h[1].load(Relaxed), h[2].load(Relaxed))
        }
        + &format!(" | ABC tables in exact blocks {} (refused, doubling used {})",
            if swf::avm2::read::WIIFLASH_M148_ABC_EXACT.load(Relaxed) { "on" } else { "off" },
            swf::avm2::read::WIIFLASH_M148_ABC_STATS[1].load(Relaxed))
}
