//! WiiFlash interactive Ruffle player with audio (experiment, Mission #5; based on Mission #4).
//!
//! Real upstream Ruffle (AVM1 + AVM2, device font enabled) rendering through
//! `wiiflash_gx`. Platform-independent pieces (input translation, controls,
//! saves, diagnostics, SWF validation) live here and are exercised on the PC by
//! src/bin/*; the Wii application (selector, play loop, menus) is in `wii`.
#![feature(alloc_error_hook)] // Wii: FATAL screen; PC (M138): the fault-injection harness prints the failing call stack

pub mod audio;
pub mod music;
// Mission 57: GX DMA region (32-byte aligned buffers >= 32 KiB kept out of newlib's heap)
pub mod dmaregion_core;
pub mod dmaregion;
pub mod heapwalk;
pub mod bridge;
pub mod controls;
pub mod gamepad;
pub mod profile_id;
pub mod keyboard;
/// Mission 85: the physical USB keyboard keys of the graphical keyboard mapping screen (one table).
pub mod usb_keys;
pub mod measure;
pub mod flight; // Mission 99: flight recorder
pub mod m94; // Mission 94: memory pressure controller
pub mod m107; // Mission 107: main-loop policies (memory check interval)
pub mod m108; // Mission 108: O(1) memory readings
pub mod m110; // Mission 110: switches + Measure line (overlap in gx_renderer)
pub mod m111; // Mission 111: switches + Measure line
pub mod m112; // Mission 112: switches + Measure line
pub mod m113; // Mission 113: glyph-coverage cliff switch + Measure line
pub mod m114; // Mission 114: moving-text glyph switches + Measure line
pub mod m115; // Mission 115: switches + Measure line
pub mod m116;
pub mod m1161; // Mission 116.1: restart robustness (watchdog, breadcrumbs, switches)
pub mod m1162; // Mission 116.2: silent restart, centred scrollbar handle
pub mod m117; // Mission 117: multi-file games, keyboard + Wii Remote pointer, silent first boot
pub mod m118; // Mission 118: automatic game folders, Run 3 / Stage3D
pub mod m119; // Mission 119: MP3 streaming, media cache limit, Stage3D textures
pub mod m120; // Mission 120: AS3 memory diet
pub mod m121; // Mission 121: AS3 performance barrier (B1 HOME escape)
pub mod m122; // Mission 122: render-target residency, forwarder-aware Exit to HBC
pub mod m123; // Mission 123: AS3 performance and memory architecture (row bands, ...)
pub mod m124; // Mission 124: session memory, allocator, slow-loop attribution, AVM2, Stage3D
pub mod m125; // Mission 125: Stage3D render-to-texture, AVM2, PvZ residency, BitmapData
pub mod m126; // Mission 126: GX render-to-texture, sustained memory, diagnostics
pub mod m127; // Mission 127: AVM2 compare-and-branch fusion, ...
pub mod m128; // Mission 128: AVM2 execution / memory architecture
pub mod m129; // Mission 129: second-generation execution architecture
pub mod m133; // Mission 133: community compatibility fixes (switches)
pub mod m134; // Mission 134: texture memory / rendering (switches)
pub mod m136; // Mission 136: gradient bakes / memory (switches)
pub mod m137; // Mission 137: memory architecture / rendering integrity (switches)
pub mod m138; // Mission 138: allocation resilience / session reliability (switches)
pub mod m139;
pub mod m139pool;
pub mod m140; // Mission 139: allocation safety / memory architecture (switches)
pub mod m141; // Mission 141: physical-evidence fixes, Developer Settings (switches)
pub mod m142; // Mission 142: session memory, tiles, AVM1, textures, fatal allocations (switches)
pub mod m143; // Mission 143: AVM1 predecoded streams, texture backing, tile sampling, blend modes (switches)
pub mod m144; // Mission 144: physical-Wii recovery (switches, export line)
pub mod m145; // Mission 145: performance switches (native AVM1)
pub mod m146; // Mission 146: switches + export lines (localized invalidation, ...)
pub mod m147; // Mission 147: switches + export lines (bounded shape construction, shape retry gate, ...)
pub mod m148; // Mission 148: switches + export lines (banded BitmapData writes, ...)
pub mod m149; // Mission 149: switches + export lines (segmented SWF bodies, ...)
pub mod m150; // Mission 150: switches + export line
pub mod m151; // Mission 151: switches + export line
pub mod m152; // Mission 152: switches + export line
#[cfg(test)]
extern crate alloc;
pub mod m153; // Mission 153: switches + export line
pub mod m154; // Mission 154: switches + export line
pub mod m1551;
pub mod m1552; // Mission 155.2: switch
pub mod m156; // Mission 156: switch, report line
pub mod bundle; // Mission 155.1: switches
pub mod m155; // Mission 155: switches + export line
#[cfg(test)]
#[path = "../lyon_tessellation-m142/src/scratch.rs"]
mod m153_scratch_tests; // that crate's tests cannot be built offline
mod m153_fixture; // Mission 153 (A2/C4, region-tests binary only): the physical FATAL state of beta 1.52
pub mod m152t; // Mission 152 (D1): loading-episode summaries
pub mod m145d; // Mission 145 (I): automatic diagnostics policy (public defaults off), storage budget, retention
pub mod m144k; // Mission 144 (K): crash-surviving checkpoints, interrupted-session detection, crash-report reserve
pub mod devcfg; // Mission 141 (H): Developer Settings file + marker routing
mod m136_fixture; // Mission 136 (region-tests binary only): gradient rebake under synthetic fragmentation
mod m147_fixture; // Mission 147 (A3, region-tests binary only): FPAW2 shapes under synthetic fragmentation
mod m147c_fixture; // Mission 147 (C2): room for a refused movie body (region-tests only)
mod m148a_fixture; // Mission 148 (A4): a 2880x1501 BitmapData under fragmentation (region-tests only)
#[cfg(test)]
mod m149_tests; // Mission 149 (A5): segmented bodies of real game files (read only)
mod m149a_fixture; // Mission 149 (A5): segmented bodies under fragmentation (region-tests only)
#[cfg(test)]
mod m149e_fixture; // Mission 149 (E1): floodFill refused under memory pressure (region-tests only)
pub mod m130; // Mission 130: memory and execution architecture (census driver, switches)
pub mod m127timing; // Mission 127: per-update timing log of an M113 replay
pub mod m124pool; // Mission 124 (D): small-object pool in front of newlib
pub mod spill; // Mission 118 (R4): large media payloads of the root SWF on the SD card
pub mod gamefolder; // Mission 117: game folders with swfii.txt
pub mod m113replay; // Mission 113 (O2): Wii replay of M105 input recordings
pub mod m96; // Mission 96: memory stability across and inside games
pub mod m98; // Mission 98: game-session memory
#[cfg(not(target_os = "rvl-ios"))]
pub mod wiimodel; // Mission 115: PC Wii memory model (two arenas, newlib-style malloc)
pub mod pacing;
pub mod menu;
pub mod player2; // Mission 89: optional Player 2
pub mod browser;
pub mod appdir; // Mission 111: the app folder (themes/, browser/, mapping/)
pub mod load_error;
pub mod recorder;
pub mod inputrec; // Mission 105: input record / replay
pub mod wprof; // Mission 104: sampling profiler (Record Performance option)
pub mod twips_selftest;
pub mod osk;
pub mod ui;
pub mod diag;
pub mod locale;
pub mod navigator;
pub mod storage;
#[cfg(target_os = "rvl-ios")]
mod wii;

use controls::{Action, Controls, bit};
use ruffle_core::config::Letterbox;
use ruffle_core::events::MouseButton;
use ruffle_core::tag_utils::SwfMovieData;
use ruffle_core::{Player, PlayerBuilder, PlayerEvent};
use std::alloc::{GlobalAlloc, Layout, System};
use std::any::Any;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wiiflash_gx::GxRenderBackend;
use wiiflash_gx::device::GxDevice;

// ------------------------------------------------------------------ allocator
/// Counts live Rust heap bytes (incl. GX vertex/texture buffers) and enforces
/// an optional explicit budget (same implementation as Missions #2/#3).
pub struct CountingAlloc;
static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static LIMIT: AtomicUsize = AtomicUsize::new(0);

/// Mission 45: what the allocator saw when an allocation failed, and the most recent large allocations. Fixed-size
/// statics written with atomics only, so they are safe inside the allocator and the out-of-memory hook (no heap use).
/// Records written by two threads at once can mix fields (diagnostic only). Normal-path cost: one size comparison.
pub mod m100;
/// Mission 101 (A3): PC-only page-access trace of the SWF body (Windows; off unless WIIFLASH_M101_TRACE is set).
#[cfg(windows)]
pub mod m101_trace;
pub mod m45 {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    #[allow(clippy::declare_interior_mutable_const)]
    const Z: AtomicUsize = AtomicUsize::new(0);
    /// Allocations of at least this size are recorded in the ring.
    pub const BIG: usize = 256 << 10;
    pub const RING: usize = 8;
    pub const KINDS: [&str; 4] = ["?", "alloc", "zeroed", "realloc"];
    pub const REASONS: [&str; 3] = ["?", "Rust budget", "malloc returned NULL"];
    /// Number of failed allocations so far (handled ones included, e.g. a GX buffer that was refused gracefully).
    pub static FAILS: AtomicUsize = Z;
    /// Last failure: size, align, kind (1 alloc, 2 zeroed, 3 realloc), reason (1 budget, 2 malloc), Rust heap at the
    /// failure, play-loop number, Ruffle profiler category.
    pub static FAIL: [AtomicUsize; 7] = [Z; 7];
    /// Ring of large allocations: sequence, size, align, kind, Rust heap after, play-loop number, profiler category.
    pub static BIG_SEQ: AtomicUsize = Z;
    #[allow(clippy::declare_interior_mutable_const)]
    const ROW: [AtomicUsize; 7] = [Z; 7];
    pub static BIG_RING: [[AtomicUsize; 7]; RING] = [ROW; RING];
    /// Current play-loop number (set by the Wii play loop).
    pub static LOOP: AtomicUsize = Z;
    /// Optional `fn()` called right after a failure, before anything else runs (Wii: measures malloc's state then).
    /// It must not use the Rust heap.
    pub static PROBE: AtomicUsize = Z;

    /// Mission 46: for the last failure, the old block's size and address (realloc; 0 otherwise) and the failing
    /// thread (see THREAD_FN; 0 if unknown).
    pub static FAIL_OLD: [AtomicUsize; 3] = [Z; 3];
    /// Mission 100: refusals by reason so far [-, Rust budget, malloc], and for the last refusal: the budget in force,
    /// the overflow tiers' outcome (crate::m100::ovf_text; 0 = not tried) and newlib's sbrk failures at that moment.
    pub static FAIL_BY: [AtomicUsize; 3] = [Z; 3];
    pub static FAIL_M100: [AtomicUsize; 3] = [Z; 3];
    /// Optional `fn() -> usize` giving the current thread's id (Wii: the kernel thread pointer). No heap use.
    pub static THREAD_FN: AtomicUsize = Z;
    /// Thread ids registered by name: [Ruffle play thread, audio mixer thread].
    pub static THREADS: [AtomicUsize; 2] = [Z; 2];
    pub fn thread_id() -> usize {
        let f = THREAD_FN.load(Relaxed);
        if f == 0 {
            return 0;
        }
        // SAFETY: only ever set from a `fn() -> usize` by `set_thread_fn`.
        let f: fn() -> usize = unsafe { std::mem::transmute::<usize, fn() -> usize>(f) };
        f()
    }
    pub fn set_thread_fn(f: fn() -> usize) {
        THREAD_FN.store(f as usize, Relaxed);
    }
    /// Called at the start of a named thread: 0 = Ruffle play thread, 1 = audio mixer.
    pub fn register_thread(slot: usize) {
        THREADS[slot].store(thread_id(), Relaxed);
    }
    fn category() -> usize {
        ruffle_core::wiiflash_profile::CURRENT.load(Relaxed) as usize
    }
    #[cold]
    #[inline(never)]
    pub(crate) fn failed(size: usize, align: usize, kind: usize, reason: usize, cur: usize, old: usize, ptr: usize) {
        for (f, v) in FAIL.iter().zip([size, align, kind, reason, cur, LOOP.load(Relaxed), category()]) {
            f.store(v, Relaxed);
        }
        for (f, v) in FAIL_OLD.iter().zip([old, ptr, thread_id()]) {
            f.store(v, Relaxed);
        }
        FAILS.fetch_add(1, Relaxed);
        FAIL_BY[reason.min(2)].fetch_add(1, Relaxed);
        let ovf = if reason == 2 { crate::dmaregion::take_last_ovf() } else { 0 };
        for (f, v) in FAIL_M100.iter().zip([super::heap_limit(), ovf, super::m100_sbrk_fails()]) {
            f.store(v, Relaxed);
        }
        let p = PROBE.load(Relaxed);
        if p != 0 {
            // SAFETY: only ever set from a `fn()` by `set_probe`.
            let f: fn() = unsafe { std::mem::transmute::<usize, fn()>(p) };
            f();
        }
    }
    /// Mission 147 (D1): the largest LIVE Rust allocations of at least BIG bytes with their owner category (memtag at the
    /// allocation) and play loop: a fixed table (no allocation), entries removed when freed. When full, a new block
    /// replaces the smallest one if larger (so the table holds the largest blocks made since it last had room). Shown on
    /// the FATAL screen / exports: the beta 1.46 FATAL listed live blocks of 8,861 / 1,025 / 723 KiB with no owner.
    pub const LIVE_N: usize = 16;
    pub static LIVE: [[AtomicUsize; 4]; LIVE_N] = [const { [Z; 4] }; LIVE_N];
    #[cold]
    #[inline(never)]
    pub(crate) fn live_add(p: usize, size: usize) {
        let tag = ruffle_core::memtag::current() as usize;
        let (mut slot, mut small) = (usize::MAX, usize::MAX);
        for (i, e) in LIVE.iter().enumerate() {
            let z = e[1].load(Relaxed);
            if z == 0 {
                slot = i;
                break;
            }
            if z < small {
                small = z;
                slot = i;
            }
        }
        if slot == usize::MAX || (LIVE[slot][1].load(Relaxed) != 0 && small >= size) {
            return;
        }
        let e = &LIVE[slot];
        e[0].store(p, Relaxed);
        e[1].store(size, Relaxed);
        e[2].store(tag, Relaxed);
        e[3].store(LOOP.load(Relaxed), Relaxed);
    }
    #[cold]
    #[inline(never)]
    pub(crate) fn live_del(p: usize) {
        for e in LIVE.iter() {
            if e[0].load(Relaxed) == p && e[1].load(Relaxed) != 0 {
                e[1].store(0, Relaxed);
                e[0].store(0, Relaxed);
                return;
            }
        }
    }
    /// "8861 KiB SWF_LOAD (loop 12), ..." largest first. Allocation-free formatting is not needed here (report time).
    pub fn live_line() -> String {
        let mut v: [(usize, usize, usize); LIVE_N] = [(0, 0, 0); LIVE_N];
        for (i, e) in LIVE.iter().enumerate() {
            v[i] = (e[1].load(Relaxed), e[2].load(Relaxed), e[3].load(Relaxed));
        }
        v.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        let parts: Vec<String> = v.iter().filter(|x| x.0 != 0).take(8)
            .map(|&(z, t, l)| format!("{} KiB {} (loop {l})", z >> 10, ruffle_core::memtag::NAMES.get(t).copied().unwrap_or("?")))
            .collect();
        if parts.is_empty() { "none".into() } else { parts.join(", ") }
    }
    #[cold]
    #[inline(never)]
    pub(crate) fn big(size: usize, align: usize, kind: usize, cur: usize) {
        let seq = BIG_SEQ.fetch_add(1, Relaxed) + 1;
        let row = &BIG_RING[seq % RING];
        for (f, v) in row.iter().zip([seq, size, align, kind, cur, LOOP.load(Relaxed), category()]) {
            f.store(v, Relaxed);
        }
        #[cfg(not(target_os = "rvl-ios"))]
        m52_call(kind, size, align, cur);
    }
    /// Mission 52 (PC harness only; not compiled for the Wii): optional `fn(kind, size, align, heap after, category)`
    /// called after every allocation of at least BIG bytes (kind 1 alloc, 2 zeroed, 3 realloc) and every free of one
    /// (kind 4), to see which code makes the large renderer allocations seen on the Wii and how long they live.
    #[cfg(not(target_os = "rvl-ios"))]
    pub static M52_HOOK: AtomicUsize = Z;
    #[cfg(not(target_os = "rvl-ios"))]
    #[cold]
    #[inline(never)]
    pub(crate) fn m52_call(kind: usize, size: usize, align: usize, cur: usize) {
        let h = M52_HOOK.load(Relaxed);
        if h != 0 {
            // SAFETY: only ever set from a `fn(usize, usize, usize, usize, usize)` by the PC harness.
            let f: fn(usize, usize, usize, usize, usize) = unsafe { std::mem::transmute::<usize, _>(h) };
            f(kind, size, align, cur, category());
        }
    }
    /// Mission 54 (PC harness only): every allocation, free and realloc of at least M54_EV_MIN bytes (old or new size)
    /// goes to the hook set by the harness: kind (1 alloc, 2 zeroed, 3 realloc, 4 free), new pointer, new size, old
    /// pointer, old size. M54_ALLOCS counts every allocation (alloc, zeroed, realloc). Not compiled for the Wii.
    #[cfg(not(target_os = "rvl-ios"))]
    pub static M54_EV_MIN: AtomicUsize = AtomicUsize::new(usize::MAX);
    #[cfg(not(target_os = "rvl-ios"))]
    pub static M54_EV_HOOK: AtomicUsize = Z;
    #[cfg(not(target_os = "rvl-ios"))]
    pub static M54_ALLOCS: AtomicUsize = Z;
    #[cfg(not(target_os = "rvl-ios"))]
    #[inline]
    pub(crate) fn m54_ev(kind: usize, p: usize, size: usize, q: usize, old: usize) {
        // Mission 57 (PC only): bits 8+ of `kind` carry the layout alignment (the event log replays newlib's memalign).
        if kind & 0xff != 4 {
            M54_ALLOCS.fetch_add(1, Relaxed);
        }
        if size.max(old) >= M54_EV_MIN.load(Relaxed) {
            let h = M54_EV_HOOK.load(Relaxed);
            if h != 0 {
                // SAFETY: only ever set from a `fn(usize, usize, usize, usize, usize)` by the PC harness.
                let f: fn(usize, usize, usize, usize, usize) = unsafe { std::mem::transmute::<usize, _>(h) };
                f(kind, p, size, q, old);
            }
        }
    }
    pub fn set_probe(f: fn()) {
        PROBE.store(f as usize, Relaxed);
    }
    /// Mission 46: live Rust bytes and blocks by size class (class = bit length of the requested size, capped at
    /// CLASSES - 1), to compare with newlib's in-use chunks by the same classes (heap walk). Requested sizes, no
    /// headers. Two relaxed atomic adds per allocation and per free.
    pub const CLASSES: usize = 24;
    pub static CLS_B: [AtomicUsize; CLASSES] = [Z; CLASSES];
    pub static CLS_N: [AtomicUsize; CLASSES] = [Z; CLASSES];
    #[inline]
    pub fn class(n: usize) -> usize {
        ((usize::BITS - n.leading_zeros()) as usize).min(CLASSES - 1)
    }
    #[inline]
    pub(crate) fn cls_add(n: usize) {
        let c = class(n);
        CLS_B[c].fetch_add(n, Relaxed);
        CLS_N[c].fetch_add(1, Relaxed);
        #[cfg(not(target_os = "rvl-ios"))]
        CHURN[c].fetch_add(1, Relaxed);
    }
    /// Mission 108 (O2b), PC harness only: allocations by size class since the last take (churn, not live).
    #[cfg(not(target_os = "rvl-ios"))]
    pub static CHURN: [AtomicUsize; CLASSES] = [Z; CLASSES];
    #[inline]
    pub(crate) fn cls_sub(n: usize) {
        let c = class(n);
        CLS_B[c].fetch_sub(n, Relaxed);
        CLS_N[c].fetch_sub(1, Relaxed);
    }
    /// Large allocations, oldest first (at most RING), as [seq, size, align, kind, heap after, loop, category].
    pub fn recent_big() -> impl Iterator<Item = [usize; 7]> {
        let last = BIG_SEQ.load(Relaxed);
        (last.saturating_sub(RING - 1)..=last).filter(|&s| s > 0).map(|s| {
            let r = &BIG_RING[s % RING];
            std::array::from_fn(|i| r[i].load(Relaxed))
        })
    }
}

