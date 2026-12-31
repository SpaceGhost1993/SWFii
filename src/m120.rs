//! Mission 120 ("AS3 memory diet"): smaller memory use of large AS3 games, with ActionScript behaviour unchanged.
//! - A1 verified methods (core avm2/verify.rs): a verified method's op list and exception table keep no growth slack.
//!   Switch m120-opshrink-off.txt.
//! - A2 ABC bytecode (swf avm2/read.rs, core avm2.rs/script.rs/verify.rs): a parsed ABC keeps the place of each method
//!   body's bytecode in the movie's SWF data (in memory and unchanged as long as the movie) instead of a copy.
//!   Switch m120-coderef-off.txt.
//! - A3 vtables (core avm2/vtable.rs): a vtable whose resolved-traits map is identical (same entries, same iteration
//!   order) to its superclass's or its class definition's map uses that map instead of a copy (a class object and its
//!   class always match; so does a subclass that adds no traits). Maps never change after construction.
//!   Switch m120-vtshare-off.txt.
//! - A5 AS3 objects (core avm2/dynamic_map.rs, object/script_object.rs): an object's dynamic-property table and its
//!   bound-method list are allocated when first used (4 bytes each until then). Switch m120-objslim-off.txt.
//! - A3 property maps (core avm2/property_map.rs): one inline (namespace, value) pair per name instead of two (type
//!   layout only; same lookups and iteration order; no switch).
//! - A9 Stage3D render-to-texture (gx_renderer s3d.rs): a draw into a texture samples the GX textures' tiles in place
//!   instead of a full plain-RGBA copy of each texture per draw (same texel values). Switch m120-rttdirect-off.txt.
//! - H3 code size (Cargo.toml): opt-level "s" for cold crates (rustfft, id3, encoding_rs, flash-lso, time, chrono, url).
//! m120-off.txt turns every Mission 120 change off. All switches are empty files in SD:/wiiflash/.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use ruffle_core::wiiflash_m120 as core_m120;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

fn apply(on: bool, off: &dyn Fn(&str) -> bool) {
    ON.store(on, Relaxed);
    core_m120::OP_SHRINK.store(on && !off("opshrink"), Relaxed);
    core_m120::CODE_REF.store(on && !off("coderef"), Relaxed);
    core_m120::VTABLE_SHARE.store(on && !off("vtshare"), Relaxed);
    core_m120::OBJ_SLIM.store(on && !off("objslim"), Relaxed);
    wiiflash_gx::s3d::M120_RTT_DIRECT.store(on && !off("rttdirect"), Relaxed);
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let on = !sw_at(dir, "m120-off.txt");
    apply(on, &|n| sw_at(dir, &format!("m120-{n}-off.txt")));
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M120_OFF / WIIFLASH_M120_<NAME>_OFF (NAME upper case, e.g. OPSHRINK).
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let on = std::env::var_os("WIIFLASH_M120_OFF").is_none();
    apply(on, &|n| std::env::var_os(format!("WIIFLASH_M120_{}_OFF", n.to_ascii_uppercase())).is_some());
}

/// One line for logs: which Mission 120 changes are on.
pub fn line() -> String {
    format!("m120: on {} opshrink {} coderef {} vtshare {} (maps shared {} built {}) objslim {} rttdirect {}", ON.load(Relaxed) as u8,
            core_m120::OP_SHRINK.load(Relaxed) as u8, core_m120::CODE_REF.load(Relaxed) as u8,
            core_m120::VTABLE_SHARE.load(Relaxed) as u8, core_m120::VT_SHARED.load(Relaxed), core_m120::VT_BUILT.load(Relaxed),
            core_m120::OBJ_SLIM.load(Relaxed) as u8, wiiflash_gx::s3d::M120_RTT_DIRECT.load(Relaxed) as u8)
}
