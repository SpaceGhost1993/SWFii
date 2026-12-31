//! WiiFlash Mission 151 continuation (M151R): BitmapData.draw failure reporting (core side counters).
//! The renderer side (tiles-only large bitmaps, synchronous recovery) lives in the gx_renderer crate.
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Draws the renderer could not do after its synchronous recovery (target unchanged and consistent; reported as
/// BitmapDataDrawError::OutOfMemory, never as a success).
pub static DRAW_LOST: AtomicU32 = AtomicU32::new(0);
/// Mission 152 (B2): BitmapData.draw calls the renderer returned nothing for (dropped: the target keeps its old pixels;
/// "Render backend does not support BitmapData.draw"). Never counted before M152: the black level backgrounds.
pub static DRAW_DROPPED: AtomicU32 = AtomicU32::new(0);

pub fn line() -> String {
    format!("draws lost after renderer recovery {}", DRAW_LOST.load(Relaxed))
}