// Without "memprof": plain counting (the Wii build). With "memprof" (PC
// harness only): every block gets a header (max(16, align) bytes before the
// user pointer, tag in its last byte), so live bytes can be attributed to the
// subsystem tag active when the block was allocated (ruffle_core::memtag /
// wiiflash_gx::memtag). Header bytes are NOT included in the counts.
#[cfg(feature = "memprof")]
pub mod memprof {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    pub const N: usize = ruffle_core::memtag::COUNT;
    #[allow(clippy::declare_interior_mutable_const)]
    const Z: AtomicUsize = AtomicUsize::new(0);
    pub static CUR: [AtomicUsize; N] = [Z; N];
    pub static PEAK: [AtomicUsize; N] = [Z; N];
    pub static ALLOCS: [AtomicUsize; N] = [Z; N];
    pub static BYTES_IN: [AtomicUsize; N] = [Z; N];
    pub static BYTES_OUT: [AtomicUsize; N] = [Z; N];
    /// Largest single allocation per tag.
    pub static MAX_ONE: [AtomicUsize; N] = [Z; N];
    /// Per-tag live bytes at the moment of the total peak (refreshed whenever the
    /// total peak grows by >= 256 KiB).
    pub static AT_PEAK: [AtomicUsize; N] = [Z; N];
    pub static SNAP_TOTAL: AtomicUsize = AtomicUsize::new(0);
    pub static BLOCKS: AtomicUsize = AtomicUsize::new(0);
    /// Mission 31 (PC harness only): every block records the epoch it was born in (second-last header byte), so
    /// blocks born while a game ran and still alive after its unload can be counted exactly. Set by the harness.
    pub const EPOCHS: usize = 64;
    pub static EPOCH: AtomicUsize = AtomicUsize::new(0);
    #[allow(clippy::declare_interior_mutable_const)]
    const ZT: [AtomicUsize; N] = [Z; N];
    pub static EP_N: [AtomicUsize; EPOCHS] = [Z; EPOCHS];
    pub static EP_B: [AtomicUsize; EPOCHS] = [Z; EPOCHS];
    pub static EP_TAG_N: [[AtomicUsize; N]; EPOCHS] = [ZT; EPOCHS];
    pub static EP_TAG_B: [[AtomicUsize; N]; EPOCHS] = [ZT; EPOCHS];
    #[inline]
    pub fn epoch() -> usize {
        EPOCH.load(Relaxed) % EPOCHS
    }
    pub fn ep_alloc(e: usize, t: usize, n: usize) {
        EP_N[e].fetch_add(1, Relaxed);
        EP_B[e].fetch_add(n, Relaxed);
        EP_TAG_N[e][t].fetch_add(1, Relaxed);
        EP_TAG_B[e][t].fetch_add(n, Relaxed);
    }
    pub fn ep_free(e: usize, t: usize, n: usize) {
        EP_N[e].fetch_sub(1, Relaxed);
        EP_B[e].fetch_sub(n, Relaxed);
        EP_TAG_N[e][t].fetch_sub(1, Relaxed);
        EP_TAG_B[e][t].fetch_sub(n, Relaxed);
    }
    #[inline]
    pub fn tag() -> usize {
        let g = wiiflash_gx::memtag::current();
        (if g != 0 { g } else { ruffle_core::memtag::current() }) as usize % N
    }
    /// Mission 120 (M1): header size = alignment of the whole block. On the Wii a block aligned to at most 8 now gets
    /// an 8-byte header, so it still goes through plain malloc like in the normal build (a 16-byte header forced
    /// memalign(16) for EVERY block, which left ~113k 24-byte holes in Run 3 and made memprof fragmentation unlike the
    /// normal build). PC unchanged (16).
    #[cfg(target_os = "rvl-ios")]
    pub const MIN_HDR: usize = 8;
    #[cfg(not(target_os = "rvl-ios"))]
    pub const MIN_HDR: usize = 16;
    /// Mission 120: marker byte at user-3, so a heap walk can find the tag of any chunk (tools/m120_chunkowners.py).
    pub const MARK: u8 = 0xA5;
    #[inline]
    pub fn off(align: usize) -> usize {
        align.max(MIN_HDR)
    }
    pub fn on_alloc(t: usize, n: usize) {
        let c = CUR[t].fetch_add(n, Relaxed) + n;
        PEAK[t].fetch_max(c, Relaxed);
        ALLOCS[t].fetch_add(1, Relaxed);
        BYTES_IN[t].fetch_add(n, Relaxed);
        MAX_ONE[t].fetch_max(n, Relaxed);
    }
    pub fn on_free(t: usize, n: usize) {
        CUR[t].fetch_sub(n, Relaxed);
        BYTES_OUT[t].fetch_add(n, Relaxed);
    }
    /// Mission 46 (PC memory-profiler build only): when `TRACE_SIZE` is set (harness env WIIFLASH_TRACE_SIZE), every
    /// realloc to exactly that size prints its call stack, to find which code makes a size seen on the Wii.
    pub static TRACE_SIZE: [AtomicUsize; 2] = [Z, Z];
    pub static TRACE_LEFT: AtomicUsize = Z;
    std::thread_local! { static IN_TRACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    pub fn trace_size(new: usize, align: usize, old: usize, tag: usize) {
        // TRACE_SIZE = [1, n]: range mode, every realloc growing to 64 KiB ..= n bytes.
        let range = TRACE_SIZE[0].load(Relaxed) == 1 && new > old && new >= 64 << 10 && new <= TRACE_SIZE[1].load(Relaxed);
        if (!range && !TRACE_SIZE.iter().any(|s| s.load(Relaxed) == new)) || TRACE_LEFT.load(Relaxed) == 0 {
            return;
        }
        if IN_TRACE.with(|g| g.replace(true)) {
            return;
        }
        TRACE_LEFT.fetch_sub(1, Relaxed);
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        let keep: Vec<&str> = bt.lines().filter(|l| l.contains("ruffle") || l.contains("wiiflash") || l.contains("swf::") || l.contains("lyon") || l.contains("at ")).take(40).collect();
        eprintln!("m46trace: realloc {old} -> {new} align {align} tag {} frame {}\n{}", ruffle_core::memtag::NAMES[tag],
                  TRACE_FRAME.load(Relaxed), keep.join("\n"));
        IN_TRACE.with(|g| g.set(false));
    }
    pub static TRACE_FRAME: AtomicUsize = Z;
    /// Mission 120 (PC memory-profiler build only): backtraces of the first WIIFLASH_M120_TRACE_N (default 20)
    /// allocations of at least WIIFLASH_M120_TRACE_MIN bytes (default 512) made under memtag WIIFLASH_M120_TRACE_TAG.
    #[cfg(not(target_os = "rvl-ios"))]
    pub static M120_TRACE: [AtomicUsize; 5] = [AtomicUsize::new(usize::MAX), Z, Z, Z, Z];
    #[cfg(not(target_os = "rvl-ios"))]
    pub fn m120_trace_init() {
        let get = |k: &str, d: usize| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        if std::env::var_os("WIIFLASH_M120_TRACE_TAG").is_some() {
            M120_TRACE[0].store(get("WIIFLASH_M120_TRACE_TAG", usize::MAX), Relaxed);
            M120_TRACE[1].store(get("WIIFLASH_M120_TRACE_MIN", 512), Relaxed);
            M120_TRACE[2].store(get("WIIFLASH_M120_TRACE_N", 20), Relaxed);
            M120_TRACE[3].store(get("WIIFLASH_M120_TRACE_EVERY", 1).max(1), Relaxed);
        }
    }
    #[cfg(not(target_os = "rvl-ios"))]
    pub fn m120_trace(tag: usize, size: usize) {
        if tag != M120_TRACE[0].load(Relaxed) || size < M120_TRACE[1].load(Relaxed) || M120_TRACE[2].load(Relaxed) == 0 {
            return;
        }
        if M120_TRACE[4].fetch_add(1, Relaxed) % M120_TRACE[3].load(Relaxed).max(1) != 0 {
            return;
        }
        if IN_TRACE.with(|g| g.replace(true)) {
            return;
        }
        M120_TRACE[2].fetch_sub(1, Relaxed);
        // Mission 151R: the trace's own memory (symbolization) stays outside the M115 Wii model
        super::m151r_host_scope(|| {
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        let keep: Vec<&str> = bt.lines().filter(|l| l.contains(": ") && !l.contains(": std::") && !l.contains(": core::") && !l.contains(": alloc::") && !l.contains("backtrace")).take(24).collect();
        eprintln!("m120trace: alloc {size} tag {}
{}", ruffle_core::memtag::NAMES[tag], keep.join("
"));
        });
        IN_TRACE.with(|g| g.set(false));
    }
    /// Mission 49 (PC memory-profiler build only): allocation event log for blocks of at least `EV_MIN` bytes
    /// (0 = off). Fixed static storage, no allocation inside the allocator. Entry: [kind 1 alloc / 2 free /
    /// 3 realloc, size (new size for realloc), old size, Rust live bytes after the event, tag].
    pub const EV_CAP: usize = 4096;
    #[allow(clippy::declare_interior_mutable_const)]
    const ZE: [AtomicUsize; 5] = [Z, Z, Z, Z, Z];
    pub static EV: [[AtomicUsize; 5]; EV_CAP] = [ZE; EV_CAP];
    pub static EV_N: AtomicUsize = Z;
    pub static EV_MIN: AtomicUsize = Z;
    #[inline]
    pub fn ev(kind: usize, size: usize, old: usize, tag: usize) {
        let min = EV_MIN.load(Relaxed);
        if min == 0 || size.max(old) < min {
            return;
        }
        let i = EV_N.fetch_add(1, Relaxed);
        if i < EV_CAP {
            for (k, v) in [kind, size, old, super::heap_current(), tag].into_iter().enumerate() {
                EV[i][k].store(v, Relaxed);
            }
        }
    }
    pub fn maybe_snapshot(total: usize) {
        if total >= SNAP_TOTAL.load(Relaxed) + (256 << 10) {
            SNAP_TOTAL.store(total, Relaxed);
            for i in 0..N {
                AT_PEAK[i].store(CUR[i].load(Relaxed), Relaxed);
            }
        }
    }
    pub fn reset_peaks() {
        for i in 0..N {
            PEAK[i].store(CUR[i].load(Relaxed), Relaxed);
            AT_PEAK[i].store(CUR[i].load(Relaxed), Relaxed);
        }
        SNAP_TOTAL.store(super::heap_current(), Relaxed);
    }
    /// (name, current, peak, at_total_peak, allocations, bytes allocated, bytes freed)
    pub fn rows() -> Vec<(&'static str, usize, usize, usize, usize, usize, usize)> {
        (0..N)
            .map(|i| {
                (ruffle_core::memtag::NAMES[i], CUR[i].load(Relaxed), PEAK[i].load(Relaxed), AT_PEAK[i].load(Relaxed),
                 ALLOCS[i].load(Relaxed), BYTES_IN[i].load(Relaxed), BYTES_OUT[i].load(Relaxed))
            })
            .collect()
    }
}

/// Mission 102 (PC harness only, WIIFLASH_M102_LIMIT_EXCL_HARNESS=1, opt-in): the heap limit ignores the PC harness's own
/// buffers (the CPU stand-in for the Wii's GPU framebuffers, captured audio), which do not exist in the Wii's Rust heap.
/// The harness wraps those allocations in `m102_harness_alloc` (never refused, their net bytes recorded and subtracted).
/// Off by default: earlier constrained tests (SM63 66 MiB) keep their exact conditions.
#[cfg(not(target_os = "rvl-ios"))]
pub static M102_EXCL_HARNESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(not(target_os = "rvl-ios"))]
static M102_IN_HARNESS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0); // nesting depth
#[cfg(not(target_os = "rvl-ios"))]
static M102_HARNESS_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Mission 102 (PC model, WIIFLASH_M102_LARGE_RESERVE_KIB, default 0 = off): allocations of 64 KiB or more are refused
/// when they would leave less than this many bytes under the heap limit. Stands for the Wii heap's fragmentation, which
/// refuses large blocks (newlib "refused by malloc") while small allocations still fit; the PC limit is a plain counter.
#[cfg(not(target_os = "rvl-ios"))]
pub static M102_LARGE_RESERVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// The PC model's large-allocation reserve in bytes (always 0 on the Wii).
pub fn m102_large_reserve() -> usize {
    #[cfg(not(target_os = "rvl-ios"))]
    return M102_LARGE_RESERVE.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(target_os = "rvl-ios")]
    return 0;
}

