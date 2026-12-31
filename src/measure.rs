//! Mission 72: Measure Gameplay, a lightweight 10-second speed measurement.
//!
//! The main loop already times each Ruffle tick, render and present and reads the CPU counters for every loop.
//! This module only adds those numbers into one fixed-size block while a measurement runs. It turns on no profiler
//! scopes, counts no actions or properties, allocates nothing per loop (the block is allocated when the measurement
//! is chosen in the menu, before it starts), and writes no file and uses no network until the 10 seconds are over.
//! The summary text is made after the end, once.

use std::fmt::Write;
use std::time::{Duration, Instant};

/// Length of a measurement.
pub const SECONDS: u64 = 10;
/// Per-loop durations kept for the median and the 95th percentile (more loops than this are still counted in the sums).
pub const KEPT: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// Chosen in the menu; starts with the first loop after the game resumes.
    Armed,
    Running,
    /// 10 seconds are over; the summary can be made and saved.
    Done,
}

/// Everything a measurement keeps. Fixed size (about 4 KiB, mostly `loop_us`).
pub struct Measure {
    state: State,
    start: Option<Instant>,
    end: Option<Instant>,
    last_loop_start: Option<Instant>,
    frames_start: u32,
    frames_end: u32,
    loops: u32,
    tick_us: u64,
    render_us: u64,
    vsync_us: u64,
    sleep_us: u64,
    deadline_loops: u32,
    worst_loop_us: u32,
    /// Sums of the per-loop CPU counter deltas over the Ruffle tick: cycles, instructions, L1 data misses, cycles (check).
    pmc_tick: [u64; 4],
    loop_us: [u32; KEPT],
    /// Mission 92: renderer phase totals (us, counts) at the start and at the end (see wiiflash_gx::m92_phase).
    ph: [([u32; PH], [u32; PH]); 2],
    /// Mission 93: phase totals at the previous loop start (for the per-loop differences of the slowest loops).
    ph_prev: ([u32; PH], [u32; PH]),
    frames_prev: u32,
    /// Mission 93: the last add_loop values (they belong to the loop that the next loop_start ends).
    last: [u32; 3],
    /// Mission 93: the slowest loops of the window, slowest first.
    slow: [SlowLoop; SLOW],
    /// Mission 93: loops by duration (see BUCKET_MS): count, microseconds, cache renders, CPU filter microseconds.
    buckets: [[u64; 4]; BUCKETS],
    /// Mission 93: audio, filter and memory counters at the start and at the end (see `extra_counters`).
    ex: [[u32; NEX]; 2],
    /// Mission 104: m104_counters at the start and at the end.
    ex4: [[u32; NEX4]; 2],
    /// Mission 94: the last loop's segments outside tick and render (see `add_segments`) and their window sums.
    seg: [u32; NSEG],
    seg_sum: [u64; NSEG],
    /// Mission 94: memory counters at the previous loop start (per-loop differences of the slowest loops) and at the
    /// window's start and end.
    m94_prev: [u32; NM94],
    m94: [[u32; NM94]; 2],
    /// Mission 124 (E2): tick counters at the previous loop start.
    m124_prev: [u32; crate::m124::NT],
    /// Mission 95: M40 PCM cache counters (starts, hits, misses, uncacheable) at the start and end of the window.
    pcm: [[u32; 4]; 2],
    /// Mission 94: root timeline frame at the window's start and end (0 = unknown).
    root_frames: [u32; 2],
}

/// Mission 94: main-loop segments outside the Ruffle tick and render, measured by the loop (microseconds):
/// before the tick (input, controller snapshots, player lock), loader futures after the render, the M94 memory step,
/// and the shape re-parses / their count inside the render (part of the walk).
pub const NSEG: usize = 12;
pub mod seg {
    pub const PRE: usize = 0;
    pub const LOADS: usize = 1;
    pub const M94: usize = 2;
    pub const REPARSE_US: usize = 3;
    pub const REPARSE_N: usize = 4;
    /// Mission 95, parts of PRE: controller poll; input events delivered to the player (including the Flash handlers
    /// they run: button actions, onPress/onRelease, onKeyDown, Key/Mouse listeners); waiting for the player lock.
    /// PRE minus these three = the rest of the loop start (pause/diagnostic pages, toasts).
    pub const POLL: usize = 5;
    pub const EVENTS: usize = 6;
    pub const LOCK: usize = 9;
    /// Mission 95, outside PRE (before the next loop's start, so inside this loop's time): the diagnostic memory
    /// samples (M46 history: mallinfo every 30 loops; M62 timeline: heap walk every 10 s) and the M76 sleep to the
    /// next Flash frame.
    pub const SAMPLES: usize = 7;
    pub const SLEEP: usize = 8;
    /// Mission 155 (J1): ActionScript 3 run INSIDE the render call (Event.RENDER listeners after Stage.invalidate, with the
    /// GC step after them): time and number of runs. Part of Render + present, but game code, not drawing.
    pub const RENDER_AS_US: usize = 10;
    pub const RENDER_AS_N: usize = 11;
}

/// Mission 94: memory counters (cumulative, wrapping): newlib refusals seen, blocks the region held after a refusal
/// (M92 large + M94 small), KiB released by the pressure controller (textures), texture evictions, pressure events
/// (hard, soft), KiB released from the parsed-shape cache's account, refusals the region could not hold either.
pub const NM94: usize = 17;
pub mod m94c {
    pub const REFUSALS: usize = 0;
    pub const HELD: usize = 1;
    pub const RECLAIMED_KIB: usize = 2;
    pub const EVICTIONS: usize = 3;
    pub const HARD: usize = 4;
    pub const SOFT: usize = 5;
    pub const SHAPE_KIB: usize = 6;
    pub const NOT_HELD: usize = 7;
    /// Mission 96: textures rebuilt after eviction; of those, rebuilt before (evicted and rebuilt more than once =
    /// residency thrashing); newlib refusals below 16 KiB held by the region (M96 tiny tier).
    pub const REBUILDS: usize = 8;
    pub const REBUILD_AGAIN: usize = 9;
    pub const TINY_HELD: usize = 10;
    /// Mission 99: failed texture rebuilds (both modes) and their microseconds; of the M99 gate: refused by the probe
    /// before decoding, skipped while backing off, rebuilt after earlier failures; AVM1/AVM2 calls refused by the stack guard.
    pub const RB_FAILS: usize = 11;
    pub const RB_FAIL_US: usize = 12;
    pub const RB_PROBE: usize = 13;
    pub const RB_SKIPPED: usize = 14;
    pub const RB_RECOVERED: usize = 15;
    pub const STACK_TRIPS: usize = 16;
}

/// Mission 94: the counters of `m94c` now.
pub fn m94_counters() -> [u32; NM94] {
    use std::sync::atomic::Ordering::Relaxed;
    let o = crate::dmaregion::overflow_stats();
    let sm = crate::dmaregion::small_stats();
    let r = wiiflash_gx::backend::m94r::snapshot();
    use wiiflash_gx::backend::m99g;
    let g = m99g::snapshot();
    let small_refused = sm.4.iter().fold(0u32, |a, &b| a.wrapping_add(b));
    [crate::m94::refusals(), o.0.wrapping_add(sm.0), crate::m94::RECLAIMED_KIB.load(Relaxed),
     r[wiiflash_gx::backend::m94r::EVICT_GRAD].wrapping_add(r[wiiflash_gx::backend::m94r::EVICT_BMP]),
     crate::m94::HARD.load(Relaxed), crate::m94::SOFT.load(Relaxed), crate::m94::SHAPE_RELEASED.load(Relaxed),
     o.3.wrapping_add(small_refused),
     r[wiiflash_gx::backend::m94r::REBUILD_GRAD].wrapping_add(r[wiiflash_gx::backend::m94r::REBUILD_BMP]),
     r[wiiflash_gx::backend::m94r::REBUILD_AGAIN], crate::dmaregion::tiny_stats().0,
     g[m99g::FAILS], g[m99g::FAIL_US], g[m99g::PROBE_REFUSED], g[m99g::SKIPPED], g[m99g::RECOVERED],
     ruffle_core::wiiflash_profile::M99_STACK_TRIPS.load(Relaxed)]
}

/// Mission 93: slowest loops kept with their phase differences.
pub const SLOW: usize = 6;
/// Mission 93: loop-duration histogram edges, milliseconds (a loop of d ms goes into the last bucket with edge <= d).
pub const BUCKET_MS: [u32; 6] = [0, 20, 50, 100, 200, 400];
pub const BUCKETS: usize = BUCKET_MS.len();

/// Mission 93: one slow loop: its number in the window, its time, tick / render / refresh wait, the Flash updates it
/// ran, and the renderer phase differences (microseconds, calls) over it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SlowLoop {
    pub index: u32,
    pub us: u32,
    pub tick_us: u32,
    pub render_us: u32,
    pub vsync_us: u32,
    pub updates: u32,
    pub ph_us: [u32; PH],
    pub ph_n: [u32; PH],
    /// Mission 94: this loop's segments outside tick and render (see `seg`) and memory counter differences (`m94c`).
    pub seg: [u32; NSEG],
    pub m94: [u32; NM94],
    /// Mission 124 (E2): the tick's counter differences (crate::m124::tick_counters).
    pub m124: [u32; crate::m124::NT],
}

