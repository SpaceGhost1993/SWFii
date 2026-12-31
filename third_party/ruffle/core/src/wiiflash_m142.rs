//! WiiFlash Mission 142 (E): remaining fatal allocation classes, core side (switches + counters).
//!
//! - E2 AVM2 verifier: compact byte tags (4 B per code byte instead of a 24-byte ByteInfo), no byte-offset HashMap
//!   (binary search over the sorted op offsets), every large verifier buffer reserved fallibly with one bounded
//!   renderer recovery + retry, then Flash's catchable Error #1000 instead of the FATAL screen.
//! - E3 PNG in DefineBitsJPEG2/3: decoded row by row into bands (render utils `wiiflash_decode_png_rows`) instead of
//!   one whole-image buffer.
//! Counters are plain atomics (no allocation, no locks) and appear in the diagnostic export's M142 line.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// E3: PNG row decoding for library images split into bands (sd:/wiiflash/m142-png-rows-off.txt = M141 whole-image).
pub static PNG_ROWS_ON: AtomicBool = AtomicBool::new(true);

/// E2: verifier buffers refused at first, then reserved after the bounded recovery.
pub static VERIFY_RETRY_OK: AtomicU32 = AtomicU32::new(0);
/// E2: methods whose verification ended in Error #1000 because a buffer stayed refused.
pub static VERIFY_REFUSED: AtomicU32 = AtomicU32::new(0);
/// E2: largest verifier buffer refused (bytes).
pub static VERIFY_REFUSED_MAX: AtomicU32 = AtomicU32::new(0);
/// E3: library PNG images split into bands by the row decoder (no whole-image buffer).
pub static PNG_ROWS: AtomicU32 = AtomicU32::new(0);

/// One line for the diagnostic export and the PC harness.
/// E5: AVM2 methods left unfused because the fuse pass's copy was refused (same semantics, slower ops).
pub static FUSE_SKIPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// WiiFlash Mission 144 (J3): morph frames not drawn this frame because the frame table could not grow
pub static SHAPE_SKIPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn line() -> String {
    format!(
        "verifier buffers recovered {} refused (Error #1000) {} largest {} B, fuse copies refused {}, morph frames deferred (M144) {} | png rows {} ({}, decoder buffer refused {}) | {}",
        VERIFY_RETRY_OK.load(Relaxed),
        VERIFY_REFUSED.load(Relaxed),
        VERIFY_REFUSED_MAX.load(Relaxed),
        FUSE_SKIPPED.load(Relaxed),
        SHAPE_SKIPPED.load(Relaxed),
        if PNG_ROWS_ON.load(Relaxed) { "on" } else { "off" },
        PNG_ROWS.load(Relaxed),
        ruffle_render::utils::WIIFLASH_M142_PNG_ADMIT_REFUSED.load(Relaxed),
        ruffle_render::wiiflash_m142::line(),
    )
}

/// A2: every lazily made lock of ruffle_core that a game can reach, made now (at boot, before any game): a std Mutex
/// boxes its OS mutex at its first lock and a static never frees it (see SWFii src/m142.rs).
/// Mission 155.1 (B2): the calling (player) thread's thread-locals. On the Wii each is a heap block of its own, made at the
/// first use; made during a game it split that game's freed heap (Dolphin: 3.2 MB lost in every process after a restart).
pub fn prewarm_thread() {
    crate::wiiflash_profile::m1551_prewarm();
    let _ = crate::memtag::current();
    let _ = crate::shape_cache::stats();
    ruffle_render::commands::wiiflash_m138_release_commands();
}
pub fn prewarm() {
    crate::wiiflash_inputlog::m142_prewarm();
    crate::backend::audio::wiiflash_m142_prewarm();
    crate::backend::audio::wiiflash_m119::m142_prewarm();
    drop(crate::wiiflash_profile::M118_CENSUS_TAB.lock());
    swf::read::wiiflash_m142_prewarm();
}
