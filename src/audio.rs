//! Flash audio for WiiFlash (Mission #5).
//!
//! Sound semantics are entirely Ruffle's: the player gets a `WiiAudioBackend`
//! that forwards every `AudioBackend` call to Ruffle's own `AudioMixer`
//! (`impl_audio_mixer_backend!`), exactly like Ruffle's desktop and test
//! frontends. This module only moves the mixer's output to the speakers:
//!
//! ```text
//!  Ruffle thread           mixer thread (higher priority)      AI DMA interrupt
//!  start/stop sounds  -->  AudioMixerProxy::mix::<i16>()  -->  RING  -->  fill() -> DMA buffer
//!  (AudioMixer)            48 kHz stereo, tops the ring up     (SPSC)     2 x 256 frames
//!                          to TARGET_FRAMES every ~4 ms
//! ```
//!
//! * Mission 27: the mixer sums in f32, then each sample saturates to i16. `mix::<i16>` adds i16 with plain `+`
//!   inside dasp, and that wraps in a release build: loud overlapping sounds flipped to the opposite full scale.
//! * `RING` is a static, never-freed single-producer/single-consumer queue of
//!   packed stereo frames (one `AtomicU32` per frame, so a frame can never tear).
//!   Only 32-bit atomics are used (the Wii's PowerPC 750 has no 64-bit atomics).
//! * The consumer (`fill`) runs in interrupt context on the Wii: it never
//!   allocates, locks, blocks, panics, calls other functions or uses floating
//!   point (link.py checks the compiled code). On underrun it outputs silence.
//! * The producer never queues more than `TARGET_FRAMES` (100 ms), so a fast
//!   game loop cannot overfill it; a slow game does not starve audio because
//!   mixing runs on its own thread, like Ruffle's desktop player (cpal pulls
//!   from the mixer in real time).
//! * Switching games: `end_session` removes the mixer proxy under its lock (so
//!   no mix is in progress), then asks the consumer to drop queued frames.
use ruffle_core::backend::audio::{
    AudioBackend, AudioMixer, AudioMixerProxy, DecodeError, RegisterError, SoundHandle, SoundInstanceHandle,
    SoundStreamInfo, SoundTransform, swf,
};
use ruffle_core::impl_audio_mixer_backend;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use std::time::{Duration, Instant};

pub const SAMPLE_RATE: u32 = 48_000;
/// Ring capacity in stereo frames (power of two): 8192 frames = 170.7 ms.
pub const RING_FRAMES: usize = 8192;
const MASK: u32 = RING_FRAMES as u32 - 1;
/// Frames the mixer thread keeps queued: 4800 = 100 ms of output latency.
pub const TARGET_FRAMES: u32 = 4800;
/// Frames mixed per `AudioMixerProxy::mix` call (10 ms).
pub const MIX_CHUNK: usize = 480;
/// Frames per AI DMA block on the Wii (host.c): 256 frames = 1 KiB = 5.33 ms.
pub const DMA_FRAMES: u32 = 256;

pub const FLAG_MUTE: u32 = 1;
pub const FLAG_PAUSE: u32 = 2;
/// Output right sample first in each frame (see `fill`).
pub const FLAG_RIGHT_FIRST: u32 = 4;
const FLAG_CLEAR: u32 = 8;
const FLAG_ACTIVE: u32 = 16;

pub struct Ring {
    buf: [AtomicU32; RING_FRAMES],
    /// Frames written (producer only), wrapping.
    head: AtomicU32,
    /// Frames consumed (consumer only), wrapping.
    tail: AtomicU32,
    flags: AtomicU32,
    // statistics, each written by one side only
    pub underrun_events: AtomicU32,
    pub underrun_frames: AtomicU32,
    pub callbacks: AtomicU32,
    pub min_fill: AtomicU32,
}

impl Ring {
    pub const fn new() -> Self {
        Ring {
            buf: [const { AtomicU32::new(0) }; RING_FRAMES],
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            flags: AtomicU32::new(FLAG_RIGHT_FIRST),
            underrun_events: AtomicU32::new(0),
            underrun_frames: AtomicU32::new(0),
            callbacks: AtomicU32::new(0),
            min_fill: AtomicU32::new(u32::MAX),
        }
    }

    /// Queued frames (as seen by the producer).
    pub fn fill(&self) -> u32 {
        self.head.load(Relaxed).wrapping_sub(self.tail.load(Acquire))
    }

    /// Producer: append interleaved L,R samples; returns frames written (never blocks).
    pub fn push(&self, interleaved: &[i16]) -> usize {
        let head = self.head.load(Relaxed);
        let free = RING_FRAMES as u32 - head.wrapping_sub(self.tail.load(Acquire));
        let n = (interleaved.len() / 2).min(free as usize);
        for (i, f) in interleaved.chunks_exact(2).take(n).enumerate() {
            let v = ((f[0] as u16 as u32) << 16) | f[1] as u16 as u32;
            self.buf[(head.wrapping_add(i as u32) & MASK) as usize].store(v, Relaxed);
        }
        self.head.store(head.wrapping_add(n as u32), Release);
        n
    }

    pub fn set_flag(&self, f: u32, on: bool) {
        if on {
            self.flags.fetch_or(f, AcqRel);
        } else {
            self.flags.fetch_and(!f, AcqRel);
        }
    }
    pub fn flags(&self) -> u32 {
        self.flags.load(Acquire)
    }
    /// Ask the consumer to drop everything queued (takes effect at its next call).
    pub fn request_clear(&self) {
        self.set_flag(FLAG_CLEAR, true);
    }

    /// Consumer: write `frames` stereo frames of big-endian signed 16-bit PCM to
    /// `out` (4 bytes per frame). Interrupt-safe: no allocation, locks, calls,
    /// panics or floating point. Silence on underrun, mute or pause.
    ///
    /// # Safety
    /// `out` must be valid for `frames * 4` writable bytes; only one consumer.
    #[inline(never)]
    pub unsafe fn fill_raw(&self, out: *mut u8, frames: u32) -> u32 {
        let flags = self.flags.load(Acquire);
        let head = self.head.load(Acquire);
        let mut tail = self.tail.load(Relaxed);
        if flags & FLAG_CLEAR != 0 {
            tail = head;
            self.flags.fetch_and(!FLAG_CLEAR, AcqRel);
        }
        self.callbacks.store(self.callbacks.load(Relaxed).wrapping_add(1), Relaxed);
        let avail = head.wrapping_sub(tail);
        let n = if flags & FLAG_PAUSE != 0 { 0 } else if avail < frames { avail } else { frames };
        let mute = flags & FLAG_MUTE != 0;
        let swap = flags & FLAG_RIGHT_FIRST != 0;
        let mut i = 0;
        while i < frames {
            let mut v = 0u32;
            if i < n {
                // SAFETY: masked index is always < RING_FRAMES
                v = unsafe { self.buf.get_unchecked((tail.wrapping_add(i) & MASK) as usize) }.load(Relaxed);
                if mute {
                    v = 0;
                }
            }
            let (first, second) = if swap { (v as u16, (v >> 16) as u16) } else { ((v >> 16) as u16, v as u16) };
            // SAFETY: i < frames and the caller guarantees frames*4 bytes
            unsafe {
                let p = out.add((i * 4) as usize);
                *p = (first >> 8) as u8;
                *p.add(1) = first as u8;
                *p.add(2) = (second >> 8) as u8;
                *p.add(3) = second as u8;
            }
            i += 1;
        }
        if flags & (FLAG_ACTIVE | FLAG_PAUSE) == FLAG_ACTIVE {
            if avail < self.min_fill.load(Relaxed) {
                self.min_fill.store(avail, Relaxed);
            }
            if n < frames {
                self.underrun_events.store(self.underrun_events.load(Relaxed).wrapping_add(1), Relaxed);
                self.underrun_frames.store(self.underrun_frames.load(Relaxed).wrapping_add(frames - n), Relaxed);
            }
        }
        self.tail.store(tail.wrapping_add(n), Release);
        n
    }
}