/// Mission 151R (PC): harness-only buffers stay outside the M115 Wii model (WIIFLASH_M151R_MODEL_HARNESS_IN=1 = the old
/// behaviour, for comparisons with earlier model results).
#[cfg(not(target_os = "rvl-ios"))]
pub static M151R_MODEL_HARNESS_OUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 102 (PC): run a harness-only allocation outside the heap limit (see M102_EXCL_HARNESS).
#[cfg(not(target_os = "rvl-ios"))]
pub fn m102_harness_alloc<R>(f: impl FnOnce() -> R) -> R {
    // Mission 138 (D): the scope also marks harness-only buffers for the fault injection (never refused there).
    let excl = M102_EXCL_HARNESS.load(Relaxed);
    // Mission 151R: also under the M115 Wii memory model. Before, the scope was skipped there, so the harness's own
    // buffers (the captured audio grows ~172 KiB per second of game) lived inside the modelled Wii heap; a long model
    // run then failed on a 12.5 MiB harness PCM resize (FPAW2, runs/m151r/m5-h4bt) and model fragmentation was skewed.
    if !excl && !m138_fault::active() && !(M151R_MODEL_HARNESS_OUT.load(Relaxed) && wiimodel::ON.load(Relaxed)) {
        return f();
    }
    // Only the outermost scope records the net change (a nested scope is part of it).
    let outer = M102_IN_HARNESS.fetch_add(1, Relaxed) == 0;
    let before = CUR.load(Relaxed);
    let r = f();
    let after = CUR.load(Relaxed);
    if outer && excl {
        M102_HARNESS_BYTES.fetch_add(after.wrapping_sub(before), Relaxed);
    }
    M102_IN_HARNESS.fetch_sub(1, Relaxed);
    r
}

/// Mission 151R (PC diagnostic): run `f` with every allocation on the host allocator (outside the Wii model).
#[cfg(not(target_os = "rvl-ios"))]
pub fn m151r_host_scope<R>(f: impl FnOnce() -> R) -> R {
    M102_IN_HARNESS.fetch_add(1, Relaxed);
    let r = f();
    M102_IN_HARNESS.fetch_sub(1, Relaxed);
    r
}

/// Mission 115 (PC): inside a harness-only allocation scope (those stay outside the Wii memory model).
#[cfg(not(target_os = "rvl-ios"))]
#[inline]
pub fn m102_in_harness() -> bool {
    M102_IN_HARNESS.load(Relaxed) != 0
}

/// Mission 102 (PC): harness bytes excluded from the limit.
#[cfg(not(target_os = "rvl-ios"))]
pub fn m102_harness_bytes() -> usize {
    M102_HARNESS_BYTES.load(Relaxed)
}

/// Bytes the heap limit is compared with (= heap_current() on the Wii).
#[inline]
fn limit_use() -> usize {
    let c = CUR.load(Relaxed);
    #[cfg(not(target_os = "rvl-ios"))]
    if M102_EXCL_HARNESS.load(Relaxed) {
        return c.saturating_sub(M102_HARNESS_BYTES.load(Relaxed));
    }
    c
}

/// Mission 102: heap use as the limit sees it (heap_current() except in the opt-in PC mode above).
pub fn heap_current_for_limit() -> usize {
    limit_use()
}

/// Mission 138 (D): PC-only allocation fault injection (never compiled for the Wii). It refuses REAL allocations made by
/// the real engine paths, so a sweep of the game library shows which paths survive a refusal (fallible handling,
/// recovery, deferral) and which end the program. Modes (PC harness environment, see player-host-run.rs):
/// MAXBLOCK = refuse every request larger than N bytes (the Wii's "largest free block" stand-in: 287 KiB after SM63's
/// level 1, 80 KiB in owner export 23); EXACT = refuse requests of exactly N bytes, LEFT times; EVERY = refuse every
/// k-th request of at least MIN bytes. All are inactive before play-loop AFTER (the SWF body and the first frames load
/// on a fresh heap on the Wii too), and inactive while the PC harness allocates its own buffers.
#[cfg(not(target_os = "rvl-ios"))]
pub mod m138_fault {
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
    pub static MAXBLOCK: AtomicUsize = AtomicUsize::new(0);
    pub static AFTER: AtomicUsize = AtomicUsize::new(0);
    pub static EXACT: AtomicUsize = AtomicUsize::new(0);
    pub static EXACT_LEFT: AtomicU32 = AtomicU32::new(0);
    /// Mission 139 (J2): EXACT refuses only requests of this alignment (0 = any), e.g. 32 = GX texture buffers.
    pub static EXACT_ALIGN: AtomicUsize = AtomicUsize::new(0);
    pub static EVERY: AtomicU32 = AtomicU32::new(0);
    pub static EVERY_MIN: AtomicUsize = AtomicUsize::new(0);
    static EVERY_N: AtomicU32 = AtomicU32::new(0);
    /// refusals made, their bytes, and the largest refused request
    pub static REFUSED: AtomicU32 = AtomicU32::new(0);
    pub static REFUSED_KIB: AtomicUsize = AtomicUsize::new(0);
    pub static REFUSED_MAX: AtomicUsize = AtomicUsize::new(0);
    /// Mission 144 (J1): SITE mode: requests of at least SITE_MIN bytes whose call stack contains the SITE text (a
    /// function path, e.g. "decode_png") are counted (SITE_HITS: proof the path ran) and, after SITE_SKIP hits, refused
    /// SITE_LEFT times. The stack is resolved per candidate request (slow: choose SITE_MIN accordingly); the check's own
    /// allocations are not checked again.
    pub static SITE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    pub static SITE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    pub static SITE_MIN: AtomicUsize = AtomicUsize::new(0);
    pub static SITE_SKIP: AtomicU32 = AtomicU32::new(0);
    pub static SITE_LEFT: AtomicU32 = AtomicU32::new(0);
    /// [candidate requests checked, hits (stack matched), refused at the site]
    pub static SITE_STATS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
    pub static SITE_LAST_HIT: AtomicUsize = AtomicUsize::new(0);
    thread_local! { static IN_CHECK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    /// Mission 155.2 (PC test): inside code that makes sure of its room first (a refusal between the check and the use
    /// cannot happen on the single play thread; injected there it shows nothing).
    fn prechecked() -> bool {
        if IN_CHECK.with(|c| c.replace(true)) {
            return true;
        }
        let s = std::backtrace::Backtrace::force_capture().to_string();
        IN_CHECK.with(|c| c.set(false));
        !s.contains("blocks_ok") && !s.contains("wiiflash_png_admit")
            && ["png::", "miniz_oxide::", "::optimizer::", "new_utf8_bytes", "string::join", "BinaryData>::to_vec", "index_buffer_3d::upload_from_vector", "vtable::VTable>::init_vtable", "regexp::RegExp"].iter().any(|k| s.contains(k))
    }
    fn site_refuse(n: usize) -> bool {
        if n < SITE_MIN.load(Relaxed) || IN_CHECK.with(|c| c.replace(true)) {
            return false;
        }
        SITE_STATS[0].fetch_add(1, Relaxed);
        let hit = {
            let s = std::backtrace::Backtrace::force_capture().to_string();
            let want = SITE.lock().map(|g| g.clone()).unwrap_or_default();
            !want.is_empty() && s.contains(want.as_str())
        };
        IN_CHECK.with(|c| c.set(false));
        if !hit {
            return false;
        }
        let h = SITE_STATS[1].fetch_add(1, Relaxed) + 1;
        SITE_LAST_HIT.store(n, Relaxed);
        if h > SITE_SKIP.load(Relaxed) && SITE_LEFT.fetch_update(Relaxed, Relaxed, |l| l.checked_sub(1)).is_ok() {
            SITE_STATS[2].fetch_add(1, Relaxed);
            return true;
        }
        false
    }
    /// Any injection mode set (also after the fatal hook cleared them: then false).
    /// Mission 144 (J, PC): the measured run is over (the harness report follows): no further refusals. The counters
    /// stay readable; the fatal hook stays installed.
    pub fn stop() {
        MAXBLOCK.store(0, Relaxed);
        EXACT.store(0, Relaxed);
        EXACT_LEFT.store(0, Relaxed);
        EVERY.store(0, Relaxed);
        SITE_ON.store(false, Relaxed);
    }
    pub fn active() -> bool {
        (MAXBLOCK.load(Relaxed) | EXACT.load(Relaxed)) != 0 || EVERY.load(Relaxed) != 0 || SITE_ON.load(Relaxed)
    }
    /// Mission 148 (E1, PC only): census of large requests (WIIFLASH_M148_BIGLOG=<min bytes>): per call site (the first
    /// engine frames of the stack) the count, largest and total bytes, first frame, and whether the request came through
    /// a fallible path (a `try_` frame inside std/alloc, i.e. try_reserve / try_with_capacity / Box::try_new).
    pub static BIG_MIN: AtomicUsize = AtomicUsize::new(0);
    pub struct BigSite { pub key: String, pub count: u32, pub max: usize, pub total: u64, pub frame: usize, pub fallible: bool }
    pub static BIG: std::sync::Mutex<Vec<BigSite>> = std::sync::Mutex::new(Vec::new());
    fn big_note(n: usize) {
        if IN_CHECK.with(|c| c.replace(true)) {
            return;
        }
        let s = std::backtrace::Backtrace::force_capture().to_string();
        let mut fallible = false;
        let mut key = Vec::new();
        for line in s.lines() {
            let t = line.trim_start();
            if t.starts_with("at ") {
                continue;
            }
            let Some((_, f)) = t.split_once(": ") else { continue };
            let f = f.trim_start_matches('<');
            if f.starts_with("std::") || f.starts_with("core::") || f.starts_with("alloc::") || f.starts_with("__") || f.contains("m138_fault") || f.contains("m138_refuse") || f.contains("CountingAlloc")
                || f.starts_with("wiiflash_memory_player::") && f.contains("alloc") && key.is_empty()
                || f.starts_with("hashbrown::") || f.starts_with("backtrace")
            {
                // (try_allocate_in is also behind the infallible with_capacity: not a sign)
                if key.is_empty() && (f.contains("try_reserve") || f.contains("try_with_capacity") || f.contains("try_new")) {
                    fallible = true;
                }
                continue;
            }
            if key.is_empty() && f.rsplit("::").next().is_some_and(|last| last.starts_with("try_") || last.contains("_try_")) {
                fallible = true; // the engine's own fallible helper
            }
            // drop the hash suffix
            let f = f.rsplit_once("::h").filter(|(_, h)| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit())).map_or(f, |(a, _)| a);
            key.push(f.to_string());
            if key.len() == 6 {
                break;
            }
        }
        let key = key.join(" <- ");
        let fr = super::m45::LOOP.load(Relaxed);
        if let Ok(mut v) = BIG.lock() {
            if let Some(e) = v.iter_mut().find(|e| e.key == key) {
                e.count += 1;
                e.max = e.max.max(n);
                e.total += n as u64;
                e.fallible &= fallible;
            } else if v.len() < 2000 {
                v.push(BigSite { key, count: 1, max: n, total: n as u64, frame: fr, fallible });
            }
        }
        IN_CHECK.with(|c| c.set(false));
    }
    /// The census, largest request first (one line per site).
    pub fn big_report() -> Vec<String> {
        BIG_MIN.store(0, Relaxed); // M155.2: the report's own requests are not recorded (they waited for the lock held here)
        let Ok(mut v) = BIG.lock() else { return Vec::new() };
        v.sort_by(|a, b| b.max.cmp(&a.max));
        v.iter().map(|e| format!("M148 big {} max {} KiB x{} total {} KiB first frame {} | {}",
            if e.fallible { "FALLIBLE  " } else { "INFALLIBLE" }, e.max >> 10, e.count, e.total >> 10, e.frame, e.key)).collect()
    }
    #[inline]
    pub fn refuse(n: usize, align: usize) -> bool {
        let bm = BIG_MIN.load(Relaxed);
        if bm != 0 && n >= bm && super::M102_IN_HARNESS.load(Relaxed) == 0 {
            big_note(n);
        }
        let (mb, ex, ev) = (MAXBLOCK.load(Relaxed), EXACT.load(Relaxed), EVERY.load(Relaxed));
        let site = SITE_ON.load(Relaxed);
        if (mb | ex) == 0 && ev == 0 && !site {
            return false;
        }
        if super::m45::LOOP.load(Relaxed) < AFTER.load(Relaxed) || super::M102_IN_HARNESS.load(Relaxed) != 0
            || wiiflash_gx::soft::PC_DEVICE.load(Relaxed) != 0
        {
            return false;
        }
        if site && site_refuse(n) {
            REFUSED.fetch_add(1, Relaxed);
            REFUSED_KIB.fetch_add(n >> 10, Relaxed);
            REFUSED_MAX.fetch_max(n, Relaxed);
            return true;
        }
        let r = (mb != 0 && n > mb)
            || (ex != 0 && n == ex && { let a = EXACT_ALIGN.load(Relaxed); a == 0 || a == align }
                && EXACT_LEFT.fetch_update(Relaxed, Relaxed, |l| l.checked_sub(1)).is_ok())
            || (ev != 0 && n >= EVERY_MIN.load(Relaxed) && EVERY_N.fetch_add(1, Relaxed) % ev == ev - 1 && !prechecked());
        if r {
            REFUSED.fetch_add(1, Relaxed);
            REFUSED_KIB.fetch_add(n >> 10, Relaxed);
            REFUSED_MAX.fetch_max(n, Relaxed);
        }
        r
    }

    /// A refusal that reaches an infallible allocation prints "M138 FATAL alloc N B" and the call stack (then Rust aborts).
    pub fn install_fatal_hook() {
        std::alloc::set_alloc_error_hook(|l| {
            MAXBLOCK.store(0, Relaxed);
            EXACT.store(0, Relaxed);
            EVERY.store(0, Relaxed);
            SITE_ON.store(false, Relaxed);
            let fr = super::m45::LOOP.load(Relaxed);
            eprintln!("M138 FATAL alloc {} B align {} at frame {fr} (refused {} so far)", l.size(), l.align(), REFUSED.load(Relaxed));
            println!("M138 FATAL alloc {} B align {} at frame {fr}", l.size(), l.align());
            let s = std::backtrace::Backtrace::force_capture().to_string();
            // frame lines are "  N: path"; drop file lines ("at ...") and std/core/alloc internals (not ruffle_core)
            let internal = |x: &str| {
                let f = x.trim_start().split_once(": ").map(|(_, f)| f.trim_start_matches('<')).unwrap_or("");
                f.starts_with("std::") || f.starts_with("core::") || f.starts_with("alloc::")
            };
            // Mission 144 (J): every frame is listed (internal ones marked "~", e.g. a Vec generic or a trait impl on a
            // std type), and the source line of each non-internal frame (an allocation inlined into a caller is found)
            let mut show_at = false;
            for line in s.lines().take(160) {
                let t = line.trim_start();
                if t.starts_with("at ") {
                    if show_at {
                        eprintln!("M138 stack      {t}");
                    }
                    show_at = false;
                    continue;
                }
                let int = internal(line);
                show_at = !int;
                eprintln!("M138 stack {}{line}", if int { "~" } else { "" });
            }
        });
    }
}

