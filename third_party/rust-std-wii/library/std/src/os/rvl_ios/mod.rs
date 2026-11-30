//! Definitions for the Nintendo Wii (Broadway PowerPC running under IOS,
//! devkitPPC newlib + libogc). WiiFlash project-local std platform overlay.

#![forbid(unsafe_op_in_unsafe_fn)]
#![stable(feature = "raw_ext", since = "1.1.0")]

pub mod fs;
pub(crate) mod raw;