pub static RING: Ring = Ring::new();

/// Called by host.c from the AI DMA interrupt for every DMA block.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wiiflash_audio_fill(out: *mut u8, frames: u32) {
    unsafe { RING.fill_raw(out, frames) };
}

// ------------------------------------------------------------------ Ruffle backend
/// Ruffle `AudioBackend`: all sound semantics are Ruffle's `AudioMixer`.
pub struct WiiAudioBackend {
    mixer: ObservedMixer,
}

/// Counts only; never read from the DMA interrupt. Delegation remains upstream.
pub static SOUND_EVENTS: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];
pub fn sound_events() -> [u32;8] { std::array::from_fn(|i|SOUND_EVENTS[i].load(Relaxed)) }
struct ObservedMixer { inner:AudioMixer }
impl std::ops::Deref for ObservedMixer {type Target=AudioMixer;fn deref(&self)->&AudioMixer{&self.inner}}
impl std::ops::DerefMut for ObservedMixer {fn deref_mut(&mut self)->&mut AudioMixer{&mut self.inner}}
impl ObservedMixer {
    fn register_sound(&mut self,sound:&swf::Sound)->Result<SoundHandle,RegisterError> {
        SOUND_EVENTS[0].fetch_add(1,Relaxed);self.inner.register_sound(sound)
    }
    // Mission 34: same count; the mixer references the payload in the retained SWF data instead of copying it.
    fn register_sound_from_body(&mut self,sound:&swf::Sound,body:&ruffle_core::tag_utils::SwfSlice)->Result<SoundHandle,RegisterError> {
        SOUND_EVENTS[0].fetch_add(1,Relaxed);self.inner.register_sound_from_body(sound,body)
    }
    fn start_sound(&mut self,sound:SoundHandle,settings:&swf::SoundInfo)->Result<SoundInstanceHandle,DecodeError> {
        SOUND_EVENTS[1].fetch_add(1,Relaxed);let r=self.inner.start_sound(sound,settings);
        if r.is_err(){SOUND_EVENTS[2].fetch_add(1,Relaxed);}r
    }
    fn start_stream(&mut self,data:ruffle_core::tag_utils::SwfSlice,info:&swf::SoundStreamHead)->Result<SoundInstanceHandle,DecodeError> {
        SOUND_EVENTS[7].fetch_add(1,Relaxed);self.inner.start_stream(data,info)
    }
    fn stop_sound(&mut self,sound:SoundInstanceHandle) {SOUND_EVENTS[3].fetch_add(1,Relaxed);self.inner.stop_sound(sound)}
    fn stop_all_sounds(&mut self) {SOUND_EVENTS[4].fetch_add(1,Relaxed);self.inner.stop_all_sounds()}
    fn set_sound_transform(&mut self,sound:SoundInstanceHandle,t:SoundTransform) {
        SOUND_EVENTS[5].fetch_add(1,Relaxed);
        if t.left_to_left==0.0 && t.left_to_right==0.0 && t.right_to_left==0.0 && t.right_to_right==0.0 {SOUND_EVENTS[6].fetch_add(1,Relaxed);}
        self.inner.set_sound_transform(sound,t)
    }
}

impl WiiAudioBackend {
    pub fn new() -> Self {
        for c in &SOUND_EVENTS {c.store(0,Relaxed);}
        WiiAudioBackend { mixer: ObservedMixer{inner:AudioMixer::new(2, SAMPLE_RATE)} }
    }
    pub fn proxy(&self) -> AudioMixerProxy {
        self.mixer.proxy()
    }
}

impl Default for WiiAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioBackend for WiiAudioBackend {
    impl_audio_mixer_backend!(mixer);
    fn play(&mut self) {
        RING.set_flag(FLAG_PAUSE, false);
    }
    fn pause(&mut self) {
        RING.set_flag(FLAG_PAUSE, true);
    }
}

// ------------------------------------------------------------------ producer
/// The current game's mixer (None between games).
pub(crate) static SLOT: Mutex<Option<AudioMixerProxy>> = Mutex::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

/// Mixer-thread statistics (written by the mixer thread only).
pub struct MixStats {
    pub frames_mixed: AtomicU32,
    pub mix_us: AtomicU32,
    pub worst_mix_us: AtomicU32,
    pub overrun_skips: AtomicU32,
    /// Mission 27: output samples beyond full scale, so saturated. Each one would have wrapped before Mission 27.
    pub clipped_samples: AtomicU32,
    /// Output samples that moved by `JUMP_LIMIT` or more from the previous one on their channel.
    pub jumps: AtomicU32,
    /// Largest absolute output sample.
    pub peak: AtomicU32,
    /// Longest time between two producer steps, microseconds. The queue covers 100 ms.
    pub worst_gap_us: AtomicU32,
    /// Last output frame, packed like the ring, for `jumps` across chunks.
    last_frame: AtomicU32,
}
/// A jump this large in one sample at 48 kHz is more than either side of full scale can make in ordinary audio.
pub const JUMP_LIMIT: i32 = 40_000;
pub static STATS: MixStats = MixStats {
    frames_mixed: AtomicU32::new(0),
    mix_us: AtomicU32::new(0),
    worst_mix_us: AtomicU32::new(0),
    overrun_skips: AtomicU32::new(0),
    clipped_samples: AtomicU32::new(0),
    jumps: AtomicU32::new(0),
    peak: AtomicU32::new(0),
    worst_gap_us: AtomicU32::new(0),
    last_frame: AtomicU32::new(0),
};

/// Mission 27: Ruffle's mix into `float`, then saturating conversion into `out` (interleaved stereo). The same rounding as
/// dasp's own f32 to i16 conversion, and Rust's float cast saturates. Mixer thread only: never call this from the interrupt.
pub fn mix_saturating(proxy: &AudioMixerProxy, float: &mut [f32], out: &mut [i16]) {
    let float = &mut float[..out.len()];
    proxy.mix_f32(float); // Mission 39: block mixer unless switched off (same samples)
    let (mut clipped, mut jumps, mut peak) = (0u32, 0u32, 0i32);
    let last = STATS.last_frame.load(Relaxed);
    let mut prev = [(last >> 16) as i16 as i32, last as u16 as i16 as i32];
    for (i, (f, o)) in float.iter().zip(out.iter_mut()).enumerate() {
        let v = *f * 32768.0;
        clipped += (v >= 32768.0 || v < -32768.0) as u32;
        let s = v as i16;
        *o = s;
        let s = s as i32;
        let c = i & 1;
        jumps += ((s - prev[c]).abs() >= JUMP_LIMIT) as u32;
        prev[c] = s;
        peak = peak.max(s.abs());
    }
    STATS.last_frame.store(((prev[0] as u16 as u32) << 16) | prev[1] as u16 as u32, Relaxed);
    STATS.clipped_samples.fetch_add(clipped, Relaxed);
    STATS.jumps.fetch_add(jumps, Relaxed);
    STATS.peak.fetch_max(peak as u32, Relaxed);
}