#[inline]
fn m138_refuse(_n: usize, _align: usize) -> bool {
    #[cfg(not(target_os = "rvl-ios"))]
    return m138_fault::refuse(_n, _align);
    #[allow(unreachable_code)]
    false
}

#[inline]
fn over_limit(extra: usize) -> bool {
    let lim = LIMIT.load(Relaxed);
    let over = lim != 0 && limit_use() + extra > lim;
    #[cfg(not(target_os = "rvl-ios"))]
    let over = (over || (lim != 0 && extra >= 64 << 10 && limit_use() + extra + M102_LARGE_RESERVE.load(Relaxed) > lim))
        && M102_IN_HARNESS.load(Relaxed) == 0;
    #[cfg(not(target_os = "rvl-ios"))]
    if over && M95_LIMIT_TRACE.load(Relaxed) && {
        let x = M102_TRACE_EXACT.load(Relaxed);
        if x == 0 { extra >= 512 << 10 } else { extra == x }
    } {
        m95_limit_trace(extra);
    }
    over
}

/// Mission 95, PC diagnostics (WIIFLASH_M95_LIMIT_TRACE): the first refusal >= 512 KiB by the heap limit prints one
/// backtrace (the limit is lifted while it is captured). Bounded: once per run.
#[cfg(not(target_os = "rvl-ios"))]
pub static M95_LIMIT_TRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Mission 102 (PC diagnostics, WIIFLASH_M102_TRACE_EXACT=<bytes>): trace the first refusal of exactly this size instead.
#[cfg(not(target_os = "rvl-ios"))]
pub static M102_TRACE_EXACT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(not(target_os = "rvl-ios"))]
#[cold]
fn m95_limit_trace(extra: usize) {
    if !M95_LIMIT_TRACE.swap(false, Relaxed) {
        return;
    }
    let lim = LIMIT.swap(0, Relaxed);
    let bt = std::backtrace::Backtrace::force_capture();
    eprintln!("M95 limit trace: refused {extra} B at {} KiB of {} KiB
{bt}", CUR.load(Relaxed) / 1024, lim / 1024);
    LIMIT.store(lim, Relaxed);
}
#[inline]
fn grow(n: usize) {
    let c = CUR.fetch_add(n, Relaxed) + n;
    if PEAK.fetch_max(c, Relaxed) < c {
        #[cfg(feature = "memprof")]
        memprof::maybe_snapshot(c);
    }
}

/// Mission 109 (PC measurement only, WIIFLASH_M109_ALLOC_TRACE): return addresses on the stack of every allocation
/// while ON, counted in a fixed table (inclusive counts per address; no heap use).
#[cfg(windows)]
pub mod m109_atrace {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(false);
    pub const SLOTS: usize = 1 << 15;
    pub static TAB: [[AtomicU64; 2]; SLOTS] = [const { [AtomicU64::new(0), AtomicU64::new(0)] }; SLOTS];
    pub static ALLOCS: AtomicU64 = AtomicU64::new(0);
    unsafe extern "system" {
        fn RtlCaptureStackBackTrace(skip: u32, n: u32, out: *mut *mut core::ffi::c_void, hash: *mut u32) -> u16;
    }
    #[cold]
    #[inline(never)]
    pub fn record() {
        ON.store(false, Relaxed); // no re-entry while recording
        let mut buf = [core::ptr::null_mut(); 14];
        let n = unsafe { RtlCaptureStackBackTrace(2, 14, buf.as_mut_ptr(), core::ptr::null_mut()) } as usize;
        ALLOCS.fetch_add(1, Relaxed);
        for (k, a) in buf[..n].iter().enumerate() {
            let a = *a as u64;
            if buf[..k].iter().any(|b| *b as u64 == a) { continue; }
            let mut i = (a.wrapping_mul(0x9E3779B97F4A7C15) >> 49) as usize;
            for _ in 0..SLOTS {
                let cur = TAB[i][0].load(Relaxed);
                if cur == a || cur == 0 {
                    TAB[i][0].store(a, Relaxed);
                    TAB[i][1].fetch_add(1, Relaxed);
                    break;
                }
                i = (i + 1) & (SLOTS - 1);
            }
        }
        // caller edges (callee frame k, caller frame k+1)
        for w in buf[..n].windows(2) {
            let (a, b) = (w[0] as u64, w[1] as u64);
            let mut i = ((a ^ b.rotate_left(29)).wrapping_mul(0x9E3779B97F4A7C15) >> 49) as usize;
            for _ in 0..SLOTS {
                let ca = EDGE[i][0].load(Relaxed);
                if (ca == a && EDGE[i][1].load(Relaxed) == b) || ca == 0 {
                    EDGE[i][0].store(a, Relaxed);
                    EDGE[i][1].store(b, Relaxed);
                    EDGE[i][2].fetch_add(1, Relaxed);
                    break;
                }
                i = (i + 1) & (SLOTS - 1);
            }
        }
        ON.store(true, Relaxed);
    }
    pub static EDGE: [[AtomicU64; 3]; SLOTS] = [const { [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)] }; SLOTS];
}

unsafe impl GlobalAlloc for CountingAlloc {
    #[cfg(not(feature = "memprof"))]
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        #[cfg(windows)]
        if m109_atrace::ON.load(Relaxed) {
            m109_atrace::record();
        }
        if over_limit(l.size()) || m138_refuse(l.size(), l.align()) {
            m45::failed(l.size(), l.align(), 1, 1, CUR.load(Relaxed), 0, 0);
            return std::ptr::null_mut();
        }
        let p = unsafe { dmaregion::alloc(l, false) };
        #[cfg(not(target_os = "rvl-ios"))]
        if !p.is_null() {
            m45::m54_ev(1 | l.align() << 8, p as usize, l.size(), 0, 0);
        }
        #[cfg(not(target_os = "rvl-ios"))]
        m140::bt::on_alloc(p as usize, l.size()); // Mission 140 (A1, PC diagnostics)
        #[cfg(target_os = "rvl-ios")]
        if !p.is_null() {
            m98::on_alloc(p as usize, l.size());
        }
        #[cfg(all(feature = "census", target_os = "rvl-ios"))]
        if !p.is_null() {
            crate::m130::atrace::record(l.size());
        }
        if !p.is_null() {
            grow(l.size());
            m45::cls_add(l.size());
            if l.size() >= m45::BIG {
                m45::big(l.size(), l.align(), 1, CUR.load(Relaxed));
                m45::live_add(p as usize, l.size());
            }
        } else {
            m45::failed(l.size(), l.align(), 1, 2, CUR.load(Relaxed), 0, 0);
        }
        p
    }
    #[cfg(not(feature = "memprof"))]
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if over_limit(l.size()) || m138_refuse(l.size(), l.align()) {
            m45::failed(l.size(), l.align(), 2, 1, CUR.load(Relaxed), 0, 0);
            return std::ptr::null_mut();
        }
        let p = unsafe { dmaregion::alloc(l, true) };
        #[cfg(not(target_os = "rvl-ios"))]
        if !p.is_null() {
            m45::m54_ev(2 | l.align() << 8, p as usize, l.size(), 0, 0);
        }
        #[cfg(not(target_os = "rvl-ios"))]
        m140::bt::on_alloc(p as usize, l.size()); // Mission 140 (A1, PC diagnostics)
        #[cfg(target_os = "rvl-ios")]
        if !p.is_null() {
            m98::on_alloc(p as usize, l.size());
        }
        #[cfg(all(feature = "census", target_os = "rvl-ios"))]
        if !p.is_null() {
            crate::m130::atrace::record(l.size());
        }
        if !p.is_null() {
            grow(l.size());
            m45::cls_add(l.size());
            if l.size() >= m45::BIG {
                m45::big(l.size(), l.align(), 2, CUR.load(Relaxed));
                m45::live_add(p as usize, l.size());
            }
        } else {
            m45::failed(l.size(), l.align(), 2, 2, CUR.load(Relaxed), 0, 0);
        }
        p
    }
    #[cfg(not(feature = "memprof"))]
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        #[cfg(target_os = "rvl-ios")]
        m98::on_free(p as usize, l.size());
        unsafe { dmaregion::dealloc(p, l) };
        #[cfg(not(target_os = "rvl-ios"))]
        m45::m54_ev(4 | l.align() << 8, 0, 0, p as usize, l.size());
        #[cfg(not(target_os = "rvl-ios"))]
        m140::bt::on_free(p as usize, l.size()); // Mission 140 (A1, PC diagnostics)
        CUR.fetch_sub(l.size(), Relaxed);
        m45::cls_sub(l.size());
        if l.size() >= m45::BIG {
            m45::live_del(p as usize);
        }
        #[cfg(not(target_os = "rvl-ios"))]
        if l.size() >= m45::BIG {
            m45::m52_call(4, l.size(), l.align(), CUR.load(Relaxed));
        }
    }
    #[cfg(not(feature = "memprof"))]
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        if new > l.size() && (over_limit(new - l.size()) || m138_refuse(new, l.align())) {
            m45::failed(new, l.align(), 3, 1, CUR.load(Relaxed), l.size(), p as usize);
            return std::ptr::null_mut();
        }
        let q = unsafe { dmaregion::realloc(p, l, new) };
        #[cfg(not(target_os = "rvl-ios"))]
        if !q.is_null() {
            m45::m54_ev(3 | l.align() << 8, q as usize, new, p as usize, l.size());
        }
        #[cfg(not(target_os = "rvl-ios"))]
        if !q.is_null() {
            m140::bt::on_free(p as usize, l.size()); // Mission 140 (A1, PC diagnostics)
            m140::bt::on_alloc(q as usize, new);
        }
        #[cfg(target_os = "rvl-ios")]
        if !q.is_null() {
            m98::on_free(p as usize, l.size());
            m98::on_alloc(q as usize, new);
        }
        #[cfg(all(feature = "census", target_os = "rvl-ios"))]
        if !q.is_null() {
            crate::m130::atrace::record(new);
        }
        if !q.is_null() {
            m45::cls_sub(l.size());
            m45::cls_add(new);
            if l.size() >= m45::BIG {
                m45::live_del(p as usize);
            }
            if new >= m45::BIG {
                m45::live_add(q as usize, new);
            }
            if new >= l.size() {
                grow(new - l.size());
                if new >= m45::BIG {
                    m45::big(new, l.align(), 3, CUR.load(Relaxed));
                }
            } else {
                CUR.fetch_sub(l.size() - new, Relaxed);
            }
        } else {
            m45::failed(new, l.align(), 3, 2, CUR.load(Relaxed), l.size(), p as usize);
        }
        q
    }

    #[cfg(feature = "memprof")]
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        unsafe { self.alloc_impl(l, false) }
    }
    #[cfg(feature = "memprof")]
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        unsafe { self.alloc_impl(l, true) }
    }
    #[cfg(feature = "memprof")]
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        let o = memprof::off(l.align());
        let t = unsafe { *p.sub(1) } as usize % memprof::N;
        let e = unsafe { *p.sub(2) } as usize % memprof::EPOCHS;
        unsafe { dmaregion::dealloc(p.sub(o), Layout::from_size_align_unchecked(l.size() + o, l.align().max(memprof::MIN_HDR))) }; // M57: region-aware (PC memprof only)
        CUR.fetch_sub(l.size(), Relaxed);
        memprof::on_free(t, l.size());
        memprof::ep_free(e, t, l.size());
        memprof::BLOCKS.fetch_sub(1, Relaxed);
        memprof::ev(2, l.size(), 0, t);
        #[cfg(not(target_os = "rvl-ios"))]
        m45::m54_ev(4 | l.align() << 8, 0, 0, p as usize, l.size()); // Mission 96: survivor tracer (PC memprof only)
    }
    #[cfg(feature = "memprof")]
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        if new > l.size() && over_limit(new - l.size()) {
            return std::ptr::null_mut();
        }
        let o = memprof::off(l.align());
        let t = unsafe { *p.sub(1) } as usize % memprof::N;
        let old = unsafe { Layout::from_size_align_unchecked(l.size() + o, l.align().max(memprof::MIN_HDR)) };
        let q = unsafe { dmaregion::realloc(p.sub(o), old, new + o) };
        if q.is_null() {
            return q;
        }
        // the header moved with the block; the block keeps its original tag
        // Mission 31: a block that grows keeps its birth epoch only if it stays where it is; a moved block is
        // re-born in the current epoch (its old address was freed), which is what matters for fragmentation.
        let e_old = unsafe { *q.add(o - 2) } as usize % memprof::EPOCHS;
        memprof::ep_free(e_old, t, l.size());
        let e_new = if q == unsafe { p.sub(o) } { e_old } else { memprof::epoch() };
        unsafe { *q.add(o - 2) = e_new as u8 };
        memprof::ep_alloc(e_new, t, new);
        memprof::trace_size(new, l.align(), l.size(), t);
        if new >= l.size() {
            grow(new - l.size());
            memprof::on_alloc(t, new - l.size());
            memprof::ALLOCS[t].fetch_sub(1, Relaxed); // a resize is not a new allocation
        } else {
            CUR.fetch_sub(l.size() - new, Relaxed);
            memprof::on_free(t, l.size() - new);
        }
        memprof::ev(3, new, l.size(), t);
        #[cfg(not(target_os = "rvl-ios"))]
        m45::m54_ev(3 | l.align() << 8, unsafe { q.add(o) } as usize, new, p as usize, l.size()); // Mission 96 (PC memprof)
        unsafe { q.add(o) }
    }
}

#[cfg(feature = "memprof")]
impl CountingAlloc {
    unsafe fn alloc_impl(&self, l: Layout, zero: bool) -> *mut u8 {
        if over_limit(l.size()) {
            return std::ptr::null_mut();
        }
        let o = memprof::off(l.align());
        let Ok(full) = Layout::from_size_align(l.size() + o, l.align().max(memprof::MIN_HDR)) else {
            return std::ptr::null_mut();
        };
        let base = unsafe { dmaregion::alloc(full, zero) };
        if base.is_null() {
            return base;
        }
        let p = unsafe { base.add(o) };
        let t = memprof::tag();
        let e = memprof::epoch();
        #[cfg(not(target_os = "rvl-ios"))]
        memprof::m120_trace(t, l.size());
        unsafe { *p.sub(1) = t as u8 };
        unsafe { *p.sub(2) = e as u8 };
        unsafe { *p.sub(3) = memprof::MARK };
        memprof::on_alloc(t, l.size());
        memprof::ep_alloc(e, t, l.size());
        memprof::BLOCKS.fetch_add(1, Relaxed);
        grow(l.size());
        memprof::ev(1, l.size(), 0, t);
        #[cfg(not(target_os = "rvl-ios"))]
        m45::m54_ev(if zero { 2 } else { 1 } | l.align() << 8, p as usize, l.size(), 0, 0); // Mission 96 (PC memprof)
        p
    }
}
#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;
pub fn heap_current() -> usize {
    CUR.load(Relaxed)
}
pub fn heap_peak() -> usize {
    PEAK.load(Relaxed)
}
pub fn reset_heap_peak() {
    PEAK.store(CUR.load(Relaxed), Relaxed)
}
/// Mission 100: newlib sbrk failures so far (Wii; 0 on the PC).
pub fn m100_sbrk_fails() -> usize {
    #[cfg(target_os = "rvl-ios")]
    {
        unsafe extern "C" {
            fn wiiflash_trace_totals(out: *mut u32);
        }
        let mut t = [0u32; 4];
        unsafe { wiiflash_trace_totals(t.as_mut_ptr()) };
        t[1] as usize
    }
    #[cfg(not(target_os = "rvl-ios"))]
    {
        0
    }
}
pub fn heap_limit() -> usize {
    LIMIT.load(Relaxed)
}
pub fn set_heap_limit(b: usize) {
    LIMIT.store(b, Relaxed)
}
pub fn kib(b: usize) -> usize {
    b / 1024
}