/// Mission 93: cumulative counters read at the start and the end of a window (all 32-bit, wrapping differences).
pub const NEX: usize = 32;
/// Mission 104: window counters (see m104_counters and the ex::C_* indices minus 32)
pub const NEX4: usize = 16;
pub mod ex {
    pub const SND_REQ: usize = 0; // sound start requests
    pub const SND_CAP: usize = 1; // refused at the 32-sound limit
    pub const SND_FAIL: usize = 2; // refused by the decoder
    pub const SND_STREAM_CAP: usize = 3; // stream sounds refused at the limit
    pub const UNDERRUNS: usize = 4; // audio output underrun events (silence)
    pub const UNDERRUN_FRAMES: usize = 5; // silent output frames from underruns (48 kHz)
    pub const MIX_US: usize = 6; // mixer thread time, microseconds
    pub const M93_LISTS: usize = 7; // filter lists done in tile order
    pub const M93_NOOP: usize = 8; // of them unsupported-only (padding only)
    pub const M93_GLOWS: usize = 9; // glows done in tile order
    pub const M93_DECLINED: usize = 10; // filter lists handed to the M92 path
    pub const FS: usize = 11; // glow/shadow filters left out because their memory was refused (M92)
    pub const OVF: usize = 12; // large blocks the GX region took after newlib refused them (M92)
    pub const OVF_REFUSED: usize = 13; // ... refused by the region too
    pub const PREDECODES: usize = 14; // M93 early decodes of overlapping repeats of a short sound
    pub const PREDECODE_US: usize = 15; // their game-thread time, microseconds
    // Mission 97: why filter lists went to the M92 path (first reason met), BlurFilter steps done in tile order, and
    // bitmaps larger than 1024 made from rows (streamed downscale)
    pub const DECL_BLUR: usize = 16;
    pub const DECL_CMATRIX: usize = 17;
    pub const DECL_RADIUS: usize = 18;
    pub const DECL_MEM: usize = 19;
    pub const M97_BLURS: usize = 20;
    pub const M97_BLUR_US: usize = 21;
    pub const M97_LISTS: usize = 22;
    pub const BMP_DIRECT: usize = 23;
    pub const BMP_SAVED_KIB: usize = 24;
    pub const BMP_REBUILD: usize = 25;
    pub const BMP_ROWS_FAILED: usize = 26;
    // Mission 97 AVM1: clip-value pushes whose path check used the epoch / walked the parent chain
    pub const PATH_SKIPPED: usize = 27;
    pub const PATH_WALKED: usize = 28;
    // Mission 97 scene transitions: gradient textures baked, of them with the stop table built once, bake time (us)
    pub const GRAD_BAKES: usize = 29;
    pub const GRAD_FAST: usize = 30;
    pub const GRAD_US: usize = 31;
    // Mission 104 (window differences): bitmap caches re-rendered by reason / reused (core), cache entries not drawn,
    // over the GX limit, big-bitmap tiles built and their microseconds, tile draws, draws back on the M103 path,
    // ColorMatrix filters and microseconds
    pub const C_NEW: usize = 0;
    pub const C_INV: usize = 1;
    pub const C_MAT: usize = 2;
    pub const C_SIZE: usize = 3;
    pub const C_REUSED: usize = 4;
    pub const C_SKIPPED: usize = 5;
    pub const C_TOO_LARGE: usize = 6;
    pub const T_BUILDS: usize = 7;
    pub const T_US: usize = 8;
    pub const T_DRAWS: usize = 9;
    pub const T_FALLBACK: usize = 10;
    pub const CM_N: usize = 11;
    pub const CM_US: usize = 12;
    pub const C_UNCACHED: usize = 13;
    pub const C_RETRIED: usize = 14;
    pub const C_RETRY_MARKED: usize = 15;
}

/// Mission 93: the counters of `ex` now.
pub fn extra_counters() -> [u32; NEX] {
    use std::sync::atomic::Ordering::Relaxed;
    use wiiflash_gx::filters::{m93_get, m93c};
    let s = ruffle_core::backend::audio::wiiflash_m93_sound::snapshot();
    let (ovf, _, _, ovf_refused) = crate::dmaregion::overflow_stats();
    let a = ruffle_core::backend::audio::wiiflash_m93_audio::snapshot();
    use wiiflash_gx::backend::m97b;
    let b = m97b::snapshot();
    let g97 = wiiflash_gx::backend::m97g::snapshot();
    [s[0], s[1], s[2], s[4], crate::audio::RING.underrun_events.load(Relaxed), crate::audio::RING.underrun_frames.load(Relaxed),
     crate::audio::STATS.mix_us.load(Relaxed), m93_get(m93c::LISTS) as u32, m93_get(m93c::NOOP_LISTS) as u32, m93_get(m93c::GLOWS) as u32,
     m93_get(m93c::DECLINED) as u32, wiiflash_gx::filters::M92_FILTER_MEM_SKIPS.load(Relaxed), ovf, ovf_refused, a[0], a[1],
     m93_get(m93c::DECL_BLUR) as u32, m93_get(m93c::DECL_CMATRIX) as u32, m93_get(m93c::DECL_RADIUS) as u32, m93_get(m93c::DECL_MEM) as u32,
     m93_get(m93c::M97_BLURS) as u32, m93_get(m93c::M97_BLUR_US) as u32, m93_get(m93c::M97_LISTS) as u32, b[m97b::DIRECT], b[m97b::SAVED_KIB],
     b[m97b::REBUILD], b[m97b::ROWS_FAILED],
     ruffle_core::wiiflash_m97_path::SKIPPED.load(Relaxed), ruffle_core::wiiflash_m97_path::WALKED.load(Relaxed),
     g97[wiiflash_gx::backend::m97g::BAKES], g97[wiiflash_gx::backend::m97g::BAKES_FAST], g97[wiiflash_gx::backend::m97g::BAKE_US]]
}

/// Mission 104: bitmap-cache, tile and ColorMatrix counters (window differences; indices ex::C_* .. ex::CM_US).
pub fn m104_counters() -> [u32; NEX4] {
    use ruffle_core::wiiflash_profile::m104_cache as k4;
    use wiiflash_gx::backend::m104s as z4;
    let (c4, t4) = (k4::snapshot(), z4::snapshot());
    [c4[k4::NEW], c4[k4::INVALIDATED], c4[k4::MATRIX], c4[k4::SIZE], c4[k4::REUSED], t4[z4::CACHE_SKIPPED], t4[z4::CACHE_TOO_LARGE],
     t4[z4::BUILDS], t4[z4::BUILD_US], t4[z4::DRAWS], t4[z4::FALLBACK], t4[z4::CMATRIX], t4[z4::CMATRIX_US], t4[z4::CACHE_UNCACHED], c4[k4::RETRIED], t4[z4::CACHE_RETRY_MARKED]]
}

/// Mission 95: the voice-lifecycle report (AudioManager voices: requests, refusals, natural ends, stops, lifetimes
/// against the expected length). One line per tracked sound, busiest first; the sound is named by its declared length.
pub fn m95_voice_lines(v: &ruffle_core::backend::audio::wiiflash_m95_voice::Snapshot) -> Vec<String> {
    use ruffle_core::backend::audio::wiiflash_m95_voice::HIST_MS;
    let mut out = Vec::new();
    let mut rows: Vec<_> = v.rows.iter().filter(|r| r.key != 0 && r.requests > 0).collect();
    rows.sort_by(|a, b| b.requests.cmp(&a.requests).then(a.key.cmp(&b.key)));
    let line = |name: String, r: &ruffle_core::backend::audio::wiiflash_m95_voice::Row| {
        let avg = if r.ended > 0 { r.life_ms_sum as f64 / r.ended as f64 } else { 0.0 };
        let exp = if r.ended > 0 { r.expect_ms_sum as f64 / r.ended as f64 } else { 0.0 };
        format!("  {name}: {} requests, {} started, {} refused at the limit, {} by the decoder | {} ended ({} started before the window; lifetime avg {:.0} ms, max {} ms; expected {:.0} ms), {} too long, {} stopped | loops up to {}, envelopes {}, in/out points {}",
            r.requests, r.accepted, r.refused_cap, r.refused_decoder, r.ended, r.ended_before, avg, r.life_ms_max, exp, r.over_long, r.stopped, r.loops_max,
            r.with_envelope, r.with_in_out)
    };
    for r in &rows {
        let name = if r.key == u64::MAX { "stream sounds".to_string() } else { format!("sound #{} ({} ms)", r.key & 0xffff_ffff, r.ms) };
        out.push(line(name, r));
    }
    if v.other.requests > 0 || v.other.ended > 0 || v.other.stopped > 0 {
        out.push(line("other sounds".to_string(), &v.other));
    }
    let lab = |k: usize| if k + 1 == HIST_MS.len() { format!(">={}", HIST_MS[k - 1]) } else { format!("<{}", HIST_MS[k]) };
    let h: Vec<String> = (0..HIST_MS.len()).map(|k| format!("{} ms {}", lab(k), v.hist[k])).collect();
    out.push(format!("  Lifetimes of voices that ended by themselves (Flash time): {} | longest wall-clock {} ms", h.join(", "), v.wall_max_ms));
    out.push(format!("  Voices registered at the end: {} (oldest {} ms)", v.live, v.oldest_live_ms));
    // Mission 97: window semantics (ends can exceed starts: voices started before the window end inside it)
    let (eb, sb) = v.rows.iter().chain(std::iter::once(&v.other)).fold((0u32, 0u32), |(a, b), r| (a + r.ended_before, b + r.stopped_before));
    let (st, en, sp) = v.rows.iter().chain(std::iter::once(&v.other)).fold((0u32, 0u32, 0u32), |(a, b, c), r| (a + r.accepted, b + r.ended, c + r.stopped));
    out.push(format!("  Mission 97 window: {} voices active at the start, {} started in the window, {} ended by themselves ({} of them started before the window), {} stopped ({} started before), {} active at the end; longest wall-clock of voices started in the window {} ms (the longest above can include time the HOME menu was open)",
        v.live_at_start, st, en, eb, sp, sb, v.live, v.wall_max_in_ms));
    out
}

/// Mission 95: M40 PCM cache counters now (starts, hits, misses, uncacheable).
pub fn pcm_counters() -> [u32; 4] {
    use ruffle_core::backend::audio::wiiflash_m40 as c;
    use std::sync::atomic::Ordering::Relaxed;
    [c::STARTS.load(Relaxed), c::HITS.load(Relaxed), c::MISSES.load(Relaxed), c::UNCACHEABLE.load(Relaxed)]
}

/// Mission 95: the VOICES section of the report.
fn m95_voices(o: &mut String, s: &Summary) {
    use std::sync::atomic::Ordering::Relaxed;
    let _ = writeln!(o, "VOICES (Mission 95; sound instances of this window: who asked, who was refused, how long each voice held");
    let _ = writeln!(o, "its place; Flash and SWFii play at most 32 at once and refuse new starts while 32 play)");
    for l in m95_voice_lines(&s.voices) {
        let _ = writeln!(o, "{l}");
    }
    let c = &s.pcm;
    let _ = writeln!(o, "  Decoded-sound cache (M40): {} event starts, {} replayed from the cache, {} decoded, {} not cacheable; cache {} KiB",
        c[0], c[1], c[2], c[3], ruffle_core::backend::audio::wiiflash_m40::BYTES.load(Relaxed) / 1024);
}

/// Mission 92: number of renderer phases.
pub const PH: usize = wiiflash_gx::m92_phase::N;

/// Values reported by a finished measurement (also used by the tests).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub secs: f64,
    pub loops: u32,
    pub flash_updates: u32,
    pub updates_per_sec: f64,
    pub loops_per_sec: f64,
    pub avg_loop_ms: f64,
    pub median_loop_ms: f64,
    pub p95_loop_ms: f64,
    /// Mission 124: 99th percentile loop time (ms).
    pub p99_loop_ms: f64,
    pub worst_loop_ms: f64,
    pub avg_tick_ms: f64,
    pub avg_render_ms: f64,
    pub avg_vsync_ms: f64,
    pub avg_sleep_ms: f64,
    pub deadline_loops: u32,
    pub cycles_per_tick: f64,
    pub instr_per_tick: f64,
    pub l1d_per_tick: f64,
    pub cycles_check: f64,
    /// Mission 92: per loop, milliseconds and calls of each renderer phase (wiiflash_gx::m92_phase indices).
    pub phase_ms: [f64; PH],
    pub phase_n: [f64; PH],
    /// Mission 93: slowest loops (slowest first; unused entries have us = 0) and the loop-duration histogram.
    pub slow: [SlowLoop; SLOW],
    pub buckets: [[u64; 4]; BUCKETS],
    /// Mission 93: differences of the `ex` counters over the window, and the most sounds registered at once.
    pub ex: [u32; NEX],
    /// Mission 104: window differences of m104_counters.
    pub ex4: [u32; NEX4],
    pub max_sounds: u32,
    /// Mission 94: per loop averages of the segments (ms; re-parses: ms and count), memory counter differences over the
    /// window, root timeline frames at the start and end.
    pub seg_ms: [f64; NSEG],
    pub m94: [u32; NM94],
    pub root_frames: [u32; 2],
    /// Mission 95: the voice-lifecycle table of the window, and the M40 PCM cache counter differences.
    pub voices: ruffle_core::backend::audio::wiiflash_m95_voice::Snapshot,
    pub pcm: [u32; 4],
}

