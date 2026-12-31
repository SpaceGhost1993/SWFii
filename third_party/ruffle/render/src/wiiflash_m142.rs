//! WiiFlash Mission 142 (E): remaining fatal allocation classes, render side (switches + counters).
//!
//! - E1 tessellation: the shape tessellator's output buffers and lyon's event queue are reserved fallibly before a
//!   path is tessellated (bound from the path's own segment count), with one bounded renderer recovery + retry.
//! Counters are plain atomics (no allocation, no locks).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// E1: fallible tessellation reservations (sd:/wiiflash/m142-tess-off.txt = M141).
pub static TESS_ON: AtomicBool = AtomicBool::new(true);
/// E1: reservations refused at first, then made after the bounded recovery.
pub static TESS_RETRY_OK: AtomicU32 = AtomicU32::new(0);
/// E1: shapes whose tessellation was not done because the memory stayed refused (drawn when memory allows).
pub static TESS_REFUSED: AtomicU32 = AtomicU32::new(0);
/// E1: largest refused tessellation reservation (bytes).
pub static TESS_REFUSED_MAX: AtomicU32 = AtomicU32::new(0);

pub fn line() -> String {
    format!(
        "tessellation reserve {} (recovered {}, refused {}, largest {} B)",
        if TESS_ON.load(Relaxed) { "on" } else { "off" },
        TESS_RETRY_OK.load(Relaxed),
        TESS_REFUSED.load(Relaxed),
        TESS_REFUSED_MAX.load(Relaxed),
    )
}

/// E1: a path left out of a tessellation because memory was refused (`bytes` = rough size, for attribution).
#[cold]
#[inline(never)]
pub fn refused(bytes: usize) {
    TESS_REFUSED.fetch_add(1, Relaxed);
    TESS_REFUSED_MAX.fetch_max(bytes.min(u32::MAX as usize) as u32, Relaxed);
}