// ------------------------------------------------------------------ stages
pub const STAGES: &[&str] = &[
    "0 startup", "1 scanning games", "2 selector", "3 reading SWF", "4 parsing SWF", "5 building player",
    "6 first frame", "7 playing", "8 unloading", "9 paused",
];
static STAGE: AtomicUsize = AtomicUsize::new(0);
pub fn stage(i: usize) {
    STAGE.store(i, Relaxed)
}
/// Mission 47: the stage index (see STAGES).
pub fn current_stage() -> usize {
    STAGE.load(Relaxed)
}
pub fn last_stage() -> &'static str {
    STAGES[STAGE.load(Relaxed).min(STAGES.len() - 1)]
}

// ------------------------------------------------------------------ movies
pub struct MovieInfo {
    pub version: u8,
    pub as3: bool,
    pub frames: u16,
    pub fps: f64,
    pub width: f64,
    pub height: f64,
    pub compression: &'static str,
    /// Size of the .swf file as read from SD (freed right after parsing).
    pub file_bytes: usize,
    /// Size of the uncompressed SWF Ruffle keeps for the whole session.
    pub swf_bytes: usize,
}

/// Largest SWF file the player will try to load. Mission 34: files are streamed from SD (never held whole in memory),
/// so this no longer protects memory: the declared-size limit below and the memory checks do. It only refuses files
/// too big to be a SWF within the declared limit (a compressed SWF is at most slightly larger than its contents), so
/// a huge file is never read just to be refused. M32 and earlier: 32 MiB, because the whole file was read into RAM.
pub const MAX_SWF_BYTES: usize = MAX_UNCOMPRESSED_BYTES + (1 << 20);
/// Largest declared uncompressed size accepted for compressed (CWS/ZWS) SWFs;
/// checked from the header before anything is decompressed.
pub const MAX_UNCOMPRESSED_BYTES: usize = 48 << 20;

/// Mission 31: parsing needs the whole uncompressed SWF as ONE block (zlib/LZMA output, or Ruffle's copy of an
/// uncompressed file), and an allocation failure there is fatal (Ruffle allocates it infallibly). This asks the
/// allocator for exactly that block first, fallibly, and gives it straight back. Failure becomes an ordinary
/// load error, so WiiFlash returns to the game list. Passing does not promise that the rest of the game fits.
/// Only the file header is read; nothing about the SWF is changed.
pub fn check_parse_room(data: &[u8]) -> Result<(), String> {
    let declared = data.get(4..8).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).unwrap_or(0);
    check_parse_room_for(declared)
}

/// Mission 34: `check_parse_room` from the declared size alone (the streamed loader has only read the header).
pub fn check_parse_room_for(declared: usize) -> Result<(), String> {
    if declared == 0 || declared > MAX_UNCOMPRESSED_BYTES {
        return Ok(()); // parse_movie reports these itself
    }
    match Vec::<u8>::new().try_reserve_exact(declared) {
        Ok(()) => Ok(()),
        Err(_) => Err(format!(
            "not enough memory in one piece: the uncompressed SWF needs a single {} KiB block{}",
            declared / 1024,
            largest_block_note()
        )),
    }
}

/// Text describing the largest block malloc can currently give (Wii only; empty elsewhere).
#[cfg(target_os = "rvl-ios")]
fn largest_block_note() -> String {
    unsafe extern "C" {
        fn wiiflash_host_largest_block() -> u32;
    }
    format!(", and the largest free block is {} KiB", unsafe { wiiflash_host_largest_block() } / 1024)
}
#[cfg(not(target_os = "rvl-ios"))]
fn largest_block_note() -> String {
    String::new()
}

/// Validates and parses a SWF. Every failure is an error message, never a crash
/// in this function (Ruffle's parser returns errors for malformed headers).
pub fn parse_movie(data: &[u8], url: String) -> Result<(SwfMovieData, MovieInfo), String> {
    let _memtag = ruffle_core::memtag::scope(ruffle_core::memtag::SWF_LOAD);
    if data.len() > MAX_SWF_BYTES {
        return Err(format!("file too large ({} KiB, limit {} KiB)", data.len() / 1024, MAX_SWF_BYTES / 1024));
    }
    let compression = match data.get(..3) {
        Some(b"FWS") => "none",
        Some(b"CWS") => "zlib",
        Some(b"ZWS") => "lzma",
        _ => return Err("not a SWF file (missing FWS/CWS/ZWS signature)".into()),
    };
    let declared = data.get(4..8).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    match declared {
        None => return Err("truncated SWF header".into()),
        Some(n) if n > MAX_UNCOMPRESSED_BYTES => {
            return Err(format!(
                "SWF declares {} KiB uncompressed (limit {} KiB)",
                n / 1024,
                MAX_UNCOMPRESSED_BYTES / 1024
            ));
        }
        _ => {}
    }
    let file_bytes = data.len();
    let inflated;
    let mut data = data;
    if compression == "lzma" {
        if data.len() < 17 {
            return Err("truncated LZMA SWF header".into());
        }
        inflated = inflate_zws(&mut &data[12..], data[3], declared.unwrap_or(0))?;
        data = &inflated;
    }
    let m = SwfMovieData::from_data(data, url, None, None).map_err(|e| format!("SWF parse error: {e}"))?;
    let info = MovieInfo {
        version: m.version(),
        as3: m.is_action_script_3(),
        frames: m.num_frames(),
        fps: m.frame_rate().to_f64(),
        width: m.width().to_pixels(),
        height: m.height().to_pixels(),
        compression,
        file_bytes,
        swf_bytes: m.wiiflash_logical_len(), // Mission 149: the original body size
    };
    Ok((m, info))
}

/// LZMA SWF (ZWS) -> uncompressed SWF (FWS) with the output capped at the size
/// the header declares. Ruffle's own ZWS path decodes into an unbounded buffer
/// (lzma-rs without an output limit), so a small file could otherwise expand
/// until the Wii runs out of memory. Same decoder and options as Ruffle
/// (lzma-rs 0.3.0, Flash's 5-byte properties, end-of-payload marker), and the
/// same tolerance: if the stream is damaged, whatever decoded is passed on and
/// Ruffle reports "SWF length doesn't match header" (as for its own ZWS path).
/// Mission 34: reads the LZMA stream from `input` (positioned after the 12-byte ZWS header: signature, version,
/// declared size, compressed size), so it can come straight from the SD card; `version` is the header's byte 3.
fn inflate_zws<R: std::io::BufRead>(input: &mut R, version: u8, declared: usize) -> Result<Vec<u8>, String> {
    use std::io::Write;
    struct Capped {
        v: Vec<u8>,
        cap: usize,
    }
    impl Write for Capped {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let room = self.cap - self.v.len();
            if b.len() > room {
                self.v.extend_from_slice(&b[..room]);
                return Err(std::io::Error::other("LZMA data exceeds the size declared in the SWF header"));
            }
            self.v.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    if declared < 8 + 13 {
        return Err("LZMA SWF declares an impossible size".into());
    }
    let cap = declared - 8;
    let mut out = Capped { v: Vec::new(), cap };
    // Mission 34: cap + 8, because the 8-byte FWS header goes in front of the data. M32 reserved only `cap`, so a complete
    // stream overflowed the block by 8 bytes and the Vec doubled: ~3x the SWF size at the peak instead of ~2x (measured).
    out.v.try_reserve_exact(cap + 8).map_err(|_| format!("not enough memory for {} KiB of SWF data", cap / 1024))?;
    out.v.extend_from_slice(b"FWS");
    out.v.push(version);
    out.v.extend_from_slice(&(declared as u32).to_le_bytes());
    out.cap = cap + 8;
    let r = lzma_rs::lzma_decompress_with_options(
        input,
        &mut out,
        &lzma_rs::decompress::Options {
            unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(None),
            memlimit: Some(cap.max(1 << 16)),
            allow_incomplete: true,
        },
    );
    let got = out.v.len() - 8;
    match r {
        Ok(()) => {}
        Err(_) if got == cap => {} // trailing data beyond the declared size is ignored (as Flash does)
        Err(e) if got >= 13 => tracing::warn!("LZMA SWF: decoded {got} of {cap} bytes ({e})"),
        Err(e) => return Err(format!("LZMA SWF could not be decompressed: {e}")),
    }
    Ok(out.v)
}

// ------------------------------------------------------------------ Mission 34: streamed loading
/// What a SWF's first 8 bytes say, checked as `parse_movie` checks them.
#[derive(Clone, Copy, Debug)]
pub struct SwfHead {
    pub compression: &'static str,
    pub version: u8,
    /// Uncompressed size declared in the header (including the 8 header bytes).
    pub declared: usize,
}

/// Checks a SWF header: signature, then the declared size against `MAX_UNCOMPRESSED_BYTES`. Same messages as
/// `parse_movie`.
pub fn check_head(head: &[u8]) -> Result<SwfHead, String> {
    let compression = match head.get(..3) {
        Some(b"FWS") => "none",
        Some(b"CWS") => "zlib",
        Some(b"ZWS") => "lzma",
        _ => return Err("not a SWF file (missing FWS/CWS/ZWS signature)".into()),
    };
    let Some(b) = head.get(4..8) else { return Err("truncated SWF header".into()) };
    let declared = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
    if declared > MAX_UNCOMPRESSED_BYTES {
        return Err(format!("SWF declares {} KiB uncompressed (limit {} KiB)", declared / 1024, MAX_UNCOMPRESSED_BYTES / 1024));
    }
    Ok(SwfHead { compression, version: head[3], declared })
}

/// Hashes every byte it passes on, counts them, and remembers the first read error (a decompressor treats a read
/// error like the end of a damaged stream; the loader must report it instead of playing a truncated game).
struct HashingReader<R> {
    inner: R,
    sha: profile_id::Sha256,
    bytes: u64,
    error: Option<String>,
}

impl<R: std::io::Read> std::io::Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.inner.read(buf) {
            Ok(n) => {
                self.sha.update(&buf[..n]);
                self.bytes += n as u64;
                Ok(n)
            }
            Err(e) => {
                if e.kind() != std::io::ErrorKind::Interrupted && self.error.is_none() {
                    self.error = Some(e.to_string());
                }
                Err(e)
            }
        }
    }
}

/// A movie loaded by `load_movie_file`.
pub struct StreamedMovie {
    pub movie: SwfMovieData,
    pub info: MovieInfo,
    /// SHA-256 of the complete file, the same value `profile_id::sha256` gives for the whole file.
    pub sha256: String,
    /// Largest temporary buffer the loader itself held at once (the ZWS intermediate copy; 0 for FWS/CWS).
    pub temp_bytes: usize,
}

/// Size of each SD read, for both the decompressors' input and the final hash pass.
pub const STREAM_CHUNK: usize = 64 << 10;

