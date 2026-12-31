//! Mission 18: universal 10-second performance recorder.
//!
//! Works on any SWF (no game-specific code). While a capture runs, one fixed-size
//! `Sample` is stored per main-loop iteration in storage reserved before timing
//! starts: no allocation, formatting or filesystem access happens per loop. The
//! text report is built and written only after the capture has ended.
//!
//! Timing uses `Instant` (monotonic real time), never SWF frames: a game running
//! at 3 FPS still records for 10 real seconds. The capture ends at the first loop
//! boundary at or after 10 s and the real duration and overrun are reported.
use crate::{MovieInfo, heap_current, heap_limit, heap_peak, kib};
use ruffle_core::Player;
use ruffle_core::wiiflash_profile as cpu;
use std::fmt::Write as _;
use std::time::{Duration, Instant};
use wiiflash_gx::Stats;
use wiiflash_gx::device::GxDevice;

pub const RECORD_SECONDS: u64 = 10;
/// 10 s at 60 loops/s is 600 samples; beyond capacity samples are counted as dropped.
pub const SAMPLE_CAPACITY: usize = 1024;
pub const REPORT_CAPACITY: usize = 160 << 10;
pub const GX_REJECT_NAMES: [&str; 6] = ["bad primitive or z mode", "non-finite position matrix", "non-finite texture matrix (gradient with a singular matrix)", "bad texture", "bad count or alignment", "bad index or vertex"];
/// Mission 116 (P1): the tester build (build.py variant "tester") says so.
/// Mission 116.1 (H9): from VERSION.toml via build.py / host-build.py (a build without it fails to compile).
pub const BUILD_ID: &str = env!("SWFII_BUILD_ID");
/// Mission 54: short build tag shown on the out-of-memory screen (M47-M53 printed a fixed "M47" there, the mission that
/// introduced the screen format, whatever the build).
/// Mission 116.1 (H9): from VERSION.toml (was a fixed "M109" since Mission 109).
pub const BUILD_TAG: &str = concat!(env!("SWFII_TAG"), " #", env!("SWFII_STAMP"));
/// Mission 133 (P0 build identity): build.py's stamp (UTC MMDD.HHMM; "pc" on the PC harness). BUILD_TAG above carries it
/// on every FATAL/OOM line, and link.py looks for that exact string ("<tag> #<stamp>") in boot.dol (stale-staticlib check).
pub const BUILD_STAMP: &str = env!("SWFII_STAMP");
/// Mission 99: " LTO" in the codegen-units 1 + fat LTO comparison build (build.py WIIFLASH_VARIANT=lto), else empty.
pub const VARIANT: &str = match option_env!("WIIFLASH_VARIANT_TAG") { Some(s) => s, None => "" };
/// Mission 107: the real compiler settings of this build (build.py WIIFLASH_BUILD_PROFILE, from Cargo.toml + the
/// variant's overrides). M99-M106 printed "LTO" for ANY variant, so M106's cgu1 build (no LTO) was labelled LTO.
pub const PROFILE: &str = match option_env!("WIIFLASH_BUILD_PROFILE") { Some(s) => s, None => "unknown (not built by build.py)" };
/// WiiFlash clamps Flash time at this many ms per loop (see the play loop).
const FLASH_DT_CAP_MS: f64 = 100.0;
const NA: &str = "Unavailable.";

/// Exclusive profiler buckets that execute ActionScript or its dispatch.
const SCRIPT_BUCKETS: [usize; 19] = [cpu::AVM1, cpu::NATIVE, cpu::CALL_SETUP, cpu::RESOLVE, cpu::TIMELINE1, cpu::BUTTON,
    cpu::HIT, cpu::AVM2, cpu::TIMELINE2, cpu::ACTIONS, cpu::TIMERS,
    cpu::FAMILY, cpu::FAMILY + 1, cpu::FAMILY + 2, cpu::FAMILY + 3, cpu::FAMILY + 4, cpu::FAMILY + 5, cpu::FAMILY + 6, cpu::FAMILY + 7];

/// One main-loop iteration. Microseconds unless noted.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Sample {
    pub t_us: u32,
    pub loop_us: u32,
    pub avm_us: u32,
    pub gc_us: u32,
    pub render_us: u32,
    pub gpu_us: u32,
    pub vsync_us: u32,
    pub input_us: u32,
    pub tick_us: u32,
    pub draws: u32,
    pub tris: u32,
    pub allocs: u32,
    pub heap_kib: u32,
}

/// Slow-changing state read just before the capture starts and after it ends.
#[derive(Clone, Default)]
pub struct Probe {
    pub heap: usize,
    pub heap_peak: usize,
    pub heap_limit: usize,
    pub live_gc: usize,
    pub gc: [u64; 8],
    pub gx: Stats,
    /// Mission 61 filter counters (wiiflash_gx::filters::M61_C) at the probe.
    pub m61: [u64; wiiflash_gx::filters::m61c::N],
    /// texture bytes, texture peak, texture count, vertex bytes, vertex peak
    pub device: [usize; 5],
    /// cacheAsBitmap/filter textures: live, peak, budget
    pub cache: (u64, u64, u64),
    /// parsed-shape cache: bytes, entries, budget, parses, re-parses
    pub shapes: (usize, usize, usize, usize, usize),
    pub sound_events: [u32; 8],
    pub underrun_events: u32,
    pub underrun_frames: u32,
    pub frames_mixed: u32,
    pub mix_us: u32,
    pub mix_worst_us: u32,
    pub audio_fill: u32,
    pub audio_min_fill: u32,
    /// Mission 27: clipped samples, jumps, peak, worst mixer gap in microseconds, overrun skips.
    pub audio_quality: [u32; 5],
    /// Mission 27, Wii only: see audio::dma_stats.
    pub dma: [u32; 4],
    pub as_errors: u64,
    pub as_warnings: u64,
    pub traces: u64,
    /// Wii only: malloc arena, in use, free in arena, MEM1 left, MEM2 left.
    pub mem: Option<[u32; 5]>,
    /// Wii only: geometry rejected at the GX layer.
    pub gx_rejected: Option<u32>,
    /// Wii only: the same draws split by reason, see GX_REJECT_NAMES.
    pub gx_reject_kinds: Option<[u32; 6]>,
    /// Wii only: no-progress reports from the watchdog thread.
    pub watchdog_reports: Option<u32>,
    /// Mission 46, Wii only: newlib heap walk and in-use bytes by size class (pre-formatted lines).
    pub heap_walk: Option<String>,
}

/// Mission 28: column meanings are in DIAGNOSTIC_FORMAT.md. render_us includes gpu_wait_us and vsync_wait_us.
pub const CSV_HEADER: &str = "t_us,loop_us,avm_us,gc_us,render_us,gpu_wait_us,vsync_wait_us,input_us,tick_us,draws,tris,allocs,heap_kib\n";

/// Read everything the capture reports at its boundaries. No per-block tracking.
pub fn probe<D: GxDevice + 'static>(p: &mut Player) -> Probe {
    use crate::audio;
    use std::sync::atomic::Ordering::Relaxed;
    let (as_errors, as_warnings, traces) = crate::diag::with(|d| (d.error.total, d.warn.total, d.trace.total));
    let mut out = Probe {
        heap: heap_current(),
        heap_peak: heap_peak(),
        heap_limit: heap_limit(),
        live_gc: p.wiiflash_gc_count(),
        gc: p.wiiflash_gc_counters(),
        device: wiiflash_gx::device_stats(),
        m61: std::array::from_fn(wiiflash_gx::filters::m61_get),
        shapes: ruffle_core::shape_cache::stats(),
        sound_events: audio::sound_events(),
        underrun_events: audio::RING.underrun_events.load(Relaxed),
        underrun_frames: audio::RING.underrun_frames.load(Relaxed),
        frames_mixed: audio::STATS.frames_mixed.load(Relaxed),
        mix_us: audio::STATS.mix_us.load(Relaxed),
        mix_worst_us: audio::STATS.worst_mix_us.load(Relaxed),
        audio_fill: audio::RING.fill(),
        audio_min_fill: audio::RING.min_fill.load(Relaxed),
        audio_quality: [audio::STATS.clipped_samples.load(Relaxed), audio::STATS.jumps.load(Relaxed), audio::STATS.peak.load(Relaxed), audio::STATS.worst_gap_us.load(Relaxed), audio::STATS.overrun_skips.load(Relaxed)],
        dma: audio::dma_stats(),
        as_errors,
        as_warnings,
        traces,
        ..Probe::default()
    };
    if let Some(b) = crate::backend::<D>(p) {
        out.gx = b.stats.clone();
        out.cache = b.cache_bytes();
    }
    out
}

/// Measurements for one finished loop, gathered by the play loop.
#[derive(Clone, Copy, Default)]
pub struct LoopInput {
    pub loop_us: u32,
    pub tick_us: u32,
    pub render_us: u32,
    /// Wall-clock input phase, including script run by input events.
    pub input_us: u32,
    /// Controller polling outside the profiler's input scope.
    pub poll_us: u32,
    /// PC harness only: time spent holding the loop to the SWF frame rate.
    pub idle_us: u32,
    pub gpu_us: u32,
    pub vsync_us: u32,
    pub draws: u32,
    pub tris: u32,
    pub gc: [u64; 8],
    pub live_gc: usize,
    pub heap: usize,
    pub audio_fill: u32,
    /// Mission 70 (Wii): performance-monitor deltas [cycles, instructions, L1D misses, cycles (PMC4)] for the
    /// Ruffle tick and for the whole loop; zero where unavailable (PC).
    pub pmc_tick: [u32; 4],
    pub pmc_loop: [u32; 4],
}

/// Fixed facts about the capture, prepared before timing starts.
#[derive(Clone, Default)]
pub struct Meta {
    pub swf_file: String,
    pub swf_version: u8,
    pub as3: bool,
    pub stage: (f64, f64),
    pub fps: f64,
    pub platform: &'static str,
    /// True when GPU/copy and VSync times come from the real GX path.
    pub has_present_times: bool,
    pub audio_enabled: bool,
    /// True when sound goes through the real-time queue and mixer thread, so
    /// underruns, queue depth and mixer time mean something (Wii only).
    pub audio_queue: bool,
    pub cpu_profile_compiled: bool,
    pub cpu_profile_was_on: bool,
    pub controller: String,
    pub settings: String,
}

impl Meta {
    pub fn new(swf_file: &str, info: &MovieInfo, platform: &'static str) -> Self {
        Self {
            swf_file: swf_file.chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect(),
            swf_version: info.version,
            as3: info.as3,
            stage: (info.width, info.height),
            fps: info.fps,
            platform,
            cpu_profile_compiled: cfg!(feature = "cpu-profile"),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Armed,
    Running,
    Done,
}

#[derive(Clone, Copy, Default)]
struct BucketTotal {
    ns: u64,
    calls: u64,
    worst_ns: u64,
}

/// Bounded writer: on overflow the text is cut and marked, it never grows.
pub struct ReportBuf {
    buf: Vec<u8>,
    cap: usize,
    pub truncated: bool,
}
impl ReportBuf {
    fn new(cap: usize) -> Result<Self, String> {
        let mut buf = Vec::new();
        buf.try_reserve_exact(cap).map_err(|_| format!("not enough memory for a {} KiB report buffer", cap / 1024))?;
        Ok(Self { buf, cap, truncated: false })
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf).unwrap_or("")
    }
    pub fn clear(&mut self) {
        self.buf.clear();
        self.truncated = false;
    }
}
const TRUNCATED_NOTE: &str = "\n[REPORT TRUNCATED: fixed report buffer is full]\n";
impl core::fmt::Write for ReportBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        if self.truncated {
            return Ok(());
        }
        let room = self.cap.saturating_sub(self.buf.len() + TRUNCATED_NOTE.len());
        if s.len() > room {
            self.buf.extend_from_slice(TRUNCATED_NOTE.as_bytes());
            self.truncated = true;
        } else {
            self.buf.extend_from_slice(s.as_bytes());
        }
        Ok(())
    }
}

pub struct Recorder {
    phase: Phase,
    meta: Meta,
    samples: Vec<Sample>,
    sorted: Vec<u32>,
    report: ReportBuf,
    /// Mission 99: appended sections (see set_extra).
    extra: String,
    start: Instant,
    length: Duration,
    duration: Duration,
    start_probe: Probe,
    end_probe: Probe,
    cpu_active: bool,
    prev_cpu: Option<cpu::Snapshot>,
    prev_gc_alloc: u64,
    // Totals cover every loop, including loops whose sample was dropped.
    loops: u64,
    dropped: u64,
    sum_loop: u64,
    sum_tick: u64,
    sum_render: u64,
    sum_gpu: u64,
    sum_vsync: u64,
    sum_input: u64,
    sum_input_self: u64,
    sum_idle: u64,
    sum_pmc_tick: [u64; 4],
    sum_pmc_loop: [u64; 4],
    reserved: usize,
    worst_loop: u32,
    worst_loop_at: u32,
    over_slow: u64,
    over_cap: u64,
    sum_draws: u64,
    max_draws: u32,
    sum_tris: u64,
    max_tris: u32,
    live_min: usize,
    live_max: usize,
    heap_max: usize,
    fill_min: u32,
    fill_max: u32,
    fill_sum: u64,
    buckets: [BucketTotal; cpu::N],
    flash_frames: u64,
    clips: u64,
    hit_tests: u64,
    overflow: u64,
    button_checks: u64,
    handler_names: u64,
    gc_phases: [u64; 4],
    setup_gc: [u64; 2],
    string_sources: [u64; 4],
    movie_paths: [u64; 2],
    // Recorder self-measurement.
    self_ns: u64,
    self_worst_ns: u64,
    self_last_ns: u64,
    scope_ns: f64,
    // Mission 19: detailed AVM1 recording. Storage is reserved before timing starts.
    deep: Option<Box<DeepData>>,
    format_ms: u32,
    last_error_lines: Vec<String>,
}

