//! WiiFlash Mission 150: switches and counters (set by the player from SD switch files / PC environment).
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Mission 150: a 64-bit counter from two 32-bit atomics (the Wii target has no 64-bit atomics). Written by one thread
/// at a time (the player thread); a reader on another thread may see a torn value (diagnostics only). Same method names
/// as the std atomics, so the call sites read the same.
pub struct C64 {
    lo: std::sync::atomic::AtomicU32,
    hi: std::sync::atomic::AtomicU32,
}
impl C64 {
    pub const fn new(v: u64) -> Self {
        Self { lo: std::sync::atomic::AtomicU32::new(v as u32), hi: std::sync::atomic::AtomicU32::new((v >> 32) as u32) }
    }
    pub fn load(&self, _: std::sync::atomic::Ordering) -> u64 {
        use std::sync::atomic::Ordering::Relaxed;
        ((self.hi.load(Relaxed) as u64) << 32) | self.lo.load(Relaxed) as u64
    }
    pub fn store(&self, v: u64, _: std::sync::atomic::Ordering) {
        use std::sync::atomic::Ordering::Relaxed;
        self.lo.store(v as u32, Relaxed);
        self.hi.store((v >> 32) as u32, Relaxed);
    }
    pub fn fetch_add(&self, v: u64, o: std::sync::atomic::Ordering) -> u64 {
        let old = self.load(o);
        self.store(old.wrapping_add(v), o);
        old
    }
    pub fn fetch_max(&self, v: u64, o: std::sync::atomic::Ordering) -> u64 {
        let old = self.load(o);
        if v > old {
            self.store(v, o);
        }
        old
    }
}


/// A3 (draw sync): a translate-only BitmapData.draw (Normal/Layer, no scale/rotation) whose target or source has a
/// pending GPU result first resolves that result (exact pixels; on the GX backend an untile from the texture in main
/// memory) and then takes upstream's exact CPU blit (copy_on_cpu / blend_and_transform), instead of the whole render
/// path (on the Wii: the CPU soft rasteriser over the whole drawn area). Off = 1.49 (m150-drawsync-off.txt).
/// E: build the Nellymoser MDCT plan at start-up (wiiflash_m140::warm_statics).
pub static WARM_NELLY: AtomicBool = AtomicBool::new(true);
pub static DRAW_SYNC: AtomicBool = AtomicBool::new(true);
/// [draws taken to the CPU blit after a sync, target syncs, source syncs, syncs that could not resolve (memory: GPU path
/// kept), pixels blitted, draws left on the render path for a fractional translation]
pub static DRAW_SYNC_N: [C64; 6] = [const { C64::new(0) }; 6];
/// Largest side of a bitmap the sync path accepts (GX texture limit: larger ones are scaled or tiled: M139/M140).
pub const DRAW_SYNC_MAX_SIDE: u32 = 1024;

/// A1: BitmapData.draw as a whole [calls, total us, slowest us, render_offscreen us, render_offscreen calls]
pub static DRAW_T: [C64; 5] = [const { C64::new(0) }; 5];

pub fn line() -> String {
    let t = |i: usize| DRAW_T[i].load(Relaxed);
    let n = |i: usize| DRAW_SYNC_N[i].load(Relaxed);
    format!(
        "warm nellymoser {} | draw calls {} total {} ms slowest {} us (render path {} calls {} ms) | drawsync {} (CPU blits after sync {}, target syncs {}, source syncs {}, unresolved {}, kpx {}, fractional left on the render path {})",
        WARM_NELLY.load(Relaxed) as u8, t(0), t(1) / 1000, t(2), t(4), t(3) / 1000, DRAW_SYNC.load(Relaxed) as u8, n(0), n(1), n(2), n(3), n(4) / 1000, n(5)
    )
}
