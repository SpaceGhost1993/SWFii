//! Provides the string implementations used in AVM1 and AVM2.
//!
//! This uses the same representation as `wstr`, but also includes support for
//! garbage collection, dependent strings, and interning.
#![expect(clippy::module_inception)]

mod avm_string;
mod common;
mod context;
mod interner;
mod repr;

pub use avm_string::AvmString;
pub use common::CommonStrings;
pub use context::{HasStringContext, StringContext};
pub use interner::{AvmAtom, AvmStringInterner, WIIFLASH_M106_INTSTR, WIIFLASH_M106_INTSTR_HITS, WIIFLASH_M106_INTSTR_FILLS, WIIFLASH_M106_CONCAT_HITS, WIIFLASH_M106_CONCAT_FILLS, WIIFLASH_M106_CONCAT_MAX, WIIFLASH_M106_VERIFY, WIIFLASH_M106_VERIFY_N, WIIFLASH_M106_VERIFY_BAD};
