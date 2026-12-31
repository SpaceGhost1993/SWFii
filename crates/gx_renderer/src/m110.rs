//! Mission 110: CPU/GPU overlap safety machinery (device-independent part).
//!
//! The overlap itself is in the device: `GxDevice::end_frame` may leave the frame "in flight" (the GPU still draws it
//! and the display copy is queued; `gpu_busy()` is true) and `sync_gpu()` waits until it is finished. The backend keeps
//! every handle the in-flight frame drew (its keep lists, moved aside at end_frame) and releases them only after the
//! sync (`GxRenderBackend::m110_sync`), and it syncs before any operation that frees, reuses, overwrites or reads
//! GPU-visible memory (see the inventory in the M110 report).
//!
//! This module is the CHECK machinery, off by default (cost: one relaxed atomic load per GPU buffer free/write):
//! - read sets: every texture and vertex-array range a frame's draws reference (`note_read`), bounded (`CAP` ranges per
//!   frame, overflow counted, never grown past the cap);
//! - at end_frame the frame's set becomes the in-flight set (sorted, merged); it is cleared when the frame completes;
//! - every free and every CPU write of a GPU buffer (`AlignedBuf` drop / `as_mut_slice`) is checked against the
//!   in-flight set: an overlap is a violation (counted; PC prints the first ones);
//! - poisoning: with checking on, a freed GPU buffer is filled with `POISON` first, so a late GPU read would show up
//!   as wrong pixels (PC simulated GPU: in the screenshot; Wii check mode: on screen).
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Read-set tracking + checks + poisoning on (PC: WIIFLASH_M110_SIM / _CHECK; Wii: m110-overlap-check.txt).
pub static CHECK: AtomicBool = AtomicBool::new(false);
/// Overlap allowed at all (m110-off.txt / m110-overlap-off.txt clear it; the device asks before leaving a frame in flight).
pub static OVERLAP: AtomicBool = AtomicBool::new(true);
pub static VIOLATIONS: AtomicU32 = AtomicU32::new(0);
pub static CHECKS: AtomicU32 = AtomicU32::new(0);
pub static POISONED_KIB: AtomicU32 = AtomicU32::new(0);
pub static READ_OVERFLOW: AtomicU32 = AtomicU32::new(0);
/// Frames left in flight; frames whose release was forced early by memory pressure; handles/buffers held for the
/// in-flight frame (max seen); syncs that found the frame still running (= a real wait).
pub static FRAMES_IN_FLIGHT: AtomicU32 = AtomicU32::new(0);
pub static PRESSURE_DRAINS: AtomicU32 = AtomicU32::new(0);
pub static HELD_MAX: AtomicU32 = AtomicU32::new(0);
pub static HELD_KIB_MAX: AtomicU32 = AtomicU32::new(0);
pub static SYNC_WAITS: AtomicU32 = AtomicU32::new(0);
pub static SYNC_WAIT_US: AtomicU32 = AtomicU32::new(0);
pub static SYNC_WAIT_US_MAX: AtomicU32 = AtomicU32::new(0);
pub static SYNC_CALLS: AtomicU32 = AtomicU32::new(0);

pub const POISON: u8 = 0xA5;
/// Most ranges one frame's read set holds (a frame of SM63 draws ~1-2 thousand); past it the frame is "overflowed"
/// and each further range is counted in READ_OVERFLOW but not tracked (the check is then incomplete, and says so).
pub const CAP: usize = 16384;

struct Sets {
    cur: Vec<(usize, usize)>,
    inflight: Vec<(usize, usize)>,
}
static SETS: Mutex<Sets> = Mutex::new(Sets { cur: Vec::new(), inflight: Vec::new() });

#[inline]
/// Mission 142 (A2): see backend::m142_prewarm.
pub fn m142_prewarm() {
    drop(SETS.lock());
}

pub fn checking() -> bool {
    CHECK.load(Relaxed)
}

/// A draw of the frame being built reads [start, start + len).
pub fn note_read(start: usize, len: usize) {
    if len == 0 || start == 0 {
        return;
    }
    let mut s = SETS.lock().unwrap_or_else(|e| e.into_inner());
    if s.cur.capacity() == 0 {
        s.cur.reserve_exact(CAP);
    }
    if s.cur.len() >= CAP {
        READ_OVERFLOW.fetch_add(1, Relaxed);
        return;
    }
    s.cur.push((start, start + len));
}

