//! Mission 125: Stage3D render-to-texture acceleration, Run 3 steady gameplay, AVM2 execution, PvZ memory residency,
//! BitmapData copies, GC triggers, HOME latch.
//!
//! Switches: empty files in SD:/wiiflash/: m125-off.txt = every Mission 125 change off; m125-<name>-off.txt one change.
//! - tiledraster (C5/C6): render-to-texture draws on the GX path rasterised straight into the target's GX tiles, and
//!   render-target clears by tile pattern fill (wiiflash_gx::s3d::M125_TILED). Off = Mission 124 (banded).
//! - subgrid (C6): subdivided Stage3D triangles (GX path) through a shared grid: each grid point evaluated once,
//!   sub-triangles inside every clip plane emitted without the clipper's copies (wiiflash_gx::s3d::M125_SUBGRID). Off =
//!   Mission 124 (each sub-triangle copied and clipped, its corners evaluated per sub-triangle).
//! - clip (C6): Stage3D GX-path clipper: whole triangles clipped straight from the shaded vertices, clip passes of
//!   planes that cut nothing skipped; identity swizzles read without the shuffle (wiiflash_gx::s3d::M125_CLIP). Off =
//!   Mission 124 (the swizzle shortcut stays: same values).
//! - vertex (D3): Stage3D vertex programs of the plain `m44 op, va, vc` (+ `mov v, va`) shape computed straight into
//!   the output (wiiflash_gx::s3d::M125_VERTEX). Off = the general interpreter (Mission 124).
//! - lazybands (G/F): a never-written BitmapData that copyPixels writes in row bands (Mission 123 writebands) makes a
//!   band only when a row in it is first written; untouched bands read as the fill colour
//!   (ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_LAZYBANDS). Off = Mission 124 (every band made at once).
//! - avm2fuse (E2): fused AVM2 ops for the most frequent sequences (ruffle_core avm2::optimizer::wiiflash_m125_fuse),
//!   decided when a method is verified. Off = Mission 124 op lists.
//! - refill (G5): BitmapData refilled and written again and again keeps its buffer (whole fills in place;
//!   ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_REFILL). Off = Mission 114 (every whole fill drops the buffer).
//! - input (J): HOME latch in host.c (64-report WPAD event buffers, every queued report checked for HOME). Off =
//!   WPAD_ScanPads as in Mission 124.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);