/// Mission 34: reads, decompresses, parses and hashes a SWF file in ONE streamed pass, without ever holding the
/// whole compressed file in memory (M32 read the whole file first: file + uncompressed SWF at the same time).
/// - FWS and CWS: Ruffle's own decompressor reads the file through a 64 KiB buffer straight into the one
///   uncompressed block it keeps (`SwfMovieData::from_reader`). Same decompressor and parser as before.
/// - ZWS: the LZMA decoder reads the file the same way and writes into WiiFlash's capped buffer (as before); Ruffle
///   then takes its own copy of it, as before. Ruffle's movie type can only be built through its decompressor, which
///   always allocates its own block, so this one intermediate copy remains (the compressed file no longer does).
/// - Hash: every byte read from the file is hashed as it passes; after parsing, the bytes the decompressor did not
///   need (trailing data) are read and hashed too, so the hash always covers the exact, complete file.
/// - `before_parse(head, file_len)` runs after the header is checked and before anything large is allocated; it
///   holds the memory checks and may refuse with (stage, message).
///   Errors are (stage, message) with the stages the Wii's load error screen already uses.
pub fn load_movie_file(
    path: &std::path::Path,
    url: String,
    before_parse: impl FnOnce(&SwfHead, usize) -> Result<(), (&'static str, String)>,
) -> Result<StreamedMovie, (&'static str, String)> {
    let _memtag = ruffle_core::memtag::scope(ruffle_core::memtag::SWF_LOAD);
    let read_err = |e: std::io::Error| ("reading the file", e.to_string());
    let file = std::fs::File::open(path).map_err(read_err)?;
    let file_len = file.metadata().map_err(read_err)?.len() as usize;
    load_movie_from(file, file_len, url, before_parse)
}

/// `load_movie_file` for any reader of `file_len` bytes (tests use readers that fail part-way).
pub fn load_movie_from<F: std::io::Read>(
    file: F,
    file_len: usize,
    url: String,
    before_parse: impl FnOnce(&SwfHead, usize) -> Result<(), (&'static str, String)>,
) -> Result<StreamedMovie, (&'static str, String)> {
    use std::io::Read;
    let read_err = |e: std::io::Error| ("reading the file", e.to_string());
    if file_len > MAX_SWF_BYTES {
        return Err(("checking the file size", format!("file too large ({} KiB, limit {} KiB)", file_len / 1024, MAX_SWF_BYTES / 1024)));
    }
    let mut hr = HashingReader { inner: file, sha: profile_id::Sha256::new(), bytes: 0, error: None };
    let mut head = [0u8; 8];
    let mut got = 0;
    while got < 8 {
        match hr.read(&mut head[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(read_err(e)),
        }
    }
    let head = check_head(&head[..got]).map_err(|e| ("parsing the SWF", e))?;
    before_parse(&head, file_len)?;
    let mut temp_bytes = 0;
    let movie = if head.compression == "lzma" {
        if file_len < 17 {
            return Err(("parsing the SWF", "truncated LZMA SWF header".into()));
        }
        let mut input = std::io::BufReader::with_capacity(STREAM_CHUNK, &mut hr);
        input.read_exact(&mut [0u8; 4]).map_err(read_err)?; // compressed length (ignored, as before)
        let inflated = inflate_zws(&mut input, head.version, head.declared);
        drop(input);
        if let Some(e) = hr.error.take() {
            return Err(("reading the file", e));
        }
        let inflated = inflated.map_err(|e| ("parsing the SWF", e))?;
        temp_bytes = inflated.len();
        // Ruffle copies it into its own block, which it cannot allocate fallibly: ask for that block first, while the
        // intermediate copy is still held, so a shortage is a load error instead of a crash. Mission 149: a segmented
        // body (swf::wiiflash_seg, from_data) needs no such block (its blocks are fallible, at most one tag or pool).
        let seg = swf::wiiflash_seg::ON.load(std::sync::atomic::Ordering::Relaxed)
            && inflated.len() >= swf::wiiflash_seg::MIN_BODY.load(std::sync::atomic::Ordering::Relaxed);
        if !seg && Vec::<u8>::new().try_reserve_exact(inflated.len()).is_err() {
            return Err(("checking free memory", format!(
                "not enough memory in one piece: the uncompressed SWF needs a second {} KiB block while it is copied{}",
                inflated.len() / 1024, largest_block_note())));
        }
        #[cfg(windows)]
        crate::m101_trace::expect_body(head.declared.saturating_sub(8));
        SwfMovieData::from_data(&inflated, url, None, None).map_err(|e| ("parsing the SWF", format!("SWF parse error: {e}")))?
    } else {
        #[cfg(windows)]
        crate::m101_trace::expect_body(head.declared.saturating_sub(8));
        let m = SwfMovieData::from_reader(std::io::Read::chain(&head_bytes(&head)[..], std::io::BufReader::with_capacity(STREAM_CHUNK, &mut hr)), file_len, url, None);
        if let Some(e) = hr.error.take() {
            return Err(("reading the file", e));
        }
        m.map_err(|e| ("parsing the SWF", format!("SWF parse error: {e}")))?
    };
    #[cfg(windows)]
    crate::m101_trace::arm(movie.data().as_ptr(), movie.data().len());
    // The rest of the file (normally nothing, or a few trailing bytes) only goes through the hash.
    let mut buf = vec![0u8; STREAM_CHUNK];
    loop {
        match hr.read(&mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(read_err(e)),
        }
    }
    drop(buf);
    let info = MovieInfo {
        version: movie.version(),
        as3: movie.is_action_script_3(),
        frames: movie.num_frames(),
        fps: movie.frame_rate().to_f64(),
        width: movie.width().to_pixels(),
        height: movie.height().to_pixels(),
        compression: head.compression,
        file_bytes: hr.bytes as usize,
        swf_bytes: movie.wiiflash_logical_len(), // Mission 149: the original body size (segmented or not)
    };
    Ok(StreamedMovie { movie, info, sha256: hr.sha.finish(), temp_bytes })
}

/// Mission 118 (R4): moves the root movie's large media payloads to SD:/wiiflash/cache (src/spill.rs). Call right after
/// loading, before the player is built. None = the body is already shared (nothing changed).
pub fn m118_media(movie: &mut SwfMovieData, sha256: &str) -> Option<spill::Report> {
    let _memtag = ruffle_core::memtag::scope(ruffle_core::memtag::SWF_LOAD);
    if movie.wiiflash_segs().is_some() {
        // Mission 149 (A): a segmented body (core + out-of-line segments)
        let (core, segs) = movie.wiiflash_seg_body_mut()?;
        let r = spill::compact_seg(core, segs, sha256);
        swf::wiiflash_pack::pack_root(core, segs); // Mission 156 (E1)
        return Some(r);
    }
    let body = movie.wiiflash_body_mut()?;
    Some(spill::compact(body, sha256))
}

/// The 8 header bytes `check_head` read, given back to Ruffle's decompressor in front of the rest of the file.
fn head_bytes(h: &SwfHead) -> [u8; 8] {
    let sig: &[u8; 3] = match h.compression {
        "none" => b"FWS",
        "zlib" => b"CWS",
        _ => b"ZWS",
    };
    let d = (h.declared as u32).to_le_bytes();
    [sig[0], sig[1], sig[2], h.version, d[0], d[1], d[2], d[3]]
}

/// Mission 34: optional SD read-speed test (HOME menu). Reads `path` sequentially in `STREAM_CHUNK` pieces into one
/// reused buffer (the file is opened read-only and never held whole), up to `max_bytes`. Returns (bytes, seconds).
pub fn sd_read_speed(path: &std::path::Path, max_bytes: u64, now: impl Fn() -> f64) -> std::io::Result<(u64, f64)> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; STREAM_CHUNK];
    let mut total = 0u64;
    let t0 = now();
    while total < max_bytes {
        let want = (max_bytes - total).min(STREAM_CHUNK as u64) as usize;
        match f.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => total += n as u64,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok((total, (now() - t0).max(0.0)))
}

/// Stable movie URL from a filesystem path ("sd:/wiiflash/games/x.swf" ->
/// "file:///sd/wiiflash/games/x.swf"). SharedObject names derive from it.
pub fn movie_url(path: &str) -> String {
    let p = path.replace('\\', "/").replace(":/", "/");
    format!("file:///{}", p.trim_start_matches('/'))
}

/// A built player plus what the play loop must drive besides it.
pub struct Built {
    pub keyboard_focus: Arc<ui::KeyboardFocus>,
    pub player: Arc<Mutex<Player>>,
    pub proxy: Option<ruffle_core::backend::audio::AudioMixerProxy>,
    /// Executor for Ruffle's loader futures (loadMovie, URLLoader, ...). Call
    /// `run_loads()` once per frame while the player is NOT locked.
    pub loads: ruffle_core::backend::navigator::NullExecutor,
}

impl Built {
    pub fn run_loads(&mut self) {
        let _memtag = ruffle_core::memtag::scope(ruffle_core::memtag::LOADER);
        ruffle_core::loader::wiiflash_m144_retry::wake_frame(); // Mission 144 (J): memory-refused loads retry
        self.loads.run();
    }
}

/// Viewport scale factor ("browser zoom") so the SWF's declared stage fits the
/// screen. Ruffle uses it only for StageScaleMode.NO_SCALE, where the stage is
/// viewport / factor: such games assume the window equals their declared size
/// (a 920x320 NO_SCALE game in a 640x480 window would otherwise be cropped).
/// SHOW_ALL / EXACT_FIT / NO_BORDER scale by the movie size and ignore it.
pub fn fit_scale(vw: u32, vh: u32, mw: f64, mh: f64) -> f64 {
    if mw < 1.0 || mh < 1.0 {
        return 1.0;
    }
    (vw as f64 / mw).min(vh as f64 / mh).clamp(0.25, 4.0)
}

/// Mission #7: memory lines shared by the Wii diagnostics page and the PC
/// harness. Only explicit counters (no per-block headers), so they cost nothing
/// measurable during gameplay. `cache` = (live, peak, budget) of the
/// cacheAsBitmap/filter cache textures, when known.
pub fn memory_report_lines(p: &Player, info: &MovieInfo, cache: Option<(u64, u64, u64)>) -> Vec<String> {
    use ruffle_core::memtag::counters as c;
    let d = wiiflash_gx::device_stats();
    let mut v = vec![
        format!("Rust heap {} KiB (peak {} KiB, budget {} KiB)", kib(heap_current()), kib(heap_peak()), kib(heap_limit())),
        format!(
            "SWF: file {} KiB (freed after parse), uncompressed {} KiB (kept by Ruffle)",
            kib(info.file_bytes), kib(info.swf_bytes)
        ),
        format!(
            "GX textures {} KiB in {} (peak {} KiB) | GX shape vertex buffers {} KiB (peak {} KiB)",
            kib(d[0]), d[2], kib(d[1]), kib(d[3]), kib(d[4])
        ),
        format!(
            "SWF bitmaps decoded: {} ({} KiB RGBA, transient: converted to GX textures)",
            c::get(&c::BITMAP_DECODES), kib(c::get(&c::BITMAP_DECODE_BYTES))
        ),
        format!("Sounds registered: {} ({} KiB of sound data)", c::get(&c::SOUNDS), kib(c::get(&c::SOUND_BYTES))),
        format!("ActionScript/display objects: {} live GC objects", p.wiiflash_gc_count()),
        {
            let (b, n, budget, parses, reparses) = ruffle_core::shape_cache::stats();
            format!(
                "Parsed-shape cache {} KiB in {} shapes (budget {} KiB) | shapes defined {}, re-parsed on demand {}",
                kib(b), n, kib(budget), parses, reparses
            )
        },
    ];
    if let Some((live, peak, budget)) = cache {
        v.push(format!(
            "cacheAsBitmap/filter cache {} KiB (peak {} KiB, budget {} KiB)",
            live / 1024, peak / 1024, budget / 1024
        ));
    }
    v
}

/// One Ruffle frame (ActionScript + timeline), attributed to the AVM tag.
pub fn run_frame(p: &mut Player) {
    let _memtag = ruffle_core::memtag::scope(ruffle_core::memtag::AVM);
    p.run_frame();
}

/// Ruffle tick (frames due + timers), attributed to the AVM tag.
pub fn tick(p: &mut Player, dt: ruffle_core::FloatDuration) {
    let _memtag = ruffle_core::memtag::scope(ruffle_core::memtag::AVM);
    p.tick(dt);
}

/// Ruffle render pass, attributed to the render tag (the GX backend re-tags
/// texture/shape/offscreen allocations itself).
pub fn render(p: &mut Player) {
    let _memtag = ruffle_core::memtag::scope(ruffle_core::memtag::RENDER);
    p.render();
}

/// Mission 23: the frame this movie's stage allows. Only a letterboxed stage has bars to leave out:
/// NO_SCALE, EXACT_FIT, NO_BORDER and any non-default alignment are size-aware and keep the normal frame.
pub fn adaptive_target(p:&mut Player)->Option<wiiflash_gx::device::DisplayFrame> {
    if p.viewport_dimensions().width!=wiiflash_gx::device::WIDE_LOGICAL_W as u32 {return None;}
    p.mutate_with_update_context(|c|{
        let s=c.stage;
        if s.scale_mode()!=ruffle_core::StageScaleMode::ShowAll||!s.align().is_empty()||s.letterbox()!=Letterbox::On {return None;}
        let m=s.view_matrix();
        wiiflash_gx::device::adaptive_frame(m.tx.to_pixels(),s.view_bounds().width().to_pixels()*m.a as f64)
    })
}

/// Mission 23: between frames, brings the device to the frame the setting and the stage ask for.
pub fn sync_adaptive<D:GxDevice+'static>(p:&mut Player) {
    let want=if wiiflash_gx::backend::ADAPTIVE.load(std::sync::atomic::Ordering::Relaxed) {adaptive_target(p)} else {None};
    if let Some(b)=backend::<D>(p) {
        let d=b.device_mut();
        if d.display_frame()!=want {d.set_display_frame(want);}
    }
}

/// Builds a real Ruffle player rendering through the GX backend.
/// `url` is the movie URL (see movie_url). The navigator serves files below
/// `sandbox_dir` (a games folder, e.g. "sd:/wiiflash/games"), whose URL is
/// movie_url(sandbox_dir); on the PC `fs_root` is the real folder used for it.
/// Mission 90: Rust heap (bytes) when the player build starts (the loaded SWF is then already in memory) and what
/// the build itself added (AVM1 + AVM2 built-in classes, stage, renderer, audio). Written once per game; read by the
/// Wii's out-of-memory screen and the memory reports. 0 before the first build.
pub static BOOT_HEAP_AT_BUILD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static BOOT_BUILD_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Mission 90: how an allocation failure looks in the allocator's figures. `request`: bytes asked for; `heap`,
/// `used`, `free_total`, `largest`: the malloc arena at failure; `headroom`: bytes the arena could still grow by.
/// "EXH": less free memory in total (with headroom) than the request - exhausted. "FULL": at least 97% of the arena in
/// use - the free remainder is scattered because the heap is full (exhaustion in practice). "FRAG": enough free memory
/// in total, yet no block large enough - fragmentation. "?": figures missing.
pub fn oom_verdict(request: usize, heap: usize, used: usize, free_total: usize, largest: usize, headroom: usize) -> &'static str {
    if heap == 0 {
        return "?";
    }
    if free_total.saturating_add(headroom) < request {
        "EXH"
    } else if (used as u64) * 100 >= (heap as u64) * 97 {
        "FULL"
    } else if largest < request {
        "FRAG"
    } else {
        "?"
    }
}

pub fn build_player<D: GxDevice + 'static>(
    dev: D,
    movie: SwfMovieData,
    storage: Box<dyn ruffle_core::backend::storage::StorageBackend>,
    echo: Option<fn(&str)>,
    with_audio: bool,
    url: &str,
    sandbox_dir: &str,
    fs_root: std::path::PathBuf,
) -> Built {
    let _memtag = ruffle_core::memtag::scope(ruffle_core::memtag::PLAYER_INIT);
    let heap0 = heap_current();
    BOOT_HEAP_AT_BUILD.store(heap0, std::sync::atomic::Ordering::Relaxed);
    ruffle_core::memtag::counters::reset();
    ruffle_core::shape_cache::clear();
    ruffle_core::shape_cache::reset_stats();
    wiiflash_gx::reset_device_peaks();
    let (w, h) = dev.dims();
    let fit = fit_scale(w, h, movie.width().to_pixels(), movie.height().to_pixels());
    let loads = ruffle_core::backend::navigator::NullExecutor::new();
    let root_url = movie_url(sandbox_dir);
    let root_path = url::Url::parse(&root_url).map(|u| u.path().to_string()).unwrap_or_else(|_| navigator::URL_ROOT.into());
    let nav = navigator::SandboxNavigator::new(&loads, url, &root_path, fs_root).with_spoof(crate::m117::spoof().as_deref());
    let mut b = PlayerBuilder::new();
    // Mission 34 PC harness only (never compiled for the Wii): time-independent preloading, so builds of different
    // speed can be compared frame by frame (as in Mission 33). Off unless the variable is set.
    #[cfg(not(target_os = "rvl-ios"))]
    if std::env::var_os("M33_BLOCKING_LOAD").is_some() {
        b = b.with_load_behavior(ruffle_core::LoadBehavior::Blocking);
    }
    let mut proxy = None;
    if with_audio {
        let a = audio::WiiAudioBackend::new();
        proxy = Some(a.proxy());
        b = b.with_audio(a);
    }
    let keyboard_focus=Arc::new(ui::KeyboardFocus::default());
    let p = b
        .with_ui(ui::WiiUi {state:keyboard_focus.clone()})
        .with_renderer(GxRenderBackend::new(dev))
        .with_navigator(nav)
        .with_locale(locale::WiiFlashLocale::new())
        .with_log(diag::DiagLog { echo })
        .with_storage(storage)
        .with_movie(movie)
        .with_autoplay(true)
        .with_letterbox(Letterbox::On)
        .with_viewport_dimensions(w, h, fit)
        .with_max_execution_duration(crate::m118::script_time_limit()) // Mission 118 R16 (15 s when off)
        .build();
    BOOT_BUILD_BYTES.store(heap_current().saturating_sub(heap0), std::sync::atomic::Ordering::Relaxed);
    Built { player: p, proxy, loads, keyboard_focus }
}

pub fn backend<D: GxDevice + 'static>(p: &mut Player) -> Option<&mut GxRenderBackend<D>> {
    let r: &mut dyn ruffle_render::backend::RenderBackend = p.renderer_mut();
    (r as &mut dyn Any).downcast_mut::<GxRenderBackend<D>>()
}

// ------------------------------------------------------------------ input
/// Translates Wii Remote state (button bits + IR pointer) into Ruffle events.
pub struct InputState {
    held_prev: u32,
    pointer: Option<(f64, f64)>,
    last_pos: Option<(f64, f64)>,
    in_stage: bool,
    last_click: Option<(Instant, f64, f64, usize)>,
    pub log: bool,
}

/// Double-click window: Ruffle's own detector needs both clicks within 2 px,
/// which IR pointer jitter rarely achieves, so the player supplies the click
/// index with a TV-friendly radius instead.
pub const DOUBLE_CLICK_MS: u128 = 500;
pub const DOUBLE_CLICK_RADIUS: f64 = 12.0;

impl Default for InputState {
    fn default() -> Self {
        Self { held_prev: 0, pointer: None, last_pos: None, in_stage: false, last_click: None, log: false }
    }
}

impl InputState {
    fn note(&self, s: String) {
        if self.log {
            diag::with(|d| d.input.push(&s));
        }
    }

    pub fn pointer(&self) -> Option<(f64, f64)> {
        self.pointer
    }

    /// `held`: currently held button bits; `ir`: pointer in viewport pixels.
    pub fn update(&mut self, p: &mut Player, c: &Controls, held: u32, ir: Option<(f64, f64)>, now: Instant) {
        let _memtag = ruffle_core::memtag::scope(ruffle_core::memtag::INPUT);
        match ir {
            Some((x, y)) => {
                if !self.in_stage {
                    p.set_mouse_in_stage(true);
                    self.in_stage = true;
                    self.note(format!("pointer enter {x:.0},{y:.0}"));
                }
                if self.pointer != Some((x, y)) {
                    p.handle_event(PlayerEvent::MouseMove { x, y });
                }
                self.pointer = Some((x, y));
                self.last_pos = Some((x, y));
            }
            None => {
                if self.in_stage {
                    self.in_stage = false;
                    p.set_mouse_in_stage(false);
                    p.handle_event(PlayerEvent::MouseLeave);
                    self.note("pointer left screen".into());
                }
                self.pointer = None;
            }
        }
        let changed = held ^ self.held_prev;
        for (i, (name, b)) in controls::BUTTONS.iter().enumerate() {
            if changed & b == 0 {
                continue;
            }
            let down = held & b != 0;
            self.dispatch(p, c.map[i], down, name, now);
        }
        self.held_prev = held;
    }