/// Begin playing a new game's audio. The ring is cleared of anything left over.
pub fn start_session(proxy: AudioMixerProxy) {
    let mut s = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    RING.request_clear();
    for a in [&STATS.frames_mixed, &STATS.mix_us, &STATS.worst_mix_us, &STATS.overrun_skips, &STATS.clipped_samples, &STATS.jumps, &STATS.peak, &STATS.worst_gap_us, &STATS.last_frame] {
        a.store(0, Relaxed);
    }
    for a in [&RING.underrun_events, &RING.underrun_frames] {
        a.store(0, Relaxed);
    }
    RING.min_fill.store(u32::MAX, Relaxed);
    ruffle_core::backend::audio::wiiflash_m39_voices::reset();
    ruffle_core::backend::audio::wiiflash_m40::reset();
    ruffle_core::backend::audio::wiiflash_m41::reset();
    RING.set_flag(FLAG_PAUSE, false);
    RING.set_flag(FLAG_ACTIVE, true);
    *s = Some(proxy);
}

/// Stop the current game's audio. When this returns no mix is in progress and
/// the mixer thread holds no reference to the game's sounds; queued frames are
/// dropped by the consumer at its next callback.
pub fn end_session() {
    let mut s = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    *s = None;
    RING.set_flag(FLAG_ACTIVE, false);
    RING.request_clear();
}

/// Mission 88: a game's audio session exists (between start_session and end_session).
pub fn session_active() -> bool {
    SLOT.lock().map(|s| s.is_some()).unwrap_or_else(|e| e.into_inner().is_some())
}

/// One producer step: top the ring up to `TARGET_FRAMES`. Returns frames mixed.
/// Mission 88: with no game session, SWFii's menu music (crate::music) uses the ring instead, under this same lock, so a
/// game start (start_session) can never interleave with a music write. A game session always has the ring to itself.
pub fn pump(scratch: &mut [i16; MIX_CHUNK * 2], float: &mut [f32; MIX_CHUNK * 2]) -> u32 {
    let s = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(proxy) = s.as_ref() else { return crate::music::pump_menu(&mut scratch[..]) };
    crate::music::release_if_open();
    if RING.flags() & FLAG_PAUSE != 0 {
        return 0;
    }
    let mut total = 0;
    while RING.fill() < TARGET_FRAMES {
        let want = ((TARGET_FRAMES - RING.fill()) as usize).min(MIX_CHUNK);
        let t = Instant::now();
        mix_saturating(proxy, &mut float[..], &mut scratch[..want * 2]);
        let us = t.elapsed().as_micros() as u32;
        STATS.mix_us.fetch_add(us, Relaxed);
        STATS.worst_mix_us.fetch_max(us, Relaxed);
        let n = RING.push(&scratch[..want * 2]);
        if n < want {
            STATS.overrun_skips.fetch_add(1, Relaxed);
        }
        STATS.frames_mixed.fetch_add(n as u32, Relaxed);
        total += n as u32;
    }
    total
}

/// Start the (single, session-long) mixer thread. `prio` is called first on
/// the new thread (the Wii raises its LWP priority above the Ruffle thread).
pub fn spawn_mixer_thread(prio: fn()) -> std::io::Result<std::thread::JoinHandle<()>> {
    RUNNING.store(true, Release);
    STOP.store(false, Release);
    // M138 I: 128 KiB (was 256): owner Wii exports 16-19 and every M138 Dolphin run used at most 13 KiB.
    std::thread::Builder::new().name("audio-mix".into()).stack_size(128 << 10).spawn(move || {
        let _memtag = ruffle_core::memtag::scope(ruffle_core::memtag::AUDIO_MIX);
        crate::m45::register_thread(1); // Mission 46: lets the out-of-memory screen name this thread
        prio();
        let mut scratch = Box::new([0i16; MIX_CHUNK * 2]);
        let mut float = Box::new([0f32; MIX_CHUNK * 2]);
        let mut last = Instant::now();
        while !STOP.load(Acquire) {
            let now = Instant::now();
            STATS.worst_gap_us.fetch_max(now.duration_since(last).as_micros() as u32, Relaxed);
            last = now;
            pump(&mut scratch, &mut float);
            std::thread::sleep(Duration::from_millis(4));
        }
        RUNNING.store(false, Release);
    })
}

/// Mission 121 (B1): the mixer thread is running (it ends after stop_mixer_thread, within one 4 ms pump).
pub fn mixer_running() -> bool {
    RUNNING.load(Acquire)
}

pub fn stop_mixer_thread() {
    STOP.store(true, Release);
}

/// Mission 39/40: requested and actually active mixer, voices playing (session average and largest, counted once per
/// mix call).
pub fn mixer_line() -> String {
    let (avg, max) = ruffle_core::backend::audio::wiiflash_m39_voices::get();
    let (req, act) = (requested_mode(), active_mode());
    let fpu = if act == MixerMode::Direct && ruffle_core::backend::audio::wiiflash_m41::fpu() { " [direct_fpu on]" } else { "" };
    format!("  mixer ACTIVE {}{} | requested {}{} | voices playing avg {:.1} max {} this session",
        act.describe(), fpu, req.key(), if req != act { " (MISMATCH)" } else { "" }, avg, max)
}

/// Mission 40: PCM cache counters (session totals since the game started, plus current size).
pub fn cache_line() -> String {
    let c = ruffle_core::backend::audio::wiiflash_m40::get();
    format!("  PCM cache (M40): starts {} | hits {} (decoders avoided) | misses {} | not cacheable {} | inserted {} | evicted {} | failed {} | stopped early {} | insert skipped {} | now {} KiB in {} sounds, peak {} KiB, budget {} KiB, recording {} KiB",
        c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[8], c[9] / 1024, c[11], c[10] / 1024, c[12] / 1024, c[13] / 1024)
}

/// Mission 40: time spent pulling resampled frames from voices in the block mixer, split by source (session totals).
/// Mission 41: per-voice mixing time (session totals): the mix arithmetic of voices on the M40 path (after their fill,
/// which `fill_line` reports) and direct voices (replay + resample + transform + mix together).
pub fn mix_line() -> String {
    use ruffle_core::backend::audio as ra;
    if !ra::wiiflash_m40::timing() {
        return "  Voice mix timer (M41): off (mixer_timing = no)".into();
    }
    let ((mu, mf), (du, df)) = ra::wiiflash_m41::get();
    let per = |us: u32, f: u32| if f > 0 { us as f64 * 1000.0 / f as f64 } else { 0.0 };
    format!("  Voice mix timer (M41): M40-path mix arithmetic {:.1} ms for {} output frames ({:.0} ns/frame) | direct voices (replay + resample + mix) {:.1} ms for {} ({:.0} ns/frame) | direct starts {}",
        mu as f64 / 1000.0, mf, per(mu, mf), du as f64 / 1000.0, df, per(du, df), ra::wiiflash_m41::DIRECT_STARTS.load(Relaxed))
}

