//! Mission 128: AVM2 execution architecture, memory architecture (see notes/M128_ARCHITECTURE.md).
//!
//! Switches: empty files in SD:/wiiflash/: m128-off.txt = every Mission 128 change off; m128-<name>-off.txt one change;
//! OPT-IN changes (OPT_IN below) are off unless m128-<name>-on.txt exists (PC: WIIFLASH_M128_<NAME>_ON).
//! - stackcache (F1/F3): runs of simple AVM2 ops (local/stack moves, constant pushes, slot reads of objects, integer
//!   arithmetic on integers, branches, the M125/M127 fused ops) execute with the operand-stack pointer and the timeout
//!   counter in registers (ruffle_core avm2 Activation::m128_fast_run). Exact: each op is executed only when its
//!   original arm would do the same thing without user code, allocation or error; otherwise the original arm runs it.
//!   Read at every method call. Off = Mission 127. OPT-IN since 2026-12-05: PC -4 %, but Dolphin +3.4 % emulated cycles per
//!   update (LLVM PowerPC builds no jump table below 64 cases; with one it is neutral): TRIED - NO GAIN on PowerPC.
//! - nullobj (G1): `x == null` (fused M127NullIf) decides an Object that is not XML/XMLList as false directly
//!   (abstract_eq gives exactly that) instead of pushing null and running op_equals. Off = Mission 127.
//! - gpushare (J): written BitmapData in sync with their GX texture and not written for 30 frames keep their pixels
//!   only in the texture (RGBA8, read back exactly on the next CPU use); see ruffle_core bitmap_data::m128_share.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);

/// The switch names (m128-<name>-off.txt), in `line()` order. Only names with an implementation behind them.
pub const NAMES: &[&str] = &["stackcache", "nullobj", "gpushare"];
pub static SW: [AtomicBool; 3] = [const { AtomicBool::new(true) }; 3];
pub const STACKCACHE: usize = 0;
pub const NULLOBJ: usize = 1;
pub const GPUSHARE: usize = 2;
/// Changes that are off by default (verdict: no gain on PowerPC); m128-<name>-on.txt turns one on.
pub const OPT_IN: &[usize] = &[STACKCACHE];

#[inline]
pub fn on(i: usize) -> bool {
    SW[i].load(Relaxed)
}

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

/// The experimental JIT is OFF by default: opt in with SD:/wiiflash/m128-jit-on.txt (contents may set
/// "budget=<bytes> hot=<backward-branch hits>"), PC WIIFLASH_M128_JIT=1 (+ WIIFLASH_M128_JIT_BUDGET / _HOT).
/// m128-off.txt also turns it off. The E1 self-test runs once when it is turned on.
fn apply_jit(on: bool, opts: &str) {
    use ruffle_core::wiiflash_m128_jit as j;
    for w in opts.split_whitespace() {
        if let Some(v) = w.strip_prefix("budget=").and_then(|v| v.parse::<u32>().ok()) {
            j::BUDGET.store(v.clamp(4096, 1 << 20), Relaxed);
        }
        if let Some(v) = w.strip_prefix("hot=").and_then(|v| v.parse::<u32>().ok()) {
            j::HOT.store(v.max(1), Relaxed);
        }
        if let Some(v) = w.strip_prefix("resume=").and_then(|v| v.parse::<u32>().ok()) {
            j::RESUME_ON.store(v != 0, Relaxed);
        }
        // Mission 129: "calls=0" (no generic op calls inside regions), "methods=0" (no method-entry regions)
        if let Some(v) = w.strip_prefix("calls=").and_then(|v| v.parse::<u32>().ok()) {
            j::M129_CALLS.store(v != 0, Relaxed);
        }
        if let Some(v) = w.strip_prefix("methods=").and_then(|v| v.parse::<u32>().ok()) {
            j::M129_METHODS.store(v != 0, Relaxed);
        }
        // "keep=0": a flush drops every region (no hot regions kept)
        if let Some(v) = w.strip_prefix("keep=").and_then(|v| v.parse::<u32>().ok()) {
            j::M129_KEEP.store(v != 0, Relaxed);
        }
        // "shared=0": every region with its own prologue/epilogue (M128 layout)
        if let Some(v) = w.strip_prefix("shared=").and_then(|v| v.parse::<u32>().ok()) {
            j::M129_SHARED.store(v != 0, Relaxed);
        }
        // "decay=0": hit counts never age (M128 behaviour)
        if let Some(v) = w.strip_prefix("decay=").and_then(|v| v.parse::<u32>().ok()) {
            j::M129_DECAY.store(v != 0, Relaxed);
        }
        // "slot=0": no C6 inline slot reads (GetSlot through the helper)
        if let Some(v) = w.strip_prefix("slot=").and_then(|v| v.parse::<u32>().ok()) {
            j::M129_INLINE_SLOT.store(v != 0, Relaxed);
        }
        // "fast=0": no C5 fast paths (every generic op through the generic call)
        if let Some(v) = w.strip_prefix("fast=").and_then(|v| v.parse::<u32>().ok()) {
            j::M129_FAST.store(v != 0, Relaxed);
        }
    }
    let on = on && ON.load(Relaxed);
    if on && j::SELFTEST.load(Relaxed) == 0 {
        let r = j::selftest();
        println!("[M128] JIT {r}");
    }
    // A failed self-test keeps the JIT off.
    j::JIT.store(on && j::SELFTEST.load(Relaxed) == 1, Relaxed);
}