    fn dispatch(&mut self, p: &mut Player, a: Action, down: bool, name: &str, now: Instant) {
        match a {
            Action::None => {}
            Action::MouseLeft | Action::MouseRight => {
                // Releases still happen at the last known position if the pointer left the screen.
                let Some((x, y)) = self.last_pos else { return };
                let button = if a == Action::MouseLeft { MouseButton::Left } else { MouseButton::Right };
                if down {
                    let index = if button == MouseButton::Left {
                        let i = match self.last_click {
                            Some((t, lx, ly, li))
                                if now.duration_since(t).as_millis() < DOUBLE_CLICK_MS
                                    && (lx - x).powi(2) + (ly - y).powi(2) < DOUBLE_CLICK_RADIUS.powi(2) =>
                            {
                                li + 1
                            }
                            _ => 0,
                        };
                        self.last_click = Some((now, x, y, i));
                        Some(i)
                    } else {
                        None
                    };
                    p.handle_event(PlayerEvent::MouseDown { x, y, button, index });
                    self.note(format!("{name} {button:?} down {x:.0},{y:.0} click#{}", index.unwrap_or(0)));
                } else {
                    p.handle_event(PlayerEvent::MouseUp { x, y, button });
                    self.note(format!("{name} {button:?} up {x:.0},{y:.0}"));
                }
            }
            Action::Key(phys, logical) => {
                let key = controls::key_descriptor(phys, logical);
                if down {
                    p.handle_event(PlayerEvent::KeyDown { key });
                    if let Some(e)=keyboard::text_event(key,0) { p.handle_event(e); }
                } else {
                    p.handle_event(PlayerEvent::KeyUp { key });
                }
                self.note(format!("{name} {phys:?} {}", if down { "down" } else { "up" }));
            }
        }
    }

    /// Release every mapped button the game believes is held (used on pause /
    /// leaving a game, so no key or mouse button stays stuck down).
    pub fn release_all(&mut self, p: &mut Player, c: &Controls, now: Instant) {
        let held = self.held_prev;
        for (i, (name, b)) in controls::BUTTONS.iter().enumerate() {
            if held & b != 0 {
                self.dispatch(p, c.map[i], false, name, now);
            }
        }
        self.held_prev = 0;
    }
}

/// Load the control mapping: defaults, then global file, then per-game file.
pub fn load_controls(global: &std::path::Path, swf: &std::path::Path) -> (Controls, Vec<String>, Vec<String>) {
    let mut c = Controls::default();
    let (mut used, mut warn) = (Vec::new(), Vec::new());
    let per_game = swf.with_extension("controls.txt");
    for f in [global.to_path_buf(), per_game] {
        if let Ok(t) = std::fs::read_to_string(&f) {
            warn.extend(c.apply(&t, &f.to_string_lossy()));
            used.push(f.to_string_lossy().into_owned());
        }
    }
    (c, used, warn)
}

pub const RESERVED: u32 = bit::HOME | bit::ONE;

#[cfg(test)]
mod fit_tests {
    use super::fit_scale;
    use wiiflash_gx::device::{adaptive_frame, ADAPTIVE_SCALE, WIDE_LOGICAL_W};
    /// Stage centred in the viewport, height 480 unless the width limits it.
    fn stage(w: f64, h: f64) -> (f64, f64) {
        let k = (WIDE_LOGICAL_W / w).min(480.0 / h);
        ((WIDE_LOGICAL_W - w * k) / 2.0, w * k)
    }
    #[test]
    fn frames_for_common_stages() {
        for (w, h, fb, vi_x) in [(800.0, 600.0, 528, 96), (640.0, 480.0, 528, 96), (550.0, 400.0, 560, 80), (800.0, 500.0, 640, 40), (300.0, 600.0, 320, 200)] {
            let (l, sw) = stage(w, h);
            let f = adaptive_frame(l, sw).unwrap();
            assert_eq!((f.fb, f.vi_x), (fb, vi_x), "{w}x{h}");
            assert_eq!(f.fb % 16, 0);
            assert!(f.vi_x as u32 + f.fb <= 720);
            // No clipping: the whole stage lies inside the frame.
            assert!(f.left as f64 <= l + 1e-3 && (f.left + f.width) as f64 >= l + sw - 1e-3, "{w}x{h}");
            // Same place on screen as the normal 704 frame.
            let normal = 8.0 + f.left as f64 * 704.0 / 854.0;
            assert!((normal - f.vi_x as f64).abs() < 1e-3, "{w}x{h}");
            // One whole EFB pixel offset, so glyph snapping stays on the grid.
            let px = f.left * ADAPTIVE_SCALE;
            assert!((px - px.round()).abs() < 1e-3);
            assert!((f.width * ADAPTIVE_SCALE - f.fb as f32).abs() < 1e-3);
        }
    }
    #[test]
    fn stages_that_keep_the_normal_frame() {
        for (w, h) in [(800.0, 450.0), (640.0, 360.0), (1000.0, 200.0), (780.0, 480.0)] {
            let (l, sw) = stage(w, h);
            assert_eq!(adaptive_frame(l, sw), None, "{w}x{h}");
        }
        assert_eq!(adaptive_frame(0.0, 640.0), None, "off centre");
        assert_eq!(adaptive_frame(f64::NAN, 640.0), None);
        assert_eq!(adaptive_frame(107.0, 0.0), None);
    }

    #[test]
    fn fit_scale_cases() {
        assert_eq!(fit_scale(640, 480, 640.0, 480.0), 1.0);
        assert!((fit_scale(640, 480, 920.0, 320.0) - 640.0 / 920.0).abs() < 1e-9);
        assert!((fit_scale(640, 480, 550.0, 400.0) - 1.2).abs() < 1e-9 || (fit_scale(640, 480, 550.0, 400.0) - 640.0 / 550.0).abs() < 1e-9);
        assert_eq!(fit_scale(640, 480, 0.0, 0.0), 1.0);
        assert_eq!(fit_scale(640, 480, 20000.0, 20000.0), 0.25);
    }
}


/// Mission 45: the allocator records large allocations and failed ones (size, align, kind, reason) without heap use.
#[cfg(all(test, not(feature = "memprof")))]
mod m45_alloc_tests {
    use super::m45;
    use std::sync::atomic::Ordering::Relaxed;

    #[test]
    fn large_allocations_are_recorded() {
        let v: Vec<u8> = Vec::with_capacity(300_000);
        let found = m45::recent_big().any(|r| r[1] == 300_000 && r[3] == 1);
        drop(v);
        assert!(found || m45::BIG_SEQ.load(Relaxed) > m45::RING, "a 300000-byte allocation is in the ring");
    }

    #[test]
    fn failed_allocation_is_recorded() {
        static PROBED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        fn probe() {
            PROBED.store(true, Relaxed);
        }
        m45::set_probe(probe);
        let before = m45::FAILS.load(Relaxed);
        let mut v: Vec<u8> = Vec::new();
        assert!(v.try_reserve_exact(1 << 45).is_err(), "32 TiB must be refused");
        assert!(m45::FAILS.load(Relaxed) > before);
        assert_eq!(m45::FAIL[0].load(Relaxed), 1 << 45);
        assert_eq!(m45::FAIL[1].load(Relaxed), 1);
        assert_eq!(m45::FAIL[3].load(Relaxed), 2, "malloc refused it (no budget set in tests)");
        assert!(PROBED.load(Relaxed));
        // Mission 46: a failed realloc records the old block, and the block and its contents stay valid.
        let mut w: Vec<u8> = (0..100u8).collect();
        let (old_ptr, old_cap) = (w.as_ptr() as usize, w.capacity());
        assert!(w.try_reserve_exact(1 << 45).is_err());
        assert_eq!(m45::FAIL[0].load(Relaxed), (1 << 45) + 100);
        assert_eq!(m45::FAIL[2].load(Relaxed), 3, "kind realloc");
        assert_eq!(m45::FAIL_OLD[0].load(Relaxed), old_cap);
        assert_eq!(m45::FAIL_OLD[1].load(Relaxed), old_ptr);
        assert_eq!(w.as_ptr() as usize, old_ptr);
        assert!(w.iter().copied().eq(0..100u8));
        m45::PROBE.store(0, Relaxed);
    }

    #[test]
    fn size_classes() {
        assert_eq!(m45::class(0), 0);
        assert_eq!(m45::class(1), 1);
        assert_eq!(m45::class(16), 5);
        assert_eq!(m45::class(81920), 17);
        assert_eq!(m45::class(1 << 30), m45::CLASSES - 1);
    }

    /// Mission 46: the allocator's live-byte count and per-class counts against an independent ledger over 20,000
    /// random allocations, reallocations (growth and shrinkage, all four alignments) and frees, plus failed
    /// reallocations. Ignored in the parallel run (other tests allocate at the same time); run alone with
    /// `--ignored --test-threads=1 m46_ledger`.
    #[test]
    #[ignore]
    fn m46_ledger() {
        use std::alloc::{GlobalAlloc, Layout};
        let a = &super::GLOBAL;
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed };
        let mut live: Vec<(*mut u8, Layout)> = Vec::with_capacity(4096); // allocated before the baseline below
        let cur0 = super::heap_current();
        let b0: [usize; m45::CLASSES] = std::array::from_fn(|c| m45::CLS_B[c].load(Relaxed));
        let n0: [usize; m45::CLASSES] = std::array::from_fn(|c| m45::CLS_N[c].load(Relaxed));
        let check = |live: &Vec<(*mut u8, Layout)>| {
            let total: usize = live.iter().map(|(_, l)| l.size()).sum();
            assert_eq!(super::heap_current() - cur0, total, "live bytes");
            for c in 0..m45::CLASSES {
                let (b, n) = live.iter().filter(|(_, l)| m45::class(l.size()) == c).fold((0, 0), |(b, n), (_, l)| (b + l.size(), n + 1));
                assert_eq!(m45::CLS_B[c].load(Relaxed) - b0[c], b, "class {c} bytes");
                assert_eq!(m45::CLS_N[c].load(Relaxed) - n0[c], n, "class {c} blocks");
            }
        };
        for i in 0..20_000 {
            let r = rnd();
            let size = 1 + (r as usize >> 8) % (1 << (r % 19));
            let align = [1, 4, 8, 32][(r >> 40) as usize % 4];
            match (r >> 50) % 4 {
                0 | 1 if live.len() < 3000 => unsafe {
                    let l = Layout::from_size_align(size, align).unwrap();
                    let p = if r & 1 == 0 { a.alloc(l) } else { a.alloc_zeroed(l) };
                    assert!(!p.is_null());
                    live.push((p, l));
                },
                2 if !live.is_empty() => unsafe {
                    let k = (r >> 20) as usize % live.len();
                    let (p, l) = live[k];
                    let q = a.realloc(p, l, size);
                    assert!(!q.is_null());
                    live[k] = (q, Layout::from_size_align(size, l.align()).unwrap());
                },
                _ if !live.is_empty() => unsafe {
                    let (p, l) = live.swap_remove((r >> 20) as usize % live.len());
                    a.dealloc(p, l);
                },
                _ => {}
            }
            if i % 1000 == 999 {
                check(&live);
                if let Some(&(p, l)) = live.first() {
                    let q = unsafe { a.realloc(p, l, 1 << 45) };
                    assert!(q.is_null(), "a 32 TiB realloc fails");
                    check(&live); // a failed realloc changes nothing
                }
            }
        }
        for (p, l) in live.drain(..) {
            unsafe { a.dealloc(p, l) };
        }
        assert_eq!(super::heap_current(), cur0);
    }
}

/// Mission 34: the streamed loader must give exactly what M32's whole-file path gives (same movie data, header,
/// lengths) and the same SHA-256 as hashing the whole file, for FWS, CWS and ZWS, with trailing data, truncation,
/// corruption, dishonest headers and read errors.
#[cfg(test)]
mod m34_loader_tests {
    use super::*;

    fn body(pad: usize) -> Vec<u8> {
        let mut b = vec![0x00, 0x00, 0x18, 0x01, 0x00]; // empty rect, 24 fps, 1 frame
        b.extend_from_slice(&[0x44, 0x11, 0x08, 0, 0, 0]); // FileAttributes (AS3 flag)
        b.extend_from_slice(&((777u16 << 6) | 0x3f).to_le_bytes()); // an unknown long tag, to make it big
        b.extend_from_slice(&(pad as u32).to_le_bytes());
        b.extend((0..pad).map(|i| (i * 7 % 253) as u8));
        b.extend_from_slice(&[0x40, 0x00, 0x00, 0x00]); // ShowFrame, End
        b
    }
    fn fws(b: &[u8]) -> Vec<u8> {
        let mut v = b"FWS\x0a".to_vec();
        v.extend_from_slice(&((b.len() + 8) as u32).to_le_bytes());
        v.extend_from_slice(b);
        v
    }
    fn adler(d: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &x in d { a = (a + x as u32) % 65521; b = (b + a) % 65521; }
        (b << 16) | a
    }
    fn cws(b: &[u8]) -> Vec<u8> {
        let mut v = b"CWS\x0a".to_vec();
        v.extend_from_slice(&((b.len() + 8) as u32).to_le_bytes());
        v.extend_from_slice(&[0x78, 0x01]);
        let chunks: Vec<&[u8]> = b.chunks(65535).collect();
        for (i, c) in chunks.iter().enumerate() {
            v.push((i + 1 == chunks.len()) as u8);
            v.extend_from_slice(&(c.len() as u16).to_le_bytes());
            v.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
            v.extend_from_slice(c);
        }
        v.extend_from_slice(&adler(b).to_be_bytes());
        v
    }
    fn zws(b: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        lzma_rs::lzma_compress(&mut &b[..], &mut out).unwrap();
        let mut v = b"ZWS\x0d".to_vec();
        v.extend_from_slice(&((b.len() + 8) as u32).to_le_bytes());
        v.extend_from_slice(&((out.len() - 13) as u32).to_le_bytes());
        v.extend_from_slice(&out[..5]);
        v.extend_from_slice(&out[13..]);
        v
    }
    fn streamed(file: &[u8]) -> Result<StreamedMovie, (&'static str, String)> {
        load_movie_from(file, file.len(), "file:///sd/t.swf".into(), |_, _| Ok(()))
    }
    fn same(file: &[u8]) {
        let s = streamed(file).map_err(|e| e.1).unwrap();
        let (m, info) = parse_movie(file, "file:///sd/t.swf".into()).unwrap();
        assert_eq!(s.movie.data(), m.data());
        assert_eq!((s.movie.version(), s.movie.num_frames(), s.movie.is_action_script_3()), (m.version(), m.num_frames(), m.is_action_script_3()));
        assert_eq!((s.movie.compressed_len(), s.movie.uncompressed_len()), (m.compressed_len(), m.uncompressed_len()));
        assert_eq!(s.movie.header().compression() as u8, m.header().compression() as u8);
        assert_eq!((s.info.compression, s.info.file_bytes, s.info.swf_bytes), (info.compression, file.len(), info.swf_bytes));
        assert_eq!(s.sha256, profile_id::sha256(file));
    }

    #[test]
    fn streamed_equals_whole_file_for_all_formats() {
        for pad in [0usize, 1000, 200_000] {
            let b = body(pad);
            for f in [fws(&b), cws(&b), zws(&b)] {
                same(&f);
                let mut t = f.clone();
                t.extend_from_slice(&[9u8; 70_000]); // trailing data: ignored by the parser, covered by the hash
                // (ZWS with trailing data is refused by lzma-rs in both loaders: "more bytes are available")
                match (streamed(&t), parse_movie(&t, "file:///sd/t.swf".into())) {
                    (Ok(_), Ok(_)) => same(&t),
                    (Err(_), Err(_)) => assert_eq!(&t[..3], b"ZWS"),
                    (a, b) => panic!("trailing data {}: streamed ok {} whole-file ok {}", String::from_utf8_lossy(&t[..3]), a.is_ok(), b.is_ok()),
                }
            }
        }
    }