/// The switch names (m125-<name>-off.txt), in `line()` order. Only names with an implementation behind them.
pub const NAMES: &[&str] = &["tiledraster", "input", "subgrid", "avm2fuse", "refill", "clip", "vertex", "lazybands"];
pub static SW: [AtomicBool; 8] = [const { AtomicBool::new(true) }; 8];
pub const TILEDRASTER: usize = 0;
pub const INPUT: usize = 1;
pub const SUBGRID: usize = 2;
pub const AVM2FUSE: usize = 3;
pub const REFILL: usize = 4;
pub const CLIP: usize = 5;
pub const VERTEX: usize = 6;
pub const LAZYBANDS: usize = 7;

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wiiflash_m125_input(on: i32);
    fn wiiflash_m125_latched() -> u32;
}
/// E2: fused ops made at verification, by kind.
pub fn fused() -> String {
    const K: [&str; 8] = ["local-if-true", "local-if-false", "local-slot", "local-local", "set-get-local", "slot-slot", "pop-if-true", "pop-if-false"];
    let v: Vec<String> = K.iter().zip(ruffle_core::wiiflash_profile::M125_FUSED.iter()).map(|(k, c)| format!("{k} {}", c.load(Relaxed))).collect();
    v.join(", ")
}
/// J: HOME presses seen only through the latch (Wii; 0 on the PC).
pub fn latched() -> u32 {
    #[cfg(target_os = "rvl-ios")]
    return unsafe { wiiflash_m125_latched() };
    #[cfg(not(target_os = "rvl-ios"))]
    0
}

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
    wiiflash_gx::s3d::M125_TILED.store(SW[TILEDRASTER].load(Relaxed), Relaxed);
    wiiflash_gx::s3d::M125_SUBGRID.store(SW[SUBGRID].load(Relaxed), Relaxed);
    wiiflash_gx::s3d::M125_CLIP.store(SW[CLIP].load(Relaxed), Relaxed);
    wiiflash_gx::s3d::M125_VERTEX.store(SW[VERTEX].load(Relaxed), Relaxed);
    ruffle_core::wiiflash_profile::M125_FUSE.store(SW[AVM2FUSE].load(Relaxed), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_REFILL.store(SW[REFILL].load(Relaxed), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_LAZYBANDS.store(SW[LAZYBANDS].load(Relaxed), Relaxed);
    #[cfg(target_os = "rvl-ios")]
    unsafe {
        wiiflash_m125_input(SW[INPUT].load(Relaxed) as i32)
    };
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let all = !sw_at(dir, "m125-off.txt");
    apply(all, &|n| sw_at(dir, &format!("m125-{n}-off.txt")));
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M125_OFF / WIIFLASH_M125_<NAME>_OFF (NAME upper case, e.g. TILEDRASTER).
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let all = std::env::var_os("WIIFLASH_M125_OFF").is_none();
    apply(all, &|n| std::env::var_os(format!("WIIFLASH_M125_{}_OFF", n.to_ascii_uppercase())).is_some());
}

/// The M125 line of Measure Gameplay / Record Performance and the PC harness.
pub fn line() -> String {
    let sw: Vec<String> = NAMES.iter().enumerate().map(|(i, n)| format!("{n} {}", if on(i) { "on" } else { "off" })).collect();
    format!("{} | {} | fused AVM2 ops made {} | BitmapData whole fills in place {} ({} KiB not made again), buffers dropped after an idle fill {} | lazy written bands: sets {} ({} KiB not made at creation), bands made on a write {} ({} KiB), copy rows that changed nothing left unmade {} | HOME presses caught by the latch {}", if ON.load(Relaxed) { sw.join(", ") } else { "OFF (m125-off.txt)".into() }, wiiflash_gx::s3d::m125_rtt_line(), fused(), {
        use ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_REFILL_STATS as R;
        R[0].load(Relaxed)
    }, ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_REFILL_STATS[1].load(Relaxed), ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_REFILL_STATS[2].load(Relaxed), {
        use ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_LAZYBAND_STATS as L;
        L[0].load(Relaxed)
    }, ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_LAZYBAND_STATS[3].load(Relaxed), ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_LAZYBAND_STATS[1].load(Relaxed), ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_LAZYBAND_STATS[2].load(Relaxed), ruffle_core::bitmap::bitmap_data::WIIFLASH_M125_LAZYBAND_STATS[4].load(Relaxed), latched())
}

/// Mission 155.2: tests that change or rely on the global bitmap switches take this lock (m125_switches turned lazy bands off
/// for a moment while the m123 band test ran in another thread: 2 of 11 suite runs failed).
#[cfg(test)]
pub static TEST_SWITCHES: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m125_switches() {
        let _lock = TEST_SWITCHES.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("m125sw-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let ds = d.to_string_lossy().to_string();
        read_switches_in(&ds);
        assert!(on(TILEDRASTER) && wiiflash_gx::s3d::M125_TILED.load(Relaxed));
        std::fs::write(d.join("m125-tiledraster-off.txt"), b"").unwrap();
        read_switches_in(&ds);
        assert!(!on(TILEDRASTER) && !wiiflash_gx::s3d::M125_TILED.load(Relaxed));
        std::fs::remove_file(d.join("m125-tiledraster-off.txt")).unwrap();
        std::fs::write(d.join("m125-off.txt"), b"").unwrap();
        read_switches_in(&ds);
        assert!(!ON.load(Relaxed) && !on(TILEDRASTER));
        std::fs::remove_file(d.join("m125-off.txt")).unwrap();
        read_switches_in(&ds);
        assert!(on(TILEDRASTER) && wiiflash_gx::s3d::M125_TILED.load(Relaxed));
        let _ = std::fs::remove_dir_all(&d);
    }
}