/// L: opt-in bounded pressure collection: the M124 sliced path with chosen slice length / loop limit ("slice_ms=<n>
/// loops=<n>", defaults 60 ms and 4 loops). Turns crate::m124::GC_SLICES_OPT_IN on.
fn apply_gcslice(on: bool, opts: &str) {
    use crate::m94::{L_LOOPS, L_SLICE_MS};
    if !(on && ON.load(Relaxed)) {
        return;
    }
    let (mut ms, mut loops) = (60u32, 4u32);
    for w in opts.split_whitespace() {
        if let Some(v) = w.strip_prefix("slice_ms=").and_then(|v| v.parse::<u32>().ok()) {
            ms = v.clamp(1, 1000);
        }
        if let Some(v) = w.strip_prefix("loops=").and_then(|v| v.parse::<u32>().ok()) {
            loops = v.clamp(1, 64);
        }
    }
    L_SLICE_MS.store(ms, Relaxed);
    L_LOOPS.store(loops, Relaxed);
    crate::m124::GC_SLICES_OPT_IN.store(true, Relaxed);
}

fn apply(all: bool, off: &dyn Fn(&str) -> bool, opt_on: &dyn Fn(&str) -> bool) {
    ON.store(all, Relaxed);
    for (i, n) in NAMES.iter().enumerate() {
        let v = if OPT_IN.contains(&i) { opt_on(n) } else { !off(n) };
        SW[i].store(all && v, Relaxed);
    }
    ruffle_core::wiiflash_m128::STACKCACHE.store(SW[STACKCACHE].load(Relaxed), Relaxed);
    ruffle_core::wiiflash_m128::NULLOBJ.store(SW[NULLOBJ].load(Relaxed), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M128_GPUSHARE.store(SW[GPUSHARE].load(Relaxed), Relaxed);
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let all = !sw_at(dir, "m128-off.txt");
    apply(all, &|n| sw_at(dir, &format!("m128-{n}-off.txt")), &|n| sw_at(dir, &format!("m128-{n}-on.txt")));
    let jit = std::fs::read_to_string(format!("{dir}/m128-jit-on.txt"));
    apply_jit(jit.is_ok(), jit.as_deref().unwrap_or(""));
    let gs = std::fs::read_to_string(format!("{dir}/m128-gcslice-on.txt"));
    apply_gcslice(gs.is_ok(), gs.as_deref().unwrap_or(""));
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M128_OFF / WIIFLASH_M128_<NAME>_OFF (NAME upper case, e.g. STACKCACHE).
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let all = std::env::var_os("WIIFLASH_M128_OFF").is_none();
    apply(all, &|n| std::env::var_os(format!("WIIFLASH_M128_{}_OFF", n.to_ascii_uppercase())).is_some(),
        &|n| std::env::var_os(format!("WIIFLASH_M128_{}_ON", n.to_ascii_uppercase())).is_some());
    let opts = format!("budget={} hot={} resume={} calls={} methods={} fast={}", std::env::var("WIIFLASH_M128_JIT_BUDGET").unwrap_or_default(),
        std::env::var("WIIFLASH_M128_JIT_HOT").unwrap_or_default(), std::env::var("WIIFLASH_M128_JIT_RESUME").unwrap_or_default(),
        std::env::var("WIIFLASH_M128_JIT_CALLS").unwrap_or_default(), std::env::var("WIIFLASH_M128_JIT_METHODS").unwrap_or_default(),
        std::env::var("WIIFLASH_M128_JIT_FAST").unwrap_or_default());
    apply_jit(std::env::var_os("WIIFLASH_M128_JIT").is_some(), &opts);
    let gs = std::env::var("WIIFLASH_M128_GCSLICE");
    apply_gcslice(gs.is_ok(), gs.as_deref().unwrap_or(""));
}

/// The M128 line of Measure Gameplay / Record Performance, the timing log and the PC harness.
pub fn line() -> String {
    let sw: Vec<String> = NAMES.iter().enumerate().map(|(i, n)| format!("{n} {}", if on(i) { "on" } else { "off" })).collect();
    let s = if ON.load(Relaxed) { sw.join(", ") } else { "OFF (m128-off.txt)".into() };
    let gs = if crate::m124::GC_SLICES_OPT_IN.load(Relaxed) {
        format!("gcslice {} ms x {} loops", crate::m94::L_SLICE_MS.load(Relaxed), crate::m94::L_LOOPS.load(Relaxed))
    } else {
        "gcslice off".into()
    };
    let j = &ruffle_core::bitmap::bitmap_data::M128_STATS;
    let gp = format!("gpushare adopted {} ({} KiB dropped), read back {}, readback failures {}, refused {}, list {}",
        j[0].load(Relaxed), j[1].load(Relaxed), j[2].load(Relaxed), j[3].load(Relaxed), j[4].load(Relaxed), j[5].load(Relaxed));
    s + ", " + &gs + ", " + &gp + " | " + &ruffle_core::wiiflash_m128_jit::line()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The PowerPC encoder/interpreter and the JIT code generator checks (ruffle_core `checks` modules).
    #[test]
    fn m128_ppc_and_jit_checks() {
        use ruffle_core::wiiflash_m128_jit::checks as j;
        use ruffle_core::wiiflash_ppc::checks as p;
        p::m128_ppc_encodings();
        p::m128_ppc_interpreter_loop_and_helper();
        j::m128_jit_layout_and_selftest();
        j::m128_jit_integer_loop_matches_interpreter_semantics();
        j::m128_jit_number_compare_and_truth();
        j::m128_jit_multiply_loop();
        j::m131_jit_numinline();
    }

    #[test]
    fn m128_switches() {
        let d = std::env::temp_dir().join(format!("m128sw-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let ds = d.to_str().unwrap();
        read_switches_in(ds);
        // opt-in: off by default
        assert!(!on(STACKCACHE) && !ruffle_core::wiiflash_m128::stackcache());
        assert!(on(NULLOBJ) && ruffle_core::wiiflash_m128::nullobj());
        std::fs::write(d.join("m128-nullobj-off.txt"), b"").unwrap();
        read_switches_in(ds);
        assert!(!on(NULLOBJ) && !ruffle_core::wiiflash_m128::nullobj());
        std::fs::remove_file(d.join("m128-nullobj-off.txt")).unwrap();
        std::fs::write(d.join("m128-stackcache-on.txt"), b"").unwrap();
        read_switches_in(ds);
        assert!(on(STACKCACHE) && ruffle_core::wiiflash_m128::stackcache());
        std::fs::write(d.join("m128-off.txt"), b"").unwrap();
        read_switches_in(ds);
        assert!(!on(STACKCACHE) && line().contains("OFF"));
        std::fs::remove_file(d.join("m128-off.txt")).unwrap();
        std::fs::remove_file(d.join("m128-stackcache-on.txt")).unwrap();
        read_switches_in(ds);
        assert!(!on(STACKCACHE));
        let _ = std::fs::remove_dir(&d);
    }
}
