//! Mission 127: gameplay automation (host side, not in this crate), AVM2 compare-and-branch fusion, ...
//!
//! Switches: empty files in SD:/wiiflash/: m127-off.txt = every Mission 127 change off; m127-<name>-off.txt one change.
//! - cmpfuse (B4): Equals/StrictEquals/LessThan/LessEquals/GreaterThan/GreaterEquals followed by IfTrue/IfFalse, and
//!   PushNull+Equals+branch, run as one fused op (ruffle_core avm2/optimizer/wiiflash_m127_fuse.rs). Exact: the
//!   fused op calls the original ops' code. Read before any method is verified. Off = Mission 126.
//! - s3dlane (E1/E2): Stage3D vertex programs on the CPU: an instruction with a one-lane write mask (mov/add/sub/mul/div,
//!   direct sources) computes only that lane, and a straight-line program zeroes per vertex only the temporaries and
//!   varyings it can read or output before writing them (wiiflash_gx s3d.rs). Bit-exact (randomized test against the
//!   reference interpreter). Read before any program is created. Off = Mission 126.
//! - vgrow (C3): AVM2 Vector and dense Array backing stores of 8 KiB or more grow by 25 % instead of doubling (one
//!   contiguous request of 1.25x instead of 2x the old block: the owner's Run 3 crash was a ~29 KiB Vector realloc
//!   with a 26 KiB largest free block). Capacity only; contents and semantics unchanged. Off = Mission 126.
//! - gcgrow (C4): the M116 pressure GC's "low reading" trigger also needs 1 MiB of heap growth since the last forced
//!   cycle (refusals and critical readings still collect at once). Same collector; fewer full cycles. Off = Mission 126.
//! - B4 also includes two always-on exact code changes without a switch: the fused M125 ops push/pop directly (no
//!   discarded Result through drop_glue) and M127CmpIf/M127NullIf decide number/primitive comparisons inline.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);

/// The switch names (m127-<name>-off.txt), in `line()` order. Only names with an implementation behind them.
pub const NAMES: &[&str] = &["cmpfuse", "s3dlane", "vgrow", "gcgrow"];
pub static SW: [AtomicBool; 4] = [const { AtomicBool::new(true) }; 4];
pub const CMPFUSE: usize = 0;
pub const S3DLANE: usize = 1;
pub const VGROW: usize = 2;
pub const GCGROW: usize = 3;

#[inline]
pub fn on(i: usize) -> bool {
    SW[i].load(Relaxed)
}

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

fn apply(all: bool, off: &dyn Fn(&str) -> bool) {
    ON.store(all, Relaxed);
    for (i, n) in NAMES.iter().enumerate() {
        SW[i].store(all && !off(n), Relaxed);
    }
    ruffle_core::wiiflash_profile::M127_FUSE.store(SW[CMPFUSE].load(Relaxed), Relaxed);
    wiiflash_gx::s3d::M127_VLANE.store(SW[S3DLANE].load(Relaxed), Relaxed);
    ruffle_core::wiiflash_m127::VGROW.store(SW[VGROW].load(Relaxed), Relaxed);
    crate::m94::M127_GCGROW.store(SW[GCGROW].load(Relaxed), Relaxed);
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let all = !sw_at(dir, "m127-off.txt");
    apply(all, &|n| sw_at(dir, &format!("m127-{n}-off.txt")));
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M127_OFF / WIIFLASH_M127_<NAME>_OFF (NAME upper case, e.g. CMPFUSE).
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let all = std::env::var_os("WIIFLASH_M127_OFF").is_none();
    apply(all, &|n| std::env::var_os(format!("WIIFLASH_M127_{}_OFF", n.to_ascii_uppercase())).is_some());
}

/// The M127 line of Measure Gameplay / Record Performance and the PC harness.
pub fn line() -> String {
    let sw: Vec<String> = NAMES.iter().enumerate().map(|(i, n)| format!("{n} {}", if on(i) { "on" } else { "off" })).collect();
    const K: [&str; 7] = ["eq", "stricteq", "lt", "le", "gt", "ge", "null"];
    let f: Vec<String> = K.iter().zip(ruffle_core::wiiflash_profile::M127_FUSED.iter()).map(|(k, c)| format!("{k} {}", c.load(Relaxed))).collect();
    use ruffle_core::wiiflash_m127 as v;
    format!("{} | fused sequences: {} | vgrow: moderated grows {}, {} KiB not requested vs doubling, largest store request {} KiB",
        if ON.load(Relaxed) { sw.join(", ") } else { "OFF (m127-off.txt)".into() }, f.join(", "),
        v::GROWS.load(Relaxed), v::SAVED_KIB.load(Relaxed), v::LARGEST.load(Relaxed) / 1024)
        + &format!(" | gcgrow: low-reading checks without a forced cycle {}", crate::m94::M127_LOW_SKIPPED.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m127_switches() {
        let d = std::env::temp_dir().join(format!("m127sw-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let ds = d.to_string_lossy().to_string();
        read_switches_in(&ds);
        assert!(on(CMPFUSE) && ruffle_core::wiiflash_profile::M127_FUSE.load(Relaxed));
        std::fs::write(d.join("m127-cmpfuse-off.txt"), b"").unwrap();
        read_switches_in(&ds);
        assert!(!on(CMPFUSE) && !ruffle_core::wiiflash_profile::M127_FUSE.load(Relaxed));
        std::fs::remove_file(d.join("m127-cmpfuse-off.txt")).unwrap();
        std::fs::write(d.join("m127-gcgrow-off.txt"), b"").unwrap();
        read_switches_in(&ds);
        assert!(!on(GCGROW) && !crate::m94::M127_GCGROW.load(Relaxed) && on(CMPFUSE));
        std::fs::remove_file(d.join("m127-gcgrow-off.txt")).unwrap();
        read_switches_in(&ds);
        assert!(on(GCGROW) && crate::m94::M127_GCGROW.load(Relaxed));
        std::fs::write(d.join("m127-off.txt"), b"").unwrap();
        read_switches_in(&ds);
        assert!(!ON.load(Relaxed) && !on(CMPFUSE));
        std::fs::remove_file(d.join("m127-off.txt")).unwrap();
        read_switches_in(&ds);
        assert!(on(CMPFUSE) && on(S3DLANE) && wiiflash_gx::s3d::M127_VLANE.load(Relaxed));
        std::fs::write(d.join("m127-s3dlane-off.txt"), b"").unwrap();
        read_switches_in(&ds);
        assert!(on(CMPFUSE) && !on(S3DLANE) && !wiiflash_gx::s3d::M127_VLANE.load(Relaxed));
        std::fs::remove_file(d.join("m127-s3dlane-off.txt")).unwrap();
        read_switches_in(&ds);
        let _ = std::fs::remove_dir_all(&d);
    }
}