struct DeepData {
    hot: Option<cpu::HotSnapshot>,
    counter_ns: f64,
}

impl Drop for Recorder {
    /// A cancelled or finished detailed recording always turns the counters off.
    fn drop(&mut self) {
        if self.deep.is_some() {
            cpu::hot_enable(false);
        }
    }
}

fn opcode_name(op: u8) -> String {
    let name = match op {
        0x04 => "NextFrame", 0x05 => "PrevFrame", 0x06 => "Play", 0x07 => "Stop", 0x0a => "Add", 0x0b => "Subtract", 0x0c => "Multiply", 0x0d => "Divide",
        0x0e => "Equals", 0x0f => "Less", 0x10 => "And", 0x11 => "Or", 0x12 => "Not", 0x13 => "StringEquals", 0x14 => "StringLength", 0x15 => "StringExtract",
        0x17 => "Pop", 0x18 => "ToInteger", 0x1c => "GetVariable", 0x1d => "SetVariable", 0x20 => "SetTarget2", 0x21 => "StringAdd", 0x22 => "GetProperty", 0x23 => "SetProperty",
        0x24 => "CloneSprite", 0x25 => "RemoveSprite", 0x26 => "Trace", 0x27 => "StartDrag", 0x28 => "EndDrag", 0x30 => "RandomNumber", 0x34 => "GetTime",
        0x3a => "Delete", 0x3b => "Delete2", 0x3c => "DefineLocal", 0x3d => "CallFunction", 0x3e => "Return", 0x3f => "Modulo", 0x40 => "NewObject", 0x41 => "DefineLocal2",
        0x42 => "InitArray", 0x43 => "InitObject", 0x44 => "TypeOf", 0x45 => "TargetPath", 0x46 => "Enumerate", 0x47 => "Add2", 0x48 => "Less2", 0x49 => "Equals2",
        0x4a => "ToNumber", 0x4b => "ToString", 0x4c => "PushDuplicate", 0x4d => "StackSwap", 0x4e => "GetMember", 0x4f => "SetMember", 0x50 => "Increment", 0x51 => "Decrement",
        0x52 => "CallMethod", 0x53 => "NewMethod", 0x54 => "InstanceOf", 0x55 => "Enumerate2", 0x60 => "BitAnd", 0x61 => "BitOr", 0x62 => "BitXor", 0x63 => "BitLShift",
        0x64 => "BitRShift", 0x65 => "BitURShift", 0x66 => "StrictEquals", 0x67 => "Greater", 0x68 => "StringGreater", 0x69 => "Extends", 0x81 => "GotoFrame", 0x83 => "GetUrl",
        0x87 => "StoreRegister", 0x88 => "ConstantPool", 0x8b => "SetTarget", 0x8c => "GotoLabel", 0x8e => "DefineFunction2", 0x8f => "Try", 0x94 => "With", 0x96 => "Push",
        0x99 => "Jump", 0x9a => "GetUrl2", 0x9b => "DefineFunction", 0x9d => "If", 0x9e => "Call", 0x9f => "GotoFrame2",
        _ => return format!("0x{op:02x}"),
    };
    name.to_string()
}

impl Recorder {
    /// Reserve all storage. Fails with a message (never aborts) if memory is short.
    pub fn try_new(meta: Meta) -> Result<Self, String> {
        let mut samples = Vec::new();
        samples.try_reserve_exact(SAMPLE_CAPACITY).map_err(|_| "not enough memory for recording samples".to_string())?;
        let mut sorted = Vec::new();
        sorted.try_reserve_exact(SAMPLE_CAPACITY).map_err(|_| "not enough memory for recording samples".to_string())?;
        let report = ReportBuf::new(REPORT_CAPACITY)?;
        Ok(Self {
            extra: String::new(),
            phase: Phase::Armed,
            meta,
            samples,
            sorted,
            report,
            start: Instant::now(),
            length: Duration::from_secs(RECORD_SECONDS),
            duration: Duration::ZERO,
            start_probe: Probe::default(),
            end_probe: Probe::default(),
            cpu_active: false,
            prev_cpu: None,
            prev_gc_alloc: 0,
            loops: 0,
            dropped: 0,
            sum_loop: 0,
            sum_tick: 0,
            sum_render: 0,
            sum_gpu: 0,
            sum_vsync: 0,
            sum_input: 0,
            sum_input_self: 0,
            sum_idle: 0,
            sum_pmc_tick: [0; 4],
            sum_pmc_loop: [0; 4],
            reserved: SAMPLE_CAPACITY * (size_of::<Sample>() + 4) + REPORT_CAPACITY,
            worst_loop: 0,
            worst_loop_at: 0,
            over_slow: 0,
            over_cap: 0,
            sum_draws: 0,
            max_draws: 0,
            sum_tris: 0,
            max_tris: 0,
            live_min: usize::MAX,
            live_max: 0,
            heap_max: 0,
            fill_min: u32::MAX,
            fill_max: 0,
            fill_sum: 0,
            buckets: [BucketTotal::default(); cpu::N],
            flash_frames: 0,
            clips: 0,
            hit_tests: 0,
            overflow: 0,
            button_checks: 0,
            handler_names: 0,
            gc_phases: [0; 4],
            setup_gc: [0; 2],
            string_sources: [0; 4],
            movie_paths: [0; 2],
            self_ns: 0,
            self_worst_ns: 0,
            self_last_ns: 0,
            deep: None,
            scope_ns: 0.0,
            format_ms: 0,
            last_error_lines: Vec::new(),
        })
    }

    pub fn is_armed(&self) -> bool {
        self.phase == Phase::Armed
    }
    pub fn is_running(&self) -> bool {
        self.phase == Phase::Running
    }
    pub fn is_done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// Bytes of sample and report storage reserved (reported, since it is on the heap).
    pub fn reserved_bytes(&self) -> usize {
        self.reserved
    }

    /// Timing begins here: call as gameplay resumes, with a fresh profiler window.
    /// Make this a detailed AVM1 recording (call before `start`).
    pub fn set_deep(&mut self) {
        self.deep = Some(Box::new(DeepData { hot: None, counter_ns: 0.0 }));
    }

    pub fn is_deep(&self) -> bool {
        self.deep.is_some()
    }

    pub fn start(&mut self, now: Instant, probe: Probe, fresh_cpu: cpu::Snapshot) {
        if self.deep.is_some() {
            cpu::hot_enable(true);
        }
        self.prev_gc_alloc = probe.gc[0];
        self.start_probe = probe;
        self.cpu_active = cpu::enabled();
        self.prev_cpu = Some(fresh_cpu);
        self.start = now;
        self.phase = Phase::Running;
    }

    /// The profiler window was reset by someone else (the 5 s diagnostics window).
    pub fn profile_window_reset(&mut self, fresh_cpu: cpu::Snapshot) {
        self.prev_cpu = Some(fresh_cpu);
    }

    /// Whole seconds left, rounded up, for the on-screen countdown.
    pub fn seconds_left(&self, now: Instant) -> u64 {
        let left = self.length.saturating_sub(now.saturating_duration_since(self.start));
        left.as_millis().div_ceil(1000) as u64
    }

    /// Mission 70: Broadway performance-monitor summary (Wii). Counts every instruction the CPU completes while the
    /// window is open, including interrupts and the audio thread.
    fn write_pmc(&self, o: &mut ReportBuf) -> core::fmt::Result {
        let n = self.loops.max(1) as f64;
        if self.sum_pmc_loop[0] == 0 {
            return writeln!(o, "    CPU counters (M70): Unavailable (no performance monitor on this platform).");
        }
        for (label, s, us) in [("Ruffle tick", &self.sum_pmc_tick, self.sum_tick), ("Whole loop ", &self.sum_pmc_loop, self.sum_loop)] {
            let ipc = if s[0] > 0 { s[1] as f64 / s[0] as f64 } else { 0.0 };
            let mhz = if us > 0 { s[0] as f64 / us as f64 } else { 0.0 };
            writeln!(o, "    CPU counters (M70) {label}: {:.2} M cycles/loop, {:.2} M instructions/loop, IPC {:.3}, {:.1} K L1 data misses/loop ({:.1} per 1000 instr), {:.0} MHz by wall time",
                s[0] as f64 / n / 1e6, s[1] as f64 / n / 1e6, ipc, s[2] as f64 / n / 1e3,
                if s[1] > 0 { s[2] as f64 * 1000.0 / s[1] as f64 } else { 0.0 }, mhz)?;
        }
        let s = &self.sum_pmc_loop;
        writeln!(o, "    CPU counter check: PMC4 cycles / PMC1 cycles = {:.4} (1.0000 expected); MHz near 729 expected",
            if s[0] > 0 { s[3] as f64 / s[0] as f64 } else { 0.0 })
    }

    /// Store one finished loop. Returns true when the capture has just ended; the
    /// caller then reads the end state and calls `finish`. Bounded, no allocation.
    pub fn record(&mut self, now: Instant, l: &LoopInput, snapshot: &cpu::Snapshot) -> bool {
        if self.phase != Phase::Running {
            return false;
        }
        let self_start = Instant::now();
        let elapsed = now.saturating_duration_since(self.start);
        let t_us = elapsed.as_micros().min(u32::MAX as u128) as u32;
        self.loops += 1;
        self.sum_loop += l.loop_us as u64;
        self.sum_tick += l.tick_us as u64;
        self.sum_render += l.render_us as u64;
        self.sum_gpu += l.gpu_us as u64;
        self.sum_vsync += l.vsync_us as u64;
        self.sum_input += l.input_us as u64;
        self.sum_idle += l.idle_us as u64;
        for i in 0..4 {
            self.sum_pmc_tick[i] += l.pmc_tick[i] as u64;
            self.sum_pmc_loop[i] += l.pmc_loop[i] as u64;
        }
        if l.loop_us > self.worst_loop {
            self.worst_loop = l.loop_us;
            self.worst_loop_at = t_us;
        }
        if (l.loop_us as f64) > self.slow_threshold_us() {
            self.over_slow += 1;
        }
        if (l.loop_us as f64) > FLASH_DT_CAP_MS * 1000.0 {
            self.over_cap += 1;
        }
        self.sum_draws += l.draws as u64;
        self.max_draws = self.max_draws.max(l.draws);
        self.sum_tris += l.tris as u64;
        self.max_tris = self.max_tris.max(l.tris);
        self.live_min = self.live_min.min(l.live_gc);
        self.live_max = self.live_max.max(l.live_gc);
        self.heap_max = self.heap_max.max(l.heap);
        self.fill_min = self.fill_min.min(l.audio_fill);
        self.fill_max = self.fill_max.max(l.audio_fill);
        self.fill_sum += l.audio_fill as u64;

        let (mut avm_ns, mut gc_ns, mut input_ns) = (0u64, 0u64, 0u64);
        if let Some(prev) = self.prev_cpu {
            for i in 0..cpu::N {
                let (b, p) = (&snapshot.buckets[i], &prev.buckets[i]);
                let ns = b.ns.saturating_sub(p.ns);
                let total = &mut self.buckets[i];
                total.ns = total.ns.saturating_add(ns);
                total.calls = total.calls.saturating_add(b.calls.saturating_sub(p.calls));
                total.worst_ns = total.worst_ns.max(b.worst_ns);
                if SCRIPT_BUCKETS.contains(&i) {
                    avm_ns += ns;
                } else if i == cpu::GC {
                    gc_ns = ns;
                } else if i == cpu::INPUT {
                    input_ns = ns;
                }
            }
            self.flash_frames += snapshot.frames.saturating_sub(prev.frames);
            self.clips += snapshot.clips.saturating_sub(prev.clips);
            self.hit_tests += snapshot.hit_tests.saturating_sub(prev.hit_tests);
            self.overflow += snapshot.overflow.saturating_sub(prev.overflow);
            self.button_checks += snapshot.button_checks.saturating_sub(prev.button_checks);
            self.handler_names += snapshot.handler_names.saturating_sub(prev.handler_names);
            for i in 0..4 {
                self.gc_phases[i] += snapshot.gc_phases[i].saturating_sub(prev.gc_phases[i]);
                self.string_sources[i] += snapshot.string_sources[i].saturating_sub(prev.string_sources[i]);
            }
            for i in 0..2 {
                self.setup_gc[i] += snapshot.setup_gc[i].saturating_sub(prev.setup_gc[i]);
                self.movie_paths[i] += snapshot.movie_paths[i].saturating_sub(prev.movie_paths[i]);
            }
        }
        self.prev_cpu = Some(*snapshot);
        // Self time only: script run by an input event is counted as script.
        let input_self = if self.cpu_active { (input_ns / 1000).min(u32::MAX as u64) as u32 + l.poll_us } else { l.input_us };
        self.sum_input_self += input_self as u64;

        let allocs = l.gc[0].saturating_sub(self.prev_gc_alloc);
        self.prev_gc_alloc = l.gc[0];
        if self.samples.len() < self.samples.capacity() {
            self.samples.push(Sample {
                t_us,
                loop_us: l.loop_us,
                avm_us: (avm_ns / 1000).min(u32::MAX as u64) as u32,
                gc_us: (gc_ns / 1000).min(u32::MAX as u64) as u32,
                render_us: l.render_us,
                gpu_us: l.gpu_us,
                vsync_us: l.vsync_us,
                input_us: input_self,
                tick_us: l.tick_us,
                draws: l.draws,
                tris: l.tris,
                allocs: allocs.min(u32::MAX as u64) as u32,
                heap_kib: kib(l.heap) as u32,
            });
        } else {
            self.dropped += 1;
        }
        let finished = elapsed >= self.length;
        if finished {
            self.duration = elapsed;
            self.phase = Phase::Done;
        }
        let spent = self_start.elapsed().as_nanos() as u64;
        self.self_ns += spent;
        self.self_worst_ns = self.self_worst_ns.max(spent);
        self.self_last_ns = spent;
        finished
    }

