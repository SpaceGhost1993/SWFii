//! Mission 126: GX hardware render-to-texture, Run 3 sustained memory (owner OOM), allocator fragmentation, shared
//! CPU/GX image storage, Stage3D buffers, AGAL vertex programs, PvZ, GC pressure, diagnostic overhead.
//!
//! Switches: empty files in SD:/wiiflash/: m126-off.txt = every Mission 126 change off; m126-<name>-off.txt one change.
//! - gxrtt (B): Stage3D render-to-texture draws that the RGB8 EFB represents exactly are drawn by the GPU (EFB, then one
//!   texture copy per target binding) instead of the CPU rasteriser (wiiflash_gx::s3d::M126_GXRTT). Off = Mission 125.
//! - rttinplace (A3): the GPU copy writes the render target's tiles in place; its copy-on-write twin is freed
//!   (Run 3: 1 MiB contiguous). Off = the Mission 122 twin.
//! Opt-in diagnostic: m126-gxrtt-verify.txt = every GPU render-to-texture draw is also rasterised by the CPU and the
//! texels compared at the copy (counted in the M126 line; one extra target-sized buffer per session).
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);

/// The switch names (m126-<name>-off.txt), in `line()` order. Only names with an implementation behind them.
pub const NAMES: &[&str] = &["gxrtt", "rttinplace"];
pub static SW: [AtomicBool; 2] = [const { AtomicBool::new(true) }; 2];
pub const GXRTT: usize = 0;
pub const RTTINPLACE: usize = 1;

#[inline]
pub fn on(i: usize) -> bool {
    SW[i].load(Relaxed)
}

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

fn apply(all: bool, off: &dyn Fn(&str) -> bool, verify: bool) {
    ON.store(all, Relaxed);
    for (i, n) in NAMES.iter().enumerate() {
        SW[i].store(all && !off(n), Relaxed);
    }
    wiiflash_gx::s3d::M126_GXRTT.store(SW[GXRTT].load(Relaxed), Relaxed);
    wiiflash_gx::s3d::M126_RTTINPLACE.store(SW[RTTINPLACE].load(Relaxed), Relaxed);
    wiiflash_gx::s3d::M126_GXRTT_VERIFY.store(verify, Relaxed);
}
/// Mission 126 (B5): opt-in diagnostic m126-gxrtt-redclear.txt (GPU render-to-texture sessions start from red).
pub fn set_redclear(on: bool) {
    wiiflash_gx::s3d::M126_GXRTT_REDCLEAR.store(on, Relaxed);
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let all = !sw_at(dir, "m126-off.txt");
    apply(all, &|n| sw_at(dir, &format!("m126-{n}-off.txt")), sw_at(dir, "m126-gxrtt-verify.txt"));
    set_redclear(sw_at(dir, "m126-gxrtt-redclear.txt"));
    wiiflash_gx::s3d::M126_GXRTT_M60CLEAR.store(sw_at(dir, "m126-gxrtt-m60clear.txt"), Relaxed);
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M126_OFF / WIIFLASH_M126_<NAME>_OFF (NAME upper case, e.g. GXRTT); WIIFLASH_M126_GXRTT_VERIFY.
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let all = std::env::var_os("WIIFLASH_M126_OFF").is_none();
    apply(all, &|n| std::env::var_os(format!("WIIFLASH_M126_{}_OFF", n.to_ascii_uppercase())).is_some(), std::env::var_os("WIIFLASH_M126_GXRTT_VERIFY").is_some());
}

/// The M126 line of Measure Gameplay / Record Performance and the PC harness.
pub fn line() -> String {
    let sw: Vec<String> = NAMES.iter().enumerate().map(|(i, n)| format!("{n} {}", if on(i) { "on" } else { "off" })).collect();
    format!("{} | {}", if ON.load(Relaxed) { sw.join(", ") } else { "OFF (m126-off.txt)".into() }, wiiflash_gx::s3d::m126_rtt_line())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m126_switches() {
        let d = std::env::temp_dir().join(format!("m126sw-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let ds = d.to_string_lossy().to_string();
        read_switches_in(&ds);
        assert!(on(GXRTT) && wiiflash_gx::s3d::M126_GXRTT.load(Relaxed));
        std::fs::write(d.join("m126-gxrtt-off.txt"), b"").unwrap();
        read_switches_in(&ds);
        assert!(!on(GXRTT) && !wiiflash_gx::s3d::M126_GXRTT.load(Relaxed));
        std::fs::remove_file(d.join("m126-gxrtt-off.txt")).unwrap();
        std::fs::write(d.join("m126-off.txt"), b"").unwrap();
        read_switches_in(&ds);
        assert!(!ON.load(Relaxed) && !on(GXRTT));
        std::fs::remove_file(d.join("m126-off.txt")).unwrap();
        read_switches_in(&ds);
        assert!(on(GXRTT) && wiiflash_gx::s3d::M126_GXRTT.load(Relaxed));
        let _ = std::fs::remove_dir_all(&d);
    }
}
