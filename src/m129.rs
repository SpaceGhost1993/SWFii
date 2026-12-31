//! Mission 129: second-generation execution architecture (see notes/M129_ARCHITECTURE.md).
//!
//! Switches: empty files in SD:/wiiflash/: m129-off.txt = every Mission 129 change off. OPT-IN changes are off unless
//! m129-<name>-on.txt exists (PC: WIIFLASH_M129_<NAME> set):
//! Default-on changes have m129-<name>-off.txt (PC: WIIFLASH_M129_<NAME>_OFF). The AVM2 JIT's M129 parts (generic op
//! calls, method regions) are options of the opt-in M128 JIT, written in m128-jit-on.txt: "calls=0" (no generic op
//! calls in regions), "methods=0" (no whole-method regions), "fast=0" (no C5 fast paths), "slot=0" (no C6 inline slot
//! reads), "shared=0" (C7: every region with its own prologue/epilogue), "keep=0" (C8: a flush drops every region),
//! "decay=0" (hit counts never age); "budget=<bytes>" (default 196608 since M129) and "hot=<hits>" (default 512).
//! - frameinit (C4): a bytecode method's new frame clears only its locals (ruffle_core::wiiflash_m129).
//! - trivreject (K2): the GX path's clipper drops a triangle wholly outside the first plane it would cut without
//!   copying its corners (exact: same planes and order as clip_all).
//! - notekey (K3): Stage3D state commands skip the diagnostics inventory String + lock when the value is the one the
//!   site noted last (same inventory).
//! - vcopy (K4): Stage3D vertex loop: varyings stored without a memcpy call, attribute registers reset once per draw.
//! - vjit (K1): AGAL vertex programs compiled to PowerPC (wiiflash_gx::s3djit). Default since Mission 155 (with a bit-exact check of every program on the console): runtime code generation,
//!   not yet run on a real Wii.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);

fn apply(all: bool, off: &dyn Fn(&str) -> bool, opt_on: &dyn Fn(&str) -> bool) {
    ON.store(all, Relaxed);
    ruffle_core::wiiflash_m129::FRAMEINIT.store(all && !off("frameinit"), Relaxed);
    wiiflash_gx::s3djit::ON.store(all && (opt_on("vjit") || wiiflash_gx::s3djit::DEFAULT.load(Relaxed)), Relaxed);
    wiiflash_gx::s3djit::TRIV.store(all && !off("trivreject"), Relaxed);
    wiiflash_gx::s3d::M129_NOTEKEY.store(all && !off("notekey"), Relaxed);
    wiiflash_gx::s3d::M129_VCOPY.store(all && !off("vcopy"), Relaxed);
}

pub fn read_switches_in(dir: &str) {
    let at = |n: &str| crate::devcfg::marker_in(dir, &format!("{n}"));
    apply(!at("m129-off.txt"), &|n| at(&format!("m129-{n}-off.txt")), &|n| at(&format!("m129-{n}-on.txt")));
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M129_OFF; opt-ins WIIFLASH_M129_<NAME> (e.g. WIIFLASH_M129_VJIT).
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let all = std::env::var_os("WIIFLASH_M129_OFF").is_none();
    apply(all, &|n| std::env::var_os(format!("WIIFLASH_M129_{}_OFF", n.to_ascii_uppercase())).is_some(),
        &|n| std::env::var_os(format!("WIIFLASH_M129_{}", n.to_ascii_uppercase())).is_some());
}

/// The M129 line of Measure Gameplay / Record Performance, the timing log and the PC harness.
pub fn line() -> String {
    let s = if ON.load(Relaxed) {
        let o = |b: bool| if b { "on" } else { "off" };
        format!("frameinit {}, notekey {}, vcopy {}", o(ruffle_core::wiiflash_m129::frameinit()),
            o(wiiflash_gx::s3d::M129_NOTEKEY.load(Relaxed)), o(wiiflash_gx::s3d::M129_VCOPY.load(Relaxed)))
    } else {
        "OFF (m129-off.txt)".into()
    };
    format!("{s} | {}", wiiflash_gx::s3djit::line())
}