    /// Time the caller spent gathering this loop's inputs (the profiler snapshot), so the
    /// reported sampling cost covers all of the recorder's per-loop work. It belongs to the
    /// loop just recorded, so it counts toward that loop's total for the worst case too.
    pub fn add_sample_cost(&mut self, ns: u64) {
        self.self_ns += ns;
        self.self_worst_ns = self.self_worst_ns.max(self.self_last_ns + ns);
    }

    /// Record the end state, after the capture has stopped.
    pub fn set_end_state(&mut self, end: Probe) {
        self.end_probe = end;
        if let Some(deep) = self.deep.as_mut() {
            deep.hot = Some(cpu::hot_snapshot());
            // What one counter update costs here, measured on the real counters.
            const N: u32 = 4000;
            let t = Instant::now();
            for _ in 0..N {
                cpu::hot(cpu::HOT_N - 1);
            }
            deep.counter_ns = t.elapsed().as_nanos() as f64 / N as f64;
            cpu::hot_enable(false);
        }
        self.last_error_lines = crate::diag::with(|d| d.error.lines.iter().rev().take(3).rev().cloned().collect());
    }

    fn write_hotspots(&self, o: &mut ReportBuf) -> std::fmt::Result {
        let Some(hot) = self.deep.as_ref().and_then(|d| d.hot.as_ref()) else { return Ok(()) };
        let loops = self.loops.max(1) as f64;
        let per = |n: u64| n as f64 / loops;
        let total: u64 = hot.opcodes.iter().map(|&n| n as u64).sum();
        writeln!(o, "AVM1 HOTSPOTS (detailed recording)")?;
        writeln!(o, "  Actions executed:    {} ({:.0} per loop)", total, per(total))?;
        writeln!(o, "  Most frequent actions:")?;
        let mut order: Vec<usize> = (0..256).filter(|&i| hot.opcodes[i] != 0).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(hot.opcodes[i]));
        for &i in order.iter().take(24) {
            let n = hot.opcodes[i] as u64;
            writeln!(o, "    {:<16} {:>10} {:>9.0}/loop {:>5.1}%", opcode_name(i as u8), n, per(n), n as f64 * 100.0 / total.max(1) as f64)?;
        }
        let scope_ns = self.scope_ns.max(0.0);
        writeln!(o, "  Estimated self time by action family (1 in {} timed, then scaled):", cpu::SAMPLE_EVERY)?;
        writeln!(o, "  Scope timing cost is removed; rows exclude native, scope-resolution and setup time.")?;
        let mut sampled = 0u64;
        for f in 0..cpu::FAMILIES {
            let b = &self.buckets[cpu::FAMILY + f];
            sampled += b.calls;
            let corrected = (b.ns as f64 - b.calls as f64 * scope_ns / 2.0).max(0.0);
            let estimate_ms = corrected * cpu::SAMPLE_EVERY as f64 / 1e6 / loops;
            writeln!(o, "    {:<22} {:>8} samples  about {:>8.2} ms/loop", cpu::NAMES[cpu::FAMILY + f], b.calls, estimate_ms)?;
        }
        writeln!(o, "  Counters per loop:")?;
        for (i, name) in cpu::HOT_NAMES.iter().enumerate().take(cpu::HOT_N - 1) {
            writeln!(o, "    {:<38} {:>10.1}", name, per(hot.counters[i] as u64))?;
        }
        let counter_ns = self.deep.as_ref().map_or(0.0, |d| d.counter_ns);
        let updates = total + hot.counters.iter().take(cpu::HOT_N - 1).map(|&n| n as u64).sum::<u64>();
        let extra_us = (updates as f64 * counter_ns + sampled as f64 * scope_ns) / 1000.0;
        writeln!(o, "  Extra overhead:      ESTIMATE {:.2} ms/loop ({:.1}% of loop time) = {} counter updates x {:.0} ns + {} timed actions x {:.0} ns", extra_us / loops / 1000.0, extra_us * 100.0 / self.sum_loop.max(1) as f64, updates, counter_ns, sampled, scope_ns)?;
        writeln!(o, "  This is on top of the profiler overhead above, so timings here run slower than a standard recording.")?;
        writeln!(o, "  Estimates, not exact: a timed action's cost can be close to the timer's own cost.")?;
        writeln!(o)?;
        Ok(())
    }

    /// Measure what one enabled profiler scope costs on this machine (after the
    /// capture; the caller resets the profiler window afterwards).
    /// Mission 28: the saved report, the per-loop table and the summaries, for a diagnostic session. After the capture only.
    pub fn report_bytes(&self) -> &[u8] {
        self.report.as_bytes()
    }
    /// Mission 99: text appended to the report (Measure Gameplay sections of the same window + the flight recorder);
    /// set after the capture, before format_report.
    pub fn set_extra(&mut self, text: String) {
        self.extra = text;
    }
    /// Mission 144 (K): the capture so far, for the incremental checkpoint (no allocation; `w` is a fixed buffer).
    pub fn m144_partial(&self, w: &mut dyn std::fmt::Write) {
        let n = self.loops.max(1);
        let ms = |s: u64| s as f64 / n as f64 / 1000.0;
        let _ = write!(w, "capture so far: {} loops ({} dropped), {} Flash frames in {:.1} s | per loop ms: loop {:.2} tick {:.2} render {:.2} gpu {:.2} vsync {:.2} input {:.2} idle {:.2} | worst loop {:.1} ms at {:.1} s | loops over the slow mark {} | draws {:.0} tris {:.0} per loop | heap max {} KiB, live {}..{} KiB",
            self.loops, self.dropped, self.flash_frames, self.start.elapsed().as_secs_f64(),
            ms(self.sum_loop), ms(self.sum_tick), ms(self.sum_render), ms(self.sum_gpu), ms(self.sum_vsync), ms(self.sum_input), ms(self.sum_idle),
            self.worst_loop as f64 / 1000.0, self.worst_loop_at as f64 / 1e6, self.over_slow,
            self.sum_draws as f64 / n as f64, self.sum_tris as f64 / n as f64, self.heap_max >> 10, self.live_min >> 10, self.live_max >> 10);
    }

    pub fn meta(&self) -> &Meta {
        &self.meta
    }
    pub fn duration_us(&self) -> u64 {
        self.duration.as_micros() as u64
    }
    /// Err only for low memory: the table is simply left out of the session.
    pub fn session_csv(&self) -> Result<Vec<u8>, String> {
        use std::io::Write;
        let mut o: Vec<u8> = Vec::new();
        o.try_reserve_exact(CSV_HEADER.len() + self.samples.len() * 96).map_err(|_| "low memory".to_string())?;
        o.extend_from_slice(CSV_HEADER.as_bytes());
        for s in &self.samples {
            let _ = writeln!(o, "{},{},{},{},{},{},{},{},{},{},{},{},{}", s.t_us, s.loop_us, s.avm_us, s.gc_us, s.render_us, s.gpu_us, s.vsync_us, s.input_us, s.tick_us, s.draws, s.tris, s.allocs, s.heap_kib);
        }
        Ok(o)
    }
    pub fn session_summary_json(&self) -> String {
        let (a, b) = (&self.start_probe, &self.end_probe);
        let n = self.loops.max(1);
        let gc: [u64; 8] = std::array::from_fn(|i| b.gc[i].saturating_sub(a.gc[i]));
        let g = &self.buckets[cpu::GC];
        let cpu_field = |v: String| if self.cpu_active { v } else { "null".to_string() };
        let wd = match (a.watchdog_reports, b.watchdog_reports) { (Some(x), Some(y)) => y.wrapping_sub(x).to_string(), _ => "null".to_string() };
        let mem = b.mem.map_or("null".to_string(), |m| format!("{{\"malloc_arena\": {}, \"malloc_in_use\": {}, \"malloc_free\": {}, \"mem1_left\": {}, \"mem2_left\": {}}}", m[0], m[1], m[2], m[3], m[4]));
        format!("{{\"loops\": {}, \"samples_dropped\": {}, \"flash_updates\": {}, \"flash_updates_per_s\": {}, \"loop_avg_us\": {}, \"loop_worst_us\": {}, \"tick_avg_us\": {}, \"render_avg_us\": {}, \"gpu_wait_avg_us\": {}, \"vsync_wait_avg_us\": {}, \"render_cpu_avg_us\": {}, \"draws_avg\": {}, \"draws_max\": {}, \"tris_avg\": {}, \"tris_max\": {}, \"heap_max_bytes\": {}, \"heap_peak_bytes\": {}, \"heap_limit_bytes\": {}, \"gc_calls\": {}, \"gc_worst_pause_ns\": {}, \"gc_allocated_objects\": {}, \"watchdog_reports\": {}, \"gx_rejected\": {}, \"wii_memory\": {}}}",
            self.loops, self.dropped, cpu_field(self.flash_frames.to_string()), cpu_field(format!("{:.3}", self.flash_frames as f64 / self.secs().max(1e-6))),
            self.sum_loop / n, self.worst_loop, self.sum_tick / n, self.sum_render / n, self.sum_gpu / n, self.sum_vsync / n,
            self.sum_render.saturating_sub(self.sum_gpu).saturating_sub(self.sum_vsync) / n,
            self.sum_draws / n, self.max_draws, self.sum_tris / n, self.max_tris, self.heap_max, b.heap_peak, b.heap_limit,
            cpu_field(g.calls.to_string()), cpu_field(g.worst_ns.to_string()), gc[0], wd, b.gx_rejected.map_or("null".to_string(), |v| v.to_string()), mem)
    }
    pub fn session_audio_json(&self) -> String {
        let (a, b) = (&self.start_probe, &self.end_probe);
        if !self.meta.audio_queue {
            return "{\"real_time_queue\": false, \"note\": \"not collected: no real-time audio queue in this session\"}\n".to_string();
        }
        let (ca, cb) = (a.audio_quality, b.audio_quality);
        let dma = |i: usize| b.dma[i].wrapping_sub(a.dma[i]);
        format!("{{\n \"real_time_queue\": true,\n \"counters_cover\": \"this capture, except where named session\",\n \"sample_rate\": 48000,\n \"queue_target_frames\": 4800,\n \"queue_fill_frames\": {{\"min\": {}, \"max\": {}, \"avg\": {}}},\n \"underrun_events\": {},\n \"underrun_frames\": {},\n \"clipped_samples\": {},\n \"discontinuities_over_{}\": {},\n \"session_peak\": {},\n \"mixer_worst_gap_us_session\": {},\n \"overrun_skips\": {},\n \"frames_mixed\": {},\n \"mix_us\": {},\n \"dma_interrupts\": {},\n \"dma_late\": {},\n \"dma_block_played_twice_inferred\": {},\n \"dma_worst_gap_ticks_session\": {},\n \"dma_tick_mhz\": 60.75,\n \"sound_starts\": {},\n \"sound_start_failures\": {}\n}}\n",
            self.fill_min, self.fill_max, self.fill_sum / self.loops.max(1), b.underrun_events.wrapping_sub(a.underrun_events), b.underrun_frames.wrapping_sub(a.underrun_frames),
            cb[0].wrapping_sub(ca[0]), crate::audio::JUMP_LIMIT, cb[1].wrapping_sub(ca[1]), cb[2], cb[3], cb[4].wrapping_sub(ca[4]),
            b.frames_mixed.wrapping_sub(a.frames_mixed), b.mix_us.wrapping_sub(a.mix_us), dma(0), dma(1), dma(2), b.dma[3],
            b.sound_events[1].wrapping_sub(a.sound_events[1]), b.sound_events[2].wrapping_sub(a.sound_events[2]))
    }
    pub fn format_ms(&self) -> u32 {
        self.format_ms
    }

    pub fn calibrate_scope_cost(&mut self) {
        if !self.cpu_active {
            return;
        }
        const N: u32 = 2000;
        let t = Instant::now();
        for _ in 0..N {
            let _s = cpu::scope(cpu::TICK);
        }
        self.scope_ns = t.elapsed().as_nanos() as f64 / N as f64;
    }

    fn slow_threshold_us(&self) -> f64 {
        1.5 * 1e6 / self.meta.fps.max(1.0)
    }

    fn secs(&self) -> f64 {
        self.duration.as_secs_f64().max(1e-6)
    }
    fn share(&self, us: u64) -> f64 {
        us as f64 * 100.0 / self.sum_loop.max(1) as f64
    }
    fn avg(&self, us: u64) -> f64 {
        us as f64 / self.loops.max(1) as f64
    }
    fn bucket_us(&self, i: usize) -> u64 {
        self.buckets[i].ns / 1000
    }

    fn sum_buckets(&self, list: &[usize]) -> u64 {
        list.iter().map(|&i| self.bucket_us(i)).sum()
    }

    /// Exclusive top-level categories in microseconds over the whole capture.
    fn categories(&self) -> Vec<(&'static str, u64)> {
        let script = self.sum_buckets(&SCRIPT_BUCKETS);
        let gc = self.bucket_us(cpu::GC);
        let hover = self.bucket_us(cpu::HOVER);
        let prepare = self.sum_buckets(&[cpu::PREPARE, cpu::TESS, cpu::SHAPE]);
        let submit = self.bucket_us(cpu::SUBMIT).saturating_sub(self.sum_gpu + self.sum_vsync);
        let mut v = vec![("ActionScript and timeline", script), ("Garbage collection", gc), ("Hover/drag tests", hover),
            ("Renderer preparation", prepare), ("Renderer submission (CPU)", submit)];
        if self.meta.has_present_times {
            v.push(("GPU wait + display copy", self.sum_gpu));
            v.push(("VSync wait (idle)", self.sum_vsync));
        }
        v.push(("Input and controllers", self.sum_input_self));
        v.push(("Loaders", self.bucket_us(cpu::LOADS)));
        if self.sum_idle > 0 {
            v.push(("Idle (PC harness pacing)", self.sum_idle));
        }
        let known: u64 = v.iter().map(|c| c.1).sum();
        v.push(("Other/unattributed", self.sum_loop.saturating_sub(known)));
        v.sort_by_key(|c| std::cmp::Reverse(c.1));
        v
    }

    fn correlation_draws_loop(&self) -> Option<f64> {
        let n = self.samples.len() as f64;
        if n < 8.0 {
            return None;
        }
        let (mut sx, mut sy, mut xx, mut yy, mut xy) = (0f64, 0f64, 0f64, 0f64, 0f64);
        for s in &self.samples {
            let (x, y) = (s.draws as f64, s.loop_us as f64);
            sx += x;
            sy += y;
            xx += x * x;
            yy += y * y;
            xy += x * y;
        }
        let d = (n * xx - sx * sx) * (n * yy - sy * sy);
        (d > 0.0).then(|| (n * xy - sx * sy) / d.sqrt())
    }

    fn dominant(&self, s: &Sample) -> &'static str {
        let render_cpu = s.render_us.saturating_sub(s.gpu_us + s.vsync_us);
        let options = [("script", s.avm_us), ("GC", s.gc_us), ("render", render_cpu), ("GPU", s.gpu_us), ("input", s.input_us)];
        let top = options.iter().max_by_key(|o| o.1).unwrap();
        if (top.1 as u64) * 4 < s.loop_us as u64 { "mixed" } else { top.0 }
    }

    /// Indices of the slowest stored samples, slowest first (no allocation beyond `out`).
    fn slowest(&self, count: usize) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::with_capacity(count + 1);
        for (i, s) in self.samples.iter().enumerate() {
            let pos = out.iter().position(|&j| self.samples[j].loop_us < s.loop_us).unwrap_or(out.len());
            if pos < count {
                out.insert(pos, i);
                out.truncate(count);
            }
        }
        out
    }

    /// Build the text report into the fixed buffer.
    pub fn format_report(&mut self) -> &[u8] {
        let t = Instant::now();
        let mut buf = std::mem::replace(&mut self.report, ReportBuf { buf: Vec::new(), cap: 0, truncated: false });
        buf.clear();
        self.sorted.clear();
        self.sorted.extend(self.samples.iter().map(|s| s.loop_us));
        self.sorted.sort_unstable();
        let _ = self.write_all(&mut buf);
        self.format_ms = t.elapsed().as_millis().min(u32::MAX as u128) as u32;
        self.report = buf;
        self.report.as_bytes()
    }

    fn pct(&self, q: f64) -> u32 {
        if self.sorted.is_empty() {
            return 0;
        }
        let rank = ((q * self.sorted.len() as f64).ceil() as usize).clamp(1, self.sorted.len());
        self.sorted[rank - 1]
    }

    fn write_all(&self, o: &mut ReportBuf) -> core::fmt::Result {
        let m = &self.meta;
        let (a, b) = (&self.start_probe, &self.end_probe);
        let ms = |us: f64| us / 1000.0;
        writeln!(o, "SWFii Performance Report")?;
        writeln!(o, "===========================")?;
        writeln!(o)?;
        writeln!(o, "SWF INFORMATION")?;
        writeln!(o, "  SWF file:        {}", m.swf_file)?;
        writeln!(o, "  SWF version:     {}", m.swf_version)?;
        writeln!(o, "  VM:              {}", if m.as3 { "AVM2 (ActionScript 3)" } else { "AVM1 (ActionScript 1/2)" })?;
        writeln!(o, "  Stage:           {} x {}", m.stage.0, m.stage.1)?;
        writeln!(o, "  Requested FPS:   {:.2}", m.fps)?;
        writeln!(o, "  Build:           {BUILD_ID}{VARIANT} #{BUILD_STAMP} ({PROFILE})")?;
        writeln!(o, "  AVM1 switches:   M67 property cache {}, M68 name-hash memo {}, M69 GetMember path {}",
            if ruffle_core::wiiflash_profile::m67_fast() { "on" } else { "OFF (m67-off.txt)" },
            if ruffle_core::wiiflash_profile::m68_fast() { "on" } else { "OFF (m68-off.txt)" },
            if ruffle_core::wiiflash_profile::m69_fast() { "on" } else { "OFF (m69-off.txt)" })?;
        writeln!(o, "  AVM1 fast paths: M70 number/boolean ops {}",
            if ruffle_core::wiiflash_profile::m70_fast() { "on" } else { "OFF (m70-off.txt)" })?;
        writeln!(o, "  AVM1 lookups:    M71 property lookups/dispatch {}",
            if ruffle_core::wiiflash_profile::m71_fast() { "on" } else { "OFF (m71-off.txt)" })?;
        writeln!(o, "  Number keys:     M72 number-key cache {}",
            if ruffle_core::wiiflash_profile::m72_fast() { "on" } else { "OFF (m72-off.txt)" })?;
        writeln!(o, "  Interpreter:     M73 single-pass Push {}",
            if ruffle_core::wiiflash_profile::m73_fast() { "on" } else { "OFF (m73-off.txt)" })?;
        writeln!(o, "  Interpreter:     M74 action step {}",
            if ruffle_core::wiiflash_profile::m74_fast() { "on" } else { "OFF (m74-off.txt)" })?;
        writeln!(o, "  Lookups:         M75 variable/property lookups {}",
            if ruffle_core::wiiflash_profile::m75_fast() { "on" } else { "OFF (m75-off.txt)" })?;
        writeln!(o, "  Present:         M69 no-wait present while behind {}",
            if ruffle_core::wiiflash_profile::m69_present() { "on (VSync wait skipped when a loop is slower than the SWF frame interval)" } else { "OFF (m69-present-off.txt)" })?;
        writeln!(o, "  Pacing:          M76 deadline pacing {}",
            if crate::pacing::m76_on() { "on (no refresh wait + sleep to the next Flash frame when whole refreshes would make the game late)" } else { "OFF (m76-off.txt)" })?;
        writeln!(o, "{}", crate::twips_selftest::line())?;
        writeln!(o, "  Recording type:  {}", if self.deep.is_some() { "Detailed AVM1 hotspots (extra overhead; see AVM1 HOTSPOTS)" } else { "Standard" })?;
        writeln!(o, "  Measured on:     {}", m.platform)?;
        if !m.controller.is_empty() {
            writeln!(o, "  Controller:      {}", m.controller)?;
        }
        if !m.settings.is_empty() {
            writeln!(o, "  Settings:        {}", m.settings)?;
        }
        let duration_ms = self.duration.as_secs_f64() * 1000.0;
        writeln!(o, "  Recording:       {:.1} ms real time (target {} ms, overrun {:.1} ms)", duration_ms, RECORD_SECONDS * 1000,
            duration_ms - (RECORD_SECONDS * 1000) as f64)?;
        writeln!(o, "  Clock:           monotonic real time; ended at the first loop boundary after {RECORD_SECONDS} s")?;
        writeln!(o)?;

        self.write_analysis(o)?;

        writeln!(o, "OVERALL PERFORMANCE")?;
        let secs = self.secs();
        writeln!(o, "  Main-loop rate:      {:.2} loops/s", self.loops as f64 / secs)?;
        if self.cpu_active {
            writeln!(o, "  Flash update rate:   {:.2} updates/s (requested {:.2})", self.flash_frames as f64 / secs, m.fps)?;
        } else {
            writeln!(o, "  Flash update rate:   {NA}")?;
        }
        writeln!(o, "  Average frame time:  {:.2} ms", ms(self.avg(self.sum_loop)))?;
        if self.sorted.is_empty() {
            writeln!(o, "  Median frame time:   {NA}\n  95th percentile:     {NA}")?;
        } else {
            writeln!(o, "  Median frame time:   {:.2} ms", ms(self.pct(0.5) as f64))?;
            writeln!(o, "  95th percentile:     {:.2} ms", ms(self.pct(0.95) as f64))?;
        }
        writeln!(o, "  Worst frame time:    {:.2} ms (at {:.2} s)", ms(self.worst_loop as f64), self.worst_loop_at as f64 / 1e6)?;
        writeln!(o, "  Slow frames:         {} (over {:.1} ms = 1.5 x the SWF frame interval)", self.over_slow, ms(self.slow_threshold_us()))?;
        writeln!(o, "  Frames over {FLASH_DT_CAP_MS:.0} ms:    {} (Flash time is capped at {FLASH_DT_CAP_MS:.0} ms per loop, so these lose game time)", self.over_cap)?;
        writeln!(o, "  Captured frames:     {} loops; {} samples stored", self.loops, self.samples.len())?;
        if self.dropped > 0 {
            writeln!(o, "  DROPPED SAMPLES:     {} (capacity {SAMPLE_CAPACITY}); percentiles use stored samples, totals use all loops", self.dropped)?;
        } else {
            writeln!(o, "  Dropped samples:     0")?;
        }
        writeln!(o, "  Wall-clock split (these contain the categories below; do not add them to those):")?;
        writeln!(o, "    Input:             {:.2} ms/loop (includes script run by input events)", ms(self.avg(self.sum_input)))?;
        writeln!(o, "    Ruffle tick:       {:.2} ms/loop", ms(self.avg(self.sum_tick)))?;
        self.write_pmc(o)?;
        writeln!(o, "    Render + present:  {:.2} ms/loop (includes GPU wait and VSync wait)", ms(self.avg(self.sum_render)))?;
        writeln!(o)?;

        writeln!(o, "HOW TO READ THE CATEGORIES")?;
        writeln!(o, "  'Exclusive' timings are self time: a category's time excludes categories")?;
        writeln!(o, "  nested inside it, so exclusive rows do not overlap each other.")?;
        writeln!(o, "  'Ruffle tick' and 'Render + present' are wall-clock totals that CONTAIN")?;
        writeln!(o, "  exclusive rows. 'Renderer submit (raw)' contains GPU wait and VSync wait.")?;
        writeln!(o, "  Never add wall-clock totals to exclusive rows. Code outside any profiler")?;
        writeln!(o, "  scope is not listed, so exclusive rows need not reach 100%.")?;
        writeln!(o)?;

        writeln!(o, "ACTIONSCRIPT (exclusive; ms/loop | % of loop time | worst single call ms | calls)")?;
        if !self.cpu_active {
            writeln!(o, "  {NA} This build has no CPU profiler.")?;
        } else {
            let not_this_vm = |i: usize| match i {
                cpu::AVM1 | cpu::NATIVE | cpu::CALL_SETUP | cpu::RESOLVE | cpu::TIMELINE1 | cpu::BUTTON | cpu::HIT => m.as3,
                cpu::AVM2 | cpu::TIMELINE2 => !m.as3,
                _ => false,
            };
            for (label, i) in [("AVM1 bytecode", cpu::AVM1), ("AVM1 native/coercion", cpu::NATIVE), ("AVM1 scope resolution", cpu::RESOLVE),
                ("AVM1 function setup", cpu::CALL_SETUP), ("AVM1 timeline/events", cpu::TIMELINE1), ("AVM1 button membership", cpu::BUTTON),
                ("AVM2 execution", cpu::AVM2), ("AVM2 phases/events", cpu::TIMELINE2), ("Action queue", cpu::ACTIONS), ("Timer dispatch", cpu::TIMERS),
                ("MovieClip.hitTest", cpu::HIT), ("Input events into Flash", cpu::INPUT), ("Hover/drag + hit tests", cpu::HOVER), ("Tick (other)", cpu::TICK)] {
                self.bucket_row(o, label, i, not_this_vm(i))?;
            }
            let n = self.loops.max(1);
            writeln!(o, "  Flash clips run {} | hitTest calls {} | button checks {} | handler names {}", self.clips, self.hit_tests, self.button_checks, self.handler_names)?;
            if !m.as3 {
                if self.string_sources.iter().any(|n| *n > 0) {
                    writeln!(o, "  String sources literal/path/int/float: {:?}", self.string_sources)?;
                } else {
                    writeln!(o, "  String sources: {NA}")?;
                }
                writeln!(o, "  Clip references: {} ({} per loop), path segments {}", self.movie_paths[0], self.movie_paths[0] / n, self.movie_paths[1])?;
                writeln!(o, "  Function setup allocations/payload KiB: {}/{}", self.setup_gc[0], self.setup_gc[1] / 1024)?;
            }
            if self.overflow > 0 {
                writeln!(o, "  Profiler depth overflow: {} (excess time stays with the parent)", self.overflow)?;
            }
        }
        writeln!(o, "  This report does not identify individual ActionScript functions: they are not measured.")?;
        writeln!(o)?;

        writeln!(o, "GARBAGE COLLECTION")?;
        if self.cpu_active {
            let g = &self.buckets[cpu::GC];
            let gc_d: [u64; 8] = std::array::from_fn(|i| b.gc[i].saturating_sub(a.gc[i]));
            writeln!(o, "  GC time:             {:.2} ms/loop ({:.1}% of loop time)", ms(self.avg(g.ns / 1000)), self.share(g.ns / 1000))?;
            writeln!(o, "  Worst GC pause:      {:.2} ms (one collect_debt call)", g.worst_ns as f64 / 1e6)?;
            writeln!(o, "  GC calls:            {}", g.calls)?;
            writeln!(o, "  Phase at entry:      sleep {} | mark {} | marked {} | sweep {}", self.gc_phases[0], self.gc_phases[1], self.gc_phases[2], self.gc_phases[3])?;
            writeln!(o, "  Allocated objects:   {} ({:.0}/loop)", gc_d[0], gc_d[0] as f64 / self.loops.max(1) as f64)?;
            writeln!(o, "  Allocated payload:   {} KiB (excludes GC headers and backing buffers)", gc_d[1] / 1024)?;
            writeln!(o, "  Marked/traced/roots: {} / {} / {}", gc_d[2], gc_d[3], gc_d[7])?;
            writeln!(o, "  Remembered/dropped/freed: {} / {} / {}", gc_d[4], gc_d[5], gc_d[6])?;
        } else {
            writeln!(o, "  GC time, pauses, phases and allocation counters: {NA}")?;
        }
        writeln!(o, "  Live GC objects:     start {} | end {} | min {} | max {}", a.live_gc, b.live_gc, self.live_min.min(self.live_max), self.live_max)?;
        writeln!(o, "  Rust heap:           start {} KiB | end {} KiB | change {:+} KiB", kib(a.heap), kib(b.heap), (b.heap as i64 - a.heap as i64) / 1024)?;
        writeln!(o, "  Heap at loop ends:   max {} KiB", kib(self.heap_max))?;
        if b.heap_peak > a.heap_peak {
            writeln!(o, "  Peak memory:         {} KiB (new session peak set during this capture)", kib(b.heap_peak))?;
        } else {
            writeln!(o, "  Peak memory:         {} KiB (session peak, reached before this capture)", kib(b.heap_peak))?;
        }
        if b.heap_limit > 0 {
            writeln!(o, "  Heap budget:         {} KiB ({:.0}% of budget at end)", kib(b.heap_limit), b.heap as f64 * 100.0 / b.heap_limit as f64)?;
        } else {
            writeln!(o, "  Heap budget:         {NA}")?;
        }
        match b.mem {
            Some(mem) => writeln!(o, "  malloc arena:        {} KiB, in use {} KiB, free inside {} KiB | MEM1 left {} KiB, MEM2 left {} KiB", mem[0] / 1024, mem[1] / 1024, mem[2] / 1024, mem[3] / 1024, mem[4] / 1024)?,
            None => writeln!(o, "  malloc arena:        {NA}")?,
        }
        if let Some(t) = &b.heap_walk {
            write!(o, "{t}")?;
        }
        writeln!(o)?;

        writeln!(o, "GRAPHICS")?;
        if self.cpu_active {
            let prepare = self.sum_buckets(&[cpu::PREPARE, cpu::TESS, cpu::SHAPE]);
            writeln!(o, "  Renderer preparation: {:.2} ms/loop (exclusive; {:.1}%)", ms(self.avg(prepare)), self.share(prepare))?;
            self.bucket_row(o, "  Render preparation", cpu::PREPARE, false)?;
            self.bucket_row(o, "  Shape registration", cpu::TESS, false)?;
            self.bucket_row(o, "  Shape re-parse", cpu::SHAPE, false)?;
            self.bucket_row(o, "  Renderer submit (raw)", cpu::SUBMIT, false)?;
            if m.has_present_times {
                let submit = self.bucket_us(cpu::SUBMIT).saturating_sub(self.sum_gpu + self.sum_vsync);
                writeln!(o, "  Renderer submission CPU: {:.2} ms/loop ({:.1}%) = raw submit minus GPU and VSync", ms(self.avg(submit)), self.share(submit))?;
            } else {
                writeln!(o, "  Renderer submission CPU: raw submit above (no separate GPU on this platform)")?;
            }
        } else {
            writeln!(o, "  Renderer preparation/submission: {NA}")?;
        }
        if m.has_present_times {
            writeln!(o, "  GPU/copy/present:    {:.2} ms/loop ({:.1}%)", ms(self.avg(self.sum_gpu)), self.share(self.sum_gpu))?;
            writeln!(o, "  VSync wait:          {:.2} ms/loop ({:.1}%) idle time, not work", ms(self.avg(self.sum_vsync)), self.share(self.sum_vsync))?;
        } else {
            writeln!(o, "  GPU/copy/present:    {NA}\n  VSync wait:          {NA}")?;
        }
        writeln!(o, "  Draw calls:          avg {:.1} | max {} per frame (excludes pointer and status text)", self.avg(self.sum_draws), self.max_draws)?;
        writeln!(o, "  Triangles:           avg {:.0} | max {} per frame", self.avg(self.sum_tris), self.max_tris)?;
        writeln!(o, "  Texture memory:      {} KiB in {} textures (session peak {} KiB)", kib(b.device[0]), b.device[2], kib(b.device[1]))?;
        // Mission 57: GX DMA region state when the report is written
        writeln!(o, "  {}", crate::dmaregion::report_line())?;
        {
            // Mission 58: shape-registration buffer reuse
            use ruffle_render::tessellator::m58_stats as t;
            use std::sync::atomic::Ordering::Relaxed;
            writeln!(o, "  M58 shape buffers: draws {} grew {} dropped {} | kept {} KiB (peak {}) | largest draw {} KiB | reuse {}",
                     t::DRAWS.load(Relaxed), t::GREW.load(Relaxed), t::DROPPED.load(Relaxed), t::KEPT_BYTES.load(Relaxed) / 1024,
                     t::KEPT_PEAK.load(Relaxed) / 1024, t::MAX_DRAW_BYTES.load(Relaxed) / 1024,
                     if ruffle_render::tessellator::WIIFLASH_M58_REUSE.load(Relaxed) { "on" } else { "off" })?;
            writeln!(o, "  M59 GC pacing:       {}", if ruffle_core::WIIFLASH_M59_GC_PACING.load(Relaxed) { "M59 (cycles finish ~4x sooner)" } else { "Ruffle default (m59-off.txt)" })?;
            // Mission 60: caches drawn by the GX (render to texture) versus the CPU, during the capture.
            let d = |f: fn(&Stats) -> u64| f(&b.gx).saturating_sub(f(&a.gx));
            writeln!(o, "  M60 GX caches:       {} | GX renders {} (with CPU filters {}, split {}) {} ms, of it GPU wait+copy {} ms, worst {} ms | CPU renders {} {} ms | CPU fallbacks: too large {}, unsupported {}, refused {}",
                if wiiflash_gx::backend::M60_GX_CACHE.load(Relaxed) { "on" } else { "off (m60-off.txt)" },
                d(|s| s.m60_gx_renders), d(|s| s.m60_gx_filtered), d(|s| s.m60_gx_split), d(|s| s.m60_gx_us) / 1000, d(|s| s.m60_gx_wait_us) / 1000, b.gx.m60_gx_worst_us / 1000,
                d(|s| s.m60_cpu_renders), d(|s| s.m60_cpu_us) / 1000, d(|s| s.m60_fallback_size), d(|s| s.m60_fallback_cmd), d(|s| s.m60_fallback_refused))?;
            // Mission 61: filter path, time split and skipped work during the capture.
            use wiiflash_gx::filters::m61c as c;
            let e = |i: usize| wiiflash_gx::filters::m61_diff(b.m61[i], a.m61[i]);
            writeln!(o, "  M61 filters:         {}{} | blur M61 {} (fused tiled {}, {} ms incl. conversions) / M60 {} | glow M61 {} / M60 {} | other {} | filter time {} ms: H {} ms, V {} ms, glow {} ms | untile {} ms, tile {} ms | pixels done {} k of {} k | scratch peak {} KiB, requests {} ({} KiB)",
                if wiiflash_gx::filters::M61_FILTERS.load(Relaxed) { "on" } else { "off (m61-off.txt)" },
                if wiiflash_gx::filters::M61_FUSED.load(Relaxed) { "" } else { ", fused off (m61-fused-off.txt)" },
                e(c::BLUR_OPT), e(c::FUSED), e(c::FUSED_US) / 1000, e(c::BLUR_FALLBACK), e(c::GLOW_OPT), e(c::GLOW_FALLBACK), e(c::OTHER_FALLBACK),
                e(c::FILTER_US) / 1000, e(c::H_US) / 1000, e(c::V_US) / 1000, e(c::GLOW_US) / 1000, e(c::UNTILE_US) / 1000, e(c::TILE_US) / 1000,
                e(c::PX_DONE) / 1000, e(c::PX_IN) / 1000, b.m61[c::SCRATCH_PEAK] / 1024, e(c::ALLOCS), e(c::ALLOC_BYTES) / 1024)?;
        }
        writeln!(o, "  Vertex memory:       {} KiB (session peak {} KiB)", kib(b.device[3]), kib(b.device[4]))?;
        writeln!(o, "  Shape-cache memory:  {} KiB in {} shapes (budget {} KiB); re-parses during capture {}", kib(b.shapes.0), b.shapes.1, kib(b.shapes.2), b.shapes.4.saturating_sub(a.shapes.4))?;
        writeln!(o, "  Bitmap/filter cache: {} KiB (session peak {} KiB, budget {} KiB)", b.cache.0 / 1024, b.cache.1 / 1024, b.cache.2 / 1024)?;
        writeln!(o, "  Logical bitmap backing: session peak {} KiB | glyph masks {} KiB", b.gx.backing_peak_bytes / 1024, b.gx.glyph_coverage_bytes / 1024)?;
        writeln!(o, "  During capture:      shapes +{} | bitmaps +{} | texture updates {} | cache renders {} | filters {} | BitmapData.draw {}",
            b.gx.shapes_registered.saturating_sub(a.gx.shapes_registered), b.gx.bitmaps_registered.saturating_sub(a.gx.bitmaps_registered),
            b.gx.texture_updates.saturating_sub(a.gx.texture_updates), b.gx.cache_renders.saturating_sub(a.gx.cache_renders),
            b.gx.filters_applied.saturating_sub(a.gx.filters_applied), b.gx.offscreen_draws.saturating_sub(a.gx.offscreen_draws))?;
        writeln!(o, "  CPU offscreen time:  BitmapData.draw {} ms | filters {} ms (both counted inside other rows)",
            b.gx.offscreen_us.saturating_sub(a.gx.offscreen_us) / 1000, b.gx.filters_us.saturating_sub(a.gx.filters_us) / 1000)?;
        writeln!(o)?;

        writeln!(o, "AUDIO")?;
        if m.audio_enabled {
            let d: [u32; 8] = std::array::from_fn(|i| b.sound_events[i].wrapping_sub(a.sound_events[i]));
            writeln!(o, "  Sound starts:        {} (failures {}; stream starts {})", d[1], d[2], d[7])?;
            writeln!(o, "  Sound stops:         {} (stop-all {}); transforms {} (all-zero {})", d[3], d[4], d[5], d[6])?;
        }
        if m.audio_enabled && !m.audio_queue {
            writeln!(o, "  Underruns, queue depth and mixer time: {NA} (no real-time audio queue on this platform)")?;
        } else if m.audio_enabled {
            writeln!(o, "  Underruns:           {} events, {} frames", b.underrun_events.wrapping_sub(a.underrun_events), b.underrun_frames.wrapping_sub(a.underrun_frames))?;
            let (ca, cb) = (a.audio_quality, b.audio_quality);
            writeln!(o, "  Output level:        {} clipped samples, {} jumps over {} (session peak {} of 32767)", cb[0].wrapping_sub(ca[0]), cb[1].wrapping_sub(ca[1]), crate::audio::JUMP_LIMIT, cb[2])?;
            writeln!(o, "  Mixer thread:        worst gap between top-ups {} us this session (queue target 100 ms); overrun skips {}", cb[3], cb[4].wrapping_sub(ca[4]))?;
            if b.dma[0] != 0 {
                writeln!(o, "  DMA interrupts:      {} | late {} | block played twice, inferred from timing, {} | worst gap {:.2} ms (a block is 5.33 ms)", b.dma[0].wrapping_sub(a.dma[0]), b.dma[1].wrapping_sub(a.dma[1]), b.dma[2].wrapping_sub(a.dma[2]), b.dma[3] as f64 / crate::audio::DMA_TICKS_PER_US / 1000.0)?;
            } else {
                writeln!(o, "  DMA interrupts:      {NA} (Wii only)")?;
            }
            writeln!(o, "  Queue depth:         avg {:.0} | min {} | max {} frames at loop ends (target {})", self.fill_sum as f64 / self.loops.max(1) as f64, self.fill_min.min(self.fill_max), self.fill_max, crate::audio::TARGET_FRAMES)?;
            let (mixed, us) = (b.frames_mixed.wrapping_sub(a.frames_mixed), b.mix_us.wrapping_sub(a.mix_us));
            if mixed > 0 {
                let audio_us = mixed as f64 * 1e6 / crate::audio::SAMPLE_RATE as f64;
                writeln!(o, "  Mixer CPU time:      {:.1}% of audio time, {:.2} ms/s of capture (runs on its own thread; session worst call {} us)", us as f64 * 100.0 / audio_us, us as f64 / 1000.0 / secs, b.mix_worst_us)?;
                writeln!(o, "  Mixer (Mission 41):{}", crate::audio::mixer_line())?;
                writeln!(o, "{}", crate::audio::cache_line())?;
                writeln!(o, "{}", crate::audio::fill_line())?;
                writeln!(o, "{}", crate::audio::mix_line())?;
                for l in crate::audio::config_lines() {
                    writeln!(o, "{l}")?;
                }
            } else {
                writeln!(o, "  Mixer CPU time:      {NA} (no audio was mixed)")?;
            }
        } else {
            writeln!(o, "  Audio is off for this session. Underruns, sounds, queue and mixer: {NA}")?;
            for l in crate::audio::config_lines() {
                writeln!(o, "{l}")?;
            }
        }
        writeln!(o)?;

        writeln!(o, "STABILITY")?;
        let w = |x: u64, y: u64| y.saturating_sub(x);
        let warn = [("nested mask approximated", w(a.gx.mask_nested_approx, b.gx.mask_nested_approx)),
            ("alpha mask unclipped", w(a.gx.alpha_mask_unclipped, b.gx.alpha_mask_unclipped)),
            ("blend mode unsupported", w(a.gx.blend_unsupported, b.gx.blend_unsupported)),
            ("layer blend as normal", w(a.gx.blend_layer_as_normal, b.gx.blend_layer_as_normal)),
            ("gradient approximated", w(a.gx.gradient_approx, b.gx.gradient_approx)),
            ("bitmap downscaled", w(a.gx.bitmap_downscaled, b.gx.bitmap_downscaled)),
            ("cache entries skipped", w(a.gx.bitmap_cache_entries_skipped, b.gx.bitmap_cache_entries_skipped)),
            ("offscreen unsupported", w(a.gx.offscreen_unsupported, b.gx.offscreen_unsupported)),
            ("offscreen too large", w(a.gx.offscreen_too_large, b.gx.offscreen_too_large)),
            ("filters unsupported", w(a.gx.filters_unsupported, b.gx.filters_unsupported)),
            ("Stage3D unsupported", w(a.gx.stage3d_unsupported, b.gx.stage3d_unsupported)),
            ("invalid meshes", w(a.gx.invalid_geometry, b.gx.invalid_geometry))];
        let mut any = false;
        for (name, n) in warn {
            if n > 0 {
                writeln!(o, "  Renderer warning:    {name}: {n}")?;
                any = true;
            }
        }
        if !any {
            writeln!(o, "  Renderer warnings:   none during capture")?;
        }
        match (a.gx_rejected, b.gx_rejected) {
            (Some(x), Some(y)) => writeln!(o, "  GX rejected draws:   {}", y.wrapping_sub(x))?,
            _ => writeln!(o, "  GX rejected draws:   {NA}")?,
        }
        if let (Some(x), Some(y)) = (a.gx_reject_kinds, b.gx_reject_kinds) {
            for (i, name) in GX_REJECT_NAMES.iter().enumerate() {
                let n = y[i].wrapping_sub(x[i]);
                if n != 0 {
                    writeln!(o, "    {name}: {n}")?;
                }
            }
        }
        let budget = [("GX buffer allocation failed", w(a.gx.alloc_failures, b.gx.alloc_failures)),
            ("cache budget reached", w(a.gx.cache_over_budget, b.gx.cache_over_budget)),
            ("cache bitmap over size limit", w(a.gx.cache_too_large, b.gx.cache_too_large)),
            ("logical backing refused", w(a.gx.backing_refused, b.gx.backing_refused))];
        any = false;
        for (name, n) in budget {
            if n > 0 {
                writeln!(o, "  Memory-budget warning: {name}: {n}")?;
                any = true;
            }
        }
        if !any {
            writeln!(o, "  Memory-budget warnings: none during capture")?;
        }
        match (a.watchdog_reports, b.watchdog_reports) {
            (Some(x), Some(y)) => writeln!(o, "  Watchdog reports:    {} (no-progress reports; each means the loop stalled at least 6 s)", y.wrapping_sub(x))?,
            _ => writeln!(o, "  Watchdog reports:    {NA}")?,
        }
        writeln!(o, "  ActionScript errors: {} | warnings {} | trace lines {}", b.as_errors.saturating_sub(a.as_errors), b.as_warnings.saturating_sub(a.as_warnings), b.traces.saturating_sub(a.traces))?;
        for line in &self.last_error_lines {
            let clean: String = line.chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).take(140).collect();
            writeln!(o, "    last error: {clean}")?;
        }
        writeln!(o)?;

        writeln!(o, "RECORDER")?;
        writeln!(o, "  Sampling cost:       avg {:.1} us/loop, worst {:.1} us/loop (snapshot plus sample, whole loop)", self.self_ns as f64 / 1000.0 / self.loops.max(1) as f64, self.self_worst_ns as f64 / 1000.0)?;
        writeln!(o, "  Storage:             {} KiB reserved before the capture (included in heap figures)", self.reserved_bytes() / 1024)?;
        if m.cpu_profile_was_on {
            writeln!(o, "  CPU profiler:        was already on before this capture")?;
        } else if self.cpu_active {
            writeln!(o, "  CPU profiler:        on for this capture only (off before and after)")?;
        } else {
            writeln!(o, "  CPU profiler:        {NA}")?;
        }
        if self.cpu_active && self.scope_ns > 0.0 {
            let calls: u64 = self.buckets.iter().map(|b| b.calls).sum();
            let cost_us = calls as f64 * self.scope_ns / 1000.0;
            writeln!(o, "  Profiler overhead:   ESTIMATE {:.2} ms/loop ({:.1}% of loop time) = {} scopes x {:.0} ns measured here", ms(cost_us / self.loops.max(1) as f64), cost_us * 100.0 / self.sum_loop.max(1) as f64, calls, self.scope_ns)?;
            writeln!(o, "                       The game runs a little slower while recording than without the profiler.")?;
        }
        writeln!(o)?;

        self.write_hotspots(o)?;
        self.write_slowest(o)?;
        // Mission 99: the Measure Gameplay sections of the same window and the flight recorder (before the per-loop
        // table, so a full report buffer cuts the table, not these).
        if !self.extra.is_empty() {
            o.write_str(&self.extra)?;
            writeln!(o)?;
        }
        writeln!(o, "PER-LOOP SAMPLES (ms; time since start; script, GC and input are exclusive; render includes gpu and vsync)")?;
        writeln!(o, "time_s,loop,script,gc,render,gpu,vsync,input,draws,tris,allocs,heap_kib")?;
        for s in &self.samples {
            writeln!(o, "{:.3},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{},{},{},{}", s.t_us as f64 / 1e6, ms(s.loop_us as f64), ms(s.avm_us as f64), ms(s.gc_us as f64),
                ms(s.render_us as f64), ms(s.gpu_us as f64), ms(s.vsync_us as f64), ms(s.input_us as f64), s.draws, s.tris, s.allocs, s.heap_kib)?;
        }
        if self.dropped > 0 {
            writeln!(o, "[{} further loops not stored: sample capacity {SAMPLE_CAPACITY} reached]", self.dropped)?;
        }
        writeln!(o, "END OF REPORT")?;
        Ok(())
    }

    fn bucket_row(&self, o: &mut ReportBuf, label: &str, i: usize, other_vm: bool) -> core::fmt::Result {
        let t = &self.buckets[i];
        if t.calls == 0 && other_vm {
            writeln!(o, "  {label:<26} not applicable to this VM")
        } else {
            writeln!(o, "  {label:<26} {:>8.2} | {:>5.1}% | {:>8.2} | {}", t.ns as f64 / 1e6 / self.loops.max(1) as f64, self.share(t.ns / 1000), t.worst_ns as f64 / 1e6, t.calls)
        }
    }

    fn write_analysis(&self, o: &mut ReportBuf) -> core::fmt::Result {
        writeln!(o, "ANALYSIS (computed from this capture only)")?;
        let secs = self.secs();
        let m = &self.meta;
        if !m.has_present_times {
            writeln!(o, "  NOTE: measured on the PC harness with the software renderer. Not Wii timing.")?;
        }
        if self.loops == 0 {
            writeln!(o, "  No loops were captured.\n")?;
            return Ok(());
        }
        if !self.cpu_active {
            writeln!(o, "  Detailed categories are Unavailable: this build has no CPU profiler.")?;
            writeln!(o, "  Loop {:.2}/s; average {:.1} ms.\n", self.loops as f64 / secs, self.avg(self.sum_loop) / 1000.0)?;
            return Ok(());
        }
        let rate = self.flash_frames as f64 / secs;
        let ratio = rate * 100.0 / m.fps.max(0.01);
        if ratio >= 95.0 {
            writeln!(o, "  Speed: keeping up. Flash advanced {rate:.1} of {:.1} requested updates/s ({ratio:.0}%).", m.fps)?;
        } else {
            writeln!(o, "  Speed: BEHIND. Flash advanced {rate:.1} of {:.1} requested updates/s ({ratio:.0}%).", m.fps)?;
        }
        let cats = self.categories();
        writeln!(o, "  Where loop time went (exclusive categories, largest first):")?;
        for (name, us) in cats.iter().filter(|c| c.1 > 0).take(6) {
            writeln!(o, "    {name:<28} {:>7.2} ms/loop  {:>5.1}%", self.avg(*us) / 1000.0, self.share(*us))?;
        }
        writeln!(o, "  Checks (LIKELY / POSSIBLE / not indicated, with the evidence used):")?;
        let verdict = |likely: bool, possible: bool| if likely { "LIKELY" } else if possible { "POSSIBLE" } else { "not indicated" };

        let script = self.share(self.sum_buckets(&SCRIPT_BUCKETS));
        writeln!(o, "    ActionScript bottleneck: {} ({script:.1}% of loop time)", verdict(script >= 35.0, script >= 20.0))?;

        let gc = self.share(self.bucket_us(cpu::GC));
        let gc_worst_ms = self.buckets[cpu::GC].worst_ns as f64 / 1e6;
        let slow_ms = self.slow_threshold_us() / 1000.0;
        let spikes = self.samples.iter().filter(|s| s.gc_us as f64 >= self.slow_threshold_us() * 0.5).count();
        writeln!(o, "    GC spikes: {} ({gc:.1}% of loop time; worst pause {gc_worst_ms:.1} ms; {spikes} loops with GC over half the {slow_ms:.1} ms slow limit)",
            verdict(spikes * 10 >= self.samples.len().max(1) || gc_worst_ms >= slow_ms * 2.0, gc >= 10.0 || spikes > 0))?;

        let render = self.bucket_us(cpu::SUBMIT).saturating_sub(self.sum_gpu + self.sum_vsync) + self.sum_buckets(&[cpu::PREPARE, cpu::TESS, cpu::SHAPE]);
        let render_pct = self.share(render);
        writeln!(o, "    Renderer CPU bottleneck: {} ({render_pct:.1}% of loop time)", verdict(render_pct >= 35.0, render_pct >= 20.0))?;

        if m.has_present_times {
            let gpu = self.share(self.sum_gpu);
            writeln!(o, "    GPU wait problem: {} ({gpu:.1}% of loop time waiting for GX completion and display copy)", verdict(gpu >= 35.0, gpu >= 20.0))?;
            writeln!(o, "    VSync idle: {:.1}% of loop time (high means the frame finished early and had time to spare)", self.share(self.sum_vsync))?;
        } else {
            writeln!(o, "    GPU wait problem: Unavailable.")?;
        }

        let avg_draws = self.avg(self.sum_draws);
        match self.correlation_draws_loop() {
            Some(r) => {
                let gfx = render_pct + self.share(self.sum_gpu);
                writeln!(o, "    Excessive draw calls: {} (avg {avg_draws:.0}, max {}; correlation with loop time {r:.2}; graphics {gfx:.1}% of loop time)",
                    verdict(r >= 0.6 && gfx >= 35.0, r >= 0.4 && gfx >= 20.0), self.max_draws)?;
            }
            None => writeln!(o, "    Excessive draw calls: Unavailable (too few samples or constant values; avg {avg_draws:.0})")?,
        }

        let (a, b) = (&self.start_probe, &self.end_probe);
        // Compare the first and last quarters: start vs end alone can just be two
        // points on the normal rise and fall between collections.
        let quarter = self.samples.len() / 4;
        let growth_kib = if quarter > 0 {
            let avg = |s: &[Sample]| s.iter().map(|x| x.heap_kib as f64).sum::<f64>() / s.len() as f64;
            (avg(&self.samples[self.samples.len() - quarter..]) - avg(&self.samples[..quarter])) as i64
        } else {
            (b.heap as i64 - a.heap as i64) / 1024
        };
        let near = b.heap_limit > 0 && b.heap as f64 >= b.heap_limit as f64 * 0.85;
        let budget = if b.heap_limit > 0 { format!("{} KiB budget", kib(b.heap_limit)) } else { "budget Unavailable.".to_string() };
        writeln!(o, "    Memory growth: {} (average heap {:+} KiB from first to last quarter of the capture; end {} KiB; {budget})",
            verdict(growth_kib >= 2048 || near, growth_kib >= 512), growth_kib, kib(b.heap))?;

        let input = self.share(self.sum_input_self);
        writeln!(o, "    Input overhead: {} ({input:.1}% of loop time)", verdict(input >= 10.0, input >= 5.0))?;

        if m.audio_queue {
            let under = b.underrun_events.wrapping_sub(a.underrun_events);
            writeln!(o, "    Audio underruns: {} ({under} events during capture)", verdict(under >= 10, under > 0))?;
        } else {
            writeln!(o, "    Audio underruns: Unavailable.")?;
        }

        let n = self.samples.len();
        if n >= 20 {
            let slow = self.slowest((n / 10).max(1));
            let mut counts = [("script", 0u32), ("GC", 0), ("render", 0), ("GPU", 0), ("input", 0), ("mixed", 0)];
            for &i in &slow {
                let d = self.dominant(&self.samples[i]);
                if let Some(c) = counts.iter_mut().find(|c| c.0 == d) {
                    c.1 += 1;
                }
            }
            write!(o, "  Largest contributor in the slowest {} loops:", slow.len())?;
            for (name, c) in counts.iter().filter(|c| c.1 > 0) {
                write!(o, " {name} {c}")?;
            }
            writeln!(o)?;
            let trend = {
                let half = n / 2;
                let avg = |s: &[Sample]| s.iter().map(|x| x.loop_us as u64).sum::<u64>() as f64 / s.len().max(1) as f64 / 1000.0;
                (avg(&self.samples[..half]), avg(&self.samples[half..]))
            };
            writeln!(o, "  First half of the capture averaged {:.1} ms/loop; second half {:.1} ms/loop.", trend.0, trend.1)?;
        }
        writeln!(o, "  These are measurements, not proof of cause. Allocation counts alone do not show time saved.")?;
        writeln!(o)
    }

    fn write_slowest(&self, o: &mut ReportBuf) -> core::fmt::Result {
        let ms = |us: u32| us as f64 / 1000.0;
        writeln!(o, "SLOWEST FRAMES (ms; largest = largest measured part of that loop)")?;
        writeln!(o, "  time_s   loop  script     gc  render    gpu  vsync  input  draws    tris  allocs largest")?;
        for i in self.slowest(10) {
            let s = &self.samples[i];
            writeln!(o, "  {:>6.2} {:>6.1} {:>7.1} {:>6.1} {:>7.1} {:>6.1} {:>6.1} {:>6.1} {:>6} {:>7} {:>7} {}", s.t_us as f64 / 1e6, ms(s.loop_us), ms(s.avm_us), ms(s.gc_us),
                ms(s.render_us), ms(s.gpu_us), ms(s.vsync_us), ms(s.input_us), s.draws, s.tris, s.allocs, self.dominant(s))?;
        }
        writeln!(o)
    }

    /// Test hook: every real capture uses the fixed RECORD_SECONDS.
    pub fn set_length(&mut self, length: Duration) {
        self.length = length;
    }

    #[cfg(test)]
    fn with_length(mut self, length: Duration) -> Self {
        self.length = length;
        self
    }
}

