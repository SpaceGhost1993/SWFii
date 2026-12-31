//! Mission 113: switches and the Measure Gameplay "M113" line (the glyph-coverage "render cliff" fix is in
//! crates/gx_renderer/src/m113.rs; the Wii replay of M105 input recordings in src/m113replay.rs).
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use wiiflash_gx::m113 as g;

/// Loops whose display list (GX frame submit, m92 phase LIST) took < 10 ms and >= 10 ms (counted always; cheap).
pub static DL_FAST: AtomicU32 = AtomicU32::new(0);
pub static DL_SLOW: AtomicU32 = AtomicU32::new(0);
pub static DL_US: AtomicU32 = AtomicU32::new(0);
/// Mission 115 (O2.a): the worst single loop's display-list time (us) since the window start (PC: since start).
pub static DL_WORST: AtomicU32 = AtomicU32::new(0);

/// Wii: m113-off.txt = every M113 change off; m113-cliff-off.txt = the Mission 112 glyph-coverage code exactly;
/// m113-area-off.txt = keep the first stage (exact per-pixel clipping, made cheap) but not the area accumulation.
/// PC: WIIFLASH_M113_OFF / WIIFLASH_M113_CLIFF_OFF. Read once at start (each renderer keeps the value it was made with).
pub fn set_switches(all_on: bool, on: &dyn Fn(&str) -> bool) {
    g::CLIFF.store(all_on && on("CLIFF"), Relaxed);
    g::AREA.store(all_on && on("CLIFF") && on("AREA"), Relaxed);
}

/// Called once per loop with that loop's display-list time.
#[inline]
pub fn note_loop(list_us: u32) {
    let c = if list_us < 10_000 { &DL_FAST } else { &DL_SLOW };
    c.store(c.load(Relaxed).wrapping_add(1), Relaxed);
    DL_US.store(DL_US.load(Relaxed).wrapping_add(list_us), Relaxed);
    if list_us > DL_WORST.load(Relaxed) {
        DL_WORST.store(list_us, Relaxed);
    }
}

const N: usize = 12;
fn snap() -> [u32; N] {
    [g::COV_DRAWS.load(Relaxed), g::COV_HITS.load(Relaxed), g::COV_BUILDS.load(Relaxed), g::COV_FALLBACKS.load(Relaxed),
     g::BUILD_US.load(Relaxed), g::PIXELS_EVAL.load(Relaxed), g::PIXELS_SKIPPED.load(Relaxed), g::TEXELS_BUILT.load(Relaxed),
     DL_FAST.load(Relaxed), DL_SLOW.load(Relaxed), DL_US.load(Relaxed), g::AREA_EXACT_TEXELS.load(Relaxed)]
}

pub(crate) static WIN: Mutex<[[u32; N]; 2]> = Mutex::new([[0; N]; 2]);

/// Measure Gameplay window start / end (snapshots of the counters).
pub fn window_start() {
    WIN.lock().unwrap_or_else(|e| e.into_inner())[0] = snap();
    DL_WORST.store(0, Relaxed);
}
pub fn window_end() {
    WIN.lock().unwrap_or_else(|e| e.into_inner())[1] = snap();
}

/// The Measure Gameplay line for the last window (`loops` = the window's loops).
pub fn line(loops: u32) -> String {
    let w = *WIN.lock().unwrap_or_else(|e| e.into_inner());
    line_of(std::array::from_fn(|i| w[1][i].wrapping_sub(w[0][i])), loops)
}

/// PC: the same line over the whole run (counters since start).
pub fn line_since_start(loops: u32) -> String {
    line_of(snap(), loops)
}

fn line_of(d: [u32; N], loops: u32) -> String {
    let l = loops.max(1) as f64;
    format!(
        "glyph coverage ({}{}): draws {:.1}/loop, cache hits {:.1}, rebuilds {:.1}, fallbacks {:.1} per loop; rebuild CPU {:.2} ms/loop; \
         texels built {:.0}/loop ({:.1} recomputed exactly near a rounding step), pixel tests {:.0}/loop (+{:.0} skipped as provably empty); cache {} entries {} KiB of 256 KiB | \
         display list ms per loop: loops < 10 ms {}, loops >= 10 ms {} (avg {:.2} ms, worst {:.2} ms)",
        if g::on() { "M113 fast exact path" } else { "M112 path, m113-cliff-off" },
        if g::on() && g::area_on() { " + area accumulation" } else if g::on() { ", area accumulation off" } else { "" },
        d[0] as f64 / l, d[1] as f64 / l, d[2] as f64 / l, d[3] as f64 / l, d[4] as f64 / 1000.0 / l,
        d[7] as f64 / l, d[11] as f64 / l, d[5] as f64 / l, d[6] as f64 / l,
        g::CACHE_ENTRIES.load(Relaxed), g::CACHE_BYTES.load(Relaxed) / 1024,
        d[8], d[9], d[10] as f64 / 1000.0 / (d[8] as f64 + d[9] as f64).max(1.0), DL_WORST.load(Relaxed) as f64 / 1000.0,
    )
}