impl Measure {
    /// Allocated when Measure Gameplay is chosen (before any timing), so the loop never allocates.
    pub fn new() -> Box<Self> {
        let _ = ruffle_core::wiiflash_profile::m106_gc::take(); // Mission 106: GC counters per window
        let _ = ruffle_core::wiiflash_m109::take(); // Mission 109: M109 counters per window
        Box::new(Self {
            state: State::Armed,
            start: None,
            end: None,
            last_loop_start: None,
            frames_start: 0,
            frames_end: 0,
            loops: 0,
            tick_us: 0,
            render_us: 0,
            vsync_us: 0,
            sleep_us: 0,
            deadline_loops: 0,
            worst_loop_us: 0,
            pmc_tick: [0; 4],
            loop_us: [0; KEPT],
            ph: [([0; PH], [0; PH]); 2],
            ph_prev: ([0; PH], [0; PH]),
            frames_prev: 0,
            last: [0; 3],
            slow: [SlowLoop::default(); SLOW],
            buckets: [[0; 4]; BUCKETS],
            ex: [[0; NEX]; 2],
            ex4: [[0; NEX4]; 2],
            seg: [0; NSEG],
            seg_sum: [0; NSEG],
            m94_prev: [0; NM94],
            m124_prev: [0; crate::m124::NT],
            pcm: [[0; 4]; 2],
            m94: [[0; NM94]; 2],
            root_frames: [0; 2],
        })
    }

    /// Mission 94: the segments of the loop that is running (call after its loads, before the next loop_start).
    #[inline]
    pub fn add_segments(&mut self, s: [u32; NSEG]) {
        if self.state != State::Running {
            return;
        }
        self.seg = s;
        for i in 0..NSEG {
            self.seg_sum[i] += s[i] as u64;
        }
    }

    /// Mission 95: time spent after this loop's segments and before the next loop_start (samples, pacing sleep).
    #[inline]
    pub fn add_tail(&mut self, i: usize, us: u32) {
        if self.state != State::Running || i >= NSEG {
            return;
        }
        self.seg[i] = self.seg[i].saturating_add(us);
        self.seg_sum[i] += us as u64;
    }

    /// Mission 95: true while a window is measuring (diagnostic heap walks wait until it ends).
    pub fn is_measuring(&self) -> bool {
        self.state == State::Running
    }