// ------------------------------------------------------------------ report files
/// Parses exactly "export <N>.txt" (FAT names compare case-insensitively).
pub fn export_number(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let digits = lower.strip_prefix("export ")?.strip_suffix(".txt")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

pub fn export_name(n: u32) -> String {
    format!("export {n}.txt")
}

#[derive(Debug, PartialEq)]
pub enum WriteError {
    Exists,
    Failed(String),
}

/// What the recorder needs from storage; a fake in tests, real files otherwise.
pub trait ReportStore {
    /// Highest "export N.txt" present, 0 if none. Err means the directory is unusable.
    fn highest_export(&self) -> Result<u32, String>;
    /// Create a NEW file, write it completely and close it; a failure leaves no file behind.
    fn write_new(&self, name: &str, data: &[u8]) -> Result<(), WriteError>;
}

/// Next number is above the highest existing one; an existing name is never overwritten.
pub fn save_report(store: &dyn ReportStore, data: &[u8]) -> Result<String, String> {
    let highest = store.highest_export()?;
    for attempt in 1..=32u32 {
        let n = highest.checked_add(attempt).ok_or("report numbering is exhausted")?;
        let name = export_name(n);
        match store.write_new(&name, data) {
            Ok(()) => return Ok(name),
            Err(WriteError::Exists) => continue,
            Err(WriteError::Failed(e)) => return Err(e),
        }
    }
    Err("could not find a free report name".into())
}

/// Highest export number in a directory (shared by the PC and Wii stores).
pub fn scan_highest(dir: &std::path::Path) -> Result<u32, String> {
    let rd = std::fs::read_dir(dir).map_err(|_| "SD card not available".to_string())?;
    let mut highest = 0;
    for e in rd.flatten() {
        if let Some(n) = export_number(&e.file_name().to_string_lossy()) {
            highest = highest.max(n);
        }
    }
    Ok(highest)
}

/// Plain std implementation, used by the PC harness and tests.
pub struct DirStore(pub std::path::PathBuf);
impl ReportStore for DirStore {
    fn highest_export(&self) -> Result<u32, String> {
        scan_highest(&self.0)
    }
    fn write_new(&self, name: &str, data: &[u8]) -> Result<(), WriteError> {
        use std::io::Write;
        let path = self.0.join(name);
        let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(WriteError::Exists),
            Err(e) => return Err(WriteError::Failed(format!("cannot create report: {e}"))),
        };
        let result = f.write_all(data).and_then(|_| f.sync_all());
        drop(f);
        let result = result.and_then(|_| {
            if std::fs::metadata(&path)?.len() == data.len() as u64 { Ok(()) } else { Err(std::io::Error::other("short file")) }
        });
        result.map_err(|e| {
            let _ = std::fs::remove_file(&path);
            WriteError::Failed(format!("cannot write report: {e}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn snapshot() -> cpu::Snapshot {
        cpu::snapshot(false)
    }
    fn meta() -> Meta {
        Meta { swf_file: "test.swf".into(), swf_version: 8, stage: (640.0, 480.0), fps: 40.0, platform: "unit test", audio_enabled: true, audio_queue: true, ..Meta::default() }
    }
    fn loop_input(us: u32) -> LoopInput {
        LoopInput { loop_us: us, tick_us: us / 2, render_us: us / 3, input_us: 10, draws: 5, tris: 10, heap: 1 << 20, live_gc: 100, audio_fill: 100, ..LoopInput::default() }
    }
    fn run_loops(r: &mut Recorder, start: Instant, us: u32, loops: usize) -> Option<usize> {
        let s = snapshot();
        let mut now = start;
        for i in 0..loops {
            now += Duration::from_micros(us as u64);
            if r.record(now, &loop_input(us), &s) {
                return Some(i + 1);
            }
        }
        None
    }

    #[test]
    fn sampling_worst_includes_the_snapshot_and_is_never_below_average() {
        let mut r = Recorder::try_new(meta()).unwrap();
        let t0 = Instant::now();
        r.start(t0, Probe::default(), cpu::snapshot(false));
        let snap = cpu::snapshot(false);
        for i in 0..50u64 {
            r.record(t0 + Duration::from_millis(i * 20), &LoopInput::default(), &snap);
            // A snapshot far larger than the sample itself, as measured on the Wii.
            r.add_sample_cost(40_000 + i * 100);
        }
        let avg = r.self_ns as f64 / r.loops.max(1) as f64;
        assert!(r.self_worst_ns as f64 >= avg, "worst {} below average {avg}", r.self_worst_ns);
        assert!(r.self_worst_ns >= 40_000 + 49 * 100);
        assert!(r.self_worst_ns <= r.self_ns);
    }

    #[test]
    fn detailed_counters_turn_off_when_a_recording_is_dropped() {
        let mut r = Recorder::try_new(meta()).unwrap();
        r.set_deep();
        r.start(Instant::now(), Probe::default(), cpu::snapshot(false));
        assert_eq!(cpu::hot_enabled(), cfg!(feature = "cpu-profile"));
        drop(r);
        assert!(!cpu::hot_enabled());
    }

    #[test]
    fn export_names_parse_strictly() {
        assert_eq!(export_number("export 1.txt"), Some(1));
        assert_eq!(export_number("EXPORT 42.TXT"), Some(42));
        for bad in ["export.txt", "export .txt", "export 1.txt.bak", "export 1a.txt", "xexport 1.txt", "export  1.txt", "export -1.txt", "export 99999999999.txt"] {
            assert_eq!(export_number(bad), None, "{bad}");
        }
    }

    struct Fake {
        files: RefCell<Vec<String>>,
        full: bool,
        listing_fails: bool,
    }
    impl ReportStore for Fake {
        fn highest_export(&self) -> Result<u32, String> {
            if self.listing_fails {
                return Err("SD card not available".into());
            }
            Ok(self.files.borrow().iter().filter_map(|f| export_number(f)).max().unwrap_or(0))
        }
        fn write_new(&self, name: &str, _data: &[u8]) -> Result<(), WriteError> {
            if self.full {
                return Err(WriteError::Failed("SD card is full".into()));
            }
            if self.files.borrow().iter().any(|f| f == name) {
                return Err(WriteError::Exists);
            }
            self.files.borrow_mut().push(name.into());
            Ok(())
        }
    }

    #[test]
    fn numbering_uses_highest_and_never_overwrites() {
        let f = Fake { files: RefCell::new(vec!["export 1.txt".into(), "export 3.txt".into(), "notes.txt".into()]), full: false, listing_fails: false };
        assert_eq!(save_report(&f, b"x").unwrap(), "export 4.txt");
        assert_eq!(save_report(&f, b"x").unwrap(), "export 5.txt");
        let empty = Fake { files: RefCell::new(vec![]), full: false, listing_fails: false };
        assert_eq!(save_report(&empty, b"x").unwrap(), "export 1.txt");
    }

    #[test]
    fn race_with_a_new_file_moves_to_the_next_number() {
        struct Racy(RefCell<u32>);
        impl ReportStore for Racy {
            fn highest_export(&self) -> Result<u32, String> {
                Ok(2)
            }
            fn write_new(&self, name: &str, _d: &[u8]) -> Result<(), WriteError> {
                *self.0.borrow_mut() += 1;
                if name == "export 3.txt" { Err(WriteError::Exists) } else { Ok(()) }
            }
        }
        let r = Racy(RefCell::new(0));
        assert_eq!(save_report(&r, b"x").unwrap(), "export 4.txt");
        assert_eq!(*r.0.borrow(), 2);
    }

    #[test]
    fn missing_and_full_storage_report_errors() {
        let missing = Fake { files: RefCell::new(vec![]), full: false, listing_fails: true };
        assert_eq!(save_report(&missing, b"x").unwrap_err(), "SD card not available");
        let full = Fake { files: RefCell::new(vec![]), full: true, listing_fails: false };
        assert_eq!(save_report(&full, b"x").unwrap_err(), "SD card is full");
    }

    #[test]
    fn real_directory_store() {
        let dir = std::env::temp_dir().join(format!("wiiflash-m18-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = DirStore(dir.clone());
        std::fs::write(dir.join("export 7.txt"), "old").unwrap();
        assert_eq!(save_report(&store, b"report").unwrap(), "export 8.txt");
        assert_eq!(std::fs::read(dir.join("export 8.txt")).unwrap(), b"report");
        assert_eq!(std::fs::read(dir.join("export 7.txt")).unwrap(), b"old");
        assert_eq!(store.write_new("export 8.txt", b"again"), Err(WriteError::Exists));
        assert_eq!(std::fs::read(dir.join("export 8.txt")).unwrap(), b"report");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(save_report(&DirStore(dir), b"x").is_err());
    }

    #[test]
    fn ends_on_real_time_not_frame_count() {
        // 3 FPS: 30 loops of 333.3 ms reach 10 s.
        let mut r = Recorder::try_new(meta()).unwrap();
        let start = Instant::now();
        r.start(start, Probe::default(), snapshot());
        let n = run_loops(&mut r, start, 333_334, 100).unwrap();
        assert_eq!(n, 30);
        assert!(r.is_done());
        assert!(r.duration >= Duration::from_secs(10) && r.duration < Duration::from_millis(10_400));
        // 60 FPS: same time, many more loops.
        let mut r = Recorder::try_new(meta()).unwrap();
        r.start(start, Probe::default(), snapshot());
        assert_eq!(run_loops(&mut r, start, 16_667, 2000).unwrap(), 600);
        // Nothing is recorded after the end.
        let before = r.loops;
        assert!(!r.record(start + Duration::from_secs(20), &loop_input(1), &snapshot()));
        assert_eq!(r.loops, before);
    }

    /// Mission 27: the audio counters reach the report, and the Wii-only row says so elsewhere.
    #[test]
    fn session_exports_state_what_was_measured() {
        let mut r = Recorder::try_new(meta()).unwrap();
        let start = Instant::now();
        r.start(start, Probe::default(), snapshot());
        let n = run_loops(&mut r, start, 20_000, 100_000).unwrap();
        r.set_end_state(Probe { underrun_events: 3, underrun_frames: 9, audio_quality: [11, 2, 32767, 500, 1], dma: [400, 5, 1, 900], watchdog_reports: Some(1), ..Probe::default() });
        let csv = String::from_utf8(r.session_csv().unwrap()).unwrap();
        let rows: Vec<&str> = csv.lines().collect();
        assert_eq!(rows[0], CSV_HEADER.trim_end());
        assert_eq!(rows.len(), 1 + n.min(SAMPLE_CAPACITY));
        assert!(rows[1..].iter().all(|l| l.split(',').count() == rows[0].split(',').count()));
        let a = r.session_audio_json();
        assert!(a.contains("\"underrun_events\": 3") && a.contains("\"clipped_samples\": 11") && a.contains("\"dma_late\": 5") && a.contains("\"dma_block_played_twice_inferred\": 1"), "{a}");
        let s = r.session_summary_json();
        assert!(s.contains("\"watchdog_reports\": null"), "the start probe had no watchdog value, so no number is invented: {s}");
        assert!(s.contains("\"wii_memory\": null") && s.contains("\"gx_rejected\": null"), "{s}");
        let mut quiet = Recorder::try_new(Meta { audio_queue: false, ..meta() }).unwrap();
        quiet.start(start, Probe::default(), snapshot());
        assert!(quiet.session_audio_json().contains("not collected") && !quiet.session_audio_json().contains("underrun"));
    }

    #[test]
    fn audio_counters_are_in_the_report() {
        let mut r = Recorder::try_new(meta()).unwrap();
        let start = Instant::now();
        r.start(start, Probe::default(), snapshot());
        assert!(!r.record(start + Duration::from_secs(9), &loop_input(9_000_000), &snapshot()));
        assert!(r.record(start + Duration::from_millis(12_500), &loop_input(3_500_000), &snapshot()));
        let mut end = Probe::default();
        end.audio_quality = [7, 3, 32768, 1500, 2];
        end.dma = [900, 4, 1, 648000];
        r.set_end_state(end);
        let text = String::from_utf8(r.format_report().to_vec()).unwrap();
        assert!(text.contains("7 clipped samples, 3 jumps over 40000 (session peak 32768"), "{text}");
        assert!(text.contains("worst gap between top-ups 1500 us"), "{text}");
        assert!(text.contains("DMA interrupts:      900 | late 4 | block played twice, inferred from timing, 1 | worst gap 10.67 ms"), "{text}");
    }

    #[test]
    fn long_final_frame_is_reported_as_overrun() {
        let mut r = Recorder::try_new(meta()).unwrap();
        let start = Instant::now();
        r.start(start, Probe::default(), snapshot());
        assert!(!r.record(start + Duration::from_secs(9), &loop_input(9_000_000), &snapshot()));
        assert!(r.record(start + Duration::from_millis(12_500), &loop_input(3_500_000), &snapshot()));
        let text = String::from_utf8(r.format_report().to_vec()).unwrap();
        assert!(text.contains("overrun 2500.0 ms"), "{text}");
    }

    #[test]
    fn capacity_is_fixed_and_drops_are_reported() {
        let mut r = Recorder::try_new(meta()).unwrap().with_length(Duration::from_secs(100));
        let start = Instant::now();
        r.start(start, Probe::default(), snapshot());
        let cap = r.samples.capacity();
        run_loops(&mut r, start, 1000, SAMPLE_CAPACITY + 50);
        assert_eq!(r.samples.capacity(), cap);
        assert_eq!(r.samples.len(), SAMPLE_CAPACITY);
        assert_eq!(r.dropped, 50);
        assert_eq!(r.loops, SAMPLE_CAPACITY as u64 + 50);
        r.phase = Phase::Done;
        r.duration = Duration::from_secs(1);
        let text = String::from_utf8(r.format_report().to_vec()).unwrap();
        assert!(text.contains("DROPPED SAMPLES:     50"), "{text}");
        assert!(text.contains("further loops not stored"));
    }

    #[test]
    fn report_never_exceeds_buffer() {
        let mut b = ReportBuf::new(128).unwrap();
        for _ in 0..100 {
            write!(b, "0123456789012345678901234567890123456789").unwrap();
        }
        assert!(b.truncated);
        assert!(b.as_bytes().len() <= 128);
        assert!(b.as_str().ends_with(TRUNCATED_NOTE));
    }

    #[test]
    fn median_and_percentile_are_nearest_rank() {
        let mut r = Recorder::try_new(meta()).unwrap();
        r.sorted.extend(1..=100u32);
        assert_eq!(r.pct(0.5), 50);
        assert_eq!(r.pct(0.95), 95);
        assert_eq!(r.pct(1.0), 100);
        r.sorted.clear();
        assert_eq!(r.pct(0.5), 0);
    }

    #[test]
    fn profile_window_reset_does_not_lose_or_double_count() {
        let mut r = Recorder::try_new(meta()).unwrap();
        let start = Instant::now();
        r.start(start, Probe::default(), snapshot());
        let mut a = snapshot();
        a.buckets[cpu::GC].ns = 5_000_000;
        a.buckets[cpu::GC].calls = 2;
        r.record(start + Duration::from_millis(1), &loop_input(1000), &a);
        r.profile_window_reset(snapshot()); // the 5 s diagnostics window restarted at zero
        let mut b = snapshot();
        b.buckets[cpu::GC].ns = 1_000_000;
        b.buckets[cpu::GC].calls = 1;
        r.record(start + Duration::from_millis(2), &loop_input(1000), &b);
        assert_eq!(r.buckets[cpu::GC].ns, 6_000_000);
        assert_eq!(r.buckets[cpu::GC].calls, 3);
        assert_eq!(r.samples[0].gc_us, 5000);
        assert_eq!(r.samples[1].gc_us, 1000);
    }

    #[test]
    fn unavailable_metrics_say_so_and_do_not_invent_numbers() {
        let mut r = Recorder::try_new(meta()).unwrap();
        let start = Instant::now();
        r.start(start, Probe::default(), snapshot());
        run_loops(&mut r, start, 1_000_000, 11).unwrap();
        r.cpu_active = false;
        let text = String::from_utf8(r.format_report().to_vec()).unwrap();
        assert!(text.contains("Flash update rate:   Unavailable."), "{text}");
        assert!(text.contains("GPU/copy/present:    Unavailable."));
        assert!(text.contains("malloc arena:        Unavailable."));
        assert!(text.contains("Watchdog reports:    Unavailable."));
        assert!(text.contains("does not identify individual ActionScript functions"));
        assert!(text.contains("END OF REPORT"));
    }

    #[test]
    fn analysis_flags_measured_gc_and_script_load() {
        let mut r = Recorder::try_new(Meta { has_present_times: true, ..meta() }).unwrap();
        r.cpu_active = true;
        let start = Instant::now();
        r.prev_cpu = Some(snapshot());
        r.start_probe = Probe::default();
        r.phase = Phase::Running;
        r.start = start;
        r.cpu_active = true;
        let mut s = snapshot();
        let mut now = start;
        for _ in 0..200 {
            now += Duration::from_millis(50);
            s.buckets[cpu::AVM1].ns += 30_000_000;
            s.buckets[cpu::AVM1].calls += 1;
            s.buckets[cpu::GC].ns += 20_000_000;
            s.buckets[cpu::GC].calls += 1;
            s.buckets[cpu::GC].worst_ns = 20_000_000;
            s.frames += 1;
            r.record(now, &LoopInput { loop_us: 50_000, ..loop_input(50_000) }, &s);
        }
        assert!(r.is_done());
        let text = String::from_utf8(r.format_report().to_vec()).unwrap();
        assert!(text.contains("Speed: BEHIND. Flash advanced 20.0 of 40.0"), "{text}");
        assert!(text.contains("ActionScript bottleneck: LIKELY (60.0%"), "{text}");
        assert!(text.contains("GC spikes: LIKELY"), "{text}");
        assert!(text.contains("Input overhead: not indicated"), "{text}");
    }

    #[test]
    fn script_run_by_input_events_is_not_counted_twice() {
        let mut r = Recorder::try_new(meta()).unwrap();
        let start = Instant::now();
        r.start(start, Probe::default(), snapshot());
        r.cpu_active = true;
        let mut s = snapshot();
        s.buckets[cpu::AVM1].ns = 8_000_000;
        s.buckets[cpu::INPUT].ns = 1_000_000;
        let l = LoopInput { loop_us: 20_000, input_us: 9_500, poll_us: 500, ..LoopInput::default() };
        r.record(start + Duration::from_millis(20), &l, &s);
        assert_eq!(r.samples[0].input_us, 1500, "self time, not the 9.5 ms wall clock");
        assert_eq!(r.samples[0].avm_us, 8000);
        assert_eq!(r.sum_input, 9500);
        assert_eq!(r.sum_input_self, 1500);
    }

    #[test]
    fn memory_growth_ignores_the_gc_sawtooth() {
        let mut r = Recorder::try_new(meta()).unwrap();
        let start = Instant::now();
        r.start(start, Probe { heap: 30 << 20, ..Probe::default() }, snapshot());
        r.cpu_active = true;
        let s = snapshot();
        for i in 0..200u32 {
            // Rises 12 MiB and collects back, ending near a peak of the cycle.
            let heap = (30usize << 20) + ((i % 50) as usize) * (240 << 10);
            let l = LoopInput { loop_us: 50_000, heap, ..LoopInput::default() };
            r.record(start + Duration::from_millis(50 * (i as u64 + 1)), &l, &s);
        }
        r.set_end_state(Probe { heap: (30 << 20) + (11 << 20), ..Probe::default() });
        let text = String::from_utf8(r.format_report().to_vec()).unwrap();
        assert!(text.contains("Memory growth: not indicated"), "{text}");
        assert!(text.contains("Heap budget:         Unavailable."));
    }

    #[test]
    fn slowest_frames_are_ordered() {
        let mut r = Recorder::try_new(meta()).unwrap();
        for (i, us) in [5u32, 50, 20, 40, 10].into_iter().enumerate() {
            r.samples.push(Sample { loop_us: us, t_us: i as u32, ..Sample::default() });
        }
        assert_eq!(r.slowest(3), vec![1, 3, 2]);
        assert_eq!(r.slowest(10).len(), 5);
    }
}
