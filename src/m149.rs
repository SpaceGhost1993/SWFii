//! Mission 149: switches (one empty file in SD:/wiiflash/ or Developer Settings; PC harness env vars) and export lines.
//!   m149-off.txt       every M149 change off at once (= beta 1.48); PC: WIIFLASH_M149_OFF
//!   m149-seg-off.txt   A: segmented SWF bodies off (one contiguous body block, as 1.48); PC: WIIFLASH_M149_SEG_OFF
//!   m149-fill-off.txt  E1: floodFill without the fallible preparation / undo (M148's fill); PC: WIIFLASH_M149_FILL_OFF
//!   m149-abc-off.txt   E3: a refused exact ABC table block falls back to the doubling path (M148); PC:
//!                      WIIFLASH_M149_ABC_OFF
//!   m149-jpegalpha-off.txt B3: large JPEG+alpha images decoded by the plane decoder (M148); PC:
//!                      WIIFLASH_M149_JPEGALPHA_OFF
//!   m149-imgsrc-off.txt B1/B2: large loaded PNG/GIF decoded at load (M148); PC: WIIFLASH_M149_IMGSRC_OFF
//!   m149-s3dstage-off.txt C: Stage3D upload of a banded bitmap makes the kept pixel buffer (M148); PC:
//!                      WIIFLASH_M149_S3DSTAGE_OFF
//!   m149-cmdkeep-on.txt H: command vectors above 4,096 commands kept by recent use (default OFF: no measured
//!                      benefit); PC: WIIFLASH_M149_CMDKEEP_ON
//!   m149-outline-off.txt H: glyph outline lines built by doubling (M148); PC: WIIFLASH_M149_OUTLINE_OFF
//!   m149-library-off.txt E4/F: the movie library table and font code point maps grow by doubling (M148); PC:
//!                      WIIFLASH_M149_LIBRARY_OFF
//!   m149-protect-on.txt I: M148's shape reuse protection back on (default OFF in M149: no measured benefit; cost
//!                      order + pressure eviction stay on); PC: WIIFLASH_M149_PROTECT=0/1
//!   m149-zlib-off.txt  E4: ByteArray.compress/uncompress as Ruffle (out of memory cleared the ByteArray); PC:
//!                      WIIFLASH_M149_ZLIB_OFF
//! Not switchable (same pixels, same allocations, only the code path): D1 inline band access (rollback = the 1.48 DOL).
//! PC only (measurements): WIIFLASH_M149_SEG_T (out-of-line threshold, bytes), WIIFLASH_M149_SEG_POOL (pool size,
//! bytes), WIIFLASH_M149_SEG_MIN (bodies below this stay contiguous; 0 = all).
use std::sync::atomic::Ordering::Relaxed;

fn env_off(name: &str) -> bool {
    std::env::var_os(name).is_some() || std::env::var_os("WIIFLASH_M149_OFF").is_some()
}

fn env_num(name: &str) -> Option<usize> {
    std::env::var(name).ok()?.trim().parse().ok()
}