    #[test]
    fn truncated_and_corrupt_files_behave_as_before() {
        let b = body(150_000);
        for f in [fws(&b), cws(&b), zws(&b)] {
            for cut in [3usize, 7, 8, 12, 16, 20, 40, f.len() / 2, f.len() - 1] {
                let t = &f[..cut];
                match (streamed(t), parse_movie(t, "file:///sd/t.swf".into())) {
                    (Ok(s), Ok((m, _))) => { assert_eq!(s.movie.data(), m.data()); assert_eq!(s.sha256, profile_id::sha256(t)); }
                    (Err(_), Err(_)) => {}
                    (a, b) => panic!("cut {cut} of {}: streamed ok {} whole-file ok {}", &String::from_utf8_lossy(&f[..3]), a.is_ok(), b.is_ok()),
                }
            }
            let mut c = f.clone();
            for i in (30..c.len()).step_by(997) { c[i] ^= 0x5a; }
            let (a, b) = (streamed(&c), parse_movie(&c, "file:///sd/t.swf".into()));
            assert_eq!(a.is_ok(), b.is_ok(), "corrupt {}", String::from_utf8_lossy(&f[..3]));
            if let (Ok(s), Ok((m, _))) = (a, b) { assert_eq!(s.movie.data(), m.data()); }
        }
        assert!(streamed(b"GIF89a....").err().unwrap().1.contains("not a SWF"));
        assert!(streamed(b"").err().unwrap().1.contains("not a SWF"));
        assert!(streamed(b"CWS\x0a\x01").err().unwrap().1.contains("truncated SWF header"));
    }

    #[test]
    fn dishonest_sizes_are_refused_before_allocating() {
        let mut f = cws(&body(10));
        f[4..8].copy_from_slice(&(((48u32 << 20) + 1)).to_le_bytes());
        let mut called = false;
        let e = load_movie_from(&f[..], f.len(), "u".into(), |_, _| { called = true; Ok(()) }).err().unwrap();
        assert!(e.1.contains("declares") && !called);
        let e = load_movie_from(&f[..], MAX_SWF_BYTES + 1, "u".into(), |_, _| Ok(())).err().unwrap();
        assert_eq!(e.0, "checking the file size");
        // The memory check sees the declared size and can refuse.
        let f = fws(&body(10));
        let e = load_movie_from(&f[..], f.len(), "u".into(), |h, _| Err(("checking free memory", format!("{}", h.declared)))).err().unwrap();
        assert_eq!(e, ("checking free memory", format!("{}", f.len())));
        // A small ZWS that claims a huge size: the capped decoder keeps only what is there.
        let b = body(1000);
        let mut z = zws(&b);
        z[4..8].copy_from_slice(&((40u32 << 20)).to_le_bytes());
        if let Ok(s) = streamed(&z) { assert!(s.movie.data().len() <= b.len()); }
    }

    struct Failing<'a> { data: &'a [u8], at: usize, pos: usize }
    impl std::io::Read for Failing<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos >= self.at { return Err(std::io::Error::other("SD card removed")); }
            let n = buf.len().min(self.at - self.pos).min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    #[test]
    fn read_errors_are_reported_not_played_truncated() {
        let b = body(300_000);
        for f in [fws(&b), cws(&b), zws(&b)] {
            for at in [4usize, 20, f.len() / 3, f.len() - 2] {
                let r = load_movie_from(Failing { data: &f, at, pos: 0 }, f.len(), "u".into(), |_, _| Ok(()));
                let e = r.err().expect("a read error must fail the load");
                assert_eq!(e.0, "reading the file", "{}", e.1);
                assert!(e.1.contains("SD card removed"));
            }
        }
    }

    #[test]
    fn missing_file_is_a_read_error() {
        let e = load_movie_file(std::path::Path::new("no/such/dir/x.swf"), "u".into(), |_, _| Ok(())).err().unwrap();
        assert_eq!(e.0, "reading the file");
    }

    #[test]
    fn sd_read_speed_reads_in_pieces_and_counts() {
        let p = std::env::temp_dir().join(format!("wiiflash-m34-speed-{}.bin", std::process::id()));
        std::fs::write(&p, vec![7u8; 300_000]).unwrap();
        let (n, _) = sd_read_speed(&p, 1 << 30, || 0.0).unwrap();
        let (m, _) = sd_read_speed(&p, 100_000, || 0.0).unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!((n, m), (300_000, 100_000));
    }
}
#[cfg(test)]
mod m90_oom_verdict_tests {
    use super::oom_verdict;
    #[test]
    fn verdicts() {
        // Super Mario 63 on the Wii (Mission 90 evidence): 52940 KiB arena, 52503 in use, 437 free, largest 7 KiB.
        assert_eq!(oom_verdict(65536, 52940 << 10, 52503 << 10, 437 << 10, 7 << 10, 70 << 10), "FULL");
        assert_eq!(oom_verdict(1 << 20, 50 << 20, 40 << 20, 200 << 10, 100 << 10, 0), "EXH");
        assert_eq!(oom_verdict(1 << 20, 50 << 20, 30 << 20, 20 << 20, 900 << 10, 0), "FRAG");
        assert_eq!(oom_verdict(1 << 20, 0, 0, 0, 0, 0), "?");
        assert_eq!(oom_verdict(4096, 50 << 20, 30 << 20, 20 << 20, 900 << 10, 0), "?");
    }
}

/// Mission 91: lazy AVM2 built-in classes. Real players built from the M91 fixtures (tests/m91) and an AVM2 test movie.
#[cfg(test)]
mod m91_lazy_avm2_tests {
    use super::*;
    use wiiflash_gx::soft::SoftDevice;

    fn with_player(rel: &str, frames: usize, check: fn(&mut Built, usize)) {
        let rel = rel.to_string();
        std::thread::Builder::new().stack_size(16 << 20).spawn(move || {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(&rel);
            let data = std::fs::read(&path).unwrap();
            let url = movie_url(&format!("sd:/wiiflash/games/{}", path.file_name().unwrap().to_string_lossy()));
            let (movie, _) = parse_movie(&data, url.clone()).unwrap();
            let saves = std::env::temp_dir().join(format!("swfii-m91-test-{}-{}", std::process::id(), path.file_stem().unwrap().to_string_lossy()));
            std::fs::create_dir_all(&saves).unwrap();
            let mut built = build_player(SoftDevice::new(640, 480), movie, Box::new(storage::SdStorage::new(saves.to_str().unwrap())),
                                         None, false, &url, "sd:/wiiflash/games", path.parent().unwrap().to_path_buf());
            check(&mut built, 0);
            for f in 1..=frames {
                built.run_loads();
                built.player.lock().unwrap().run_frame();
                check(&mut built, f);
            }
        }).unwrap().join().unwrap();
    }

    fn ready(b: &mut Built) -> (bool, bool) {
        b.player.lock().unwrap().mutate_with_update_context(|c| (c.avm2.is_ready(), c.m91_stage_has_avm2_object()))
    }

    #[test]
    fn avm1_root_never_loads_avm2_builtins() {
        // AVM1 root; it loads an AVM2 SWF (played as AVM1) and uses BitmapData, filters, SharedObject, Stage, Key,
        // Sound, TextField and duplicateMovieClip: none of that needs the AVM2 built-ins.
        with_player("tests/m91/lazy_mixed_m91.swf", 61, |b, f| {
            assert_eq!(ready(b), (false, false), "AVM2 built-ins (or the Stage's AVM2 object) present at frame {f}");
        });
    }

    #[test]
    fn avm2_root_loads_builtins_while_building() {
        with_player("games/draw_avm2.swf", 10, |b, f| {
            assert_eq!(ready(b), (true, true), "AVM2 root movie without built-ins at frame {f}");
        });
    }

    #[test]
    fn avm1_image_load_loads_builtins_later_with_stage_object() {
        // An image loaded by AVM1 becomes AVM2 Bitmap objects: the built-ins and the Stage's AVM2 object must appear
        // together (the Stage object is created right after the built-ins, as when they are loaded at startup).
        with_player("tests/m91/lazy_image_m91.swf", 61, |b, f| {
            let (r, s) = ready(b);
            assert_eq!(r, s, "built-ins {r} but Stage AVM2 object {s} at frame {f}");
            if f == 0 {
                assert!(!r, "AVM1 root loaded the AVM2 built-ins while building");
            }
            if f == 61 {
                assert!(r, "image loaded by AVM1 did not load the AVM2 built-ins");
            }
        });
    }
}

#[cfg(test)]
mod m92_tests {
    //! Mission 92: one-buffer lossless decoding (same bytes as M91), glow memory fallback rules, region overflow.
    use ruffle_render::utils::{m91_decode_lossless, m92_decode_lossless};
    use swf::{BitmapFormat, DefineBitsLossless};

    /// zlib stream with stored (uncompressed) deflate blocks.
    fn zlib_stored(data: &[u8]) -> Vec<u8> {
        let mut o = vec![0x78, 0x01];
        let chunks: Vec<&[u8]> = if data.is_empty() { vec![&[][..]] } else { data.chunks(65535).collect() };
        for (i, c) in chunks.iter().enumerate() {
            o.push((i + 1 == chunks.len()) as u8);
            let n = c.len() as u16;
            o.extend_from_slice(&n.to_le_bytes());
            o.extend_from_slice(&(!n).to_le_bytes());
            o.extend_from_slice(c);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &x in data {
            a = (a + x as u32) % 65521;
            b = (b + a) % 65521;
        }
        o.extend_from_slice(&((b << 16) | a).to_be_bytes());
        o
    }

    fn bytes(seed: u32, n: usize) -> Vec<u8> {
        let mut x = seed.wrapping_mul(2654435761).wrapping_add(12345);
        (0..n).map(|_| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; (x >> 3) as u8 }).collect()
    }

    fn tag(version: u8, format: BitmapFormat, w: u16, h: u16, raw: &[u8]) -> (DefineBitsLossless<'static>, Vec<u8>) {
        let z = zlib_stored(raw);
        (DefineBitsLossless { version, id: 1, format, width: w, height: h, data: std::borrow::Cow::Owned(z.clone()) }, z)
    }

    fn same(t: &DefineBitsLossless) {
        let a = m91_decode_lossless(t).expect("m91");
        let b = m92_decode_lossless(t).expect("m92");
        assert_eq!((a.width(), a.height(), a.format()), (b.width(), b.height(), b.format()));
        assert_eq!(a.data(), b.data(), "{:?} v{} {}x{}", t.format, t.version, t.width, t.height);
    }

    #[test]
    fn m92_lossless_bytes_equal_m91_for_every_format_and_padding() {
        let mut cases = 0;
        for &(w, h) in &[(1u16, 1u16), (2, 1), (3, 5), (4, 4), (5, 3), (7, 9), (8, 2), (33, 17), (250, 3), (1, 300)] {
            let (wu, hu) = (w as usize, h as usize);
            for version in [1u8, 2] {
                let seed = (w as u32) << 8 ^ h as u32 ^ (version as u32) << 20;
                // RGB32 (exact, short by a few bytes, and with trailing bytes)
                for extra in [0isize, -3, 7] {
                    let n = (wu * hu * 4) as isize + extra;
                    let (t, _) = tag(version, BitmapFormat::Rgb32, w, h, &bytes(seed, n.max(0) as usize));
                    same(&t);
                    cases += 1;
                }
                // RGB15 rows padded to an even width
                let raw = bytes(seed ^ 1, ((wu + 1) & !1) * 2 * hu);
                same(&tag(version, BitmapFormat::Rgb15, w, h, &raw).0);
                let mut longer = raw.clone();
                longer.extend_from_slice(&[9; 11]);
                same(&tag(version, BitmapFormat::Rgb15, w, h, &longer).0);
                cases += 2;
                // palette images rows padded to 4, indices beyond the palette included
                for num_colors in [0u8, 1, 15, 200, 255] {
                    let pal = (num_colors as usize + 1) * if version == 2 { 4 } else { 3 };
                    let raw = bytes(seed ^ num_colors as u32, pal + ((wu + 3) & !3) * hu);
                    same(&tag(version, BitmapFormat::ColorMap8 { num_colors }, w, h, &raw).0);
                    cases += 1;
                }
            }
        }
        assert_eq!(cases, 200);
    }

    #[test]
    fn m92_lossless_short_data_behaves_like_m91() {
        // shorter than M91 reads: M91 indexes out of bounds (panics); M92 re-runs the M91 code, so it panics the same way
        for format in [BitmapFormat::Rgb15, BitmapFormat::ColorMap8 { num_colors: 3 }] {
            let (t, _) = tag(2, format, 9, 9, &bytes(5, 40));
            let a = std::panic::catch_unwind(|| m91_decode_lossless(&t).map(|b| b.data().to_vec()));
            let b = std::panic::catch_unwind(|| m92_decode_lossless(&t).map(|b| b.data().to_vec()));
            assert_eq!(a.is_err(), b.is_err());
        }
        // corrupt zlib: both return the same error kind
        let bad = DefineBitsLossless { version: 1, id: 1, format: BitmapFormat::Rgb32, width: 2, height: 2,
            data: std::borrow::Cow::Owned(vec![0x78, 0x01, 0xff, 0x00]) };
        assert!(m91_decode_lossless(&bad).is_err() && m92_decode_lossless(&bad).is_err());
    }

    #[test]
    fn m92_lossless_large_palette_image_is_one_exact_buffer() {
        // the size class of the Super Smash Flash failure (594,425 pixels -> 2,377,700 B RGBA)
        let (w, h) = (1025u16, 580u16);
        let raw = bytes(77, 256 * 4 + ((w as usize + 3) & !3) * h as usize);
        let (t, _) = tag(2, BitmapFormat::ColorMap8 { num_colors: 255 }, w, h, &raw);
        let b = m92_decode_lossless(&t).unwrap();
        assert_eq!(b.data().len(), w as usize * h as usize * 4);
        same(&t);
    }

    #[test]
    fn m92_glow_m50_path_still_used_beyond_the_m61_radius() {
        use swf::{Color, Fixed16, Fixed8, GlowFilter, GlowFilterFlags};
        use wiiflash_gx::filters;
        // radius > M61_MAX_R: M61 declines for its limit (not memory), so the M50 code still runs (and succeeds)
        let f = GlowFilter { color: Color { r: 10, g: 200, b: 30, a: 255 }, blur_x: Fixed16::from_f32(400.0),
            blur_y: Fixed16::from_f32(400.0), strength: Fixed8::from_f32(1.0), flags: GlowFilterFlags::from_bits_retain(0x20 | 1) };
        assert!(!filters::m61_blur_ok(400.0, 400.0)); // stage-scaled blurs can exceed 255
        let img: Vec<u8> = (0..12 * 12 * 4).map(|i| if i % 4 == 3 { 255 } else { 100 }).collect();
        let mut a = img.clone();
        assert!(filters::glow(&mut a, 12, 12, &f, 0, 0));
        let mut b = img.clone();
        let skips = filters::M92_FILTER_MEM_SKIPS.load(std::sync::atomic::Ordering::Relaxed);
        assert!(filters::apply_m61(&mut b, 12, 12, &ruffle_render::filters::Filter::GlowFilter(f.clone())));
        assert_eq!(a, b);
        assert_eq!(filters::M92_FILTER_MEM_SKIPS.load(std::sync::atomic::Ordering::Relaxed), skips);
    }

    #[test]
    fn m92_texture_kinds_add_up_to_the_texture_total() {
        let mut r = wiiflash_gx::GxRenderBackend::new(wiiflash_gx::soft::SoftDevice::new(4, 4));
        use ruffle_render::backend::RenderBackend;
        let before = wiiflash_gx::texture_categories();
        let h = r.register_bitmap(ruffle_render::bitmap::Bitmap::new(16, 16, ruffle_render::bitmap::BitmapFormat::Rgba, vec![7; 1024])).unwrap();
        let c = r.create_empty_texture(std::num::NonZeroU32::new(8).unwrap(), std::num::NonZeroU32::new(8).unwrap()).unwrap();
        let mid = wiiflash_gx::texture_categories();
        assert!(mid[0].1 > before[0].1 && mid[0].0 >= before[0].0 + 1024, "bitmap kind");
        assert!(mid[1].1 > before[1].1 && mid[1].0 >= before[1].0 + 256, "cache kind");
        drop((h, c));
    }
}
