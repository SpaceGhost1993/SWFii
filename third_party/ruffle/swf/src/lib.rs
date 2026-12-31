//! # swf-rs
//!
//! Library for reading and writing Adobe Flash SWF files.
//!
//! # Organization
//!
//! This library consists of a `read` module for decoding SWF data, and a `write` library for
//! writing SWF data.

#[cfg(feature = "flate2")]
extern crate flate2;
#[macro_use]
extern crate num_derive;
extern crate num_traits;

pub mod avm1;
pub mod avm2;
pub mod error;
// TODO: Make this private?
pub mod extensions;
pub mod read;
mod string;
mod tag_code;
mod types;
pub mod write;
pub mod wiiflash_spill; // WiiFlash Mission 118 (R4): media payloads on the SD card
pub mod wiiflash_pack; // WiiFlash Mission 156 (E1): embedded data compressed in memory
pub mod wiiflash_seg; // WiiFlash Mission 149 (A): segmented SWF bodies (out-of-line definition tags)

#[cfg(test)]
mod test_data;

/// Re-exports
pub use read::{decompress_swf, parse_swf};
pub use string::*;
pub use tag_code::TagCode;
pub use types::*;
pub use write::write_swf;