pub fn read_env() {
    swf::wiiflash_seg::ON.store(!env_off("WIIFLASH_M149_SEG_OFF"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_FILL.store(!env_off("WIIFLASH_M149_FILL_OFF"), Relaxed);
    swf::avm2::read::WIIFLASH_M149_ABC_FAIL.store(!env_off("WIIFLASH_M149_ABC_OFF"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_JPEG_ALPHA.store(!env_off("WIIFLASH_M149_JPEGALPHA_OFF"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_IMG_SRC.store(!env_off("WIIFLASH_M149_IMGSRC_OFF"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_S3D_STAGE.store(!env_off("WIIFLASH_M149_S3DSTAGE_OFF"), Relaxed);
    ruffle_render::commands::WIIFLASH_M149_CMD_KEEP.store(std::env::var_os("WIIFLASH_M149_CMDKEEP_ON").is_some(), Relaxed);
    wiiflash_gx::backend::M149_OUTLINE.store(!env_off("WIIFLASH_M149_OUTLINE_OFF"), Relaxed);
    ruffle_core::WIIFLASH_M149_LIBRARY.store(!env_off("WIIFLASH_M149_LIBRARY_OFF"), Relaxed);
    ruffle_core::WIIFLASH_M149_ZLIB.store(!env_off("WIIFLASH_M149_ZLIB_OFF"), Relaxed);
    // Mission 149 (I): the M148 reuse protection (PC A/B: WIIFLASH_M149_PROTECT=0/1; Wii: m149-protect-on.txt)
    // (WIIFLASH_M149_OFF = 1.48: protection on)
    wiiflash_gx::backend::m148s::PROTECT.store(match std::env::var("WIIFLASH_M149_PROTECT") {
        Ok(v) => v.trim() != "0",
        Err(_) => std::env::var_os("WIIFLASH_M149_OFF").is_some(),
    }, Relaxed);
    if let Some(v) = env_num("WIIFLASH_M149_SEG_T") {
        swf::wiiflash_seg::THRESHOLD.store(v, Relaxed);
    }
    if let Some(v) = env_num("WIIFLASH_M149_SEG_POOL") {
        swf::wiiflash_seg::POOL.store(v, Relaxed);
    }
    if let Some(v) = env_num("WIIFLASH_M149_SEG_MIN") {
        swf::wiiflash_seg::MIN_BODY.store(v, Relaxed);
    }
}

pub fn read_switches_in(dir: &str) {
    let all = crate::devcfg::marker_in(dir, "m149-off.txt");
    swf::wiiflash_seg::ON.store(!all && !crate::devcfg::marker_in(dir, "m149-seg-off.txt"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_FILL.store(!all && !crate::devcfg::marker_in(dir, "m149-fill-off.txt"), Relaxed);
    swf::avm2::read::WIIFLASH_M149_ABC_FAIL.store(!all && !crate::devcfg::marker_in(dir, "m149-abc-off.txt"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_JPEG_ALPHA.store(!all && !crate::devcfg::marker_in(dir, "m149-jpegalpha-off.txt"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_IMG_SRC.store(!all && !crate::devcfg::marker_in(dir, "m149-imgsrc-off.txt"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_S3D_STAGE.store(!all && !crate::devcfg::marker_in(dir, "m149-s3dstage-off.txt"), Relaxed);
    ruffle_render::commands::WIIFLASH_M149_CMD_KEEP.store(!all && crate::devcfg::marker_in(dir, "m149-cmdkeep-on.txt"), Relaxed);
    wiiflash_gx::backend::M149_OUTLINE.store(!all && !crate::devcfg::marker_in(dir, "m149-outline-off.txt"), Relaxed);
    ruffle_core::WIIFLASH_M149_LIBRARY.store(!all && !crate::devcfg::marker_in(dir, "m149-library-off.txt"), Relaxed);
    ruffle_core::WIIFLASH_M149_ZLIB.store(!all && !crate::devcfg::marker_in(dir, "m149-zlib-off.txt"), Relaxed);
    // the reuse protection is default OFF in M149; m149-off.txt (= 1.48) turns it back on, as m149-protect-on.txt does
    wiiflash_gx::backend::m148s::PROTECT.store(all || crate::devcfg::marker_in(dir, "m149-protect-on.txt"), Relaxed);
}

/// The export / harness line.
pub fn line() -> String {
    use swf::wiiflash_seg as g;
    format!(
        "segmented SWF bodies {} (T {} B, pool {} KiB, min body {} KiB): movies {}, segments {}, largest core {} KiB, largest segment {} KiB, largest body {} KiB, pools halved {}, refused {}",
        if g::ON.load(Relaxed) { "on" } else { "off" },
        g::threshold(), g::pool_size() >> 10, g::MIN_BODY.load(Relaxed) >> 10,
        g::STATS[0].load(Relaxed), g::STATS[1].load(Relaxed),
        g::LARGEST[0].load(Relaxed) >> 10, g::LARGEST[1].load(Relaxed) >> 10, g::LARGEST[2].load(Relaxed) >> 10,
        g::STATS[2].load(Relaxed), g::STATS[3].load(Relaxed),
    ) + &format!(
        "; segment space given back after the media cache {} KiB; flood fill fallible {} (refused {}); ABC refused table = controlled failure {} (refused {})",
        g::REPACKED.load(Relaxed) >> 10,
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_FILL.load(Relaxed) as u8,
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_FILL_REFUSED.load(Relaxed),
        swf::avm2::read::WIIFLASH_M149_ABC_FAIL.load(Relaxed) as u8,
        swf::avm2::read::WIIFLASH_M148_ABC_STATS[0].load(Relaxed),
    ) + &format!(
        "; JPEG+alpha band sets streamed {} {}",
        if ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_JPEG_ALPHA.load(Relaxed) { "on" } else { "off" },
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_JPEG_ALPHA_N.load(Relaxed),
    ) + &{
        use ruffle_core::bitmap::bitmap_data as b;
        format!(
            "; ByteArray.compress refused (MemoryError, bytes kept) {}; library tables reserved at once {}; loaded PNG/GIF kept as source {}; Stage3D uploads staged from bands {} ({} KiB, refused {}); command lists kept above the M138 cap {} (given up {}); outlines refused {}",
            ruffle_core::WIIFLASH_M149_ZLIB_REFUSED.load(Relaxed),
            ruffle_core::WIIFLASH_M149_LIBRARY_N.load(Relaxed),
            b::WIIFLASH_M149_IMG_SRC_N.load(Relaxed), b::WIIFLASH_M149_S3D_STATS[0].load(Relaxed), b::WIIFLASH_M149_S3D_STATS[1].load(Relaxed),
            b::WIIFLASH_M149_S3D_STATS[2].load(Relaxed), ruffle_render::commands::WIIFLASH_M149_CMD_STATS[0].load(Relaxed),
            ruffle_render::commands::WIIFLASH_M149_CMD_STATS[1].load(Relaxed),
            wiiflash_gx::backend::M149_OUTLINE_REFUSED.load(Relaxed),
        )
    }
}
