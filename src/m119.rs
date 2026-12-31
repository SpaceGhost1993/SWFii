//! Mission 119: external MP3 music streamed from the SD card (S), a size limit for the SD media cache (C), and Run 3 /
//! Stage3D texture memory (G).
//! - S external MP3 streaming (core backend/audio/wiiflash_m119.rs): AS3 Sound.load and AS2 Sound.loadSound of a local
//!   file keep only the file's place (path, length) plus the length read from its first frame headers; play() decodes
//!   it from the card in pieces on the mixer thread (at most 8 such sounds at once, ~100 KiB each). Switch
//!   m119-mp3stream-off.txt = the whole file in memory (Mission 118).
//! - C SD media cache (src/spill.rs): at most `media_cache_mib` MiB (browser.txt, 0..512, default 512; 0 = no cache)
//!   and never less than 256 MiB left free on the card; least recently used files go first (cache/lru.txt), the file
//!   in use never; writes go to a .tmp file that is renamed and read back; at the first game start of a boot,
//!   unfinished .tmp files, files of an old format and files of games no longer on the card are removed. Switch
//!   m119-cachelimit-off.txt = Mission 118 (512 MiB, oldest file first, no cleanup).
//! - S4/G5 media of loaded SWFs (src/spill.rs `child`): a SWF the game loads with Loader.load / loadBytes (Plants vs.
//!   Zombies' resources.swf) gets its large sounds and pictures moved to the media cache like the root movie, each in
//!   its own cache file (up to 15 per game). Switch m119-childmedia-off.txt.
//! - G Stage3D textures (crates/gx_renderer/src/s3d.rs, texfmt.rs): a GX texture gets its GX memory at its first
//!   upload or draw (no CPU-sized buffer at createTexture), opaque JPEG pixels are uploaded as RGB rows (no RGBA copy)
//!   (switch m119-texmem-off.txt); a whole-texture upload picks the GX format from the content: grey -> IA8 (exact),
//!   opaque colour -> CMPR (lossy), colour with alpha only 0/255 -> RGB5A3 (lossy colour), else RGBA8; lossy formats
//!   only for textures of 128 x 128 texels or more (switch m119-texcompress-off.txt = all RGBA8, Mission 118).
//! m119-off.txt turns every Mission 119 change off. All switches are empty files in SD:/wiiflash/.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use ruffle_core::backend::audio::wiiflash_m119 as core_m119;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let on = !sw_at(dir, "m119-off.txt");
    ON.store(on, Relaxed);
    core_m119::ENABLED.store(on && !sw_at(dir, "m119-mp3stream-off.txt"), Relaxed);
    crate::spill::M119.store(on && !sw_at(dir, "m119-cachelimit-off.txt"), Relaxed);
    crate::spill::CHILD_ON.store(on && !sw_at(dir, "m119-childmedia-off.txt"), Relaxed);
    set_tex(on && !sw_at(dir, "m119-texmem-off.txt"), on && !sw_at(dir, "m119-texcompress-off.txt"));
    swf::wiiflash_spill::set_child_hook(Some(crate::spill::child));
    swf::wiiflash_spill::set_child_seg_hook(Some(crate::spill::child_seg)); // Mission 149 (A)
    core_m119::set_bytes_hook(Some(crate::spill::sound_bytes));
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M119_OFF / WIIFLASH_M119_MP3STREAM_OFF.
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let on = std::env::var_os("WIIFLASH_M119_OFF").is_none();
    ON.store(on, Relaxed);
    core_m119::ENABLED.store(on && std::env::var_os("WIIFLASH_M119_MP3STREAM_OFF").is_none(), Relaxed);
    crate::spill::M119.store(on && std::env::var_os("WIIFLASH_M119_CACHELIMIT_OFF").is_none(), Relaxed);
    crate::spill::CHILD_ON.store(on && std::env::var_os("WIIFLASH_M119_CHILDMEDIA_OFF").is_none(), Relaxed);
    set_tex(on && std::env::var_os("WIIFLASH_M119_TEXMEM_OFF").is_none(), on && std::env::var_os("WIIFLASH_M119_TEXCOMPRESS_OFF").is_none());
    // PC only: one family of formats at a time (diagnosis)
    if std::env::var_os("WIIFLASH_M119_TEXLOSSY_OFF").is_some() {
        wiiflash_gx::texfmt::LOSSY.store(false, Relaxed);
    }
    wiiflash_gx::texfmt::LOG.store(std::env::var_os("WIIFLASH_M119_TEXLOG").is_some(), Relaxed);
    if std::env::var_os("WIIFLASH_M119_TEXEXACT_OFF").is_some() {
        wiiflash_gx::texfmt::EXACT.store(false, Relaxed);
    }
    swf::wiiflash_spill::set_child_hook(Some(crate::spill::child));
    swf::wiiflash_spill::set_child_seg_hook(Some(crate::spill::child_seg)); // Mission 149 (A)
    core_m119::set_bytes_hook(Some(crate::spill::sound_bytes));
}

/// G2 / G3 switches.
fn set_tex(mem: bool, compress: bool) {
    wiiflash_gx::s3d::M119_TEXMEM.store(mem, Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M119_TEXRGB.store(mem, Relaxed);
    wiiflash_gx::texfmt::LOSSY.store(compress, Relaxed);
    wiiflash_gx::texfmt::EXACT.store(compress, Relaxed);
}

/// A game session starts: statistics from zero.
pub fn begin_session() {
    core_m119::reset();
}

/// Once per game loop: the streaming notes go into the load log (bounded in the core; normally empty).
pub fn tick() {
    for l in core_m119::take_log() {
        crate::m117::load_log(&l);
        crate::diag::net(&l);
    }
}

/// The game ends: remaining notes and (when anything was streamed) the totals go into the load log.
pub fn end_session() {
    tick();
    if core_m119::STATS.registered.load(Relaxed) != 0 {
        crate::m117::load_log(&format!("M119 {}", stream_line()));
    }
}

/// One status line (Measure Gameplay, load log at the end of a game).
pub fn stream_line() -> String {
    let s = &core_m119::STATS;
    format!(
        "MP3 streams: {} registered, {} started, {} playing (max {}), {} over the limit played from memory, {} refused, {} failed; SD reads {} ({} KiB), slowest {} ms",
        s.registered.load(Relaxed),
        s.started.load(Relaxed),
        s.open.load(Relaxed),
        s.peak_open.load(Relaxed),
        s.in_memory.load(Relaxed),
        s.refused.load(Relaxed),
        s.open_failures.load(Relaxed),
        s.reads.load(Relaxed),
        s.read_kib.load(Relaxed),
        s.worst_read_us.load(Relaxed).div_ceil(1000)
    )
}