/// end_frame: `in_flight` = the frame was left running; its read set becomes the in-flight set. Otherwise (the device
/// finished it synchronously) the set is dropped.
pub fn frame_submitted(in_flight: bool) {
    let mut s = SETS.lock().unwrap_or_else(|e| e.into_inner());
    let Sets { cur, inflight } = &mut *s;
    inflight.clear();
    if in_flight {
        if inflight.capacity() == 0 {
            inflight.reserve_exact(CAP);
        }
        cur.sort_unstable();
        for &(a, b) in cur.iter() {
            match inflight.last_mut() {
                Some(l) if a <= l.1 => l.1 = l.1.max(b),
                _ => inflight.push((a, b)),
            }
        }
    }
    cur.clear();
}

/// The in-flight frame has completed (after a sync): nothing is in flight.
pub fn frame_completed() {
    let mut s = SETS.lock().unwrap_or_else(|e| e.into_inner());
    s.inflight.clear();
}

/// Is [start, start + len) read by the in-flight frame?
pub fn in_flight_overlaps(start: usize, len: usize) -> bool {
    let s = SETS.lock().unwrap_or_else(|e| e.into_inner());
    let end = start + len.max(1);
    // first range whose end is past `start`
    let i = s.inflight.partition_point(|r| r.1 <= start);
    s.inflight.get(i).is_some_and(|r| r.0 < end)
}

/// A free (`what` = 0) or CPU write (1) of [start, start + len): checked against the in-flight read set.
#[cold]
pub fn check(start: usize, len: usize, what: u8) {
    CHECKS.fetch_add(1, Relaxed);
    if in_flight_overlaps(start, len) {
        let n = VIOLATIONS.fetch_add(1, Relaxed) + 1;
        #[cfg(not(target_os = "rvl-ios"))]
        if n <= 20 && std::env::var_os("WIIFLASH_M94_HEAP_LIMIT_KIB").is_none() { // a backtrace allocates (capped runs: count only)
            eprintln!("M110 OVERLAP VIOLATION #{n}: {} of {len} B at {start:#x} while the in-flight frame reads it\n{}",
                if what == 0 { "free" } else { "CPU write" }, std::backtrace::Backtrace::force_capture());
        }
        #[cfg(target_os = "rvl-ios")]
        let _ = (n, what);
    }
}

/// Handles held for the in-flight frame (count, KiB) at the moment it was left running: high-water marks.
pub fn note_held(n: usize, kib: u64) {
    HELD_MAX.fetch_max(n.min(u32::MAX as usize) as u32, Relaxed);
    HELD_KIB_MAX.fetch_max(kib.min(u32::MAX as u64) as u32, Relaxed);
}

pub fn note_wait(us: u64) {
    SYNC_WAITS.fetch_add(1, Relaxed);
    SYNC_WAIT_US.fetch_add(us.min(u32::MAX as u64) as u32, Relaxed);
    SYNC_WAIT_US_MAX.fetch_max(us.min(u32::MAX as u64) as u32, Relaxed);
}

/// Counter snapshot for the Measure "M110" line and the PC harness:
/// [frames in flight, sync calls, real waits, wait us total, wait us max, pressure drains, held max, held KiB max,
///  violations, checks, poisoned KiB, read overflow].
pub fn counters() -> [u64; 12] {
    // 32-bit counters (the Wii has no 64-bit atomics); the Measure line takes wrapping differences.
    [
        FRAMES_IN_FLIGHT.load(Relaxed), SYNC_CALLS.load(Relaxed), SYNC_WAITS.load(Relaxed), SYNC_WAIT_US.load(Relaxed),
        SYNC_WAIT_US_MAX.load(Relaxed), PRESSURE_DRAINS.load(Relaxed), HELD_MAX.load(Relaxed), HELD_KIB_MAX.load(Relaxed),
        VIOLATIONS.load(Relaxed), CHECKS.load(Relaxed), POISONED_KIB.load(Relaxed), READ_OVERFLOW.load(Relaxed),
    ]
    .map(|v| v as u64)
}

/// PC simulated GPU (`SoftDevice` with `m110_sim`): one recorded command of a frame that is rasterised only when the
/// frame "completes" (the next sync), reading the vertex arrays and textures through the same pointers the Wii GPU
/// would use. Indices and direct vertices are copied, as on the Wii (the CPU writes them into the GX FIFO).
pub enum SimCmd {
    Begin([u8; 4]),
    NextPass([u8; 4]),
    Draw(crate::device::DrawParams, SimVerts),
    End,
    /// Mission 118: Stage3D on the GPU (the texture is read through its pointer when the frame completes)
    S3dBegin([f32; 6], u32, u32),
    S3dClear([u8; 4], bool, Option<f32>),
    S3dDraw(crate::s3dgx::P3d, Vec<crate::s3dgx::V3d>),
    S3dEnd,
}
pub enum SimVerts {
    Indexed { ptr: *const u8, len: usize, count: usize, idx: Vec<u16>, uni: Option<[u8; 4]> },
    Direct(Vec<crate::device::GxVertex>),
}