    /// Mission 94: the root timeline's current frame (first and last seen while running).
    #[inline]
    pub fn note_root_frame(&mut self, f: u32) {
        if self.state != State::Running {
            return;
        }
        if self.root_frames[0] == 0 {
            self.root_frames[0] = f;
        }
        self.root_frames[1] = f;
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn is_running(&self) -> bool {
        self.state == State::Running
    }

    /// Call at the start of every main loop with the always-on Flash update counter. Starts an armed measurement,
    /// and ends a running one at the first loop boundary after 10 s. Returns true when it has just ended.
    #[inline]
    pub fn loop_start(&mut self, now: Instant, flash_frames: u32) -> bool {
        match self.state {
            State::Armed => {
                self.state = State::Running;
                self.start = Some(now);
                self.last_loop_start = Some(now);
                self.frames_start = flash_frames;
                self.ph[0] = wiiflash_gx::m92_phase::snapshot();
                self.ph_prev = self.ph[0];
                self.frames_prev = flash_frames;
                ruffle_core::backend::audio::wiiflash_m93_sound::reset_max();
                ruffle_core::backend::audio::wiiflash_m95_voice::reset();
                self.pcm[0] = pcm_counters();
                self.ex[0] = extra_counters();
                self.ex4[0] = m104_counters();
                crate::m113::window_start();
                crate::m114::window_start();
                self.m94[0] = m94_counters();
                self.m94_prev = self.m94[0];
                self.m124_prev = crate::m124::tick_counters(); // Mission 124 (E2)
                false
            }
            State::Running => {
                if let Some(prev) = self.last_loop_start {
                    let us = now.saturating_duration_since(prev).as_micros().min(u32::MAX as u128) as u32;
                    // the loop that just ended is loop number `self.loops` (counted by its add_loop)
                    if self.loops >= 1 && (self.loops as usize) <= KEPT {
                        self.loop_us[self.loops as usize - 1] = us;
                    }
                    self.worst_loop_us = self.worst_loop_us.max(us);
                    self.m93_loop_end(us, flash_frames);
                }
                self.last_loop_start = Some(now);
                if self.start.is_some_and(|s| now.saturating_duration_since(s) >= Duration::from_secs(SECONDS)) {
                    self.state = State::Done;
                    self.end = Some(now);
                    self.frames_end = flash_frames;
                    self.ph[1] = wiiflash_gx::m92_phase::snapshot();
                    self.ex[1] = extra_counters();
                    self.ex4[1] = m104_counters();
                    crate::m113::window_end();
                    crate::m114::window_end();
                    self.m94[1] = m94_counters();
                    self.pcm[1] = pcm_counters();
                    return true;
                }
                false
            }
            State::Done => false,
        }
    }

    /// Mission 93: the loop that just ended took `us`: phase differences since the previous loop start (one snapshot of
    /// the phase totals per loop, no allocation), the histogram bucket, and a place among the slowest loops.
    fn m93_loop_end(&mut self, us: u32, flash_frames: u32) {
        let now = wiiflash_gx::m92_phase::snapshot();
        let d_us: [u32; PH] = std::array::from_fn(|i| now.0[i].wrapping_sub(self.ph_prev.0[i]));
        let d_n: [u32; PH] = std::array::from_fn(|i| now.1[i].wrapping_sub(self.ph_prev.1[i]));
        self.ph_prev = now;
        crate::m113::note_loop(d_us[wiiflash_gx::m92_phase::LIST]); // Mission 113: display-list ms per loop
        let m94_now = m94_counters();
        let d_m94: [u32; NM94] = std::array::from_fn(|i| m94_now[i].wrapping_sub(self.m94_prev[i]));
        self.m94_prev = m94_now;
        let m124_now = crate::m124::tick_counters();
        let d_m124: [u32; crate::m124::NT] = std::array::from_fn(|i| m124_now[i].wrapping_sub(self.m124_prev[i]));
        self.m124_prev = m124_now;
        let seg = std::mem::take(&mut self.seg);
        let updates = flash_frames.wrapping_sub(self.frames_prev);
        self.frames_prev = flash_frames;
        let ms = us / 1000;
        let k = BUCKET_MS.iter().rposition(|&e| ms >= e).unwrap_or(0);
        let b = &mut self.buckets[k];
        b[0] += 1;
        b[1] += us as u64;
        b[2] += d_n[wiiflash_gx::m92_phase::CACHE] as u64;
        b[3] += d_us[wiiflash_gx::m92_phase::FILTER] as u64;
        if us > self.slow[SLOW - 1].us {
            let e = SlowLoop { index: self.loops, us, tick_us: self.last[0], render_us: self.last[1], vsync_us: self.last[2], updates, ph_us: d_us, ph_n: d_n,
                seg, m94: d_m94, m124: d_m124 };
            let mut i = SLOW - 1;
            while i > 0 && self.slow[i - 1].us < us {
                self.slow[i] = self.slow[i - 1];
                i -= 1;
            }
            self.slow[i] = e;
        }
    }

    /// Call once per loop after render with the numbers the loop already has. Only sums; nothing else.
    #[inline]
    pub fn add_loop(&mut self, tick_us: u32, render_us: u32, vsync_us: u32, pmc_tick: [u32; 4], sleep_us: u32, deadline: bool) {
        if self.state != State::Running {
            return;
        }
        self.loops += 1;
        self.last = [tick_us, render_us, vsync_us];
        self.tick_us += tick_us as u64;
        self.render_us += render_us as u64;
        self.vsync_us += vsync_us as u64;
        self.sleep_us += sleep_us as u64;
        self.deadline_loops += deadline as u32;
        for i in 0..4 {
            self.pmc_tick[i] += pmc_tick[i] as u64;
        }
    }

    /// The finished measurement's values (None before the end). Complete loops are those between the first and
    /// the last loop start; the last loop start ends the window.
    pub fn summary(&self) -> Option<Summary> {
        let (start, end) = (self.start?, self.end?);
        let secs = end.saturating_duration_since(start).as_secs_f64().max(1e-6);
        let loops = self.loops.max(1);
        let n = (self.loops as usize).min(KEPT);
        let mut kept: Vec<u32> = self.loop_us[..n].to_vec();
        kept.sort_unstable();
        let pick = |q: f64| if kept.is_empty() { 0.0 } else { kept[((kept.len() - 1) as f64 * q).round() as usize] as f64 / 1000.0 };
        let updates = self.frames_end.wrapping_sub(self.frames_start);
        let per = |v: u64| v as f64 / loops as f64;
        Some(Summary {
            secs,
            loops: self.loops,
            flash_updates: updates,
            updates_per_sec: updates as f64 / secs,
            loops_per_sec: self.loops as f64 / secs,
            avg_loop_ms: secs * 1000.0 / loops as f64,
            median_loop_ms: pick(0.5),
            p95_loop_ms: pick(0.95),
            p99_loop_ms: pick(0.99),
            worst_loop_ms: self.worst_loop_us as f64 / 1000.0,
            avg_tick_ms: per(self.tick_us) / 1000.0,
            avg_render_ms: per(self.render_us) / 1000.0,
            avg_vsync_ms: per(self.vsync_us) / 1000.0,
            avg_sleep_ms: per(self.sleep_us) / 1000.0,
            deadline_loops: self.deadline_loops,
            cycles_per_tick: per(self.pmc_tick[0]),
            instr_per_tick: per(self.pmc_tick[1]),
            l1d_per_tick: per(self.pmc_tick[2]),
            cycles_check: if self.pmc_tick[0] == 0 { 0.0 } else { self.pmc_tick[3] as f64 / self.pmc_tick[0] as f64 },
            phase_ms: std::array::from_fn(|i| self.ph[1].0[i].wrapping_sub(self.ph[0].0[i]) as f64 / 1000.0 / loops as f64),
            phase_n: std::array::from_fn(|i| self.ph[1].1[i].wrapping_sub(self.ph[0].1[i]) as f64 / loops as f64),
            slow: self.slow,
            buckets: self.buckets,
            ex: std::array::from_fn(|i| self.ex[1][i].wrapping_sub(self.ex[0][i])),
            ex4: std::array::from_fn(|i| self.ex4[1][i].wrapping_sub(self.ex4[0][i])),
            max_sounds: ruffle_core::backend::audio::wiiflash_m93_sound::MAX_LIVE.load(std::sync::atomic::Ordering::Relaxed),
            seg_ms: std::array::from_fn(|i| if i == seg::REPARSE_N || i == seg::RENDER_AS_N { per(self.seg_sum[i]) } else { per(self.seg_sum[i]) / 1000.0 }),
            m94: std::array::from_fn(|i| self.m94[1][i].wrapping_sub(self.m94[0][i])),
            root_frames: self.root_frames,
            voices: ruffle_core::backend::audio::wiiflash_m95_voice::snapshot(),
            pcm: std::array::from_fn(|i| self.pcm[1][i].wrapping_sub(self.pcm[0][i])),
        })
    }
}

/// One line with the ActionScript switches in effect (same names as the Record Performance report).
pub fn switch_line() -> String {
    use ruffle_core::wiiflash_profile as p;
    let s = |on: bool, name: &str| if on { format!("{name} on") } else { format!("{name} OFF") };
    [s(p::m67_fast(), "M67"), s(p::m68_fast(), "M68"), s(p::m69_fast(), "M69"), s(p::m70_fast(), "M70"), s(p::m71_fast(), "M71"),
     s(p::m72_fast(), "M72"), s(p::m69_present(), "M69 present"), s(crate::pacing::m76_on(), "M76 pacing"),
     s(wiiflash_gx::filters::M93_TILED.load(std::sync::atomic::Ordering::Relaxed), "M93 tile-order filters"),
     s(crate::m94::ON.load(std::sync::atomic::Ordering::Relaxed), "M94 residency"),
     s(crate::dmaregion::small_overflow_on(), "M94 small overflow"),
     s(wiiflash_gx::backend::M95_MASK_ALPHA_FIX.load(std::sync::atomic::Ordering::Relaxed), "M95 render fix"),
     s(ruffle_render::utils::WIIFLASH_M95_DIRECT.load(std::sync::atomic::Ordering::Relaxed), "M95 direct decode"),
     s(crate::m96::SESSION.load(std::sync::atomic::Ordering::Relaxed), "M96 session rules"),
     s(crate::dmaregion::tiny_on(), "M96 tiny tier"),
     s(wiiflash_gx::backend::M96_SUBMIT_REF.load(std::sync::atomic::Ordering::Relaxed), "M96 submit by reference"),
     s(wiiflash_gx::backend::m97b::ON.load(std::sync::atomic::Ordering::Relaxed), "M97 streamed downscale"),
     s(wiiflash_gx::backend::m102s::on(), "M102 residency"),
     s(wiiflash_gx::backend::m102s::age_on(), "M102 age eviction"),
     s(wiiflash_gx::backend::m103s::on(), "M103 residency"),
     s(wiiflash_gx::backend::m103s::cull_on(), "M103 culling + lazy registration"),
     s(wiiflash_gx::backend::m103s::crop_on(), "M103 crop textures"),
     s(wiiflash_gx::backend::m103s::big_on(), "M103 full-resolution crops of >1024 images"),
     s(wiiflash_gx::backend::m103s::scratch_on(), "M103 scratch reuse"),
     s(wiiflash_gx::filters::M97_TILED_BLUR.load(std::sync::atomic::Ordering::Relaxed), "M97 tile-order blur"),
     s(ruffle_core::wiiflash_m97_path::ON.load(std::sync::atomic::Ordering::Relaxed), "M97 path epoch"),
     s(wiiflash_gx::texels::M97_GRAD_STOPS.load(std::sync::atomic::Ordering::Relaxed), "M97 gradient stop table"),
     s(crate::m98::TRIM.load(std::sync::atomic::Ordering::Relaxed), "M98 session trim"),
     s(wiiflash_gx::texels::M98_GRAD_SYMMETRY.load(std::sync::atomic::Ordering::Relaxed), "M98 gradient octant"),
     s(crate::inputrec::M106_REC.load(std::sync::atomic::Ordering::Relaxed), "M106 recorder fsync"),
     s(ruffle_core::string::WIIFLASH_M106_INTSTR.load(std::sync::atomic::Ordering::Relaxed), "M106 AVM1 strings"),
     s(wiiflash_gx::filters::M106_FILL.load(std::sync::atomic::Ordering::Relaxed), "M106 offset glow fill"),
     s(wiiflash_gx::backend::m104s::tiles_on() && wiiflash_gx::backend::m106t::SELECTIVE.load(std::sync::atomic::Ordering::Relaxed), "M106 selective tiles"),
     s(crate::m107::MEM.load(std::sync::atomic::Ordering::Relaxed), "M107 calm memory readings"),
     s(ruffle_core::wiiflash_profile::M107_CACHE.load(std::sync::atomic::Ordering::Relaxed), "M107 text position cache keep"),
     s(ruffle_core::font::WIIFLASH_M107_FONT.load(std::sync::atomic::Ordering::Relaxed), "M107 glyph id cache"),
     s(wiiflash_gx::filters::M107_GLOW.load(std::sync::atomic::Ordering::Relaxed), "M107 glow steps"),
     s(crate::inputrec::M107_REC.load(std::sync::atomic::Ordering::Relaxed), "M107 recorder header at start"),
     s(crate::m108::MEM.load(std::sync::atomic::Ordering::Relaxed), "M108 O(1) memory readings"),
     s(wiiflash_gx::backend::m108e::on(), "M108 age eviction keeps small rebuilt textures"),
     s(ruffle_core::wiiflash_m109::call_on(), "M109 kept scopes"),
     s(ruffle_core::wiiflash_m109::member_on(), "M109 clip member path"),
     s(ruffle_core::wiiflash_m109::fuse_on(), "M109 fused pushes"),
     s(ruffle_core::wiiflash_m109::target_on(), "M109 SetTarget scope reuse"),
     s(ruffle_core::wiiflash_m109::alloc_on(), "M109 allocation cuts"),
     s(ruffle_core::wiiflash_m109::locals_on(), "M109 kept scopes with arguments/super locals"),
     s(wiiflash_gx::m113::on(), "M113 glyph coverage fast path"),
     s(wiiflash_gx::m114::text_on(), "M114 moving text"),
     s(ruffle_core::bitmap::bitmap_data::WIIFLASH_M114_LAZY_FILL.load(std::sync::atomic::Ordering::Relaxed), "M114 BitmapData buffers on first use"),
     s(wiiflash_gx::s3d::ON.load(std::sync::atomic::Ordering::Relaxed), "M114 Stage3D"),
     s(wiiflash_gx::s3dgx::ON.load(std::sync::atomic::Ordering::Relaxed), "M118 Stage3D on GX"),
     s(crate::m118::SCRIPT_TIME.load(std::sync::atomic::Ordering::Relaxed), "M118 script time 120 s"),
     s(ruffle_core::WIIFLASH_M118_HASH_ORDER.load(std::sync::atomic::Ordering::Relaxed), "M118 desktop property order"),
     s(ruffle_core::WIIFLASH_M118_REGEX.load(std::sync::atomic::Ordering::Relaxed), "M118 regex byte order"),
     s(ruffle_core::bitmap::bitmap_data::WIIFLASH_M118_TEXUPLOAD.load(std::sync::atomic::Ordering::Relaxed), "M118 texture uploads without a kept decode"),
     s(crate::m115::mem_on(), "M115 memory"),
     s(crate::m115::TICK.load(std::sync::atomic::Ordering::Relaxed), "M115 tick")].join(", ")
}

/// Mission 92: the "Render + present" time split by renderer phase (per loop averages).
fn render_breakdown(o: &mut String, s: &Summary) {
    use wiiflash_gx::m92_phase as p;
    let (ms, n) = (&s.phase_ms, &s.phase_n);
    let other = (s.avg_render_ms - s.avg_vsync_ms - ms[p::SUBMIT] - ms[p::SHAPE] - ms[p::OFFSCREEN]).max(0.0);
    let _ = writeln!(o, "RENDER BREAKDOWN (Mission 92; per loop, parts of Render + present)");
    let _ = writeln!(o, "  Display list walk, present, other: {:.2} ms (Render + present minus the rows below and the refresh wait), of which:", other);
    let _ = writeln!(o, "    ActionScript in Event.RENDER: {:.2} ms ({:.2} runs) = game code that Flash runs just before drawing, not drawing (Mission 155)",
        s.seg_ms[seg::RENDER_AS_US], s.seg_ms[seg::RENDER_AS_N]);
    let _ = writeln!(o, "  Shape registration:  {:.2} ms ({:.1} shapes; tessellation, GX geometry, bitmap-fill decodes)", ms[p::SHAPE], n[p::SHAPE]);
    let _ = writeln!(o, "  Bitmap registration: {:.2} ms ({:.1} bitmaps; RGBA to GX texture; may be inside shape registration)", ms[p::BITMAP], n[p::BITMAP]);
    let _ = writeln!(o, "  BitmapData.draw:     {:.2} ms ({:.1} draws, CPU)", ms[p::OFFSCREEN], n[p::OFFSCREEN]);
    let _ = writeln!(o, "  GX frame submit:     {:.2} ms, of which:", ms[p::SUBMIT]);
    let _ = writeln!(o, "    cache renders:     {:.2} ms ({:.1} cacheAsBitmap/filter caches per loop)", ms[p::CACHE], n[p::CACHE]);
    let _ = writeln!(o, "      CPU filters:     {:.2} ms (blur, glow, drop shadow, colour matrix)", ms[p::FILTER]);
    let _ = writeln!(o, "      texel convert:   {:.2} ms (GX tiles <-> rows around the filters)", ms[p::TEXCONV]);
    let _ = writeln!(o, "      GPU wait+copy:   {:.2} ms", ms[p::CACHE_GPU]);
    let _ = writeln!(o, "    display list:      {:.2} ms (frame drawn into GX)", ms[p::LIST]);
    let _ = writeln!(o, "    GPU finish wait:   {:.2} ms", ms[p::END_FRAME]);
}

/// Mission 93: the slowest loops, loops by duration, tile-order filters, audio and memory fallbacks.
fn m93_sections(o: &mut String, s: &Summary) {
    use wiiflash_gx::m92_phase as p;
    let ms = |us: u32| us as f64 / 1000.0;
    let _ = writeln!(o, "SLOWEST LOOPS (Mission 93; times of that loop alone; caches = cacheAsBitmap/filter cache renders)");
    for l in s.slow.iter().filter(|l| l.us > 0) {
        let u = &l.ph_us;
        let rest = (l.render_us as i64 - l.vsync_us as i64 - u[p::SUBMIT] as i64 - u[p::SHAPE] as i64 - u[p::OFFSCREEN] as i64).max(0) as u32;
        let _ = writeln!(o, "  loop {:3}: {:7.2} ms = tick {:.2} + render {:.2} (refresh wait {:.2}); {} Flash update(s)", l.index, ms(l.us),
            ms(l.tick_us), ms(l.render_us), ms(l.vsync_us), l.updates);
        let _ = writeln!(o, "            caches {} ({:.2} ms: CPU filters {:.2}, texel convert {:.2}, GPU {:.2}) | shapes {} ({:.2} ms) | bitmaps {} ({:.2} ms)",
            l.ph_n[p::CACHE], ms(u[p::CACHE]), ms(u[p::FILTER]), ms(u[p::TEXCONV]), ms(u[p::CACHE_GPU]), l.ph_n[p::SHAPE], ms(u[p::SHAPE]),
            l.ph_n[p::BITMAP], ms(u[p::BITMAP]));
        let _ = writeln!(o, "            display list {:.2} ms | GPU finish {:.2} ms | BitmapData.draw {} ({:.2} ms) | walk/present/other {:.2} ms",
            ms(u[p::LIST]), ms(u[p::END_FRAME]), l.ph_n[p::OFFSCREEN], ms(u[p::OFFSCREEN]), ms(rest));
        // Mission 94: what the walk residual contains that is now timed, and the loop outside tick and render
        let (rp, rg) = (l.seg[seg::REPARSE_US], u[p::REGEN]);
        let ras = l.seg[seg::RENDER_AS_US]; // Mission 155 (J1)
        let unattributed_walk = (rest as i64 - rp as i64 - rg as i64 - ras as i64).max(0) as u32;
        let outside = (l.us as i64 - l.tick_us as i64 - l.render_us as i64).max(0) as u32;
        let seg_known = l.seg[seg::PRE] + l.seg[seg::LOADS] + l.seg[seg::M94] + l.seg[seg::SAMPLES] + l.seg[seg::SLEEP];
        let _ = writeln!(o, "            M94 walk: shape re-parses {} ({:.2} ms), shape geometry rebuilds {} ({:.2} ms), ActionScript in Event.RENDER {} ({:.2} ms), still unattributed {:.2} ms | texture rebuilds {} ({:.2} ms, in submit)",
            l.seg[seg::REPARSE_N], ms(rp), l.ph_n[p::REGEN], ms(rg), l.seg[seg::RENDER_AS_N], ms(ras), ms(unattributed_walk), l.ph_n[p::REBUILD], ms(u[p::REBUILD]));
        let _ = writeln!(o, "            M99 failed texture rebuilds {} ({:.2} ms, in the display list); refused before decoding {}, skipped while backing off {}",
            l.m94[m94c::RB_FAILS], ms(l.m94[m94c::RB_FAIL_US]), l.m94[m94c::RB_PROBE], l.m94[m94c::RB_SKIPPED]);
        let _ = writeln!(o, "            M94 outside tick+render {:.2} ms: input/lock {:.2}, loaders {:.2}, memory step {:.2}, rest {:.2} | memory: refusals {}, held by the region {}, not held {}, textures evicted {} ({} KiB)",
            ms(outside), ms(l.seg[seg::PRE]), ms(l.seg[seg::LOADS]), ms(l.seg[seg::M94]), ms((outside as i64 - seg_known as i64).max(0) as u32),
            l.m94[m94c::REFUSALS], l.m94[m94c::HELD], l.m94[m94c::NOT_HELD], l.m94[m94c::EVICTIONS], l.m94[m94c::RECLAIMED_KIB]);
        let pre_other = (l.seg[seg::PRE] as i64 - l.seg[seg::POLL] as i64 - l.seg[seg::EVENTS] as i64 - l.seg[seg::LOCK] as i64).max(0) as u32;
        let _ = writeln!(o, "            M95 input/lock = controller poll {:.2} + player lock wait {:.2} + input events {:.2} (incl. the Flash handlers they run) + other {:.2} | diagnostic memory samples {:.2} | pacing sleep {:.2} (both in rest's place)",
            ms(l.seg[seg::POLL]), ms(l.seg[seg::LOCK]), ms(l.seg[seg::EVENTS]), ms(pre_other), ms(l.seg[seg::SAMPLES]), ms(l.seg[seg::SLEEP]));
        let _ = writeln!(o, "            {}", crate::m124::slow_line(&l.m124, l.tick_us));
    }
    let _ = writeln!(o, "LOOPS BY DURATION (Mission 93)");
    let total: u64 = s.buckets.iter().map(|b| b[1]).sum::<u64>().max(1);
    for (k, b) in s.buckets.iter().enumerate() {
        if b[0] == 0 {
            continue;
        }
        let lab = if k + 1 < BUCKETS { format!("{}-{} ms", BUCKET_MS[k], BUCKET_MS[k + 1]) } else { format!(">= {} ms", BUCKET_MS[k]) };
        let _ = writeln!(o, "  {lab:12} {:4} loops, {:5.1}% of the time, {:.1} cache renders and {:.2} ms CPU filters per loop", b[0],
            100.0 * b[1] as f64 / total as f64, b[2] as f64 / b[0] as f64, b[3] as f64 / 1000.0 / b[0] as f64);
    }
    let e = &s.ex;
    let _ = writeln!(o, "FILTERS IN TILE ORDER (Mission 93; no texel conversion)");
    let _ = writeln!(o, "  {} filter lists ({} glow lists, {} with only unsupported filters such as bevels); {} glows; {} lists took the M92 path",
        e[ex::M93_LISTS], e[ex::M93_LISTS].wrapping_sub(e[ex::M93_NOOP]), e[ex::M93_NOOP], e[ex::M93_GLOWS], e[ex::M93_DECLINED]);
    let _ = writeln!(o, "  Mission 97: M92-path lists by reason: BlurFilter {} (tile-order blur off by default, or radius > 127), ColorMatrix {}, glow radius > 127 {}, memory {}; BlurFilter steps done in tile order {} ({:.2} ms per loop) in {} lists",
        e[ex::DECL_BLUR], e[ex::DECL_CMATRIX], e[ex::DECL_RADIUS], e[ex::DECL_MEM], e[ex::M97_BLURS], e[ex::M97_BLUR_US] as f64 / 1000.0 / s.loops.max(1) as f64, e[ex::M97_LISTS]);
    let _ = writeln!(o, "  Mission 97 bitmaps larger than 1024 made from rows (streamed downscale): {} ({} KiB of whole images not built), rebuilt after eviction {}, row data given up {}",
        e[ex::BMP_DIRECT], e[ex::BMP_SAVED_KIB], e[ex::BMP_REBUILD], e[ex::BMP_ROWS_FAILED]);
    let _ = writeln!(o, "  Mission 97 AVM1 clip-value pushes: path check skipped by the path epoch {} ({:.0} per loop), parent chain walked {}",
        e[ex::PATH_SKIPPED], e[ex::PATH_SKIPPED] as f64 / s.loops.max(1) as f64, e[ex::PATH_WALKED]);
    let _ = writeln!(o, "  Mission 97 gradient textures baked {} (stop table built once: {}), {:.2} ms in all (part of shape registration)",
        e[ex::GRAD_BAKES], e[ex::GRAD_FAST], e[ex::GRAD_US] as f64 / 1000.0);
    let _ = writeln!(o, "AUDIO (Mission 93)");
    let _ = writeln!(o, "  Sound starts: {} requested; {} refused at the 32-sound limit (as in Flash); {} refused by the decoder; most sounds at once {}",
        e[ex::SND_REQ], e[ex::SND_CAP], e[ex::SND_FAIL], s.max_sounds);
    let _ = writeln!(o, "  Stream sounds refused at the limit: {}; output underruns {} ({:.1} ms of silence); mixer thread {:.1}% of real time",
        e[ex::SND_STREAM_CAP], e[ex::UNDERRUNS], e[ex::UNDERRUN_FRAMES] as f64 / 48.0, 100.0 * e[ex::MIX_US] as f64 / 1e6 / s.secs.max(1e-6));
    let _ = writeln!(o, "  Overlapping repeats of a short sound decoded once at their start (M93): {} ({:.2} ms in all, on the game thread)",
        e[ex::PREDECODES], e[ex::PREDECODE_US] as f64 / 1000.0);
    let _ = writeln!(o, "MEMORY FALLBACKS (Mission 92 rules, this window)");
    let _ = writeln!(o, "  Glow/shadow filters left out (memory refused): {}; large blocks held by the GX region after the heap refused: {} (refused there too: {})",
        e[ex::FS], e[ex::OVF], e[ex::OVF_REFUSED]);
}

/// Mission 94: main-loop time outside tick and render, the walk's newly timed parts, and memory recovery.
fn m94_sections(o: &mut String, s: &Summary) {
    use wiiflash_gx::m92_phase as p;
    let (ms, n) = (&s.phase_ms, &s.phase_n);
    let outside = (s.avg_loop_ms - s.avg_tick_ms - s.avg_render_ms).max(0.0);
    let sg = &s.seg_ms;
    let known = sg[seg::PRE] + sg[seg::LOADS] + sg[seg::M94] + sg[seg::SAMPLES] + sg[seg::SLEEP];
    let walk = (s.avg_render_ms - s.avg_vsync_ms - ms[p::SUBMIT] - ms[p::SHAPE] - ms[p::OFFSCREEN]).max(0.0);
    let _ = writeln!(o, "MAIN LOOP OUTSIDE TICK AND RENDER (Mission 94; per loop)");
    let _ = writeln!(o, "  {:.2} ms in all: input and player lock {:.2} ms, loader futures {:.2} ms, M94 memory step {:.2} ms, rest {:.2} ms",
        outside, sg[seg::PRE], sg[seg::LOADS], sg[seg::M94], (outside - known).max(0.0));
    let _ = writeln!(o, "  M95: input/lock = controller poll {:.2} + player lock wait {:.2} + input events {:.2} (incl. the Flash handlers they run) + other {:.2}; diagnostic memory samples {:.2} ms; pacing sleep {:.2} ms (not in rest)",
        sg[seg::POLL], sg[seg::LOCK], sg[seg::EVENTS], (sg[seg::PRE] - sg[seg::POLL] - sg[seg::LOCK] - sg[seg::EVENTS]).max(0.0), sg[seg::SAMPLES], sg[seg::SLEEP]);
    let _ = writeln!(o, "  (wall-clock times: the audio thread and interrupts can run inside any of them)");
    let _ = writeln!(o, "WALK, PRESENT, OTHER: NEWLY TIMED PARTS (Mission 94; per loop)");
    let _ = writeln!(o, "  {:.2} ms in all; shape re-parses during the render {:.2} ms ({:.1}); shape geometry rebuilds (M54) {:.2} ms ({:.1}); ActionScript in Event.RENDER {:.2} ms; still unattributed {:.2} ms (Ruffle's display-list walk itself, present)",
        walk, sg[seg::REPARSE_US], sg[seg::REPARSE_N], ms[p::REGEN], n[p::REGEN], sg[seg::RENDER_AS_US], (walk - sg[seg::REPARSE_US] - ms[p::REGEN] - sg[seg::RENDER_AS_US]).max(0.0));
    let _ = writeln!(o, "  Texture rebuilds after eviction (inside GX frame submit): {:.2} ms ({:.2} per loop); residency passes {:.2} ms",
        ms[p::REBUILD], n[p::REBUILD], ms[p::RECLAIM]);
    let m = &s.m94;
    let _ = writeln!(o, "MEMORY RECOVERY (Mission 94, this window)");
    let _ = writeln!(o, "  Heap refusals seen: {}; held by the GX region after a refusal (M92 large + M94 small): {}; not held: {}",
        m[m94c::REFUSALS], m[m94c::HELD], m[m94c::NOT_HELD]);
    let _ = writeln!(o, "  Pressure: {} after a refusal, {} on low memory; textures evicted {} ({} KiB); parsed shapes released {} KiB",
        m[m94c::HARD], m[m94c::SOFT], m[m94c::EVICTIONS], m[m94c::RECLAIMED_KIB], m[m94c::SHAPE_KIB]);
    let _ = writeln!(o, "  Mission 96: textures rebuilt {} (of them rebuilt before: {} = evicted and needed again more than once); refusals below 16 KiB held by the GX region {}",
        m[m94c::REBUILDS], m[m94c::REBUILD_AGAIN], m[m94c::TINY_HELD]);
    let _ = writeln!(o, "  Mission 99: texture rebuilds that failed (memory) {} ({:.2} ms, inside the display list); M99 gate: refused before decoding {}, skipped while backing off {}, rebuilt after failing before {}; calls stopped by the stack guard {}",
        m[m94c::RB_FAILS], m[m94c::RB_FAIL_US] as f64 / 1000.0, m[m94c::RB_PROBE], m[m94c::RB_SKIPPED], m[m94c::RB_RECOVERED], m[m94c::STACK_TRIPS]);
    // Mission 100: the Rust budget in force and how it was derived, refusals since boot by who refused, the Push
    // string-literal cache, and the compiler configuration of this build.
    {
        use std::sync::atomic::Ordering::Relaxed;
        let i: [usize; 4] = std::array::from_fn(|k| crate::m100::INFO[k].load(Relaxed));
        let by: [usize; 3] = std::array::from_fn(|k| crate::m45::FAIL_BY[k].load(Relaxed));
        let c = &ruffle_core::WIIFLASH_M100_STR_COUNTS;
        let rule = if i[1] != 0 {
            format!("host {} KiB + 4096 KiB - thread stacks {} KiB - C reserve {} KiB", i[0] / 1024, i[1] / 1024, i[2] / 1024)
        } else {
            format!("host {} KiB, M99 rule (m100-budget-off or m100-off)", i[0] / 1024)
        };
        let _ = writeln!(o, "  Mission 100: Rust budget {} KiB = {rule}; refusals since boot: by the budget {}, by malloc (after the overflow tiers) {}",
            i[3] / 1024, by[1], by[2]);
        let _ = writeln!(o, "  Mission 100: Push string cache {} (since boot: {} reused, {} made); build {}",
            if ruffle_core::WIIFLASH_M100_AVM1.load(Relaxed) { "on" } else { "off" }, c[0].load(Relaxed), c[1].load(Relaxed),
            crate::recorder::PROFILE);
    }
    // Mission 102: texture residency (since boot) and the last texture census (taken every 128 loops).
    {
        use std::sync::atomic::Ordering::Relaxed;
        use wiiflash_gx::backend::{m102c, m102s};
        let t = m102s::snapshot();
        let c: [u32; 3 + m102c::NR] = std::array::from_fn(|k| crate::m94::M102_CENSUS[k].load(Relaxed));
        let _ = writeln!(o, "MISSION 102 TEXTURE RESIDENCY ({}; age eviction {}, {} frames; since boot)",
            if m102s::on() { "on" } else { "OFF = M100" }, if m102s::age_on() { "on" } else { "off" }, m102s::AGE_FRAMES.load(Relaxed));
        let _ = writeln!(o, "  Census: resident {} KiB in {} textures; drawn in the last frame {} KiB; not drawn in the last frame {} KiB",
            c[0], c[1], c[0].saturating_sub(c[2]), c[2]);
        let mut by: Vec<(u32, &str)> = (0..m102c::NR).map(|r| (c[3 + r], m102c::REASON_NAMES[r])).filter(|v| v.0 > 0).collect();
        by.sort_by(|a, b| b.0.cmp(&a.0));
        let by: Vec<String> = by.iter().map(|(k, n)| format!("{n} {k} KiB")).collect();
        let _ = writeln!(o, "  By reason: {}", if by.is_empty() { "-".to_string() } else { by.join("; ") });
        let _ = writeln!(o, "  Evicted: by age {} ({} KiB freed) in {} passes ({:.2} ms); under pressure {} ({} KiB freed); for refused draws {} KiB in {} passes",
            t[m102s::AGE_EVICT], t[m102s::AGE_EVICT_KIB], t[m102s::AGE_PASSES], t[m102s::AGE_US] as f64 / 1000.0,
            t[m102s::PRESS_EVICT], t[m102s::PRESS_EVICT_KIB], t[m102s::DEMAND_EVICT_KIB], t[m102s::DEMAND_PASSES]);
        let _ = writeln!(o, "  Rebuilt after an age eviction {} ({:.2} ms); draws refused for headroom {}; bitmaps kept as deferred after a refused texture {} (built later {})",
            t[m102s::REBUILD_AFTER_AGE], t[m102s::REBUILD_AFTER_AGE_US] as f64 / 1000.0, t[m102s::HEADROOM_REFUSED],
            t[m102s::DEFERRED], t[m102s::DEFERRED_BUILT]);
        let _ = writeln!(o, "  Failed rebuilds by step: row decode {}, whole-image decode {}, texture of the decoded image {}",
            t[m102s::FAIL_ROWS], t[m102s::FAIL_DECODE], t[m102s::FAIL_REGISTER]);
        let _ = writeln!(o, "  Critical floor {} KiB: passes {}, textures released {} ({} KiB); rebuilds held back by the margin {}",
            m102s::FLOOR_KIB.load(Relaxed), t[m102s::CRIT_PASSES], t[m102s::CRIT_EVICT], t[m102s::CRIT_EVICT_KIB], t[m102s::CRIT_GATE]);
    }
    // Mission 104: bitmap-cache reuse, big-sheet tiles, ColorMatrix (this window).
    {
        use wiiflash_gx::backend::m104s as z;
        use std::sync::atomic::Ordering::Relaxed;
        let e = &s.ex4;
        let t = z::snapshot();
        let loops = s.loops.max(1) as f64;
        let rer = e[ex::C_NEW].wrapping_add(e[ex::C_INV]).wrapping_add(e[ex::C_MAT]).wrapping_add(e[ex::C_SIZE]);
        let _ = writeln!(o, "MISSION 104 ({}; filter fast path {}, big-sheet tiles {})", if z::on() { "on" } else { "OFF = M103" },
            if wiiflash_gx::filters::M104_CMATRIX_FAST.load(Relaxed) { "on" } else { "off" }, if z::tiles_on() { "on" } else { "off" });
        let _ = writeln!(o, "  Bitmap caches: re-rendered {:.1} per loop, reused unchanged {:.1} per loop", rer as f64 / loops, e[ex::C_REUSED] as f64 / loops);
        let mut why = [(e[ex::C_INV], "content/filters changed"), (e[ex::C_MAT], "scale/rotation/skew changed"), (e[ex::C_NEW], "new"), (e[ex::C_SIZE], "size changed")];
        why.sort_by(|a, b| b.0.cmp(&a.0));
        let why: Vec<String> = why.iter().filter(|w| w.0 > 0).map(|w| format!("{} {}", w.1, w.0)).collect();
        let _ = writeln!(o, "  Re-render reasons: {}", if why.is_empty() { "-".to_string() } else { why.join("; ") });
        let _ = writeln!(o, "  Cache entries not drawn: {} (texture over the 1024 GX limit {}); caches over 1024 drawn without the cache {} (fix {})",
            e[ex::C_SKIPPED], e[ex::C_TOO_LARGE], e[ex::C_UNCACHED], if z::bigcache_on() { "on" } else { "off" });
        let _ = writeln!(o, "  Failed cache renders marked for a new render {}, rendered again {} (retry {})",
            e[ex::C_RETRY_MARKED], e[ex::C_RETRIED], if z::retry_on() { "on" } else { "off = M103" });
        let _ = writeln!(o, "  ColorMatrix filters: {} ({:.2} ms per loop)", e[ex::CM_N], e[ex::CM_US] as f64 / 1000.0 / loops);
        let _ = writeln!(o, "  Big-sheet tiles: built {} ({:.2} ms, worst since boot {:.2} ms), draws {}, back on the M103 path {}; live {} KiB; dropped {}, released {} ({} KiB) since boot",
            e[ex::T_BUILDS], e[ex::T_US] as f64 / 1000.0, t[z::BUILD_WORST_US] as f64 / 1000.0, e[ex::T_DRAWS], e[ex::T_FALLBACK],
            t[z::LIVE_KIB], t[z::DROPPED], t[z::RELEASED], t[z::RELEASED_KIB]);
    }
    // Mission 103: visibility, rebuild gating, crop textures (since boot; the frame values are the last rendered frame).
    {
        use wiiflash_gx::backend::m103s as z;
        let m = z::snapshot();
        let _ = writeln!(o, "MISSION 103 VISIBLE TEXTURES ({}; culling {}, crops {}, >1024 crops {}, scratch {}; since boot)",
            if z::on() { "on" } else { "OFF = M102" }, if z::cull_on() { "on" } else { "off" }, if z::crop_on() { "on" } else { "off" },
            if z::big_on() { "on" } else { "off" }, if z::scratch_on() { "on" } else { "off" });
        let _ = writeln!(o, "  Bitmap textures drawn in the last frame {} KiB in {} (largest frame {} KiB); culled in the last frame {} KiB in {} (largest {} KiB)",
            m[z::VIS_KIB], m[z::VIS_N], m[z::VIS_MAX_KIB], m[z::CULL_KIB], m[z::CULL_N], m[z::CULL_MAX_KIB]);
        let _ = writeln!(o, "  Shapes culled: alpha 0 {}, outside the screen {} (evicted textures not rebuilt {})",
            m[z::CULL_ALPHA], m[z::CULL_OFF], m[z::CULL_EVICTED]);
        let _ = writeln!(o, "  Texture rebuilds: attempts {}, failed {}; skipped by the retry gate {}, refused before decoding (not obtainable) {}",
            m[z::ATTEMPTS], m[z::ATTEMPT_FAILS], m[z::GATE_RETRY], m[z::GATE_AVAIL]);
        let _ = writeln!(o, "  Crop textures built {} ({} KiB saved vs whole images), grown {}, slid {}, capped {}, draws skipped {}; full-resolution crops of >1024 images {}",
            m[z::CROP_BUILDS], m[z::CROP_SAVED_KIB], m[z::CROP_GROW], m[z::CROP_SLIDE], m[z::CROP_CAPPED], m[z::CROP_SKIP], m[z::CROP_BIG]);
        let _ = writeln!(o, "  Critical floor (widened): idle textures released {} ({} KiB); crop scratch {} KiB now, {} KiB largest",
            m[z::WIDE_EVICT], m[z::WIDE_EVICT_KIB], m[z::SCRATCH_KIB], m[z::SCRATCH_MAX_KIB]);
    }
    if s.root_frames != [0, 0] {
        let _ = writeln!(o, "  Root timeline frame at the start {} and at the end {}", s.root_frames[0], s.root_frames[1]);
    }
}

/// Short line for the on-screen message after the end.
pub fn toast(s: &Summary, requested_fps: f64) -> String {
    format!("Measured: {:.1} updates/s of {:.0}, tick {:.1} ms", s.updates_per_sec, requested_fps, s.avg_tick_ms)
}

/// Text saved as SD:/export N.txt after the end. `info` lines (file, build, switches) come from the caller.
pub fn report(s: &Summary, requested_fps: f64, info: &[String], cpu_counters: bool) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "SWFii Gameplay Measurement (lightweight, Mission 72)");
    let _ = writeln!(o, "=====================================================");
    for line in info {
        let _ = writeln!(o, "  {line}");
    }
    let _ = writeln!(o, "  Window:            {:.2} s real time, {} complete main loops", s.secs, s.loops);
    let _ = writeln!(o);
    let _ = writeln!(o, "SPEED");
    let _ = writeln!(o, "  Flash updates:     {:.2} per second ({} updates; the game requests {:.2})", s.updates_per_sec, s.flash_updates, requested_fps);
    let _ = writeln!(o, "  Rendered frames:   {:.2} per second (one picture per main loop)", s.loops_per_sec);
    let _ = writeln!(o, "  Speed:             {:.0}% of the requested rate", 100.0 * s.updates_per_sec / requested_fps.max(1e-6));
    let _ = writeln!(o, "  Main loop time:    average {:.2} ms, median {:.2} ms, 95th percentile {:.2} ms, 99th percentile {:.2} ms, slowest {:.2} ms", s.avg_loop_ms, s.median_loop_ms, s.p95_loop_ms, s.p99_loop_ms, s.worst_loop_ms);
    let _ = writeln!(o, "  Ruffle tick:       {:.2} ms per loop (ActionScript, timeline, GC)", s.avg_tick_ms);
    let _ = writeln!(o, "  Render + present:  {:.2} ms per loop (of which TV refresh wait {:.2} ms)", s.avg_render_ms, s.avg_vsync_ms);
    let _ = writeln!(o, "  Pacing (M76):      sleep {:.2} ms per loop until the next Flash frame; no-wait present in {} of {} loops",
        s.avg_sleep_ms, s.deadline_loops, s.loops);
    if cpu_counters && s.cycles_per_tick > 0.0 {
        let _ = writeln!(o, "  CPU in the tick:   {:.2} M cycles, {:.2} M instructions, IPC {:.3}, {:.1} K L1 data misses per loop",
            s.cycles_per_tick / 1e6, s.instr_per_tick / 1e6, s.instr_per_tick / s.cycles_per_tick.max(1.0), s.l1d_per_tick / 1e3);
        let _ = writeln!(o, "  CPU counter check: PMC4/PMC1 = {:.4} (1.0000 expected)", s.cycles_check);
    } else {
        let _ = writeln!(o, "  CPU counters:      Unavailable on this build.");
    }
    let _ = writeln!(o);
    render_breakdown(&mut o, s);
    let _ = writeln!(o);
    m93_sections(&mut o, s);
    let _ = writeln!(o);
    m94_sections(&mut o, s);
    let _ = writeln!(o);
    m95_voices(&mut o, s);
    let _ = writeln!(o);
    let _ = writeln!(o, "HOW THIS WAS MEASURED");
    let _ = writeln!(o, "  Flash updates are the game's own frames that ran; rendered frames are pictures sent to the TV (one per");
    let _ = writeln!(o, "  main loop). The TV refresh rate (about 60 Hz, or 50 Hz in PAL 50 Hz mode) is fixed by the video mode and is");
    let _ = writeln!(o, "  not a measure of game speed.");
    let _ = writeln!(o, "  No profiler: no per-action, per-property or per-function timing, no samples stored per loop beyond one");
    let _ = writeln!(o, "  number, no file or network writes until the end. The loop already measures these times for every loop;");
    let _ = writeln!(o, "  this mode only adds them up. A Record Performance report measures more and slows the game down.");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn armed_then_running_then_done_after_ten_seconds() {
        let base = Instant::now();
        let mut m = Measure::new();
        assert_eq!(m.state(), State::Armed);
        m.add_loop(1, 1, 1, [1; 4], 0, false); // ignored while armed
        assert!(!m.loop_start(at(base, 0), 100));
        assert_eq!(m.state(), State::Running);
        let mut t = 0;
        let mut frames = 100;
        while m.state() == State::Running {
            m.add_loop(40_000, 8_000, 1_000, [30_000_000, 25_000_000, 40_000, 30_000_000], 0, false);
            t += 50;
            frames += 2;
            if m.loop_start(at(base, t), frames) {
                break;
            }
        }
        assert_eq!(m.state(), State::Done);
        assert_eq!(t, 10_000);
        m.add_loop(9, 9, 9, [9; 4], 0, false); // ignored once done
        assert!(!m.loop_start(at(base, t + 50), frames + 2));
        let s = m.summary().unwrap();
        assert_eq!(s.loops, 200);
        assert_eq!(s.flash_updates, 400);
        assert!((s.secs - 10.0).abs() < 1e-9);
        assert!((s.updates_per_sec - 40.0).abs() < 1e-9);
        assert!((s.loops_per_sec - 20.0).abs() < 1e-9);
        assert!((s.avg_loop_ms - 50.0).abs() < 1e-9);
        assert!((s.median_loop_ms - 50.0).abs() < 1e-9);
        assert!((s.avg_tick_ms - 40.0).abs() < 1e-9);
        assert!((s.avg_render_ms - 8.0).abs() < 1e-9);
        assert!((s.instr_per_tick - 25e6).abs() < 1e-3);
        assert!((s.cycles_check - 1.0).abs() < 1e-12);
    }

    #[test]
    fn no_summary_before_the_end_and_counter_wrap_is_handled() {
        let base = Instant::now();
        let mut m = Measure::new();
        assert!(m.summary().is_none());
        m.loop_start(base, u32::MAX - 5);
        m.add_loop(1000, 0, 0, [0; 4], 0, false);
        assert!(m.summary().is_none());
        assert!(m.loop_start(at(base, 10_000), 10));
        let s = m.summary().unwrap();
        assert_eq!(s.flash_updates, 16);
        assert_eq!(s.loops, 1);
        assert!((s.worst_loop_ms - 10_000.0).abs() < 1e-9);
    }

    #[test]
    fn percentiles_and_more_loops_than_kept() {
        let base = Instant::now();
        let mut m = Measure::new();
        m.loop_start(base, 0);
        let mut t = 0u64;
        for i in 0..(KEPT as u64 + 500) {
            m.add_loop(0, 0, 0, [0; 4], 0, false);
            t += if i % 10 == 9 { 30 } else { 5 };
            if m.loop_start(at(base, t), 0) {
                break;
            }
        }
        let s = m.summary().unwrap();
        assert!(s.loops as usize > KEPT || m.state() == State::Done);
        assert!((s.median_loop_ms - 5.0).abs() < 1e-9);
        assert!((s.p95_loop_ms - 30.0).abs() < 1e-9);
        assert!((s.worst_loop_ms - 30.0).abs() < 1e-9);
    }

    #[test]
    fn report_text_names_every_rate_separately() {
        let s = Summary { secs: 10.0, loops: 207, flash_updates: 207, updates_per_sec: 20.7, loops_per_sec: 20.7, avg_loop_ms: 48.3,
            median_loop_ms: 47.0, p95_loop_ms: 60.0, p99_loop_ms: 65.0, worst_loop_ms: 70.0, avg_tick_ms: 44.0, avg_render_ms: 3.0, avg_vsync_ms: 0.1, avg_sleep_ms: 0.0, deadline_loops: 0,
            cycles_per_tick: 32e6, instr_per_tick: 27e6, l1d_per_tick: 39e3, cycles_check: 1.0, ..Default::default() };
        let r = report(&s, 36.0, &["SWF file: SD:test.swf".into()], true);
        for want in ["Flash updates:     20.70 per second", "Rendered frames:   20.70 per second", "game requests 36.00", "TV refresh",
            "Ruffle tick:       44.00 ms", "IPC 0.844", "SWF file: SD:test.swf", "No profiler"] {
            assert!(r.contains(want), "{want}\n{r}");
        }
        assert!(report(&s, 36.0, &[], false).contains("CPU counters:      Unavailable"));
        assert_eq!(toast(&s, 36.0), "Measured: 20.7 updates/s of 36, tick 44.0 ms");
    }

    #[test]
    fn m93_slowest_loops_and_histogram() {
        let base = Instant::now();
        let mut m = Measure::new();
        m.loop_start(base, 0);
        let mut t = 0u64;
        // loop durations: 10 ms except loops 5 (450 ms), 9 (120 ms) and 12 (30 ms); the window ends after 10 s
        let mut i = 0u32;
        loop {
            i += 1;
            m.add_loop(1000 * i, 2000 * i, 0, [0; 4], 0, false);
            t += match i { 5 => 450, 9 => 120, 12 => 30, _ => 10 };
            if m.loop_start(at(base, t), i) {
                break;
            }
        }
        let s = m.summary().unwrap();
        assert_eq!((s.slow[0].index, s.slow[0].us), (5, 450_000));
        assert_eq!((s.slow[0].tick_us, s.slow[0].render_us, s.slow[0].updates), (5000, 10_000, 1));
        assert_eq!((s.slow[1].index, s.slow[1].us), (9, 120_000));
        assert_eq!((s.slow[2].index, s.slow[2].us), (12, 30_000));
        assert!(s.slow.windows(2).all(|w| w[0].us >= w[1].us));
        assert_eq!(s.buckets[5][0], 1); // >= 400 ms
        assert_eq!(s.buckets[3][0], 1); // 100-200 ms
        assert_eq!(s.buckets[1][0], 1); // 20-50 ms
        assert_eq!(s.buckets.iter().map(|b| b[0]).sum::<u64>(), s.loops as u64);
        let r = report(&s, 32.0, &[], false);
        for w in ["SLOWEST LOOPS (Mission 93", "loop   5:  450.00 ms", "LOOPS BY DURATION", ">= 400 ms", "AUDIO (Mission 93)",
                  "refused at the 32-sound limit", "FILTERS IN TILE ORDER", "MEMORY FALLBACKS"] {
            assert!(r.contains(w), "{w}\n{r}");
        }
    }

    #[test]
    fn m94_segments_and_sections() {
        let base = Instant::now();
        let mut m = Measure::new();
        m.loop_start(base, 0);
        let mut t = 0u64;
        let mut i = 0u32;
        loop {
            i += 1;
            m.add_loop(2_000, 10_000, 0, [0; 4], 0, false);
            // loop 3 is slow: 600 ms of which 150 ms outside tick + render (input 100, loads 20, memory step 10)
            if i == 3 {
                m.add_segments([100_000, 20_000, 10_000, 3_000, 2, 1_000, 90_000, 0, 0, 4_000, 2_000, 1]);
                m.add_tail(seg::SAMPLES, 7_000);
                m.add_tail(seg::SLEEP, 3_000);
            } else {
                m.add_segments([1_000, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            }
            m.note_root_frame(10 + i);
            t += if i == 3 { 162 } else { 13 };
            if m.loop_start(at(base, t), i) {
                break;
            }
        }
        let s = m.summary().unwrap();
        assert_eq!(s.slow[0].index, 3);
        assert_eq!(s.slow[0].seg, [100_000, 20_000, 10_000, 3_000, 2, 1_000, 90_000, 7_000, 3_000, 4_000, 2_000, 1]);
        assert_eq!(s.root_frames[0], 11);
        let r = report(&s, 32.0, &[], false);
        for w in ["MAIN LOOP OUTSIDE TICK AND RENDER (Mission 94", "input/lock 100.00, loaders 20.00, memory step 10.00, rest 10.00",
                  "M95 input/lock = controller poll 1.00 + player lock wait 4.00 + input events 90.00 (incl. the Flash handlers they run) + other 5.00 | diagnostic memory samples 7.00 | pacing sleep 3.00",
                  "shape re-parses 2 (3.00 ms)", "WALK, PRESENT, OTHER: NEWLY TIMED PARTS", "MEMORY RECOVERY (Mission 94", "Root timeline frame at the start 11"] {
            assert!(r.contains(w), "{w}\n{r}");
        }
    }

    #[test]
    fn m92_render_breakdown_is_the_phase_difference_per_loop() {
        use wiiflash_gx::m92_phase as p;
        let base = Instant::now();
        let mut m = Measure::new();
        m.loop_start(base, 0);
        // phases added while running (other tests in this binary may add too: compare against the snapshots)
        let t = std::time::Instant::now();
        p::add_us(p::CACHE, 0);
        let _ = t;
        for _ in 0..4 {
            m.add_loop(0, 140_000, 200, [0; 4], 0, false);
        }
        assert!(m.loop_start(at(base, 10_000), 40));
        let s = m.summary().unwrap();
        let want: [f64; PH] = std::array::from_fn(|i| m.ph[1].0[i].wrapping_sub(m.ph[0].0[i]) as f64 / 1000.0 / 4.0);
        assert_eq!(s.phase_ms, want);
        let r = report(&s, 32.0, &[], false);
        for w in ["RENDER BREAKDOWN (Mission 92", "Shape registration:", "cache renders:", "CPU filters:", "GPU finish wait:"] {
            assert!(r.contains(w), "{w}
{r}");
        }
    }
}

/// Mission 105: big-sheet (>1024 texel bitmap) draw paths since boot (O4 diagnostics).
pub fn m105_bigsheet_line() -> String {
    // Mission 106: plus the selective-tile line and the tile build cost (worst since boot)
    let c = wiiflash_gx::backend::m104s::snapshot();
    use wiiflash_gx::backend::m104s as k;
    format!("{} | M106 tiles: {}; tile builds {} ({:.1} ms total, worst {:.2} ms), live {} KiB",
        wiiflash_gx::backend::m105b::line(), wiiflash_gx::backend::m106t::line(),
        c[k::BUILDS], c[k::BUILD_US] as f64 / 1000.0, c[k::BUILD_WORST_US] as f64 / 1000.0, c[k::LIVE_KIB])
}

/// Mission 106: integer-string and concatenation caches since boot (hits = allocations saved).
pub fn m106_strings_line() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    use ruffle_core::string as s;
    format!("integer strings: {} reused, {} made; short concatenations: {} reused, {} made; sets on undefined skipped {}; {}",
        s::WIIFLASH_M106_INTSTR_HITS.load(Relaxed), s::WIIFLASH_M106_INTSTR_FILLS.load(Relaxed),
        s::WIIFLASH_M106_CONCAT_HITS.load(Relaxed), s::WIIFLASH_M106_CONCAT_FILLS.load(Relaxed),
        ruffle_core::wiiflash_profile::M106_SET_UNDEF.load(Relaxed),
        if s::WIIFLASH_M106_INTSTR.load(Relaxed) { "on" } else { "OFF (m106-avm1-off.txt / m106-off.txt)" })
}

/// Mission 106: GC allocations and collection time per Flash update in the window (since Measure::new).
/// Mission 107: one Measure Gameplay line (cumulative since boot; small counters only, no extra work per loop).
pub fn m107_line() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    use wiiflash_gx::filters::{m93_get, m93c};
    let (reads, us, worst) = (crate::m107::READS.load(Relaxed), crate::m107::READ_US.load(Relaxed), crate::m107::READ_WORST_US.load(Relaxed));
    format!("memory readings (mallinfo) {} ({:.2} ms each, worst {:.2} ms), skipped while calm {} | text-field _x/_y writes that kept caches {} |              glyph lookups without a font parse {}, with a parse {} | glows without blur passes (radius 0) {} of {} | build {}{} ({})",
        reads, us as f64 / 1e3 / reads.max(1) as f64, worst as f64 / 1e3, crate::m107::SKIPPED.load(Relaxed),
        ruffle_core::wiiflash_profile::M107_TEXTPOS_SKIPS.load(Relaxed),
        ruffle_core::font::WIIFLASH_M107_FONT_HITS.load(Relaxed), ruffle_core::font::WIIFLASH_M107_FONT_PARSES.load(Relaxed),
        m93_get(m93c::M107_NOBLUR), m93_get(m93c::GLOWS), crate::recorder::BUILD_ID, crate::recorder::VARIANT, crate::recorder::PROFILE)
}