pub fn fill_line() -> String {
    let ((du, df), (cu, cf)) = ruffle_core::backend::audio::wiiflash_m40::fill_get();
    let per = |us: u32, f: u32| if f > 0 { us as f64 * 1000.0 / f as f64 } else { 0.0 };
    if !ruffle_core::backend::audio::wiiflash_m40::timing() {
        return "  Voice fill timer (M40): off (mixer_timing = no)".into();
    }
    format!("  Voice fill timer (M40, decode/replay + resample): decoder-fed {:.1} ms for {} output frames ({:.0} ns/frame) | cache-fed {:.1} ms for {} ({:.0} ns/frame) | rest of the mixer = Mixer CPU time minus these",
        du as f64 / 1000.0, df, per(du, df), cu as f64 / 1000.0, cf, per(cu, cf))
}

/// Text for the diagnostics page.
pub fn report_lines(decoders: &str) -> Vec<String> {
    let f = RING.flags();
    let mixed = STATS.frames_mixed.load(Relaxed);
    let us = STATS.mix_us.load(Relaxed);
    let cpu = if mixed > 0 { us as f64 / (mixed as f64 / SAMPLE_RATE as f64 * 1e6) * 100.0 } else { 0.0 };
    let min_fill = RING.min_fill.load(Relaxed);
    vec![
        format!(
            "Audio: {} Hz stereo s16, queue {}/{} frames ({} ms, target {} ms), min {} | {}{}{}",
            SAMPLE_RATE,
            RING.fill(),
            RING_FRAMES,
            RING.fill() * 1000 / SAMPLE_RATE,
            TARGET_FRAMES * 1000 / SAMPLE_RATE,
            if min_fill == u32::MAX { "-".to_string() } else { min_fill.to_string() },
            if f & FLAG_MUTE != 0 { "MUTED " } else { "" },
            if f & FLAG_PAUSE != 0 { "PAUSED " } else { "" },
            if f & FLAG_RIGHT_FIRST != 0 { "order R,L" } else { "order L,R" },
        ),
        format!("  sounds reg/start/fail/stop/all/xf/zero/stream {:?}",sound_events()),
        mixer_line(),
        cache_line(),
        fill_line(),
        mix_line(),
        format!(
            "  mixed {:.1} s, mix CPU {:.1}% (worst call {} us), underruns {} ({} frames), DMA callbacks {} | {}",
            mixed as f64 / SAMPLE_RATE as f64,
            cpu,
            STATS.worst_mix_us.load(Relaxed),
            RING.underrun_events.load(Relaxed),
            RING.underrun_frames.load(Relaxed),
            RING.callbacks.load(Relaxed),
            decoders
        ),
        format!(
            "  clipped samples {}, jumps {}, peak {}, overrun skips {}, worst mixer gap {} us",
            STATS.clipped_samples.load(Relaxed),
            STATS.jumps.load(Relaxed),
            STATS.peak.load(Relaxed),
            STATS.overrun_skips.load(Relaxed),
            STATS.worst_gap_us.load(Relaxed),
        ),
    ]
}

/// Mission 27, Wii: [DMA interrupts, late, late enough that a block played twice, worst gap in timebase ticks]. See host.c.
pub fn dma_stats() -> [u32; 4] {
    #[cfg(target_os = "rvl-ios")]
    unsafe {
        unsafe extern "C" { fn wiiflash_host_audio_stats(out: *mut u32); }
        let mut o = [0u32; 4];
        wiiflash_host_audio_stats(o.as_mut_ptr());
        o
    }
    #[cfg(not(target_os = "rvl-ios"))]
    { [0; 4] }
}
/// Timebase ticks per microsecond on the Wii (TB_TIMER_CLOCK 60750 kHz).
pub const DMA_TICKS_PER_US: f64 = 60.75;

pub const DECODERS: &str = "decoders: PCM, ADPCM, MP3, Nellymoser, AAC (Ruffle)";

// ------------------------------------------------------------------ settings
/// `sd:/wiiflash/audio.txt` (optional), lines `key = value`, '#' comments:
///   enabled = yes|no          (default yes; read when WiiFlash starts)
///   muted = yes|no            (default no; MINUS in the HOME menu toggles it; read when WiiFlash starts)
///   channel_order = RL|LR     (default RL; 2 in the HOME menu toggles it; read when WiiFlash starts)
///   mixer = cached|fast|original  (Mission 40; default cached = M39 block mixer + M40 decoded-PCM cache,
///                              fast = M39 block mixer without cache, original = Mission 37 per-frame mixer;
///                              read when WiiFlash starts AND again at every game launch)
///   pcm_cache_kib = 64..8192  (Mission 40; default 2048; read at every game launch)
///   mixer_timing = yes|no     (Mission 40; default yes; decoder vs cache fill timer in the recorder report)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioConfig {
    pub enabled: bool,
    pub muted: bool,
    pub right_first: bool,
    pub mixer: MixerMode,
    pub cache_kib: u32,
    pub timing: bool,
    /// Mission 41: `direct_fpu = yes` makes direct mixing convert without leaving the FPU (Wii experiment; same sound).
    pub direct_fpu: bool,
}

/// Mission 40: which mixer runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MixerMode {
    /// Mission 37 per-frame mixer, no cache.
    Original,
    /// Mission 39 block mixer, no cache.
    Fast,
    /// Mission 39 block mixer + Mission 40 decoded-PCM cache.
    Cached,
    /// Mission 41 (default): as Cached, and cache hits without envelope are mixed directly (replay + resample + mix in
    /// one loop, same arithmetic).
    Direct,
}

impl MixerMode {
    pub fn key(self) -> &'static str {
        match self {
            MixerMode::Original => "original",
            MixerMode::Fast => "fast",
            MixerMode::Cached => "cached",
            MixerMode::Direct => "direct",
        }
    }
    pub fn describe(self) -> &'static str {
        match self {
            MixerMode::Original => "original (M37 per-frame mixer, no cache)",
            MixerMode::Fast => "fast (M39 block mixer, no cache)",
            MixerMode::Cached => "cached (M39 block mixer + M40 PCM cache)",
            MixerMode::Direct => "direct (M39 block mixer + M40 PCM cache + M41 direct mixing)",
        }
    }
}

pub const DEFAULT_CACHE_KIB: u32 = 2048;

impl Default for AudioConfig {
    fn default() -> Self {
        AudioConfig { enabled: true, muted: false, right_first: true, mixer: MixerMode::Direct, cache_kib: DEFAULT_CACHE_KIB, timing: true, direct_fpu: false }
    }
}

