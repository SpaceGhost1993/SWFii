//! WiiFlash Mission 139 (A): allocation-failure recovery that never silently drops a required game operation.
//!
//! Mission 138 made several BitmapData operations survive a refused texture by skipping them. Mission 139 audits those
//! paths (notes/M139_RECOVERY_AUDIT.md in the experiment) and applies these rules:
//! - Nothing is written unless the whole operation can be done (no partial results); handles are acquired BEFORE any
//!   step that discards state (applyFilter cancelled the target's pending GPU result before M139).
//! - A persistent BitmapData change (draw, applyFilter) or a drawing-API fill that cannot be done is NEVER reported as
//!   done: AVM2 gets Flash's catchable "Error #1000: The system is out of memory."; AVM1 (no error mechanism for
//!   these calls) leaves the target exactly as it was and the operation is counted as NOT DONE.
//! - A texture update or a GPU->CPU read-back that fails keeps its dirty state, so the next use retries (M138 marked
//!   them clean: stale texture / stale CPU pixels for good).
//! - GPU->CPU read-backs arrive row by row (no region-sized buffer).
//! Rollback: sd:/wiiflash/m139-recovery-off.txt (= the M138 behaviour).
//!
//! Mission 139 (B): the CPU memory a write needs (a library image's pixel buffer, written row bands, own copies of
//! shared bands) is made fallibly BEFORE the operation starts; refused = the operation is not done (rules above)
//! instead of a fatal out-of-memory in the middle of it. Rollback: sd:/wiiflash/m139-prepare-off.txt.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static A_ON: AtomicBool = AtomicBool::new(true);
/// Mission 139 (B): fallible preparation of the CPU pixel memory of BitmapData writes.
pub static B_ON: AtomicBool = AtomicBool::new(true);
/// [pixel buffers made fallibly, refused, row bands made fallibly, refused]
pub static PREP: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// Mission 139 (B3): morph shapes: [interpolated lists refused (bounds-only frame), tag re-parses refused (not cached)]
pub static MORPH: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// Persistent operations not done for want of memory: [draw, applyFilter, bitmap fill], AVM2 (Error #1000 thrown)
/// and AVM1 (target unchanged, counted) together.
pub static NOT_DONE: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// BitmapData.draw calls refused because a SOURCE bitmap could not be drawn (no texture), target left unchanged.
pub static DRAW_SOURCE_MISSING: AtomicU32 = AtomicU32::new(0);
/// A (sound): AVM1 Sound.start refused for want of memory (MP3 decoder state, M138 probe): a silent stand-in keeps the
/// Sound's timing (position, onSoundComplete after the expected length) instead of never completing. [made, completed]
/// G3 (progress diagnostic, counting only): timeline frame advances of all clips (run_frame Next), AVM1
/// onSoundComplete events queued (real and stand-in sounds).
pub static PROGRESS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
pub static SILENT: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// Switch for the silent stand-in (follows A_ON).
pub fn silent_on() -> bool {
    A_ON.load(Relaxed)
}
pub const DRAW: usize = 0;
pub const FILTER: usize = 1;
pub const FILL: usize = 2;
pub const COPY: usize = 3;

#[cold]
pub fn not_done(kind: usize) {
    NOT_DONE[kind].fetch_add(1, Relaxed);
}

pub fn line() -> String {
    format!(
        "recovery {} (not done for want of memory: draw {}, applyFilter {}, bitmap fill {}, copyPixels {}; draws refused for a missing source {}) | prepare {} (pixel buffers {} refused {}, row bands {} refused {}; morph lists refused {}, morph re-parses refused {})",
        if A_ON.load(Relaxed) { "on" } else { "off" },
        NOT_DONE[DRAW].load(Relaxed),
        NOT_DONE[FILTER].load(Relaxed),
        NOT_DONE[FILL].load(Relaxed),
        NOT_DONE[COPY].load(Relaxed),
        DRAW_SOURCE_MISSING.load(Relaxed),
        if B_ON.load(Relaxed) { "on" } else { "off" },
        PREP[0].load(Relaxed),
        PREP[1].load(Relaxed),
        PREP[2].load(Relaxed),
        PREP[3].load(Relaxed),
        MORPH[0].load(Relaxed),
        MORPH[1].load(Relaxed),
    ) + &format!(" | silent sound stand-ins {} (completed {})", SILENT[0].load(Relaxed), SILENT[1].load(Relaxed))
}