/// Mission 108: one Measure Gameplay line (since boot unless stated; small counters only).
pub fn m108_line() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    use crate::m108 as m;
    let (sr, su) = (m::SLOW_READS.load(Relaxed), m::SLOW_US.load(Relaxed));
    let (hw, tw) = (m::HEAD_WORST_US.swap(0, Relaxed), m::TAIL_WORST_US.swap(0, Relaxed));
    format!("memory readings: O(1) {}, mallinfo {} ({:.2} ms each, worst {:.2} ms) | age eviction kept small rebuilt textures {} |              input/lock other split (worst since the last Measure): loop head {:.2} ms (menu/measure/diagnostics; {} loops >= 10 ms since boot),              after input {:.2} ms ({} loops >= 10 ms) | AVM1 path epoch: walked {}, skipped {}; epoch changes by depth/name/parent/movie {}/{}/{}/{}",
        m::FAST_READS.load(Relaxed), sr, su as f64 / 1e3 / sr.max(1) as f64, m::SLOW_WORST_US.load(Relaxed) as f64 / 1e3,
        wiiflash_gx::backend::m108e::KEPT.load(Relaxed), hw as f64 / 1e3, m::HEAD_OVER_10MS.load(Relaxed), tw as f64 / 1e3,
        m::TAIL_OVER_10MS.load(Relaxed), ruffle_core::wiiflash_m97_path::WALKED.load(Relaxed), ruffle_core::wiiflash_m97_path::SKIPPED.load(Relaxed),
        ruffle_core::wiiflash_m97_path::BY[0].load(Relaxed), ruffle_core::wiiflash_m97_path::BY[1].load(Relaxed),
        ruffle_core::wiiflash_m97_path::BY[2].load(Relaxed), ruffle_core::wiiflash_m97_path::BY[3].load(Relaxed))
}