/// Mission 40: text of audio.txt from its bytes. UTF-8 with or without BOM, UTF-16 (Windows Notepad "Unicode") with BOM
/// or detected by its zero bytes; anything else is read with invalid bytes replaced. Returns (text, encoding note).
pub fn decode_config_text(b: &[u8]) -> (String, &'static str) {
    fn utf16(b: &[u8], le: bool) -> String {
        let units = b.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) });
        char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect()
    }
    if let Some(r) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return (String::from_utf8_lossy(r).into_owned(), "UTF-8 with BOM");
    }
    if let Some(r) = b.strip_prefix(&[0xFF, 0xFE]) {
        return (utf16(r, true), "UTF-16 LE");
    }
    if let Some(r) = b.strip_prefix(&[0xFE, 0xFF]) {
        return (utf16(r, false), "UTF-16 BE");
    }
    if b.len() >= 4 && b.len() % 2 == 0 {
        let (even0, odd0) = (b.iter().step_by(2).filter(|&&x| x == 0).count(), b.iter().skip(1).step_by(2).filter(|&&x| x == 0).count());
        if odd0 * 2 > b.len() / 2 && even0 == 0 {
            return (utf16(b, true), "UTF-16 LE (no BOM)");
        }
        if even0 * 2 > b.len() / 2 && odd0 == 0 {
            return (utf16(b, false), "UTF-16 BE (no BOM)");
        }
    }
    match std::str::from_utf8(b) {
        Ok(s) => (s.to_string(), "UTF-8"),
        Err(_) => (String::from_utf8_lossy(b).into_owned(), "not UTF-8 (unknown characters replaced)"),
    }
}

/// Mission 40: result of looking for audio.txt.
#[derive(Clone, Debug, Default)]
pub struct LoadedConfig {
    pub cfg: AudioConfig,
    /// The file that was read, if any.
    pub path: Option<String>,
    pub encoding: &'static str,
    pub warnings: Vec<String>,
    /// Paths tried, in order.
    pub tried: Vec<String>,
    /// Other files whose name starts with "audio" next to the first path (helps spot audio.txt.example edits etc.).
    pub nearby: Vec<String>,
}

/// Mission 40: reads the first existing file of `candidates` (sd:/wiiflash/audio.txt, then audio.txt.txt, the name Windows
/// gives a new text file called "audio.txt" when extensions are hidden).
pub fn load_config(candidates: &[&str]) -> LoadedConfig {
    let mut lc = LoadedConfig::default();
    for p in candidates {
        lc.tried.push(p.to_string());
        if let Ok(b) = std::fs::read(p) {
            let (text, enc) = decode_config_text(&b);
            lc.warnings = lc.cfg.apply(&text);
            lc.path = Some(p.to_string());
            lc.encoding = enc;
            break;
        }
    }
    if let Some(first) = candidates.first() {
        let p = std::path::Path::new(first);
        if let (Some(dir), Some(own)) = (p.parent(), p.file_name()) {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for e in rd.flatten().take(256) {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if n.to_ascii_lowercase().starts_with("audio") && Some(n.as_str()) != own.to_str() {
                        lc.nearby.push(n);
                    }
                }
            }
        }
    }
    lc.nearby.sort();
    lc
}

/// Mission 40: puts the mixer mode and cache settings into Ruffle's switches. Safe when no game is playing (at startup
/// and at game launch, before the player is built).
pub fn apply_mixer(cfg: &AudioConfig) {
    use ruffle_core::backend::audio as ra;
    ra::wiiflash_set_m39_block_mix(cfg.mixer != MixerMode::Original);
    ra::wiiflash_m40::set_cache(matches!(cfg.mixer, MixerMode::Cached | MixerMode::Direct), cfg.cache_kib.clamp(64, 8192) * 1024);
    ra::wiiflash_m41::set_direct(cfg.mixer == MixerMode::Direct);
    ra::wiiflash_m41::set_fpu(cfg.direct_fpu);
    ra::wiiflash_m40::set_timing(cfg.timing);
    REQUESTED_MODE.store(cfg.mixer as u32, Relaxed);
}

/// Mission 40: the mixer that is actually running, from Ruffle's switches (not from the settings).
pub fn active_mode() -> MixerMode {
    use ruffle_core::backend::audio as ra;
    match (ra::wiiflash_m39_block_mix(), ra::wiiflash_m40::cache_on(), ra::wiiflash_m41::direct()) {
        (false, _, _) => MixerMode::Original,
        (true, false, _) => MixerMode::Fast,
        (true, true, false) => MixerMode::Cached,
        (true, true, true) => MixerMode::Direct,
    }
}

static REQUESTED_MODE: AtomicU32 = AtomicU32::new(MixerMode::Direct as u32);
pub(crate) static CONFIG_STATUS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn requested_mode() -> MixerMode {
    match REQUESTED_MODE.load(Relaxed) {
        0 => MixerMode::Original,
        1 => MixerMode::Fast,
        2 => MixerMode::Cached,
        _ => MixerMode::Direct,
    }
}

/// Mission 40: remembers what was found, for the diagnostics page and the recorder report.
pub fn set_config_status(lc: &LoadedConfig, when: &str) {
    let mut v = Vec::new();
    match &lc.path {
        Some(p) => v.push(format!("  audio.txt: read {p} {when} ({}), {} warning(s)", lc.encoding, lc.warnings.len())),
        None => v.push(format!("  audio.txt: NOT FOUND {when} (looked for {}); defaults used", lc.tried.join(", "))),
    }
    for w in lc.warnings.iter().take(4) {
        v.push(format!("  audio.txt warning: {w}"));
    }
    v.push(format!("  audio.txt requested: mixer {} | pcm_cache_kib {} | mixer_timing {} | direct_fpu {}", lc.cfg.mixer.key(), lc.cfg.cache_kib, if lc.cfg.timing { "yes" } else { "no" }, if lc.cfg.direct_fpu { "yes" } else { "no" }));
    if !lc.nearby.is_empty() {
        v.push(format!("  other audio* files there (not read): {}", lc.nearby.join(", ")));
    }
    if let Ok(mut s) = CONFIG_STATUS.lock() {
        *s = v;
    }
}

pub fn config_lines() -> Vec<String> {
    CONFIG_STATUS.lock().map(|s| s.clone()).unwrap_or_default()
}

