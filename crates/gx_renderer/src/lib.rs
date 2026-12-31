//! WiiFlash GX renderer: a Ruffle `RenderBackend` for the Nintendo Wii GPU.
//!
//! - `backend`: Ruffle integration (shapes, bitmaps, gradients, masks, blends).
//! - `device`: the small GX-level interface (`GxDevice`, `DrawParams`).
//! - `texels`: GX RGBA8 tiling and gradient baking.
//! - `ogc` (Wii only): the real device, implemented in C on libogc GX (`c/wiigx.c`).
//! - `soft`: a PC software device emulating the same GX semantics, for tests.
pub mod backend;
mod glyph_coverage;
#[cfg(not(target_os = "rvl-ios"))]
pub mod cull_test;
pub mod device;
pub mod filters;
pub mod memtag;
pub mod m110;
pub mod m113;
pub mod m114;
pub mod s3d;
pub mod s3dgx;
pub mod s3djit;
pub mod overlay;
#[cfg(target_os = "rvl-ios")]
pub mod ogc;
pub mod soft;
pub mod texels;
pub mod texfmt;
pub mod m1552parts; // Mission 155.2 (F/G): refused cells in small pieces
pub mod m142tile; // Mission 142 (B2): lossless cold tiles of large BitmapData
pub mod m154; // Mission 154 (A2): attribution of slow BitmapData.draw calls
pub mod m143tex; // Mission 143 (B2): exact compressed backing of evicted bitmap textures
pub mod rtpack; // Mission 156 (E): idle Stage3D render targets, packed without loss
#[cfg(test)]
mod m95_tests;

pub use backend::{GxRenderBackend, Stats, device_bytes_live, device_stats, reset_device_peaks, m92_phase, texture_categories};