/// Mission 107 (O4a): bitmap texture builds in frame submit: the slowest since the previous Measure (image size,
/// texture KiB, reason) and the counts by reason since boot.
pub fn m107_rebuild_line() -> String {
    use wiiflash_gx::backend::m107rb;
    format!("{} | since boot: {}", m107rb::take().unwrap_or_else(|| "none in this window".into()), m107rb::totals())
}

/// Mission 109: updates and GC allocations of the window the GC line just reported (read by the M109 line).
static M109_WINDOW: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0) }; 2];

/// Mission 109: one Measure Gameplay line (this measurement window; the counters restart at every Measure).
pub fn m109_line() -> String {
    use ruffle_core::wiiflash_m109 as m;
    use std::sync::atomic::Ordering::Relaxed;
    let c = m::take();
    let u = M109_WINDOW[0].load(Relaxed).max(1) as f64;
    let pu = |i: usize| c[i] as f64 / u;
    format!("per update: script calls {:.0} (kept scopes {:.0}, new activation scopes {:.0}; arguments objects {:.1}, super objects {:.1}), GC allocations {:.0} | fused Push+GetMember {:.0}, Push+GetVariable {:.0} (+GetMember {:.0}), refused {:.1} | clip member fast path {:.0} | SetTarget scopes reused {:.1}, made {:.1} | pre-decoded blocks 0 and prototype cache 0 (not built in M109, see the report)",
        pu(m::SCRIPT_CALLS), pu(m::KEPT), pu(m::FRESH), pu(m::ARGS), pu(m::SUPER), M109_WINDOW[1].load(Relaxed) as f64 / u,
        pu(m::FUSED), pu(m::FUSED_VAR), pu(m::FUSED_CHAIN), pu(m::FUSE_REFUSED), pu(m::MEMBER_FAST), pu(m::TARGET_REUSED), pu(m::TARGET_NEW))
}