impl AudioConfig {
    pub fn apply(&mut self, text: &str) -> Vec<String> {
        let mut warn = Vec::new();
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        for (no, line) in text.lines().enumerate() {
            let line = line.trim_start_matches('\u{feff}');
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                warn.push(format!("audio.txt line {}: expected key = value", no + 1));
                continue;
            };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
            let yes = matches!(v.as_str(), "yes" | "on" | "true" | "1");
            let no_ = matches!(v.as_str(), "no" | "off" | "false" | "0");
            match k.as_str() {
                "enabled" if yes || no_ => self.enabled = yes,
                "muted" if yes || no_ => self.muted = yes,
                "channel_order" if v == "rl" || v == "lr" => self.right_first = v == "rl",
                "mixer" if v == "fast" => self.mixer = MixerMode::Fast,
                "mixer" if v == "original" => self.mixer = MixerMode::Original,
                "mixer" if v == "cached" || v == "cache" => self.mixer = MixerMode::Cached,
                "mixer" if v == "direct" => self.mixer = MixerMode::Direct,
                "pcm_cache_kib" if v.parse::<u32>().is_ok_and(|n| (64..=8192).contains(&n)) => self.cache_kib = v.parse().unwrap(),
                "mixer_timing" if yes || no_ => self.timing = yes,
                "direct_fpu" if yes || no_ => self.direct_fpu = yes,
                _ => warn.push(format!("audio.txt line {}: unknown setting \"{line}\"", no + 1)),
            }
        }
        warn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observed_audio_matches_upstream_mixer_for_loop_pan_mute_and_stop() {
        let data:Vec<u8>=(0..512).flat_map(|_|[10000i16.to_le_bytes(),(-5000i16).to_le_bytes()].concat()).collect();
        let sound=swf::Sound{id:1,format:swf::SoundFormat{compression:swf::AudioCompression::Uncompressed,sample_rate:48000,is_stereo:true,is_16_bit:true},num_samples:512,data:&data};
        let settings=swf::SoundInfo{event:swf::SoundEvent::Event,in_sample:None,out_sample:None,num_loops:8,envelope:None};
        let mut observed=WiiAudioBackend::new();let mut reference=AudioMixer::new(2,SAMPLE_RATE);
        let a=observed.register_sound(&sound).unwrap();let b=reference.register_sound(&sound).unwrap();
        let a=observed.start_sound(a,&settings).unwrap();let b=reference.start_sound(b,&settings).unwrap();
        let pa=observed.proxy();let pb=reference.proxy();
        for (index,transform) in [SoundTransform{left_to_left:1.,left_to_right:0.,right_to_left:0.,right_to_right:1.},SoundTransform{left_to_left:0.5,left_to_right:0.,right_to_left:0.25,right_to_right:0.},SoundTransform{left_to_left:0.,left_to_right:0.,right_to_left:0.,right_to_right:0.}].into_iter().enumerate() {
            observed.set_sound_transform(a,transform.clone());reference.set_sound_transform(b,transform);
            let mut x=[0i16;1536];let mut y=[0i16;1536];pa.mix(&mut x);pb.mix(&mut y);assert_eq!(x,y);
            if index==0 {assert!(x[1024..].iter().any(|v|*v!=0));} // crosses original 512-frame sample boundary
            if index==2 {assert!(x.iter().all(|v|*v==0));}
        }
        observed.stop_sound(a);reference.stop_sound(b);
        let mut x=[1i16;256];let mut y=[1i16;256];pa.mix(&mut x);pb.mix(&mut y);assert_eq!(x,y);assert!(x.iter().all(|v|*v==0));
    }

    fn tone(amp: i16, n: usize) -> Vec<u8> {
        (0..n).flat_map(|_| [amp.to_le_bytes(), amp.to_le_bytes()].concat()).collect()
    }

