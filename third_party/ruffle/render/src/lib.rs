#![deny(clippy::unwrap_used)]

pub mod atf;
pub mod backend;
pub mod bitmap;
pub mod blend;
pub mod error;
pub mod filters;
pub mod lines;
pub mod matrix;
pub mod matrix3d;
pub mod perspective_projection;
pub mod pixel_bender_support;
// The `renderdoc` crate doesn't compile on apple platforms
#[cfg(all(feature = "renderdoc", not(target_vendor = "apple")))]
pub mod renderdoc;
pub mod shader_source;
pub mod shape_utils;
pub mod transform;
pub mod utils;
pub mod wiiflash_m142; // WiiFlash Mission 142 (E1): tessellation reservations (switches + counters)

pub mod commands;
pub mod quality;
#[cfg(feature = "tessellator")]
pub mod tessellator;
pub mod wiiflash_pieces; // Mission 155.2

pub use pixel_bender;
