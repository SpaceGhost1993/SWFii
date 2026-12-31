//! Mission 114: switches and the Measure Gameplay / Record Performance "M114" line (moving text without glyph
//! rebuilds: crates/gx_renderer/src/m114.rs).
use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;
use wiiflash_gx::m113 as g13;
use wiiflash_gx::m114 as g;

/// Wii: m114-off.txt = every M114 change off; m114-text-off.txt = the Mission 113 glyph path exactly (Mission 114
/// ships no script/tick change, see notes/M114_JOURNAL.md O1d, so there is no tick switch).
/// PC: WIIFLASH_M114_OFF / WIIFLASH_M114_TEXT_OFF.
pub fn set_switches(all_on: bool, on: &dyn Fn(&str) -> bool) {
    g::TEXT.store(all_on && on("TEXT"), Relaxed);
    // O2: BitmapData pixel buffers made on first use (m114-mem-off.txt = made in the constructor, as Mission 113).
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M114_LAZY_FILL.store(all_on && on("MEM"), Relaxed);
    // O2: long solid-colour batches split into draws of ~128 KiB (no megabyte working buffers; m114-mem-off.txt too).
    ruffle_render::tessellator::WIIFLASH_M114_SPLIT.store(all_on && on("MEM"), Relaxed);
    // O3: Stage3D (CPU Context3D, wiiflash_gx::s3d); m114-stage3d-off.txt = createContext3D fails (Mission 113).
    wiiflash_gx::s3d::ON.store(all_on && on("STAGE3D"), Relaxed);
}

/// O2 line: BitmapData pixel buffers made on first use (whole run; counters of ruffle_core's bitmap_data).
pub fn mem_line() -> String {
    let s: [u32; 8] = std::array::from_fn(|i| ruffle_core::bitmap::bitmap_data::WIIFLASH_M114_LAZY_STATS[i].load(Relaxed));
    format!("BitmapData buffers ({}): made without a buffer {} ({} KiB), buffers made on first use {} ({} KiB), whole fills that dropped a buffer {} ({} KiB), temporary uniform images for textures {} ({} KiB) | shape batches split at {} KiB: {}",
        if ruffle_core::bitmap::bitmap_data::WIIFLASH_M114_LAZY_FILL.load(Relaxed) { "M114 made on first use" } else { "m114-mem-off, made at once" },
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], ruffle_render::tessellator::WIIFLASH_M114_SPLIT_BYTES >> 10,
        ruffle_render::tessellator::m114_split_stats::SPLITS.load(Relaxed))
}

const N: usize = 25;
fn snap() -> [u32; N] {
    [g13::COV_DRAWS.load(Relaxed), g13::COV_HITS.load(Relaxed), g13::COV_BUILDS.load(Relaxed), g::APPROX.load(Relaxed),
     g::STILL_BUILDS.load(Relaxed), g::DEFERRED.load(Relaxed), g13::BUILD_US.load(Relaxed), g::T_IMAGE.load(Relaxed),
     g::T_UPLOAD.load(Relaxed), g::T_EVICT.load(Relaxed), g::FLUSHES.load(Relaxed), crate::m113::DL_FAST.load(Relaxed),
     crate::m113::DL_SLOW.load(Relaxed), crate::m113::DL_US.load(Relaxed), g13::COV_FALLBACKS.load(Relaxed), g::SEEN_FULL.load(Relaxed),
     g::Q_HITS.load(Relaxed), g::Q_BUILDS.load(Relaxed), g::RELEASED_KIB.load(Relaxed), g::NEW_TEXT.load(Relaxed),
     g::EDGES.load(Relaxed), g::ROW_STEPS.load(Relaxed), g13::TEXELS_BUILT.load(Relaxed), g13::AREA_EXACT_TEXELS.load(Relaxed), g13::PIXELS_EVAL.load(Relaxed)]
}

pub(crate) static WIN: Mutex<[[u32; N]; 2]> = Mutex::new([[0; N]; 2]);