pub fn m106_gc_line() -> String {
    let (u, a, us, worst) = ruffle_core::wiiflash_profile::m106_gc::take();
    M109_WINDOW[0].store(u as u32, std::sync::atomic::Ordering::Relaxed);
    M109_WINDOW[1].store(a as u32, std::sync::atomic::Ordering::Relaxed);
    let u1 = u.max(1) as f64;
    format!("{:.0} GC allocations per update, GC (collect_debt) {:.2} ms per update, worst {:.2} ms ({} updates)",
        a as f64 / u1, us as f64 / 1e3 / u1, worst as f64 / 1e3, u)
}

/// Mission 111: the Measure Gameplay "M111" line (UI assets, hitTest cache; see src/m111.rs).
pub fn m111_line() -> String {
    crate::m111::line()
}
/// Mission 112: the Measure Gameplay "M112" line (AVM1 lookup cache etc.; see src/m112.rs).
pub fn m112_line() -> String {
    crate::m112::line()
}
/// Mission 113: the Measure Gameplay "M113" line (glyph-coverage cliff; see src/m113.rs).
pub fn m113_line(loops: u32) -> String {
    crate::m113::line(loops)
}
/// Mission 114: the Measure Gameplay / Record Performance "M114" line (moving text; see src/m114.rs).
pub fn m114_line(loops: u32) -> String {
    format!("{} | {} | {} | {}", crate::m114::line(loops), crate::m114::mem_line(), wiiflash_gx::s3d::line(), wiiflash_gx::s3dgx::line())
}
/// Mission 110: the Measure Gameplay "M110" line (overlap; see src/m110.rs).
pub fn m110_line() -> String {
    crate::m110::line()
}
