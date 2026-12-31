//! Mission 147: switches (one empty file in SD:/wiiflash/ or Developer Settings; PC harness env vars) and export lines.
//!   m147-off.txt   every M147 change off at once (= beta 1.46); PC: WIIFLASH_M147_OFF
//! PC only, one change each: WIIFLASH_M147_SHAPE_OFF (A3: shape construction in bounded blocks: segments instead of
//! command lists, path events instead of lyon paths, chunked event queue, split output pieces, fallible conversion,
//! conversion straight from the tag), WIIFLASH_M147_RETRYGATE_OFF (B1: progress-aware retries of incomplete shapes),
//! WIIFLASH_M147_LOAD_OFF (C2: room for a refused movie body, progress-gated parse retries, controlled load failure),
//! WIIFLASH_M147_PACE_OFF (E2: paced AVM1 stream admission: sweep pacing, refusal backoff, no decode that cannot fit).
use std::sync::atomic::Ordering::Relaxed;

fn env_off(name: &str) -> bool {
    std::env::var_os(name).is_some() || std::env::var_os("WIIFLASH_M147_OFF").is_some()
}

pub fn read_env() {
    ruffle_core::loader::wiiflash_m147_load::ON.store(!env_off("WIIFLASH_M147_LOAD_OFF"), Relaxed);
    ruffle_core::wiiflash_m143_pcode::M147_PACE.store(!env_off("WIIFLASH_M147_PACE_OFF"), Relaxed);
    ruffle_render::shape_utils::WIIFLASH_M147_SHAPE.store(!env_off("WIIFLASH_M147_SHAPE_OFF"), Relaxed);
    wiiflash_gx::backend::m147g::ON.store(!env_off("WIIFLASH_M147_RETRYGATE_OFF"), Relaxed);
    wiiflash_gx::backend::m147g::WIN_FULL.store(!env_off("WIIFLASH_M147_LOAD_OFF"), Relaxed);
}

pub fn read_switches_in(dir: &str) {
    let all = crate::devcfg::marker_in(dir, "m147-off.txt");
    ruffle_core::loader::wiiflash_m147_load::ON.store(!all, Relaxed);
    ruffle_core::wiiflash_m143_pcode::M147_PACE.store(!all, Relaxed);
    ruffle_render::shape_utils::WIIFLASH_M147_SHAPE.store(!all, Relaxed);
    wiiflash_gx::backend::m147g::ON.store(!all, Relaxed);
    wiiflash_gx::backend::m147g::WIN_FULL.store(!all, Relaxed);
}

/// The export / harness line.
pub fn line() -> String {
    format!("{} | {} | {} | {} (last pass: {} textures, {} KiB, windows {})", ruffle_core::loader::wiiflash_m147_load::line(),
        ruffle_render::tessellator::m147_stats::line(), ruffle_render::shape_utils::m147_convert::line(),
        wiiflash_gx::backend::m147g::line(), ROOM_TEX.load(Relaxed), ROOM_KIB.load(Relaxed), ROOM_WINDOWS.load(Relaxed))
        + &format!(" | largest live blocks: {}", crate::m45::live_line())
}

pub static ROOM_TEX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static ROOM_KIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static ROOM_WINDOWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static GAP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Mission 147 (C2): one safe-point step for a pending movie load refused its body block (see
/// ruffle_core::loader::wiiflash_m147_load): every PASS_GAP frames while a load waits, optional caches go first (parsed
/// shapes, AVM1 lookup table, predecoded AVM1 streams, kept texture codes: all rebuilt on demand), then the cheapest
/// window of idle textures spanning the block. Counts the pass (the waiting load then probes). Returns true if it ran.
pub fn load_room_step<D: wiiflash_gx::device::GxDevice + 'static>(p: &mut ruffle_core::Player) -> bool {
    use ruffle_core::loader::wiiflash_m147_load as l;
    let need = l::NEED.load(Relaxed);
    if need == 0 || !l::on() {
        GAP.store(0, Relaxed);
        return false;
    }
    if GAP.fetch_add(1, Relaxed) % l::PASS_GAP != 0 {
        return false;
    }
    let mut freed = ruffle_core::shape_cache::trim_to(0);
    freed += ruffle_core::wiiflash_m112::release();
    freed += ruffle_core::wiiflash_m143_pcode::release();
    let (n, b, w) = crate::backend::<D>(p).map_or((0, 0, false), |be| {
        let c = be.m143_release_codes();
        let (n, b, w) = be.m147_make_contiguous(need);
        (n, b + c as u64, w)
    });
    freed += b as usize;
    ROOM_TEX.fetch_add(n, Relaxed);
    ROOM_KIB.fetch_add((freed >> 10) as u32, Relaxed);
    ROOM_WINDOWS.fetch_add(w as u32, Relaxed);
    l::LAST_FREED.store(freed, Relaxed);
    l::PASSES.fetch_add(1, Relaxed);
    true
}

