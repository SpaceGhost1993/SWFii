//! WiiFlash Mission 138 (B): engine-wide allocation-failure resilience, core side.
//!
//! Rules applied by this mission (one category at a time, each with its own rollback switch):
//! - An OPTIONAL allocation (a cache or accelerator the engine can do without) is made fallibly; when the heap refuses
//!   it, the optimisation is skipped for that use and the engine continues exactly as without it (counted here).
//! - A REQUIRED resource whose allocation is refused first gets one bounded recovery (the renderer releases idle
//!   reconstructible textures) and one retry; if it is still refused, the work is deferred to a later frame where
//!   that is semantically valid (a BitmapData that cannot get a texture this frame is drawn the next frame it gets
//!   one), and only otherwise ends in the controlled FATAL screen.
//! Counters are plain atomics (no allocation, no locks) and appear in the diagnostic export's M138 line.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Optional PCM cache recordings (Mission 40/93) reserve their buffer fallibly (sd:/wiiflash/m138-optional-off.txt = M137).
pub static OPTIONAL_ON: AtomicBool = AtomicBool::new(true);
/// BitmapData texture registration: bounded recovery + retry, then deferral of the draw (m138-bmpretry-off.txt = M137).
pub static BMP_ON: AtomicBool = AtomicBool::new(true);

/// Optional allocations declined (count, KiB) and the largest one.
pub static OPT_DECLINED: AtomicU32 = AtomicU32::new(0);
pub static OPT_DECLINED_KIB: AtomicU32 = AtomicU32::new(0);
pub static OPT_DECLINED_MAX: AtomicU32 = AtomicU32::new(0);
/// BitmapData registrations refused at first, then given a texture after the bounded recovery.
pub static BMP_RETRY_OK: AtomicU32 = AtomicU32::new(0);
/// BitmapData registrations still refused after the recovery (each one a deferred draw or a controlled failure).
pub static BMP_RETRY_FAIL: AtomicU32 = AtomicU32::new(0);
/// BitmapData draws deferred to a later frame because no texture could be made (pixels kept, nothing lost).
pub static BMP_DRAW_DEFERRED: AtomicU32 = AtomicU32::new(0);
/// BitmapData GPU->CPU read-backs the renderer could not make (CPU pixels kept as they were instead of a FATAL).
pub static SYNC_FAILED: AtomicU32 = AtomicU32::new(0);
/// Sounds not started because the MP3 decoder's state could not be allocated (instead of a FATAL).
pub static SOUND_REFUSED: AtomicU32 = AtomicU32::new(0);
/// ByteArray growths refused (Error #1000 thrown to the game, as Flash, instead of a FATAL).
pub static BYTEARRAY_REFUSED: AtomicU32 = AtomicU32::new(0);
/// BitmapData operations skipped because no texture could be made after the recovery (draw, applyFilter, bitmap
/// fills; M137: a panic "Failed to register bitmap").
pub static BMP_OP_SKIPPED: AtomicU32 = AtomicU32::new(0);
/// Largest BitmapData (pixels) refused, for attribution.
pub static BMP_FAIL_W: AtomicU32 = AtomicU32::new(0);
pub static BMP_FAIL_H: AtomicU32 = AtomicU32::new(0);

/// Records an optional allocation of `bytes` that the heap refused (the optimisation is skipped).
#[inline(never)]
#[cold]
pub fn optional_declined(bytes: usize) {
    OPT_DECLINED.fetch_add(1, Relaxed);
    OPT_DECLINED_KIB.fetch_add((bytes >> 10) as u32, Relaxed);
    OPT_DECLINED_MAX.fetch_max(bytes.min(u32::MAX as usize) as u32, Relaxed);
}

/// One line for the diagnostic export and the PC harness.
pub fn line() -> String {
    format!(
        "optional {} (declined {} = {} KiB, largest {} B) | bitmapdata {} (recovered {}, still refused {}, draws deferred {}, last refused {}x{}, read-backs failed {}, work buffers refused {}, operations skipped {}) | sounds not started (memory) {} | ByteArray growths refused (Error #1000) {} | SWF bodies refused (load error) {}",
        if OPTIONAL_ON.load(Relaxed) { "on" } else { "off" },
        OPT_DECLINED.load(Relaxed),
        OPT_DECLINED_KIB.load(Relaxed),
        OPT_DECLINED_MAX.load(Relaxed),
        if BMP_ON.load(Relaxed) { "on" } else { "off" },
        BMP_RETRY_OK.load(Relaxed),
        BMP_RETRY_FAIL.load(Relaxed),
        BMP_DRAW_DEFERRED.load(Relaxed),
        BMP_FAIL_W.load(Relaxed),
        BMP_FAIL_H.load(Relaxed),
        SYNC_FAILED.load(Relaxed),
        ruffle_render::utils::WIIFLASH_M138_CPU_BUF_REFUSED.load(Relaxed),
        BMP_OP_SKIPPED.load(Relaxed),
        SOUND_REFUSED.load(Relaxed),
        BYTEARRAY_REFUSED.load(Relaxed),
        swf::read::WIIFLASH_M138_BODY_REFUSED.load(Relaxed),
    )
}