pub fn window_start() {
    WIN.lock().unwrap_or_else(|e| e.into_inner())[0] = snap();
}
pub fn window_end() {
    WIN.lock().unwrap_or_else(|e| e.into_inner())[1] = snap();
}

/// The Measure Gameplay / Record Performance line for the last window.
pub fn line(loops: u32) -> String {
    let w = *WIN.lock().unwrap_or_else(|e| e.into_inner());
    line_of(std::array::from_fn(|i| w[1][i].wrapping_sub(w[0][i])), loops)
}

/// PC: the same line over the whole run.
pub fn line_since_start(loops: u32) -> String {
    line_of(snap(), loops)
}

fn line_of(d: [u32; N], loops: u32) -> String {
    let l = loops.max(1) as f64;
    let ms = |v: u32| v as f64 / 1000.0 / l;
    let pl = |v: u32| v as f64 / l;
    let pb = |v: u32| v as f64 / (d[2].max(1) as f64);
    format!(
        "glyph text ({}): glyph draws {:.1}/loop = exact-phase cache hits {:.1} + moving text at a cached 1/{}-pixel phase {:.1} + moving text shifted bilinearly {:.1} + exact builds {:.1} (new or still text {:.1} of which new text near no same glyph last frame {:.1}, moving-text phases {:.1}, stopped text {:.1}; stopped text left moving {:.1}) + fallbacks {:.1}; rebuild ms/loop {:.2} (coverage {:.2}, upload+flush {:.2}, eviction {:.2}), cache flushes {:.1}/loop; per build: {:.0} edges, {:.0} row steps, {:.0} texels ({:.1} exact recomputes, {:.0} exact pixel tests); cache {} entries {} KiB of {} KiB{}{} | display list: loops < 10 ms {}, >= 10 ms {} (avg {:.2} ms)",
        if g::text_on() { "M114 moving text at quantised exact phases, still text exact" } else { "M113 path, m114-text-off" },
        pl(d[0]), pl(d[1]), g::Q.load(Relaxed), pl(d[16]), pl(d[3]),
        pl(d[2]), pl(d[2].wrapping_sub(d[17]).wrapping_sub(d[4])), pl(d[19]), pl(d[17]), pl(d[4]), pl(d[5]), pl(d[14]),
        ms(d[6]), ms(d[7]), ms(d[8]), ms(d[9]), pl(d[10]),
        pb(d[20]), pb(d[21]), pb(d[22]), pb(d[23]), pb(d[24]),
        g13::CACHE_ENTRIES.load(Relaxed), g13::CACHE_BYTES.load(Relaxed) / 1024,
        if g::text_on() { g::CACHE_KIB.load(Relaxed) } else { 256 },
        if d[15] != 0 { format!(", frame set full {}", d[15]) } else { String::new() },
        if d[18] != 0 { format!(", released under memory pressure {} KiB", d[18]) } else { String::new() },
        d[11], d[12], d[13] as f64 / 1000.0 / (d[11] as f64 + d[12] as f64).max(1.0),
    )
}

/// PC verify summary of the moving-text draws (WIIFLASH_M113_VERIFY): alpha differences against the exact coverage at
/// the true phase (0..255 per texel).
pub fn verify_line() -> String {
    let one = |name: &str, v: &g::VStats| {
        let n = v.texels.load(Relaxed).max(1) as f64;
        format!("{name}: {} draws, {} pixels, largest {} of 255, mean {:.3}, > 8: {:.4}%, > 32: {:.4}%",
            v.n.load(Relaxed), v.texels.load(Relaxed), v.max.load(Relaxed), v.sum.load(Relaxed) as f64 / n,
            v.gt8.load(Relaxed) as f64 * 100.0 / n, v.gt32.load(Relaxed) as f64 * 100.0 / n)
    };
    format!("M114 verify: {} | {}", one("quantised phase", &g::V[0]), one("bilinear fallback", &g::V[1]))
}