    /// Mission 27: two loud sounds together must saturate. Before the fix these frames wrapped to the opposite sign.
    #[test]
    fn overlapping_loud_sounds_saturate_and_never_wrap() {
        for (a, b, want) in [(30000i16, 30000i16, 32767i16), (-30000, -30000, -32768), (30000, -30000, 0), (20000, 10000, 30000)] {
            let (da, db) = (tone(a, 512), tone(b, 512));
            let s = |id, data| swf::Sound { id, format: swf::SoundFormat { compression: swf::AudioCompression::Uncompressed, sample_rate: 48000, is_stereo: true, is_16_bit: true }, num_samples: 512, data };
            let settings = swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: None };
            let mut m = WiiAudioBackend::new();
            let (h1, h2) = (m.register_sound(&s(1, &da)).unwrap(), m.register_sound(&s(2, &db)).unwrap());
            m.start_sound(h1, &settings).unwrap();
            m.start_sound(h2, &settings).unwrap();
            let (mut f, mut o) = ([0f32; 200], [0i16; 200]);
            mix_saturating(&m.proxy(), &mut f, &mut o);
            assert!(o.iter().all(|&x| (x as i32 - want as i32).abs() <= 1), "{a} + {b}: {:?}", &o[..4]);
        }
    }

    /// Without overflow the result is exactly what the i16 path gives, and chunk size does not matter.
    #[test]
    fn saturating_mix_equals_i16_mix_without_overflow_any_chunks() {
        let data: Vec<u8> = (0..4096i32).flat_map(|i| [((i * 37 % 20000) as i16 - 10000).to_le_bytes(), ((i * 91 % 16000) as i16 - 8000).to_le_bytes()].concat()).collect();
        let sound = swf::Sound { id: 1, format: swf::SoundFormat { compression: swf::AudioCompression::Uncompressed, sample_rate: 44100, is_stereo: true, is_16_bit: true }, num_samples: 4096, data: &data };
        let settings = swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: None };
        let play = |m: &mut AudioMixer| { let h = m.register_sound(&sound).unwrap(); m.start_sound(h, &settings).unwrap(); m.proxy() };
        let (mut m0, mut m1, mut m2) = (AudioMixer::new(2, SAMPLE_RATE), AudioMixer::new(2, SAMPLE_RATE), AudioMixer::new(2, SAMPLE_RATE));
        let (p0, p1, p2) = (play(&mut m0), play(&mut m1), play(&mut m2));
        let (mut r, mut a, mut b, mut f) = (vec![0i16; 7680], vec![0i16; 7680], vec![0i16; 7680], vec![0f32; 7680]);
        p0.mix::<i16>(&mut r);
        mix_saturating(&p1, &mut f, &mut a);
        for c in b.chunks_mut(960) { mix_saturating(&p2, &mut f, c); }
        assert!(r.iter().any(|&x| x != 0));
        assert_eq!(r, a);
        assert_eq!(a, b);
    }

    fn frames(r: &Ring, n: u32) -> Vec<(i16, i16)> {
        let mut b = vec![0u8; n as usize * 4];
        let _ = unsafe { r.fill_raw(b.as_mut_ptr(), n) };
        b.chunks_exact(4)
            .map(|c| (i16::from_be_bytes([c[0], c[1]]), i16::from_be_bytes([c[2], c[3]])))
            .collect()
    }

    #[test]
    fn ring_order_wrap_underrun_clear() {
        let r = Ring::new();
        r.set_flag(FLAG_RIGHT_FIRST, false);
        r.set_flag(FLAG_ACTIVE, true);
        // wrap around several times with a running sequence
        let mut next = 0i16;
        let mut expect = 0i16;
        for _ in 0..50 {
            let chunk: Vec<i16> = (0..700).flat_map(|i| [next.wrapping_add(i), -next.wrapping_add(i)]).collect();
            assert_eq!(r.push(&chunk), 700);
            next = next.wrapping_add(700);
            for (l, rr) in frames(&r, 700) {
                assert_eq!((l, rr), (expect, -expect));
                expect = expect.wrapping_add(1);
            }
        }
        assert_eq!(r.underrun_events.load(Relaxed), 0);
        // underrun: 10 queued, 256 requested -> 10 real frames then silence
        r.push(&[5i16; 20]);
        let f = frames(&r, 256);
        assert!(f[..10].iter().all(|&x| x == (5, 5)) && f[10..].iter().all(|&x| x == (0, 0)));
        assert_eq!(r.underrun_events.load(Relaxed), 1);
        assert_eq!(r.underrun_frames.load(Relaxed), 246);
        // bounded: never more than capacity
        let big = vec![1i16; RING_FRAMES * 4];
        assert_eq!(r.push(&big), RING_FRAMES);
        assert_eq!(r.push(&big), 0);
        // clear drops queued frames
        r.request_clear();
        assert!(frames(&r, 16).iter().all(|&x| x == (0, 0)));
        assert_eq!(r.fill(), 0);
        // channel order flag: right sample first
        r.set_flag(FLAG_RIGHT_FIRST, true);
        r.push(&[100, -200]);
        assert_eq!(frames(&r, 1)[0], (-200, 100));
        // pause outputs silence without consuming
        r.set_flag(FLAG_PAUSE, true);
        r.push(&[7, 8]);
        assert_eq!(frames(&r, 1)[0], (0, 0));
        assert_eq!(r.fill(), 1);
        r.set_flag(FLAG_PAUSE, false);
        assert_eq!(frames(&r, 1)[0], (8, 7));
    }

    #[test]
    fn parse_audio_config() {
        let mut c = AudioConfig::default();
        let w = c.apply("# comment\nenabled = no\nchannel_order = LR\nmuted=yes\nbogus = 1\n");
        assert_eq!(c, AudioConfig { enabled: false, muted: true, right_first: false, ..AudioConfig::default() });
        assert_eq!(w.len(), 1);
        let mut d = AudioConfig::default();
        assert_eq!(d.mixer, MixerMode::Direct);
        assert!(d.apply("mixer = direct\n").is_empty());
        assert_eq!(d.mixer, MixerMode::Direct);
        assert!(d.apply("mixer = cached\n").is_empty());
        assert_eq!(d.mixer, MixerMode::Cached);
        assert!(d.apply("mixer = original\n").is_empty());
        assert!(d.mixer == MixerMode::Original && d.enabled);
        assert!(d.apply("Mixer = FAST\n").is_empty());
        assert_eq!(d.mixer, MixerMode::Fast);
        assert_eq!(d.apply("mixer = turbo\n").len(), 1);
        assert_eq!(d.mixer, MixerMode::Fast);
        assert!(d.apply("mixer=cached\npcm_cache_kib = 512\nmixer_timing = no\n").is_empty());
        assert!(d.mixer == MixerMode::Cached && d.cache_kib == 512 && !d.timing);
        assert!(!d.direct_fpu && d.apply("direct_fpu = yes\n").is_empty() && d.direct_fpu);
        assert_eq!(d.apply("pcm_cache_kib = 99999\n").len(), 1);
        assert_eq!(d.cache_kib, 512);
    }

    /// Mission 40: the user's audio.txt must select the mixer whatever editor wrote it.
    #[test]
    fn audio_txt_encodings_line_endings_and_bom() {
        let want = |text_bytes: Vec<u8>| {
            let (t, _) = decode_config_text(&text_bytes);
            let mut c = AudioConfig::default();
            let w = c.apply(&t);
            assert!(w.is_empty(), "{w:?} from {text_bytes:?}");
            assert!(c.enabled && c.mixer == MixerMode::Original, "{c:?}");
        };
        let s = "enabled = yes\nmixer = original\n";
        want(s.as_bytes().to_vec());
        want(s.replace('\n', "\r\n").into_bytes());
        want(s.replace('\n', "\r").into_bytes());
        want([&[0xEF, 0xBB, 0xBF][..], s.as_bytes()].concat());
        let le: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        want([&[0xFF, 0xFE][..], &le].concat());
        want(le.clone());
        let be: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
        want([&[0xFE, 0xFF][..], &be].concat());
        want(b"  enabled=yes  \n\tmixer =   ORIGINAL   # comment\n".to_vec());
        // Latin-1 byte in a comment: still read.
        want(b"# r\xe9glage\nmixer = original\n".to_vec());
    }

    #[test]
    fn audio_txt_discovery_fallback_and_nearby_files() {
        let dir = std::env::temp_dir().join(format!("wiiflash-m40-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let main = dir.join("audio.txt");
        let alt = dir.join("audio.txt.txt");
        let example = dir.join("audio.txt.example");
        let _ = std::fs::remove_file(&main);
        let _ = std::fs::remove_file(&alt);
        std::fs::write(&example, "mixer = original\n").unwrap();
        let c = [main.to_str().unwrap(), alt.to_str().unwrap()];
        let lc = load_config(&c);
        assert!(lc.path.is_none() && lc.cfg.mixer == MixerMode::Direct);
        assert_eq!(lc.nearby, vec!["audio.txt.example".to_string()]);
        std::fs::write(&alt, "mixer = fast\n").unwrap();
        let lc = load_config(&c);
        assert_eq!(lc.path.as_deref(), Some(c[1]));
        assert_eq!(lc.cfg.mixer, MixerMode::Fast);
        std::fs::write(&main, "\u{feff}mixer = original\r\n").unwrap();
        let lc = load_config(&c);
        assert_eq!(lc.path.as_deref(), Some(c[0]));
        assert_eq!(lc.cfg.mixer, MixerMode::Original);
        assert!(lc.warnings.is_empty());
        for f in [&main, &alt, &example] {
            std::fs::remove_file(f).unwrap();
        }
        std::fs::remove_dir(&dir).unwrap();
    }

    /// Mission 40: the settings reach Ruffle's switches and the report shows what is actually active. The global
    /// switches are shared with other tests, so they are restored to the defaults at the end.
    #[test]
    fn mixer_mode_reaches_ruffle_and_report() {
        for m in [MixerMode::Original, MixerMode::Fast, MixerMode::Cached, MixerMode::Direct] {
            let cfg = AudioConfig { mixer: m, ..AudioConfig::default() };
            apply_mixer(&cfg);
            assert_eq!(active_mode(), m);
            assert!(mixer_line().contains(m.describe()), "{}", mixer_line());
            assert!(!mixer_line().contains("MISMATCH"));
        }
        assert_eq!(ruffle_core::backend::audio::wiiflash_m40::budget(), DEFAULT_CACHE_KIB * 1024);
        apply_mixer(&AudioConfig::default());
    }

    /// Mission 40: cached replay is bit-identical to decoding, for every source stream kind (simple, loops, in/out,
    /// envelope), across uneven mix calls, with positions, peaks and sample history; and cache hits really happen.
    #[test]
    fn pcm_cache_replay_is_identical() {
        use ruffle_core::backend::audio::SoundTransform;
        let tone = |seed: i32, n: usize, st: bool| -> Vec<u8> {
            (0..n).flat_map(|k| { let v = (((k as i32 * (37 + seed)) % 4000) - 2000) as i16 * 7; if st { [v.to_le_bytes(), (v / 3).to_le_bytes()].concat() } else { v.to_le_bytes().to_vec() } }).collect()
        };
        let datas = [(tone(1, 3000, false), false, 22050u16), (tone(2, 1700, true), true, 44100), (tone(3, 900, false), false, 11025)];
        let env = |pts: &[(u32, f32, f32)]| Some(pts.iter().map(|&(s, l, r)| swf::SoundEnvelopePoint { sample: s, left_volume: l, right_volume: r }).collect::<Vec<_>>());
        let settings = [
            swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: None },
            swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 3, envelope: None },
            swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: Some(400), out_sample: Some(2500), num_loops: 2, envelope: None },
            swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: env(&[(0, 0.0, 1.0), (3000, 1.0, 0.3)]) },
            swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 0, envelope: None },
        ];
        // Mission 41: mode 0 = no cache, 1 = cache (M40 path), 2 = cache + direct mixing.
        let run = |mode: u8| -> (Vec<u32>, [u32; 14]) {
            let mut m = AudioMixer::new(2, SAMPLE_RATE);
            m.wiiflash_m40_set_local(Some(mode > 0), true);
            m.wiiflash_m41_set_local(Some(mode == 2));
            let hs: Vec<_> = datas.iter().map(|(d, st, r)| m.register_sound(&swf::Sound { id: 1, format: swf::SoundFormat { compression: swf::AudioCompression::Uncompressed, sample_rate: *r, is_stereo: *st, is_16_bit: true }, num_samples: (d.len() / if *st { 4 } else { 2 }) as u32, data: d }).unwrap()).collect();
            let p = m.proxy();
            let before = ruffle_core::backend::audio::wiiflash_m40::get();
            let mut out = Vec::new();
            let mut live = Vec::new();
            let sizes = [480usize, 37, 1, 2049, 256, 1023];
            for step in 0..600usize {
                if step % 5 == 0 {
                    let k = step / 5;
                    if let Ok(i) = m.start_sound(hs[k % hs.len()], &settings[k % settings.len()]) {
                        if k % 4 == 1 {
                            m.set_sound_transform(i, SoundTransform { left_to_left: 0.5, left_to_right: 0.25, right_to_left: 0.3, right_to_right: 0.7 });
                        }
                        live.push(i);
                    }
                }
                if step % 17 == 3 && live.len() > 3 {
                    m.stop_sound(live.remove(1));
                }
                let mut b = vec![0f32; sizes[step % sizes.len()] * 2];
                p.mix_f32(&mut b);
                out.extend(b.iter().map(|v| v.to_bits()));
                for &i in &live {
                    if let Some(pos) = m.get_sound_position(i) { out.push((pos as f32).to_bits()); } else { out.push(7); }
                    if let Some(pk) = m.get_sound_peak(i) { out.extend(pk.iter().map(|v| v.to_bits())); }
                }
                out.extend(m.get_sample_history().concat().iter().map(|v| v.to_bits()));
            }
            let after = ruffle_core::backend::audio::wiiflash_m40::get();
            let mut d = [0u32; 14];
            for i in 0..14 { d[i] = after[i].wrapping_sub(before[i]); }
            (out, d)
        };
        let (plain, _) = run(0);
        let (cached, d) = run(1);
        assert!(plain == cached, "cached output differs");
        // Counters are global and other tests run in parallel, so only lower bounds are checked.
        assert!(d[1] >= 50 && d[4] >= 5, "hits {} inserts {}", d[1], d[4]);
        let s0 = ruffle_core::backend::audio::wiiflash_m41::DIRECT_STARTS.load(Relaxed);
        let (direct, d) = run(2);
        let s1 = ruffle_core::backend::audio::wiiflash_m41::DIRECT_STARTS.load(Relaxed);
        assert!(plain == direct, "direct output differs");
        ruffle_core::backend::audio::wiiflash_m41::set_fpu(true);
        let (direct_fpu, _) = run(2);
        ruffle_core::backend::audio::wiiflash_m41::set_fpu(false);
        assert!(plain == direct_fpu, "direct (FPU conversions) output differs");
        assert!(d[1] >= 50 && s1.wrapping_sub(s0) >= 20, "hits {} direct starts {}", d[1], s1.wrapping_sub(s0));
    }

    /// Mission 93: a burst of one short sound (a new voice every mix call while the earlier ones still play, like coins):
    /// output with the early decode equals the output without any cache and with the M40 cache alone, and the early
    /// decode really happened.
    #[test]
    fn m93_burst_predecode_is_identical() {
        use ruffle_core::backend::audio::wiiflash_m93_audio as m93;
        let tone: Vec<u8> = (0..2600i32).flat_map(|k| ((((k * 53) % 3000) - 1500) as i16 * 9).to_le_bytes()).collect();
        let settings = [
            swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: None },
            swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: Some(100), out_sample: Some(2000), num_loops: 2, envelope: None },
        ];
        // mode 0 = no cache, 1 = M40 cache without the early decode, 2 = M40 cache with it (the global default)
        let run = |mode: u8, si: usize| -> Vec<u32> {
            let mut m = AudioMixer::new(2, SAMPLE_RATE);
            m.wiiflash_m40_set_local(Some(mode > 0), true);
            let h = m.register_sound(&swf::Sound { id: 1, format: swf::SoundFormat { compression: swf::AudioCompression::Uncompressed, sample_rate: 22050, is_stereo: false, is_16_bit: true }, num_samples: 2600, data: &tone }).unwrap();
            let p = m.proxy();
            let mut out = Vec::new();
            let mut live = Vec::new();
            for step in 0..90usize {
                if step < 40 {
                    if let Ok(i) = m.start_sound(h, &settings[si]) {
                        live.push(i);
                    }
                }
                let mut b = vec![0f32; [300usize, 129, 512][step % 3] * 2];
                p.mix_f32(&mut b);
                out.extend(b.iter().map(|v| v.to_bits()));
                for &i in &live {
                    out.push(m.get_sound_position(i).map(|v| (v as f32).to_bits()).unwrap_or(7));
                }
            }
            out
        };
        for si in 0..settings.len() {
            m93::set(false);
            let m40_only = run(1, si);
            m93::set(true);
            let before = m93::snapshot()[0];
            let early = run(2, si);
            let done = m93::snapshot()[0].wrapping_sub(before);
            let plain = run(0, si);
            assert!(plain == m40_only, "settings {si}: M40 cache output differs");
            assert!(plain == early, "settings {si}: early-decode output differs");
            assert!(done >= 1, "settings {si}: no early decode happened");
        }
    }

    /// Mission 41: the FPU-only i16 conversions of direct mixing equal Rust's `as i16` (millions of values incl. every
    /// edge case; all i16 wrapping sums).
    #[test]
    fn direct_mixing_conversions_match_as_casts() {
        assert_eq!(ruffle_core::backend::audio::wiiflash_m41::selfcheck(), 0);
    }

    #[test]
    fn ring_threaded_spsc() {
        // Producer and consumer on different threads; consumer at DMA cadence.
        static R: Ring = Ring::new();
        R.set_flag(FLAG_RIGHT_FIRST, false);
        let total = 48_000u32;
        let prod = std::thread::spawn(move || {
            let mut i = 0u32;
            while i < total {
                let n = 300.min(total - i);
                let chunk: Vec<i16> = (i..i + n).flat_map(|k| [k as i16, (k >> 3) as i16]).collect();
                let mut off = 0;
                while off < n as usize {
                    off += R.push(&chunk[off * 2..]);
                    std::thread::yield_now();
                }
                i += n;
            }
        });
        let mut got = 0u32;
        let mut b = vec![0u8; 256 * 4];
        while got < total {
            let n = unsafe { R.fill_raw(b.as_mut_ptr(), 256) };
            for c in b.chunks_exact(4).take(n as usize) {
                let l = i16::from_be_bytes([c[0], c[1]]);
                let r = i16::from_be_bytes([c[2], c[3]]);
                assert_eq!((l, r), (got as i16, (got >> 3) as i16), "frame {got}");
                got += 1;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        prod.join().unwrap();
    }
}
