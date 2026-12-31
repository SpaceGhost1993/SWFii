use super::decoders::{
    self, AdpcmDecoder, Decoder, G711ALawDecoder, G711MuLawDecoder, PcmDecoder, SeekableDecoder,
};
use super::{SoundHandle, SoundInstanceHandle, SoundStreamInfo, SoundTransform};
use crate::backend::audio::{DecodeError, RegisterError};
use crate::tag_utils::SwfSlice;
use ruffle_common::buffer::Substream;
use ruffle_common::duration::FloatDuration;
use slotmap::SlotMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex, RwLock};
use swf::AudioCompression;

/// Holds the last 2048 output audio frames. Frames can be written to it one by
/// one, and the last completely filled 1024-wide window can be read from it.
struct CircBuf {
    pub samples: [[f32; 2]; 2048],
    pub pos: usize,
}

impl CircBuf {
    /// Creates an empty circular buffer.
    pub fn new() -> Self {
        Self {
            samples: [[0.0; 2]; 2048],
            pos: 0,
        }
    }

    /// Writes a value into the buffer, pushing the write position forward.
    pub fn push(&mut self, sample: [f32; 2]) {
        self.samples[self.pos] = sample;
        self.pos = (self.pos + 1) % 2048;
    }

    /// Returns one half of the inner buffer, the one that is not currently
    /// being written to.
    pub fn get(&self) -> &[[f32; 2]; 1024] {
        if self.pos < 1024 {
            self.samples[1024..2048]
                .try_into()
                .expect("Length is 1024, cast is infallible")
        } else {
            self.samples[0..1024]
                .try_into()
                .expect("Length is 1024, cast is infallible")
        }
    }
}

/// An audio mixer for a Flash movie.
///
/// `AudioMixer` manages the audio state for a Flash movie. This can be used by any backend that
/// can output a raw audio stream.
///
/// An `AudioBackend` can forward audio events to the `AudioMixer`, and it will track the state of
// all sounds and mix the audio into an output buffer audio stream.
pub struct AudioMixer {
    /// The currently registered sounds.
    sounds: SlotMap<SoundHandle, Sound>,

    /// The list of actively playing sound instances.
    sound_instances: Arc<Mutex<SlotMap<SoundInstanceHandle, SoundInstance>>>,

    /// The master volume of the audio from [0.0, 1.0].
    volume: Arc<RwLock<f32>>,

    /// The number of channels in the output stream. Must be 1 or 2.
    num_output_channels: u8,

    /// The sample rate of the output stream in Hz.
    output_sample_rate: u32,

    /// The last two windows of output samples.
    output_memory: Arc<RwLock<CircBuf>>,

    /// WiiFlash Mission 40: decoded-PCM cache of finished event-sound playbacks (see `PcmCache`).
    pcm_cache: Arc<Mutex<PcmCache>>,
    /// Mission 40 tests/tools: per-mixer cache on/off (None = the global switch) and caching of every format.
    pcm_force: Option<bool>,
    pcm_all_formats: bool,
    /// WiiFlash Mission 41: direct mixing on/off for this mixer only (None = global switch); tests and PC tools.
    pcm_direct: Option<bool>,
}

/// An audio stream.
trait Stream: dasp::signal::Signal<Frame = [i16; 2]> + Send + Sync {
    /// The position of this stream in sample frames.
    ///
    /// For infinite streams, this will be the number of sample frames since the start of the
    /// stream, starting from 0.
    /// For finite streams, this will be the sample position in the underlying audio data. This may
    /// not start from 0 if this sound did not start playing from the beginning.
    fn source_position(&self) -> u32;

    /// The sample rate of the underlying audio source of this stream. For example, this will return
    /// 22050 when playing a 22KHz audio file, even if the output rate is 44KHz.
    fn source_sample_rate(&self) -> u16;

    /// WiiFlash Mission 39: writes up to `out.len()` frames, exactly the frames that the per-frame mixer loop would get
    /// from `is_exhausted()` / `next()` called alternately, and stops at the first exhausted check. Returns frames written.
    /// One virtual call per block instead of one per frame; `next()` and `is_exhausted()` are static calls in here.
    #[inline]
    fn fill_block(&mut self, out: &mut [[i16; 2]]) -> usize {
        let mut n = 0;
        while n < out.len() && !self.is_exhausted() {
            out[n] = self.next();
            n += 1;
        }
        n
    }

    /// WiiFlash Mission 41: mixes up to `acc.len()` frames straight into `acc` with the block mixer's transform, volume
    /// and peak range arithmetic, and returns the frames produced (fewer = exhausted, as `fill_block`). `None`: this
    /// stream has no direct path; the caller uses `fill_block` and mixes as before.
    #[inline]
    fn wiiflash_mix_direct(
        &mut self,
        _acc: &mut [[f32; 2]],
        _volume: f32,
        _lt: [f32; 2],
        _rt: [f32; 2],
        _range: &mut ([f32; 2], [f32; 2]),
    ) -> Option<usize> {
        None
    }
}

/// WiiFlash Mission 39: block mixing switch. On (default): `AudioMixerProxy::mix_f32` mixes in blocks and new resamplers
/// use `CachedLinear`. Off: the Mission 37 per-frame loop and dasp's `Linear`, unchanged. Both give the same samples.
static M39_BLOCK_MIX: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub fn wiiflash_set_m39_block_mix(on: bool) {
    M39_BLOCK_MIX.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub fn wiiflash_m39_block_mix() -> bool {
    M39_BLOCK_MIX.load(std::sync::atomic::Ordering::Relaxed)
}

/// WiiFlash Mission 39: voice statistics, updated once per mix call (both modes): sum of voices x frames, frames, the
/// largest voice count seen. Relaxed atomics; 32-bit only (PowerPC 750).
pub mod wiiflash_m39_voices {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    pub static VOICE_FRAMES_K: AtomicU32 = AtomicU32::new(0); // voices x frames / 1024
    static VOICE_FRAMES_REM: AtomicU32 = AtomicU32::new(0);
    pub static FRAMES_K: AtomicU32 = AtomicU32::new(0);
    static FRAMES_REM: AtomicU32 = AtomicU32::new(0);
    pub static MAX_VOICES: AtomicU32 = AtomicU32::new(0);
    fn add(k: &AtomicU32, rem: &AtomicU32, v: u32) {
        let r = rem.load(Relaxed) + v;
        k.store(k.load(Relaxed).wrapping_add(r >> 10), Relaxed);
        rem.store(r & 1023, Relaxed);
    }
    /// One mixer thread writes these; readers only read.
    pub fn record(voices: u32, frames: u32) {
        add(&VOICE_FRAMES_K, &VOICE_FRAMES_REM, voices.saturating_mul(frames));
        add(&FRAMES_K, &FRAMES_REM, frames);
        if voices > MAX_VOICES.load(Relaxed) {
            MAX_VOICES.store(voices, Relaxed);
        }
    }
    pub fn reset() {
        for a in [&VOICE_FRAMES_K, &VOICE_FRAMES_REM, &FRAMES_K, &FRAMES_REM, &MAX_VOICES] {
            a.store(0, Relaxed);
        }
    }
    /// (average voices, largest voice count)
    pub fn get() -> (f64, u32) {
        let f = FRAMES_K.load(Relaxed) as f64 * 1024.0 + FRAMES_REM.load(Relaxed) as f64;
        let v = VOICE_FRAMES_K.load(Relaxed) as f64 * 1024.0 + VOICE_FRAMES_REM.load(Relaxed) as f64;
        (if f > 0.0 { v / f } else { 0.0 }, MAX_VOICES.load(Relaxed))
    }
}

/// WiiFlash Mission 40: decoded-PCM cache switch, budget and counters. Session counters are reset per game by
/// `reset()`; `BYTES`, `ENTRIES` and `PENDING_BYTES` are instantaneous. Fill timing is measured per voice and block in the
/// block mixer: index 0 = voices fed by a real decoder, 1 = voices replaying the cache.
/// WiiFlash Mission 93: overlapping repeats of a short sound. M40 records a sound while one voice plays it; until that
/// voice has played to its end (about the sound's length), every further start of the same sound gets its own decoder
/// (M40 `Plan::Plain`). A burst of the same short sound (coins, hits) therefore runs one MP3 decoder per voice on the
/// mixer thread. With this switch on, such a start (another voice of the same key is still recording) decodes the
/// sound once, right away, through the very Recorder the recording voice uses (same source stream, same frames,
/// positions and exhaustion, then the same post-exhaustion check), inserts it, and plays it as a cache hit. The voice
/// output is the M40/M41 cache replay, verified bit-identical to the decoder-fed voice since M40; only where the
/// decoding happens changes (game thread, once, instead of the mixer thread, once per voice). Limited to sounds whose
/// decoded size is at most `MAX_BYTES`; anything that fails (overflow, invalid trace, cache busy) falls back to M40.
pub mod wiiflash_m93_audio {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static PREDECODE: AtomicBool = AtomicBool::new(true);
    /// Largest decoded size (bytes, upper estimate) decoded at once.
    pub const MAX_BYTES: u64 = 384 * 1024;
    /// Synchronous decodes done / their microseconds / ones that ended without a cache entry (fell back to M40).
    pub static DONE: AtomicU32 = AtomicU32::new(0);
    pub static US: AtomicU32 = AtomicU32::new(0);
    pub static FELL_BACK: AtomicU32 = AtomicU32::new(0);
    /// Worst single synchronous decode, microseconds.
    pub static WORST_US: AtomicU32 = AtomicU32::new(0);
    pub fn on() -> bool {
        PREDECODE.load(Relaxed)
    }
    pub fn set(on: bool) {
        PREDECODE.store(on, Relaxed);
    }
    pub fn snapshot() -> [u32; 4] {
        [DONE.load(Relaxed), US.load(Relaxed), FELL_BACK.load(Relaxed), WORST_US.load(Relaxed)]
    }
    pub(super) fn note(us: u32, ok: bool) {
        DONE.store(DONE.load(Relaxed).wrapping_add(1), Relaxed);
        US.store(US.load(Relaxed).wrapping_add(us), Relaxed);
        WORST_US.fetch_max(us, Relaxed);
        if !ok {
            FELL_BACK.store(FELL_BACK.load(Relaxed).wrapping_add(1), Relaxed);
        }
    }
}

/// WiiFlash Mission 93: play the recording stream the way the mixer plays a voice, without output: through the voice's
/// own resampler (`make_resampler`, so the source frames are pulled exactly as during playback, including the two
/// initial pulls), one output frame at a time while the stream is not exhausted (the mixer's test before every frame;
/// the block mixer fills the same frames). The Recorder therefore sees the very calls a live recording sees, and its
/// end-of-voice check (`PcmRec::finish`) decides as it would. `max_out` bounds the work when the recording aborts on
/// its size cap and the stream would go on.
fn wiiflash_m93_drain<T: dasp::signal::Signal<Frame = [i16; 2]>>(mut s: T, max_out: u64) {
    let mut n = 0u64;
    while !s.is_exhausted() && n < max_out {
        s.next();
        n += 1;
    }
}

pub mod wiiflash_m40 {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    static CACHE_ON: AtomicBool = AtomicBool::new(true);
    static BUDGET: AtomicU32 = AtomicU32::new(2 << 20);
    static TIMING: AtomicBool = AtomicBool::new(true);
    pub fn set_cache(on: bool, budget_bytes: u32) {
        CACHE_ON.store(on, Relaxed);
        BUDGET.store(budget_bytes, Relaxed);
    }
    pub fn cache_on() -> bool {
        CACHE_ON.load(Relaxed)
    }
    pub fn budget() -> u32 {
        BUDGET.load(Relaxed)
    }
    pub fn set_timing(on: bool) {
        TIMING.store(on, Relaxed);
    }
    pub fn timing() -> bool {
        TIMING.load(Relaxed)
    }
    pub static STARTS: AtomicU32 = AtomicU32::new(0);
    pub static HITS: AtomicU32 = AtomicU32::new(0);
    pub static MISSES: AtomicU32 = AtomicU32::new(0);
    pub static UNCACHEABLE: AtomicU32 = AtomicU32::new(0);
    pub static INSERTS: AtomicU32 = AtomicU32::new(0);
    pub static EVICTIONS: AtomicU32 = AtomicU32::new(0);
    pub static ABORTED: AtomicU32 = AtomicU32::new(0);
    pub static INCOMPLETE: AtomicU32 = AtomicU32::new(0);
    pub static SKIPPED: AtomicU32 = AtomicU32::new(0);
    pub static PEAK_BYTES: AtomicU32 = AtomicU32::new(0);
    pub static BYTES: AtomicU32 = AtomicU32::new(0);
    pub static ENTRIES: AtomicU32 = AtomicU32::new(0);
    pub static PENDING_BYTES: AtomicU32 = AtomicU32::new(0);
    pub static FILL_US: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
    static FILL_NS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
    pub static FILL_FRAMES: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
    #[inline]
    pub(super) fn bump(a: &AtomicU32) {
        a.fetch_add(1, Relaxed);
    }
    /// Mixer thread only (single writer).
    #[inline]
    pub(super) fn fill(replay: bool, ns: u32, frames: u32) {
        let i = replay as usize;
        let n = FILL_NS[i].load(Relaxed) + ns;
        FILL_US[i].store(FILL_US[i].load(Relaxed).wrapping_add(n / 1000), Relaxed);
        FILL_NS[i].store(n % 1000, Relaxed);
        FILL_FRAMES[i].store(FILL_FRAMES[i].load(Relaxed).wrapping_add(frames), Relaxed);
    }
    pub fn reset() {
        for a in [&STARTS, &HITS, &MISSES, &UNCACHEABLE, &INSERTS, &EVICTIONS, &ABORTED, &INCOMPLETE, &SKIPPED, &PEAK_BYTES] {
            a.store(0, Relaxed);
        }
        PEAK_BYTES.store(BYTES.load(Relaxed), Relaxed);
        for i in 0..2 {
            FILL_US[i].store(0, Relaxed);
            FILL_NS[i].store(0, Relaxed);
            FILL_FRAMES[i].store(0, Relaxed);
        }
    }
    /// [starts, hits, misses, uncacheable, inserts, evictions, aborted, incomplete, skipped, bytes, peak, entries, budget,
    ///  pending bytes]
    pub fn get() -> [u32; 14] {
        [STARTS.load(Relaxed), HITS.load(Relaxed), MISSES.load(Relaxed), UNCACHEABLE.load(Relaxed),
         INSERTS.load(Relaxed), EVICTIONS.load(Relaxed), ABORTED.load(Relaxed), INCOMPLETE.load(Relaxed),
         SKIPPED.load(Relaxed), BYTES.load(Relaxed), PEAK_BYTES.load(Relaxed), ENTRIES.load(Relaxed), budget(),
         PENDING_BYTES.load(Relaxed)]
    }
    /// ((decoder-fed us, frames), (cache-fed us, frames)) of source fill + resampling this session.
    pub fn fill_get() -> ((u32, u32), (u32, u32)) {
        ((FILL_US[0].load(Relaxed), FILL_FRAMES[0].load(Relaxed)), (FILL_US[1].load(Relaxed), FILL_FRAMES[1].load(Relaxed)))
    }
}

/// WiiFlash Mission 41: direct mixing switch and timers. A cache-fed voice without envelope is replayed, resampled,
/// transformed and mixed in one loop per block (`DirectReplay::wiiflash_mix_direct`), with exactly the arithmetic of the
/// M40 path (verified bit-identical on PC). Timers (only while `wiiflash_m40::timing()`): index 0 = mix arithmetic of
/// voices on the M40 path (after their fill), 1 = direct voices (replay + resample + transform + mix together).
pub mod wiiflash_m41 {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    static DIRECT: AtomicBool = AtomicBool::new(true);
    pub fn set_direct(on: bool) {
        DIRECT.store(on, Relaxed);
    }
    pub fn direct() -> bool {
        DIRECT.load(Relaxed)
    }
    /// Off (default): direct mixing converts with `as` casts, like the M40 path. On: FPU-only conversions
    /// (`m41_trunc_i16_*`), an experiment for the Wii's PowerPC 750. Same values either way.
    static FPU: AtomicBool = AtomicBool::new(false);
    pub fn set_fpu(on: bool) {
        FPU.store(on, Relaxed);
    }
    pub fn fpu() -> bool {
        FPU.load(Relaxed)
    }
    pub static DIRECT_STARTS: AtomicU32 = AtomicU32::new(0);
    static US: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
    static NS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
    static FRAMES: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
    /// Mixer thread only (single writer).
    #[inline]
    pub(super) fn add(i: usize, ns: u32, frames: u32) {
        let n = NS[i].load(Relaxed) + ns;
        US[i].store(US[i].load(Relaxed).wrapping_add(n / 1000), Relaxed);
        NS[i].store(n % 1000, Relaxed);
        FRAMES[i].store(FRAMES[i].load(Relaxed).wrapping_add(frames), Relaxed);
    }
    pub fn reset() {
        DIRECT_STARTS.store(0, Relaxed);
        for i in 0..2 {
            US[i].store(0, Relaxed);
            NS[i].store(0, Relaxed);
            FRAMES[i].store(0, Relaxed);
        }
    }
    /// ((M40-path mix arithmetic us, frames), (direct voices us, frames)) this session.
    pub fn get() -> ((u32, u32), (u32, u32)) {
        ((US[0].load(Relaxed), FRAMES[0].load(Relaxed)), (US[1].load(Relaxed), FRAMES[1].load(Relaxed)))
    }
    /// Checks the FPU-only conversions used by direct mixing against Rust's `as i16` on many values (all f32 integer
    /// and half-integer neighbourhoods in range, edge cases, infinities, NaN, random bit patterns). Returns mismatches.
    pub fn selfcheck() -> u64 {
        let mut bad = 0u64;
        let mut f64s: Vec<f64> = vec![0.0, -0.0, f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 1e300, -1e300, 32767.0, 32767.5,
            32767.999999, 32768.0, 32768.5, -32768.0, -32768.5, -32768.999, -32769.0, 0.5, -0.5, 1.5, -1.5, 2.5, -2.5,
            0.49999999999999994, -0.49999999999999994, f64::MIN_POSITIVE, -f64::MIN_POSITIVE, 5e-324, -5e-324];
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for i in -70_000i32..=70_000 {
            for d in [0.0, 0.5, -0.5, 1e-9, -1e-9, 0.25, 0.75, 0.999_999_999, -0.999_999_999] {
                f64s.push(i as f64 + d);
            }
            let v = i as f64;
            f64s.push(f64::from_bits(v.to_bits().wrapping_add(1)));
            f64s.push(f64::from_bits(v.to_bits().wrapping_sub(1)));
        }
        for _ in 0..2_000_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            f64s.push(f64::from_bits(x));
            f64s.push((x >> 11) as f64 / (1u64 << 53) as f64 * 140_000.0 - 70_000.0);
        }
        for &v in &f64s {
            let want = (v as i16) as f32;
            let got = super::m41_trunc_i16_f64(v);
            if want.to_bits() != got.to_bits() {
                bad += 1;
            }
            let v32 = v as f32;
            let want = (v32 as i16) as f32;
            let got = super::m41_trunc_i16_f32(v32);
            if want.to_bits() != got.to_bits() {
                bad += 1;
            }
        }
        // every f32 bit pattern with exponent up to 2^17 (covers the whole i16 range and its neighbourhood), both signs
        let mut b = 0u32;
        while b < 0x4800_0000 {
            for s in [0u32, 0x8000_0000] {
                let v = f32::from_bits(b | s);
                if ((v as i16) as f32).to_bits() != super::m41_trunc_i16_f32(v).to_bits() {
                    bad += 1;
                }
            }
            b += 7;
        }
        for a in -32768i32..=32767 {
            for c in [-32768i32, -1, 0, 1, 12345, 32767, -20000] {
                let want = ((a as i16).wrapping_add(c as i16)) as f32;
                if want.to_bits() != super::m41_wrap_i16(a as f32 + c as f32).to_bits() {
                    bad += 1;
                }
            }
        }
        bad
    }
}

/// WiiFlash Mission 41: `(y as i16) as f32` for every f64 (Rust `as`: truncation toward zero, saturation, NaN -> 0),
/// computed without leaving the FPU. On the Wii's PowerPC 750 every float<->int conversion goes through memory
/// (fctiwz + stfd + lwz, and xoris + stw + lfd + fsub back); the direct mixer needs the i16 value only as a float.
/// (y + 1.5 * 2^52) - 1.5 * 2^52 rounds |y| <= 32768 to the nearest integer exactly; one step toward zero makes it a
/// truncation. Integers of this size are exact in f32, so the final cast is exact.
#[inline(always)]
fn m41_trunc_i16_f64(y: f64) -> f32 {
    if y != y {
        return 0.0;
    }
    let y = if y > 32_767.0 {
        32_767.0
    } else if y < -32_768.0 {
        -32_768.0
    } else {
        y
    };
    const M: f64 = 6_755_399_441_055_744.0;
    let r = (y + M) - M;
    let r = if y >= 0.0 {
        if r > y { r - 1.0 } else { r }
    } else if r < y {
        r + 1.0
    } else {
        r
    };
    r as f32
}

/// WiiFlash Mission 41: `(v as i16) as f32` for every f32, without leaving the FPU (as `m41_trunc_i16_f64`, with
/// 1.5 * 2^23).
#[inline(always)]
fn m41_trunc_i16_f32(v: f32) -> f32 {
    if v != v {
        return 0.0;
    }
    let v = if v > 32_767.0 {
        32_767.0
    } else if v < -32_768.0 {
        -32_768.0
    } else {
        v
    };
    const M: f32 = 12_582_912.0;
    let r = (v + M) - M;
    if v >= 0.0 {
        if r > v { r - 1.0 } else { r }
    } else if r < v {
        r + 1.0
    } else {
        r
    }
}

/// WiiFlash Mission 41: `a.wrapping_add(b) as f32` for i16 values given as floats (their sum is exact).
#[inline(always)]
fn m41_wrap_i16(x: f32) -> f32 {
    if x > 32_767.0 {
        x - 65_536.0
    } else if x < -32_768.0 {
        x + 65_536.0
    } else {
        x
    }
}

/// WiiFlash Mission 41: the block mixer's `mul_amp` (`((s as f32 / 32768) * amp * 32768) as i16`) on a float i16 value.
#[inline(always)]
fn m41_mul_amp(s: f32, amp: f32) -> f32 {
    m41_trunc_i16_f32((s / 32_768.0) * amp * 32_768.0)
}

/// WiiFlash Mission 40: which source stream a cache entry replaces. `simple` = the DecoderStream path (no skip, in/out,
/// loops or envelope); otherwise the EventSoundStream path with these in/out points and loop count. Envelopes are applied
/// after resampling, so they are not part of the key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct PcmKey {
    sound: SoundHandle,
    simple: bool,
    in_s: Option<u32>,
    out_s: Option<u32>,
    loops: u16,
}

/// The frames a source stream produced, mono when every frame had left == right (exactly the same frames on replay).
enum PcmData {
    Stereo(Box<[[i16; 2]]>),
    Mono(Box<[i16]>),
}

impl PcmData {
    fn bytes(&self) -> usize {
        match self {
            PcmData::Stereo(d) => d.len() * 4,
            PcmData::Mono(d) => d.len() * 2,
        }
    }
    #[inline]
    fn get(&self, i: usize) -> [i16; 2] {
        match self {
            PcmData::Stereo(d) => d[i],
            PcmData::Mono(d) => [d[i], d[i]],
        }
    }
}

/// Everything the resampler observed from one source stream, from creation to exhaustion: the state before the first
/// `next()` (`pos0`, `exh0`), the frame returned by each call, the positions where `source_position()` did not simply
/// advance by one (`breaks`: call index, position after that call), and the number of calls after which the stream is
/// exhausted (`calls`). After that the stream returns [0, 0] and keeps its position (checked while recording).
struct PcmTrace {
    data: PcmData,
    rate: u16,
    pos0: u32,
    exh0: bool,
    breaks: Box<[(u32, u32)]>,
    calls: u32,
}

impl PcmTrace {
    fn bytes(&self) -> usize {
        self.data.bytes() + self.breaks.len() * 8 + 64
    }
}

struct PcmEntry {
    key: PcmKey,
    trace: Arc<PcmTrace>,
    bytes: usize,
    last: u32,
}

/// Per-key statistics (Phase B data and the PC table).
struct PcmStat {
    key: PcmKey,
    plays: u32,
    hits: u32,
    failed: bool,
    frames: u32,
    bytes: u32,
    rate: u16,
    nsf: u32,
    skip: u16,
    comp: u8,
}

/// Capture in progress for a key; `failed` marks a sound whose capture overflowed or did not replay-check.
struct PcmToken {
    failed: std::sync::atomic::AtomicBool,
}

/// WiiFlash Mission 40: decoded-PCM cache. One per AudioMixer (one per game). Entries are recorded during normal
/// playback (no extra decoding) and inserted when the voice ends after playing to its end. Budget-bounded with LRU
/// eviction; a playing voice keeps its own `Arc` of the frames, so eviction never disturbs playback.
#[derive(Default)]
struct PcmCache {
    entries: Vec<PcmEntry>,
    pending: Vec<(PcmKey, Arc<PcmToken>)>,
    stats: Vec<PcmStat>,
    bytes: usize,
    tick: u32,
}

impl PcmCache {
    fn stat(&mut self, key: PcmKey, sound: &Sound) -> usize {
        if let Some(i) = self.stats.iter().position(|s| s.key == key) {
            return i;
        }
        if self.stats.len() >= 1024 {
            // Bounded: a game that starts sounds at many different points (in_sample) cannot grow this forever.
            self.stats.clear();
        }
        self.stats.push(PcmStat {
            key,
            plays: 0,
            hits: 0,
            failed: false,
            frames: 0,
            bytes: 0,
            rate: sound.format.sample_rate,
            nsf: sound.num_sample_frames,
            skip: sound.skip_sample_frames,
            comp: sound.format.compression as u8,
        });
        self.stats.len() - 1
    }

    fn set_bytes(&mut self, delta_entries: i32) {
        use std::sync::atomic::Ordering::Relaxed;
        wiiflash_m40::BYTES.store(self.bytes as u32, Relaxed);
        if delta_entries >= 0 {
            wiiflash_m40::ENTRIES.fetch_add(delta_entries as u32, Relaxed);
        } else {
            wiiflash_m40::ENTRIES.fetch_sub((-delta_entries) as u32, Relaxed);
        }
        if self.bytes as u32 > wiiflash_m40::PEAK_BYTES.load(Relaxed) {
            wiiflash_m40::PEAK_BYTES.store(self.bytes as u32, Relaxed);
        }
    }

    fn insert(&mut self, key: PcmKey, trace: PcmTrace) {
        let bytes = trace.bytes();
        let budget = wiiflash_m40::budget() as usize;
        if bytes > budget / 2 || self.entries.iter().any(|e| e.key == key) {
            wiiflash_m40::bump(&wiiflash_m40::SKIPPED);
            return;
        }
        while self.bytes + bytes > budget && !self.entries.is_empty() {
            let (i, _) = self.entries.iter().enumerate().min_by_key(|(_, e)| e.last).unwrap();
            let e = self.entries.swap_remove(i);
            self.bytes -= e.bytes;
            self.set_bytes(-1);
            wiiflash_m40::bump(&wiiflash_m40::EVICTIONS);
        }
        if let Some(s) = self.stats.iter_mut().find(|s| s.key == key) {
            s.frames = trace.data.bytes() as u32 / if matches!(trace.data, PcmData::Mono(_)) { 2 } else { 4 };
            s.bytes = bytes as u32;
            s.rate = trace.rate;
        }
        self.tick = self.tick.wrapping_add(1);
        self.entries.push(PcmEntry { key, trace: Arc::new(trace), bytes, last: self.tick });
        self.bytes += bytes;
        self.set_bytes(1);
        wiiflash_m40::bump(&wiiflash_m40::INSERTS);
    }
}

impl Drop for PcmCache {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        wiiflash_m40::BYTES.fetch_sub((self.bytes as u32).min(wiiflash_m40::BYTES.load(Relaxed)), Relaxed);
        let n = self.entries.len() as u32;
        wiiflash_m40::ENTRIES.fetch_sub(n.min(wiiflash_m40::ENTRIES.load(Relaxed)), Relaxed);
    }
}

/// A capture in progress (lives inside a `Recorder`).
struct PcmRec {
    key: PcmKey,
    cache: Arc<Mutex<PcmCache>>,
    tok: Arc<PcmToken>,
    /// Frames while every frame so far had left == right (mono sources), else `stereo`.
    mono: Vec<i16>,
    stereo: Vec<[i16; 2]>,
    is_mono: bool,
    cap: usize,
    breaks: Vec<(u32, u32)>,
    last_pos: u32,
    calls: u32,
    done: bool,
    valid: bool,
    pos0: u32,
    exh0: bool,
    rate: u16,
    reserved: u32,
}

impl Drop for PcmRec {
    fn drop(&mut self) {
        wiiflash_m40::PENDING_BYTES.fetch_sub(self.reserved, std::sync::atomic::Ordering::Relaxed);
    }
}

impl PcmRec {
    /// Called when the voice is dropped (mixer thread after it ended, or game thread on stop).
    fn finish(mut self: Box<Self>, rate_now: u16) {
        use std::sync::atomic::Ordering::Relaxed;
        if !self.done {
            wiiflash_m40::bump(&wiiflash_m40::INCOMPLETE);
            return;
        }
        if !self.valid || rate_now != self.rate {
            self.tok.failed.store(true, Relaxed);
            wiiflash_m40::bump(&wiiflash_m40::ABORTED);
            return;
        }
        let data = if self.is_mono {
            PcmData::Mono(std::mem::take(&mut self.mono).into_boxed_slice())
        } else if self.stereo.iter().all(|f| f[0] == f[1]) {
            // Mission 138 (B): the mono copy is optional (the stereo frames are the same samples): fallible
            let mut m: Vec<i16> = Vec::new();
            if crate::wiiflash_m138::OPTIONAL_ON.load(Relaxed) && m.try_reserve_exact(self.stereo.len()).is_err() {
                crate::wiiflash_m138::optional_declined(self.stereo.len() * 2);
                PcmData::Stereo(std::mem::take(&mut self.stereo).into_boxed_slice())
            } else {
                m.extend(self.stereo.iter().map(|f| f[0]));
                PcmData::Mono(m.into_boxed_slice())
            }
        } else {
            PcmData::Stereo(std::mem::take(&mut self.stereo).into_boxed_slice())
        };
        let trace = PcmTrace {
            data,
            rate: self.rate,
            pos0: self.pos0,
            exh0: self.exh0,
            breaks: std::mem::take(&mut self.breaks).into_boxed_slice(),
            calls: self.calls,
        };
        // Never block the mixer thread: if the game thread holds the cache right now, this capture is dropped.
        match self.cache.try_lock() {
            Ok(mut c) => c.insert(self.key, trace),
            Err(_) => wiiflash_m40::bump(&wiiflash_m40::SKIPPED),
        }
    }
}

/// Source stream wrapper that records what the resampler sees, unchanged.
struct Recorder<S: Stream> {
    inner: S,
    rec: Option<Box<PcmRec>>,
}

impl<S: Stream> Recorder<S> {
    fn new(inner: S, key: PcmKey, cache: Arc<Mutex<PcmCache>>, tok: Arc<PcmToken>, cap: usize, mono: bool) -> Self {
        let reserved = (cap * if mono { 2 } else { 4 }) as u32;
        // Mission 138 (B): the recording is an optional cache. Its whole-sound buffer (SM63 level 2 intro: 580,490 B,
        // beta 1.37 FATAL on a fragmented heap) is reserved fallibly: refused = this voice plays without recording,
        // and the sound is never recorded again (the token fails, as after an overflow): plain decoding, as in Ruffle.
        let (mut v_mono, mut v_stereo): (Vec<i16>, Vec<[i16; 2]>) = (Vec::new(), Vec::new());
        if !crate::wiiflash_m138::OPTIONAL_ON.load(std::sync::atomic::Ordering::Relaxed) {
            if mono { v_mono = Vec::with_capacity(cap) } else { v_stereo = Vec::with_capacity(cap) }
        } else if (if mono { v_mono.try_reserve_exact(cap).is_err() } else { v_stereo.try_reserve_exact(cap).is_err() }) {
            crate::wiiflash_m138::optional_declined(reserved as usize);
            tok.failed.store(true, std::sync::atomic::Ordering::Relaxed);
            wiiflash_m40::bump(&wiiflash_m40::ABORTED);
            return Recorder { inner, rec: None };
        }
        wiiflash_m40::PENDING_BYTES.fetch_add(reserved, std::sync::atomic::Ordering::Relaxed);
        let (pos0, exh0, rate) = (inner.source_position(), inner.is_exhausted(), inner.source_sample_rate());
        let rec = PcmRec {
            key,
            cache,
            tok,
            mono: v_mono,
            stereo: v_stereo,
            is_mono: mono,
            cap,
            breaks: Vec::new(),
            last_pos: pos0,
            calls: 0,
            done: exh0,
            valid: true,
            pos0,
            exh0,
            rate,
            reserved,
        };
        Recorder { inner, rec: Some(Box::new(rec)) }
    }
}

impl<S: Stream> Drop for Recorder<S> {
    fn drop(&mut self) {
        if let Some(r) = self.rec.take() {
            r.finish(self.inner.source_sample_rate());
        }
    }
}

impl<S: Stream> dasp::signal::Signal for Recorder<S> {
    type Frame = [i16; 2];

    #[inline]
    fn next(&mut self) -> [i16; 2] {
        let f = self.inner.next();
        let mut abort = false;
        if let Some(r) = &mut self.rec {
            let pos = self.inner.source_position();
            let exh = self.inner.is_exhausted();
            if !r.done {
                let len = if r.is_mono { r.mono.len() } else { r.stereo.len() };
                if len >= r.cap {
                    abort = true;
                } else {
                    if !r.is_mono {
                        r.stereo.push(f);
                    } else if f[0] == f[1] {
                        r.mono.push(f[0]);
                    } else {
                        // A "mono" source gave a stereo frame: continue in stereo (rare; allocates once).
                        // Mission 138 (B): fallibly (optional cache): refused = the recording ends here.
                        let mut s: Vec<[i16; 2]> = Vec::new();
                        if crate::wiiflash_m138::OPTIONAL_ON.load(std::sync::atomic::Ordering::Relaxed) && s.try_reserve_exact(r.cap).is_err() {
                            crate::wiiflash_m138::optional_declined(r.cap * 4);
                            abort = true;
                        } else {
                            s.reserve_exact(r.cap);
                            s.extend(r.mono.iter().map(|&v| [v, v]));
                            s.push(f);
                            r.stereo = s;
                            r.mono = Vec::new();
                            r.is_mono = false;
                        }
                    }
                    if pos != r.last_pos.wrapping_add(1) {
                        r.breaks.push((r.calls, pos));
                    }
                    r.last_pos = pos;
                    r.calls += 1;
                    r.done = exh;
                }
            } else if f != [0, 0] || pos != r.last_pos || !exh {
                // After exhaustion the replay returns [0, 0] at a fixed position; anything else is not cacheable.
                r.valid = false;
            }
        }
        if abort {
            if let Some(r) = self.rec.take() {
                r.tok.failed.store(true, std::sync::atomic::Ordering::Relaxed);
                wiiflash_m40::bump(&wiiflash_m40::ABORTED);
            }
        }
        f
    }

    #[inline]
    fn is_exhausted(&self) -> bool {
        self.inner.is_exhausted()
    }
}

impl<S: Stream> Stream for Recorder<S> {
    #[inline]
    fn source_position(&self) -> u32 {
        self.inner.source_position()
    }

    #[inline]
    fn source_sample_rate(&self) -> u16 {
        self.inner.source_sample_rate()
    }
}

/// Source stream that replays a `PcmTrace`: the same frames, positions and exhaustion, call by call. Each voice has its
/// own `Replay` (own position); only the frames are shared.
struct Replay {
    t: Arc<PcmTrace>,
    c: u32,
    bi: usize,
    pos: u32,
    exh: bool,
}

impl Replay {
    fn new(t: Arc<PcmTrace>) -> Self {
        Replay { pos: t.pos0, exh: t.exh0, c: 0, bi: 0, t }
    }
}

impl dasp::signal::Signal for Replay {
    type Frame = [i16; 2];

    #[inline]
    fn next(&mut self) -> [i16; 2] {
        let t = &*self.t;
        if self.c < t.calls {
            let i = self.c;
            let f = t.data.get(i as usize);
            if self.bi < t.breaks.len() && t.breaks[self.bi].0 == i {
                self.pos = t.breaks[self.bi].1;
                self.bi += 1;
            } else {
                self.pos = self.pos.wrapping_add(1);
            }
            self.c += 1;
            if self.c == t.calls {
                self.exh = true;
            }
            f
        } else {
            [0, 0]
        }
    }

    #[inline]
    fn is_exhausted(&self) -> bool {
        self.exh
    }
}

impl Stream for Replay {
    #[inline]
    fn source_position(&self) -> u32 {
        self.pos
    }

    #[inline]
    fn source_sample_rate(&self) -> u16 {
        self.t.rate
    }
}

/// WiiFlash Mission 39: dasp's `Linear` interpolator with each source frame converted to f64 once, when it arrives,
/// instead of on every output frame. The expressions are dasp's own, in the same order (`l / 32768`, `r / 32768`,
/// `r_f - l_f`, `(diff * x + l_f) * 32768 as i16`), so every result is identical; only repeated work is removed.
struct CachedLinear {
    left: [i16; 2],
    right: [i16; 2],
    l_f: [f64; 2],
    diff: [f64; 2],
}

impl CachedLinear {
    fn new(left: [i16; 2], right: [i16; 2]) -> Self {
        let mut s = CachedLinear { left, right, l_f: [0.0; 2], diff: [0.0; 2] };
        s.update();
        s
    }
    #[inline]
    fn update(&mut self) {
        for c in 0..2 {
            let l_f = self.left[c] as f64 / 32_768.0;
            let r_f = self.right[c] as f64 / 32_768.0;
            self.l_f[c] = l_f;
            self.diff[c] = r_f - l_f;
        }
    }
}

impl dasp::interpolate::Interpolator for CachedLinear {
    type Frame = [i16; 2];
    #[inline]
    fn interpolate(&self, x: f64) -> [i16; 2] {
        [
            ((self.diff[0] * x + self.l_f[0]) * 32_768.0) as i16,
            ((self.diff[1] * x + self.l_f[1]) * 32_768.0) as i16,
        ]
    }
    #[inline]
    fn next_source_frame(&mut self, source_frame: [i16; 2]) {
        self.left = self.right;
        self.right = source_frame;
        self.update();
    }
}

/// WiiFlash Mission 41: a cache-fed voice without envelope: `Replay` + the M39 linear resampler (dasp `Converter` +
/// `CachedLinear`, the same state and expressions) + the block mixer's per-voice transform and mixing, in one loop per
/// block. Differences from the M40 path are only in how values are held, never in what is computed:
/// - resampler state stays in locals for the whole block instead of a call per output frame;
/// - the new left value of each source step is the previous right value, which M40 recomputed from the same i16;
/// - for mono cache entries both channels are always equal, so one channel is computed and used for both;
/// - the interpolated i16 and the transform's i16 results are kept as floats (`m41_trunc_i16_*`), which the M40 mixer
///   converted to integers and straight back.
struct DirectReplay {
    src: Replay,
    l_f: [f64; 2],
    r_f: [f64; 2],
    diff: [f64; 2],
    iv: f64,
    ratio: f64,
}

impl DirectReplay {
    /// As `make_resampler`: two source frames prime the interpolator, ratio = source Hz / output Hz, position 0.
    fn new(mut src: Replay, output_sample_rate: u32) -> Self {
        use dasp::signal::Signal;
        let left = src.next();
        let right = src.next();
        let source_hz: f64 = src.source_sample_rate().into();
        let target_hz: f64 = output_sample_rate.into();
        let mut s = DirectReplay { src, l_f: [0.0; 2], r_f: [0.0; 2], diff: [0.0; 2], iv: 0.0, ratio: source_hz / target_hz };
        for c in 0..2 {
            s.l_f[c] = left[c] as f64 / 32_768.0;
            s.r_f[c] = right[c] as f64 / 32_768.0;
            s.diff[c] = s.r_f[c] - s.l_f[c];
        }
        s
    }

    #[inline(always)]
    fn advance(&mut self, f: [i16; 2]) {
        for c in 0..2 {
            let l = self.r_f[c];
            let r = f[c] as f64 / 32_768.0;
            self.l_f[c] = l;
            self.r_f[c] = r;
            self.diff[c] = r - l;
        }
    }

    #[inline(always)]
    fn mix_impl<const MONO: bool, const IDENT: bool, const FPU: bool>(
        &mut self,
        acc: &mut [[f32; 2]],
        volume: f32,
        lt: [f32; 2],
        rt: [f32; 2],
        range: &mut ([f32; 2], [f32; 2]),
    ) -> usize {
        let DirectReplay { src, l_f, r_f, diff, iv, ratio } = self;
        let Replay { t, c, bi, pos, exh } = src;
        let t: &PcmTrace = t;
        let (mono, stereo): (&[i16], &[[i16; 2]]) = match &t.data {
            PcmData::Mono(d) => (d, &[]),
            PcmData::Stereo(d) => (&[], d),
        };
        let calls = t.calls;
        let breaks = &t.breaks[..];
        let (mut c_, mut bi_, mut pos_, mut exh_) = (*c, *bi, *pos, *exh);
        let (mut l0, mut l1, mut r0, mut r1, mut d0, mut d1) = (l_f[0], l_f[1], r_f[0], r_f[1], diff[0], diff[1]);
        let (mut x, ratio) = (*iv, *ratio);
        let (mut min, mut max) = *range;
        let mut k = 0;
        let n = acc.len();
        while k < n {
            if x >= 1.0 {
                if exh_ {
                    break;
                }
                while x >= 1.0 {
                    // Replay::next
                    let f = if c_ < calls {
                        let i = c_;
                        let f = if MONO { let v = mono[i as usize]; [v, v] } else { stereo[i as usize] };
                        if bi_ < breaks.len() && breaks[bi_].0 == i {
                            pos_ = breaks[bi_].1;
                            bi_ += 1;
                        } else {
                            pos_ = pos_.wrapping_add(1);
                        }
                        c_ += 1;
                        if c_ == calls {
                            exh_ = true;
                        }
                        f
                    } else {
                        [0, 0]
                    };
                    // CachedLinear::next_source_frame
                    l0 = r0;
                    r0 = f[0] as f64 / 32_768.0;
                    d0 = r0 - l0;
                    if !MONO {
                        l1 = r1;
                        r1 = f[1] as f64 / 32_768.0;
                        d1 = r1 - l1;
                    }
                    x -= 1.0;
                }
            }
            // CachedLinear::interpolate, then the block mixer's per-voice arithmetic (mul_amp, wrapping add, volume).
            let (l, r) = if FPU {
                // i16 results kept as float values
                let s0 = m41_trunc_i16_f64((d0 * x + l0) * 32_768.0);
                let s1 = if MONO { s0 } else { m41_trunc_i16_f64((d1 * x + l1) * 32_768.0) };
                if IDENT {
                    ((s0 / 32_768.0) * volume, (s1 / 32_768.0) * volume)
                } else {
                    let li = m41_wrap_i16(m41_mul_amp(s0, lt[0]) + m41_mul_amp(s1, lt[1]));
                    let ri = m41_wrap_i16(m41_mul_amp(s0, rt[0]) + m41_mul_amp(s1, rt[1]));
                    ((li / 32_768.0) * volume, (ri / 32_768.0) * volume)
                }
            } else {
                #[inline(always)]
                fn mul_amp(s: i16, amp: f32) -> i16 {
                    ((s as f32 / 32_768.0) * amp * 32_768.0) as i16
                }
                let s0 = ((d0 * x + l0) * 32_768.0) as i16;
                let s1 = if MONO { s0 } else { ((d1 * x + l1) * 32_768.0) as i16 };
                if IDENT {
                    let l = (s0 as f32 / 32_768.0) * volume;
                    (l, if MONO { l } else { (s1 as f32 / 32_768.0) * volume })
                } else {
                    let li = mul_amp(s0, lt[0]).wrapping_add(mul_amp(s1, lt[1]));
                    let ri = mul_amp(s0, rt[0]).wrapping_add(mul_amp(s1, rt[1]));
                    ((li as f32 / 32_768.0) * volume, (ri as f32 / 32_768.0) * volume)
                }
            };
            x += ratio;
            min[0] = min[0].min(l);
            min[1] = min[1].min(r);
            max[0] = max[0].max(l);
            max[1] = max[1].max(r);
            let a = &mut acc[k];
            a[0] += l;
            a[1] += r;
            k += 1;
        }
        if MONO {
            (l1, r1, d1) = (l0, r0, d0);
        }
        (*c, *bi, *pos, *exh) = (c_, bi_, pos_, exh_);
        (l_f[0], l_f[1], r_f[0], r_f[1], diff[0], diff[1]) = (l0, l1, r0, r1, d0, d1);
        *iv = x;
        *range = (min, max);
        k
    }
}

impl DirectReplay {
    /// `fill_block` (the default loop of `is_exhausted()` / `next()` calls) with the state in locals and, for mono
    /// entries, one channel computed. Writes the same frames and leaves the same state.
    #[inline(always)]
    fn fill_impl<const MONO: bool>(&mut self, out: &mut [[i16; 2]]) -> usize {
        let DirectReplay { src, l_f, r_f, diff, iv, ratio } = self;
        let Replay { t, c, bi, pos, exh } = src;
        let t: &PcmTrace = t;
        let (mono, stereo): (&[i16], &[[i16; 2]]) = match &t.data {
            PcmData::Mono(d) => (d, &[]),
            PcmData::Stereo(d) => (&[], d),
        };
        let calls = t.calls;
        let breaks = &t.breaks[..];
        let (mut c_, mut bi_, mut pos_, mut exh_) = (*c, *bi, *pos, *exh);
        let (mut l0, mut l1, mut r0, mut r1, mut d0, mut d1) = (l_f[0], l_f[1], r_f[0], r_f[1], diff[0], diff[1]);
        let (mut x, ratio) = (*iv, *ratio);
        let mut k = 0;
        let n = out.len();
        while k < n {
            if x >= 1.0 {
                if exh_ {
                    break;
                }
                while x >= 1.0 {
                    let f = if c_ < calls {
                        let i = c_;
                        let f = if MONO { let v = mono[i as usize]; [v, v] } else { stereo[i as usize] };
                        if bi_ < breaks.len() && breaks[bi_].0 == i {
                            pos_ = breaks[bi_].1;
                            bi_ += 1;
                        } else {
                            pos_ = pos_.wrapping_add(1);
                        }
                        c_ += 1;
                        if c_ == calls {
                            exh_ = true;
                        }
                        f
                    } else {
                        [0, 0]
                    };
                    l0 = r0;
                    r0 = f[0] as f64 / 32_768.0;
                    d0 = r0 - l0;
                    if !MONO {
                        l1 = r1;
                        r1 = f[1] as f64 / 32_768.0;
                        d1 = r1 - l1;
                    }
                    x -= 1.0;
                }
            }
            let s0 = ((d0 * x + l0) * 32_768.0) as i16;
            let s1 = if MONO { s0 } else { ((d1 * x + l1) * 32_768.0) as i16 };
            out[k] = [s0, s1];
            x += ratio;
            k += 1;
        }
        if MONO {
            (l1, r1, d1) = (l0, r0, d0);
        }
        (*c, *bi, *pos, *exh) = (c_, bi_, pos_, exh_);
        (l_f[0], l_f[1], r_f[0], r_f[1], diff[0], diff[1]) = (l0, l1, r0, r1, d0, d1);
        *iv = x;
        k
    }
}

impl dasp::signal::Signal for DirectReplay {
    type Frame = [i16; 2];

    /// dasp `Converter::next` with `CachedLinear` (used only outside the block mixer).
    #[inline]
    fn next(&mut self) -> [i16; 2] {
        while self.iv >= 1.0 {
            let f = self.src.next();
            self.advance(f);
            self.iv -= 1.0;
        }
        let out = [
            ((self.diff[0] * self.iv + self.l_f[0]) * 32_768.0) as i16,
            ((self.diff[1] * self.iv + self.l_f[1]) * 32_768.0) as i16,
        ];
        self.iv += self.ratio;
        out
    }

    #[inline]
    fn is_exhausted(&self) -> bool {
        self.src.is_exhausted() && self.iv >= 1.0
    }
}

impl Stream for DirectReplay {
    #[inline]
    fn source_position(&self) -> u32 {
        self.src.source_position()
    }

    #[inline]
    fn source_sample_rate(&self) -> u16 {
        self.src.source_sample_rate()
    }

    fn fill_block(&mut self, out: &mut [[i16; 2]]) -> usize {
        if matches!(self.src.t.data, PcmData::Mono(_)) {
            self.fill_impl::<true>(out)
        } else {
            self.fill_impl::<false>(out)
        }
    }

    fn wiiflash_mix_direct(
        &mut self,
        acc: &mut [[f32; 2]],
        volume: f32,
        lt: [f32; 2],
        rt: [f32; 2],
        range: &mut ([f32; 2], [f32; 2]),
    ) -> Option<usize> {
        let mono = matches!(self.src.t.data, PcmData::Mono(_));
        let ident = lt == [1.0, 0.0] && rt == [0.0, 1.0];
        let fpu = wiiflash_m41::fpu();
        if !ident && !fpu {
            // Panned voice, default: this stream's fill_block, then the M40 mixing loop (see patch_mixer3_m41.py).
            return None;
        }
        Some(match (mono, ident, fpu) {
            (true, true, false) => self.mix_impl::<true, true, false>(acc, volume, lt, rt, range),
            (true, false, false) => self.mix_impl::<true, false, false>(acc, volume, lt, rt, range),
            (false, true, false) => self.mix_impl::<false, true, false>(acc, volume, lt, rt, range),
            (false, false, false) => self.mix_impl::<false, false, false>(acc, volume, lt, rt, range),
            (true, true, true) => self.mix_impl::<true, true, true>(acc, volume, lt, rt, range),
            (true, false, true) => self.mix_impl::<true, false, true>(acc, volume, lt, rt, range),
            (false, true, true) => self.mix_impl::<false, true, true>(acc, volume, lt, rt, range),
            (false, false, true) => self.mix_impl::<false, false, true>(acc, volume, lt, rt, range),
        })
    }
}

/// A stream that wraps a `Decoder`.
struct DecoderStream<D> {
    decoder: D,
    position: u32,
    is_exhausted: bool,
}

impl<D> DecoderStream<D> {
    /// Creates a `DecoderStream` using the given decoder as a source.
    fn new(decoder: D) -> Self {
        Self {
            decoder,
            position: 0,
            is_exhausted: false,
        }
    }
}

impl<D: Decoder> Stream for DecoderStream<D> {
    #[inline]
    fn source_position(&self) -> u32 {
        self.position
    }

    #[inline]
    fn source_sample_rate(&self) -> u16 {
        self.decoder.sample_rate()
    }
}

impl<D: Decoder> dasp::signal::Signal for DecoderStream<D> {
    type Frame = [i16; 2];

    #[inline]
    fn next(&mut self) -> [i16; 2] {
        if let Some(frame) = self.decoder.next() {
            self.position += 1;
            frame
        } else {
            self.is_exhausted = true;
            Default::default()
        }
    }

    #[inline]
    fn is_exhausted(&self) -> bool {
        self.is_exhausted
    }
}

/// Contains the data and metadata for a sound in an SWF file.
///
/// A sound is defined by the `DefineSound` SWF tags and contains the audio data for the sound.
struct Sound {
    /// The format of the sound, including sample rate and compression format.
    format: swf::SoundFormat,

    /// The audio data of this sound.
    ///
    /// This will be compressed in the format indicated by `format.compression`.
    /// WiiFlash Mission 34: owned, or a reference into the movie's retained SWF data (`SoundBytes`).
    data: SoundBytes,

    /// Number of samples in this audio.
    /// This does not include `skip_sample_frames`.
    num_sample_frames: u32,

    /// The number of sample frames to skip to reach the start of the audio.
    ///
    /// MP3 encoders introduce some silence at the beginning of the audio due to encoder delay.
    /// `skip_sample_frames` indicates how many sample frames to skip to bypass the delay.
    /// This is `0` unless `format.compression` is `AudioCompression::Mp3`.
    skip_sample_frames: u16,

    /// WiiFlash Mission 119 (S2): an external MP3 played from the SD card; `data` is then empty.
    wiiflash_file: Option<(Arc<super::wiiflash_m119::FileRef>, u8)>,
}

/// An actively playing instance of a sound.
/// This sound can be either an event sound (`StartSound`) or
/// a stream sound (`SoundStreamBlock`).
/// The audio thread will iterate through all `SoundInstance`s
/// to fill the audio buffer.
struct SoundInstance {
    /// The handle the sound definition inside `sounds`.
    /// `None` if this is a stream sound.
    #[expect(dead_code)]
    handle: Option<SoundHandle>,

    /// The audio stream. Call `next()` to yield sample frames.
    stream: Box<dyn Stream>,

    /// Flag indicating whether this sound is still playing.
    /// If this flag is false, the sound will be cleaned up during the
    /// next loop of the sound thread.
    active: bool,

    /// The transform for the left channel of this sound instance.
    left_transform: [f32; 2],

    /// The transform for the right channel of this sound instance.
    right_transform: [f32; 2],

    /// Stores the per-channel "peak amplitude" (volume) of this sound
    /// over the last completely mixed 1024-frame long window.
    /// Updated whenever a new buffer is filled completely.
    peak: [f32; 2],

    /// Accumulates the per-channel minimum and maximum sample values
    /// (respectively) of this sound over the buffer currently being
    /// mixed. Used to compute `peak`, and is reset after every time.
    range: ([f32; 2], [f32; 2]),

    /// WiiFlash Mission 40: 0 = decoder, 1 = decoder while recording for the cache, 2 = cache replay (fill timing).
    wiiflash_kind: u8,
}

impl SoundInstance {
    /// Creates a new `SoundInstance` from a `Stream`, with a SoundHandle.
    fn new_sound(handle: SoundHandle, stream: Box<dyn Stream>) -> Self {
        SoundInstance {
            handle: Some(handle),
            stream,
            active: true,
            left_transform: [1.0, 0.0],
            right_transform: [0.0, 1.0],
            peak: [0.0, 0.0],
            range: ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]),
            wiiflash_kind: 0,
        }
    }

    /// Creates a new `SoundInstance` from a `Stream`, for stream sounds.
    ///
    /// Substream-backed sounds also use this.
    fn new_stream(stream: Box<dyn Stream>) -> Self {
        SoundInstance {
            handle: None,
            stream,
            active: true,
            left_transform: [1.0, 0.0],
            right_transform: [0.0, 1.0],
            peak: [0.0, 0.0],
            range: ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]),
            wiiflash_kind: 0,
        }
    }

    /// Updates `peak` from `range`, and resets the latter to default.
    fn update_peak(&mut self) {
        self.peak[0] = (self.range.1[0] - self.range.0[0]) / 2.0;
        self.peak[1] = (self.range.1[1] - self.range.0[1]) / 2.0;

        self.range = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    }
}

impl AudioMixer {
    /// Creates a new `AudioMixer` with the given number of channels and sample rate.
    pub fn new(num_output_channels: u8, output_sample_rate: u32) -> Self {
        let pcm_cache = Arc::new(Mutex::new(PcmCache::default()));
        if let Ok(mut l) = M40_LAST.lock() {
            *l = Some(Arc::downgrade(&pcm_cache));
        }
        Self {
            sounds: SlotMap::with_key(),
            sound_instances: Arc::new(Mutex::new(SlotMap::with_key())),
            volume: Arc::new(RwLock::new(1.0)),
            num_output_channels,
            output_sample_rate,
            output_memory: Arc::new(RwLock::new(CircBuf::new())),
            pcm_cache,
            pcm_force: None,
            pcm_all_formats: false,
            pcm_direct: None,
        }
    }

    /// WiiFlash Mission 40 (tests and PC tools): cache on/off for this mixer only (None = global switch), and whether
    /// uncompressed/ADPCM sounds may be cached too (normally only MP3 and Nellymoser, which are expensive to decode).
    #[doc(hidden)]
    pub fn wiiflash_m40_set_local(&mut self, force: Option<bool>, all_formats: bool) {
        self.pcm_force = force;
        self.pcm_all_formats = all_formats;
    }

    /// WiiFlash Mission 41 (tests and PC tools): direct mixing of cache-fed voices for this mixer only (None = global).
    #[doc(hidden)]
    pub fn wiiflash_m41_set_local(&mut self, direct: Option<bool>) {
        self.pcm_direct = direct;
    }

    /// Creates a proxy that may be sent to a different thread.
    pub fn proxy(&self) -> AudioMixerProxy {
        AudioMixerProxy {
            sound_instances: Arc::clone(&self.sound_instances),
            volume: Arc::clone(&self.volume),
            num_output_channels: self.num_output_channels,
            output_memory: Arc::clone(&self.output_memory),
        }
    }

    /// Mixes audio into the given `output_buffer`.
    ///
    /// All playing sound instances will be sampled and mixed to fill `output_buffer`.
    /// `output_buffer` is expected to be in 2-channel interleaved format.
    pub fn mix<'a, T>(&mut self, output_buffer: &mut [T])
    where
        T: 'a
            + Default
            + dasp::Sample<Signed = T>
            + dasp::sample::ToSample<f32>
            + dasp::sample::FromSample<i16>,
    {
        let mut sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        let volume = *self.volume.read().expect("Cannot be called reentrant");
        let mut output_memory = self
            .output_memory
            .write()
            .expect("Cannot be called reentrant");
        Self::mix_audio::<T>(
            &mut sound_instances,
            volume,
            self.num_output_channels,
            output_buffer,
            &mut output_memory,
        );
    }

    /// Instantiate a seekable decoder for audio data with the given format.
    ///
    /// A seekable decoder is used for:
    ///  * "Event" sounds on the timeline with custom start/loop settings
    ///  * ActionScript sounds that may have a custom start and loop setting
    fn make_seekable_decoder(
        format: &swf::SoundFormat,
        data: Cursor<ArcAsRef>,
    ) -> Result<Box<dyn SeekableDecoder>, decoders::Error> {
        let decoder: Box<dyn SeekableDecoder> = match format.compression {
            AudioCompression::UncompressedUnknownEndian => {
                // Cross fingers that it's little endian.
                tracing::warn!("make_decoder: PCM sound is unknown endian; assuming little endian");
                Box::new(PcmDecoder::new(
                    data,
                    format.is_stereo,
                    format.sample_rate,
                    format.is_16_bit,
                ))
            }
            AudioCompression::Uncompressed => Box::new(PcmDecoder::new(
                data,
                format.is_stereo,
                format.sample_rate,
                format.is_16_bit,
            )),
            AudioCompression::Adpcm => Box::new(AdpcmDecoder::new(
                data,
                format.is_stereo,
                format.sample_rate,
            )?),
            #[cfg(feature = "mp3")]
            AudioCompression::Mp3 => Box::new(decoders::Mp3Decoder::new_seekable(data)?),
            #[cfg(feature = "nellymoser")]
            AudioCompression::Nellymoser => Box::new(decoders::NellymoserDecoder::new(
                data,
                format.sample_rate.into(),
            )),
            AudioCompression::G711ALawPCM => Box::new(G711ALawDecoder::new(data)),
            AudioCompression::G711MuLawPCM => Box::new(G711MuLawDecoder::new(data)),
            _ => return Err(decoders::Error::UnhandledCompression(format.compression)),
        };
        Ok(decoder)
    }

    /// Transforms a `Stream` into a new `Stream` that matches the output sample rate.
    fn make_resampler<S: Stream>(&self, mut stream: S) -> Resampled<S> {
        // TODO: Allow interpolator to be user-configurable?
        let left = stream.next();
        let right = stream.next();
        let sample_rate = stream.source_sample_rate().into();
        if wiiflash_m39_block_mix() {
            // Mission 39: same arithmetic as `Linear`, see `CachedLinear`.
            return Resampled::Cached(ConverterStream(dasp::signal::interpolate::Converter::from_hz_to_hz(
                stream,
                CachedLinear::new(left, right),
                sample_rate,
                self.output_sample_rate.into(),
            )));
        }
        let interpolator = dasp::interpolate::linear::Linear::new(left, right);
        Resampled::Original(ConverterStream(dasp::signal::interpolate::Converter::from_hz_to_hz(
            stream,
            interpolator,
            sample_rate,
            self.output_sample_rate.into(),
        )))
    }

    /// Creates a `Stream` for an "event" that decodes and resamples the audio stream to the
    /// output format.
    ///
    /// This also applies the custom envelope, start/end, and looping parameters from `settings`.
    fn make_stream_from_event_sound(
        &self,
        sound: &Sound,
        settings: &swf::SoundInfo,
        data: Cursor<ArcAsRef>,
    ) -> Result<Box<dyn Stream>, DecodeError> {
        // Instantiate a decoder for the compression that the sound data uses.
        let decoder = Self::make_seekable_decoder(&sound.format, data)?;

        // Wrap the decoder into an event sound stream (controls looping/envelope)
        let stream = EventSoundStream::new_with_settings(
            decoder,
            settings,
            sound.num_sample_frames,
            sound.skip_sample_frames,
        );
        // Resample the stream to the output sample rate.
        let stream = self.make_resampler(stream);
        if let Some(envelope) = &settings.envelope {
            let envelope_signal = EnvelopeSignal::new(&envelope[..], self.output_sample_rate);
            Ok(Box::new(MulAmpStream::new(stream, envelope_signal)) as Box<dyn Stream>)
        } else {
            Ok(Box::new(stream) as Box<dyn Stream>)
        }
    }

    /// Creates a `Stream` for a simple "event" sound that decodes and resamples the audio stream
    /// to the output format.
    ///
    /// This is used for cases where there is no custom envelope or looping on the sound instance.
    /// Otherwise, `AudioMixer::make_stream_from_event_sound` should be used.
    fn make_stream_from_simple_event_sound<R: 'static + std::io::Read + Send + Sync>(
        &self,
        format: &swf::SoundFormat,
        data_stream: R,
    ) -> Result<Box<dyn Stream>, DecodeError> {
        // Instantiate a decoder for the compression that the sound data uses.
        let decoder = decoders::make_decoder(format, data_stream)?;

        // Convert the `Decoder` to a `Stream`, and resample it to output sample rate.
        let stream = DecoderStream::new(decoder);
        let stream = self.make_resampler(stream);
        Ok(Box::new(stream))
    }

    /// Creates a `Stream` that decodes and resamples a timeline "stream" sound.
    fn make_stream_from_swf_slice(
        &self,
        stream_info: &swf::SoundStreamHead,
        data_stream: SwfSlice,
    ) -> Result<Box<dyn Stream>, DecodeError> {
        // Instantiate a decoder for the compression that the sound data uses.
        let clip_stream_decoder = decoders::make_stream_decoder(stream_info, data_stream)?;

        // Convert the `Decoder` to a `Stream`, and resample it to the output sample rate.
        let stream = DecoderStream::new(clip_stream_decoder);
        let stream = Box::new(self.make_resampler(stream));
        Ok(stream)
    }

    fn make_stream_from_buffer_substream(
        &self,
        stream_info: &SoundStreamInfo,
        data_stream: Substream,
    ) -> Result<Box<dyn Stream>, DecodeError> {
        // Instantiate a decoder for the compression that the sound data uses.
        let clip_stream_decoder = decoders::make_substream_decoder(stream_info, data_stream)?;

        // Convert the `Decoder` to a `Stream`, and resample it to the output sample rate.
        let stream = DecoderStream::new(clip_stream_decoder);
        let stream = Box::new(self.make_resampler(stream));
        Ok(stream)
    }

    /// Callback to the audio thread.
    /// Refill the output buffer by stepping through all active sounds
    /// and mixing in their output.
    fn mix_audio<'a, T>(
        sound_instances: &mut SlotMap<SoundInstanceHandle, SoundInstance>,
        volume: f32,
        num_channels: u8,
        mut output_buffer: &mut [T],
        output_memory: &mut CircBuf,
    ) where
        T: 'a
            + Default
            + dasp::Sample<Signed = T>
            + dasp::sample::ToSample<f32>
            + dasp::sample::FromSample<i16>,
    {
        use dasp::{
            Sample,
            frame::{Frame, Stereo},
        };
        use std::ops::DerefMut;

        // Adapt the volume for logarithmic hearing.
        let volume = ((10_f32.powf(81_f32.log10() * volume) - 1.0) / 80.0).to_sample();

        // For each sample, mix the samples from all active sound instances.
        for buf_frame in output_buffer
            .deref_mut()
            .chunks_exact_mut(num_channels.into())
        {
            let mut output_frame = Stereo::<T::Signed>::EQUILIBRIUM;
            for (_, sound) in sound_instances.iter_mut() {
                if sound.active && !sound.stream.is_exhausted() {
                    let sound_frame = sound.stream.next();
                    let [left_0, left_1] = sound_frame.mul_amp(sound.left_transform);
                    let [right_0, right_1] = sound_frame.mul_amp(sound.right_transform);
                    let mut sound_frame: Stereo<T> = [
                        Sample::add_amp(left_0, left_1).to_sample(),
                        Sample::add_amp(right_0, right_1).to_sample(),
                    ];
                    sound_frame = sound_frame.scale_amp(volume);

                    sound.range.0[0] = sound.range.0[0].min(sound_frame[0].to_sample());
                    sound.range.0[1] = sound.range.0[1].min(sound_frame[1].to_sample());

                    sound.range.1[0] = sound.range.1[0].max(sound_frame[0].to_sample());
                    sound.range.1[1] = sound.range.1[1].max(sound_frame[1].to_sample());

                    output_frame = output_frame.add_amp(sound_frame);
                } else {
                    sound.active = false;
                }
            }

            output_memory.push([output_frame[0].to_sample(), output_frame[1].to_sample()]);

            if output_memory.pos == 0 || output_memory.pos == 1024 {
                for (_, sound) in sound_instances.iter_mut() {
                    sound.update_peak();
                }
            }

            for (buf_sample, output_sample) in buf_frame.iter_mut().zip(output_frame.iter()) {
                *buf_sample = *output_sample;
            }
        }

        // Remove all dead sounds.
        sound_instances.retain(|_, sound| sound.active);
    }

    /// WiiFlash Mission 39: `mix_audio::<f32>` for 2 output channels, computed in blocks of frames: each voice
    /// fills a block of resampled frames with one virtual call, then the same per-frame arithmetic is applied and
    /// added to the block's sums. The result is identical to `mix_audio::<f32>`:
    /// - every frame still sums 0.0 + voice 1 + voice 2 + ... in slot order, in f32;
    /// - a voice that runs out stops at the same frame and is marked inactive, as in the per-frame loop;
    /// - blocks end where `output_memory.pos` reaches 0 or 1024, so peaks are taken at the same frames;
    /// - the transform arithmetic is dasp's (`mul_amp`, `add_amp`, `to_sample`, `scale_amp`) written out. When a
    ///   voice's transform is exactly [1, 0] / [0, 1], `mul_amp` gives back the sample (x/32768 * 1 * 32768 is
    ///   exact) and the other term is 0, so that work is skipped.
    fn mix_audio_block_f32(
        sound_instances: &mut SlotMap<SoundInstanceHandle, SoundInstance>,
        volume: f32,
        output_buffer: &mut [f32],
        output_memory: &mut CircBuf,
    ) {
        use dasp::Sample;
        const BLOCK: usize = 256;
        // Adapt the volume for logarithmic hearing (same expression as mix_audio).
        let volume: f32 = ((10_f32.powf(81_f32.log10() * volume) - 1.0) / 80.0).to_sample();
        #[inline(always)]
        fn mul_amp(s: i16, amp: f32) -> i16 {
            // dasp: (s.to_float_sample() * amp).to_sample::<i16>()
            ((s as f32 / 32_768.0) * amp * 32_768.0) as i16
        }
        let frames = output_buffer.len() / 2;
        let timing = wiiflash_m40::timing();
        let mut tmp = [[0i16; 2]; BLOCK];
        let mut acc = [[0f32; 2]; BLOCK];
        let mut done = 0;
        while done < frames {
            let pos = output_memory.pos;
            let to_boundary = if pos < 1024 { 1024 - pos } else { 2048 - pos };
            let seg = (frames - done).min(BLOCK).min(to_boundary);
            let acc = &mut acc[..seg];
            acc.fill([0.0; 2]);
            for (_, sound) in sound_instances.iter_mut() {
                if !sound.active {
                    continue;
                }
                let lt = sound.left_transform;
                let rt = sound.right_transform;
                if sound.wiiflash_kind == 3 {
                    // WiiFlash Mission 41: direct mixing (replay + resample + transform + mix in one loop).
                    let t0 = timing.then(std::time::Instant::now);
                    let mut range = sound.range;
                    if let Some(n) = sound.stream.wiiflash_mix_direct(&mut *acc, volume, lt, rt, &mut range) {
                        if let Some(t0) = t0 {
                            wiiflash_m41::add(1, t0.elapsed().as_nanos() as u32, n as u32);
                        }
                        sound.range = range;
                        if n < seg {
                            sound.active = false;
                        }
                        continue;
                    }
                }
                let n = if timing {
                    // WiiFlash Mission 40: source + resampler time per voice and block (decoder-fed vs cache-fed).
                    let t0 = std::time::Instant::now();
                    let n = sound.stream.fill_block(&mut tmp[..seg]);
                    wiiflash_m40::fill(sound.wiiflash_kind >= 2,t0.elapsed().as_nanos() as u32, n as u32);
                    n
                } else {
                    sound.stream.fill_block(&mut tmp[..seg])
                };
                let t_mix = timing.then(std::time::Instant::now);
                let (mut min, mut max) = sound.range;
                if lt == [1.0, 0.0] && rt == [0.0, 1.0] {
                    for (a, f) in acc[..n].iter_mut().zip(&tmp[..n]) {
                        let l = (f[0] as f32 / 32_768.0) * volume;
                        let r = (f[1] as f32 / 32_768.0) * volume;
                        min[0] = min[0].min(l);
                        min[1] = min[1].min(r);
                        max[0] = max[0].max(l);
                        max[1] = max[1].max(r);
                        a[0] += l;
                        a[1] += r;
                    }
                } else {
                    for (a, f) in acc[..n].iter_mut().zip(&tmp[..n]) {
                        let l = mul_amp(f[0], lt[0]).wrapping_add(mul_amp(f[1], lt[1]));
                        let r = mul_amp(f[0], rt[0]).wrapping_add(mul_amp(f[1], rt[1]));
                        let l = (l as f32 / 32_768.0) * volume;
                        let r = (r as f32 / 32_768.0) * volume;
                        min[0] = min[0].min(l);
                        min[1] = min[1].min(r);
                        max[0] = max[0].max(l);
                        max[1] = max[1].max(r);
                        a[0] += l;
                        a[1] += r;
                    }
                }
                sound.range = (min, max);
                if let Some(t0) = t_mix {
                    wiiflash_m41::add(0, t0.elapsed().as_nanos() as u32, n as u32);
                }
                if n < seg {
                    sound.active = false;
                }
            }
            for (o, a) in output_buffer[done * 2..(done + seg) * 2].chunks_exact_mut(2).zip(acc.iter()) {
                output_memory.push(*a);
                o[0] = a[0];
                o[1] = a[1];
            }
            // Blocks end at a peak boundary, so this is the frame at which mix_audio updates the peaks.
            if output_memory.pos == 0 || output_memory.pos == 1024 {
                for (_, sound) in sound_instances.iter_mut() {
                    sound.update_peak();
                }
            }
            done += seg;
        }
        // Remove all dead sounds.
        sound_instances.retain(|_, sound| sound.active);
    }

    /// WiiFlash Mission 39 PC benchmark helpers (not used by the player).
    /// Decodes a registered sound to the end with the decoder the simple event path uses; returns frames decoded.
    #[doc(hidden)]
    pub fn wiiflash_m39_decode_all(&self, h: SoundHandle) -> u64 {
        let sound = &self.sounds[h];
        let data = Cursor::new(ArcAsRef(sound.data.wiiflash_real().unwrap_or_else(|_| SoundBytes::Owned(Arc::new([])))));
        let Ok(dec) = decoders::make_decoder(&sound.format, data) else { return 0 };
        dec.count() as u64
    }

    /// The decoded frames of a sound as 16-bit little-endian PCM at the source rate (mono stays mono), for
    /// registering as an uncompressed sound in the benchmark. Returns (sample rate, is_stereo, frames, bytes).
    #[doc(hidden)]
    pub fn wiiflash_m39_decoded_pcm(&self, h: SoundHandle) -> Option<(u16, bool, u32, Vec<u8>)> {
        let sound = &self.sounds[h];
        let data = Cursor::new(ArcAsRef(sound.data.wiiflash_real().unwrap_or_else(|_| SoundBytes::Owned(Arc::new([])))));
        let dec = decoders::make_decoder(&sound.format, data).ok()?;
        let rate = dec.sample_rate();
        let stereo = dec.num_channels() == 2;
        let mut out = Vec::new();
        let mut n = 0u32;
        for f in dec {
            out.extend_from_slice(&f[0].to_le_bytes());
            if stereo {
                out.extend_from_slice(&f[1].to_le_bytes());
            }
            n += 1;
        }
        Some((rate, stereo, n, out))
    }

    /// Pulls up to `frames` output frames through the simple event stream (decoder + resampler), as the mixer would,
    /// without mixing. Returns frames produced.
    #[doc(hidden)]
    pub fn wiiflash_m39_resample(&self, h: SoundHandle, frames: usize, block: bool) -> usize {
        let sound = &self.sounds[h];
        let data = Cursor::new(ArcAsRef(sound.data.wiiflash_real().unwrap_or_else(|_| SoundBytes::Owned(Arc::new([])))));
        let Ok(mut s) = self.make_stream_from_simple_event_sound(&sound.format, data) else { return 0 };
        if block {
            let mut tmp = [[0i16; 2]; 256];
            let mut n = 0;
            let mut sum = 0i32;
            while n < frames {
                let k = s.fill_block(&mut tmp[..(frames - n).min(256)]);
                sum = sum.wrapping_add(tmp[..k].iter().map(|f| f[0] as i32).sum::<i32>());
                n += k;
                if k == 0 {
                    break;
                }
            }
            std::hint::black_box(sum);
            n
        } else {
            let mut n = 0;
            let mut sum = 0i32;
            while n < frames && !s.is_exhausted() {
                sum = sum.wrapping_add(s.next()[0] as i32);
                n += 1;
            }
            std::hint::black_box(sum);
            n
        }
    }

    pub fn get_sample_history(&self) -> [[f32; 2]; 1024] {
        let output_memory = self
            .output_memory
            .read()
            .expect("Cannot be called reentrant");

        *output_memory.get()
    }

    /// Registers an embedded SWF sound with the audio mixer.
    pub fn register_sound(&mut self, swf_sound: &swf::Sound) -> Result<SoundHandle, RegisterError> {
        self.register_sound_impl(swf_sound, None)
    }

    /// WiiFlash Mission 34: like `register_sound`, but when the payload lies inside `body` (the movie's retained SWF
    /// data) the sound references it instead of copying it. Same bytes, so decoding and playback are unchanged.
    /// A playing sound holds its own clone of the reference, so the bytes stay valid until it stops.
    pub fn register_sound_from_body(
        &mut self,
        swf_sound: &swf::Sound,
        body: &SwfSlice,
    ) -> Result<SoundHandle, RegisterError> {
        self.register_sound_impl(swf_sound, Some(body))
    }

    fn register_sound_impl(
        &mut self,
        swf_sound: &swf::Sound,
        body: Option<&SwfSlice>,
    ) -> Result<SoundHandle, RegisterError> {
        let _tag = crate::memtag::scope(crate::memtag::SOUND_DATA);
        // Slice off latency seek for MP3 data.
        let (skip_sample_frames, data) = if swf_sound.format.compression == AudioCompression::Mp3 {
            if swf_sound.data.len() < 2 {
                return Err(RegisterError::ShortMp3);
            }
            let skip_sample_frames = u16::from_le_bytes([swf_sound.data[0], swf_sound.data[1]]);
            (skip_sample_frames, &swf_sound.data[2..])
        } else {
            (0, swf_sound.data)
        };

        let sound = Sound {
            format: swf_sound.format.clone(),
            data: {
                crate::memtag::counters::add(&crate::memtag::counters::SOUND_BYTES, data.len());
                crate::memtag::counters::add(&crate::memtag::counters::SOUNDS, 1);
                match body.and_then(|b| b.exact_subslice(data)) {
                    Some(s) => SoundBytes::Body(s),
                    None => SoundBytes::Owned(Arc::from(data)),
                }
            },
            num_sample_frames: swf_sound.num_samples,
            skip_sample_frames,
            wiiflash_file: None,
        };
        Ok(self.sounds.insert(sound))
    }

    /// Registers an external MP3 with the audio mixer.
    #[cfg(feature = "mp3")]
    pub fn register_mp3(&mut self, data: &[u8]) -> Result<SoundHandle, DecodeError> {
        let _tag = crate::memtag::scope(crate::memtag::SOUND_DATA);
        crate::memtag::counters::add(&crate::memtag::counters::SOUND_BYTES, data.len());
        crate::memtag::counters::add(&crate::memtag::counters::SOUNDS, 1);
        let data: Arc<[u8]> = Arc::from(data);
        // Validate that this is actually MP3 data, and calculate duration and sample rate.
        let metadata = decoders::mp3_metadata(&data)?;
        let data = SoundBytes::Owned(data);
        let sound = Sound {
            format: swf::SoundFormat {
                compression: AudioCompression::Mp3,
                sample_rate: metadata.sample_rate,
                is_stereo: true,
                is_16_bit: true,
            },
            data,
            num_sample_frames: metadata.num_sample_frames,
            skip_sample_frames: 0,
            wiiflash_file: None,
        };
        Ok(self.sounds.insert(sound))
    }

    /// WiiFlash Mission 119 (S2): registers the external MP3 in `len` bytes from `offset` of the file at `path` without
    /// reading it into memory: only its first frame headers are read now (length and sample rate, exactly as
    /// `register_mp3` computes them); playing streams it from the file. The format is `register_mp3`'s.
    #[cfg(feature = "mp3")]
    pub fn wiiflash_register_mp3_file(
        &mut self,
        path: &std::path::Path,
        offset: u64,
        len: u64,
    ) -> Result<SoundHandle, DecodeError> {
        use super::wiiflash_m119 as m119;
        let r = Arc::new(m119::FileRef { path: path.to_path_buf(), offset, len: len.min(m119::MAX_FILE) });
        let (sample_rate, num_sample_frames, channels) = m119::metadata(&r)?;
        crate::memtag::counters::add(&crate::memtag::counters::SOUNDS, 1);
        m119::STATS.registered.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let sound = Sound {
            format: swf::SoundFormat {
                compression: AudioCompression::Mp3,
                sample_rate,
                is_stereo: true,
                is_16_bit: true,
            },
            data: SoundBytes::Owned(Arc::new([])),
            num_sample_frames,
            skip_sample_frames: 0,
            wiiflash_file: Some((r, channels)),
        };
        Ok(self.sounds.insert(sound))
    }

    #[cfg(not(feature = "mp3"))]
    pub fn wiiflash_register_mp3_file(
        &mut self,
        _path: &std::path::Path,
        _offset: u64,
        _len: u64,
    ) -> Result<SoundHandle, DecodeError> {
        Err(decoders::Error::UnhandledCompression(AudioCompression::Mp3))
    }

    /// WiiFlash Mission 119 (S2/S5): the stream of a file sound (`start_sound`'s two paths with a lazily opened file
    /// decoder; never the Mission 40 PCM cache). Refused when MAX_STREAMS file sounds are playing.
    #[cfg(feature = "mp3")]
    fn wiiflash_m119_start(
        &self,
        sound: &Sound,
        settings: &swf::SoundInfo,
    ) -> Result<Box<dyn Stream>, DecodeError> {
        use super::wiiflash_m119 as m119;
        let (r, channels) = sound.wiiflash_file.as_ref().expect("file sound");
        if m119::STATS.open.load(std::sync::atomic::Ordering::Relaxed) >= m119::MAX_STREAMS {
            // S5: MAX_STREAMS files are open: this play reads its file whole into memory (as before Mission 119; the
            // bytes live only as long as this sound plays). Refused only when that memory is not there.
            let bytes = m119::read_whole(r).map_err(|e| {
                m119::STATS.refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                m119::log(format!("M119 stream {}: {} streams playing and {e}; not played", r.name(), m119::MAX_STREAMS));
                decoders::Error::WiiflashMedia("M119 stream limit".into())
            })?;
            m119::STATS.in_memory.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let data = Cursor::new(ArcAsRef(SoundBytes::wiiflash_read(bytes)));
            return if sound.skip_sample_frames == 0
                && settings.in_sample.is_none()
                && settings.out_sample.is_none()
                && settings.num_loops <= 1
                && settings.envelope.is_none()
            {
                self.make_stream_from_simple_event_sound(&sound.format, data)
            } else {
                self.make_stream_from_event_sound(sound, settings, data)
            };
        }
        let mut dec = m119::LazyMp3::new(r.clone(), sound.format.sample_rate, *channels);
        dec.prepare();
        if sound.skip_sample_frames == 0
            && settings.in_sample.is_none()
            && settings.out_sample.is_none()
            && settings.num_loops <= 1
            && settings.envelope.is_none()
        {
            let stream = DecoderStream::new(Box::new(dec) as Box<dyn Decoder>);
            return Ok(Box::new(self.make_resampler(stream)));
        }
        let stream = EventSoundStream::new_with_settings(
            Box::new(dec),
            settings,
            sound.num_sample_frames,
            sound.skip_sample_frames,
        );
        let stream = self.make_resampler(stream);
        if let Some(envelope) = &settings.envelope {
            let envelope_signal = EnvelopeSignal::new(&envelope[..], self.output_sample_rate);
            Ok(Box::new(MulAmpStream::new(stream, envelope_signal)) as Box<dyn Stream>)
        } else {
            Ok(Box::new(stream) as Box<dyn Stream>)
        }
    }

    #[cfg(not(feature = "mp3"))]
    pub fn register_mp3(&mut self, _data: &[u8]) -> Result<SoundHandle, DecodeError> {
        Err(decoders::Error::UnhandledCompression(AudioCompression::Mp3))
    }

    /// Starts a timeline audio stream.
    pub fn start_stream(
        &mut self,
        clip_data: SwfSlice,
        stream_info: &swf::SoundStreamHead,
    ) -> Result<SoundInstanceHandle, DecodeError> {
        // The audio data for stream sounds is distributed among the frames of a
        // movie clip. The stream tag reader will parse through the SWF and
        // feed the decoder audio data on the fly.
        let stream = self.make_stream_from_swf_slice(stream_info, clip_data)?;

        let mut sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        let handle = sound_instances.insert(SoundInstance::new_stream(stream));
        Ok(handle)
    }

    /// Starts a sound.
    ///
    /// The sound must have been registered using `AudioMixer::register_sound`.
    pub fn start_sound(
        &mut self,
        sound_handle: SoundHandle,
        settings: &swf::SoundInfo,
    ) -> Result<SoundInstanceHandle, DecodeError> {
        let sound = &self.sounds[sound_handle];
        #[cfg(feature = "mp3")]
        if sound.wiiflash_file.is_some() {
            // WiiFlash Mission 119 (S2): played from the SD card.
            let stream = self.wiiflash_m119_start(sound, settings)?;
            let mut sound_instances = self
                .sound_instances
                .lock()
                .expect("Cannot be called reentrant");
            return Ok(sound_instances.insert(SoundInstance::new_sound(sound_handle, stream)));
        }
        let data = Cursor::new(ArcAsRef(sound.data.wiiflash_real()?));
        let mut wiiflash_kind = 0;
        // Create a stream that decodes and resamples the sound.
        let stream = if self.pcm_force.unwrap_or_else(wiiflash_m40::cache_on) {
            // WiiFlash Mission 40: same streams, the source possibly replayed from or recorded into the PCM cache.
            let simple = sound.skip_sample_frames == 0
                && settings.in_sample.is_none()
                && settings.out_sample.is_none()
                && settings.num_loops <= 1
                && settings.envelope.is_none();
            let (s, k) = self.m40_start(sound_handle, simple, settings, data)?;
            wiiflash_kind = k;
            s
        } else if sound.skip_sample_frames == 0
            && settings.in_sample.is_none()
            && settings.out_sample.is_none()
            && settings.num_loops <= 1
            && settings.envelope.is_none()
        {
            // For simple event sounds, use a standard decoder stream.
            self.make_stream_from_simple_event_sound(&sound.format, data)?
        } else {
            // For event sounds with envelopes/other properties, wrap it in `EventSoundStream`.
            self.make_stream_from_event_sound(sound, settings, data)?
        };

        // Add sound instance to active list.
        let mut sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        let mut instance = SoundInstance::new_sound(sound_handle, stream);
        instance.wiiflash_kind = wiiflash_kind;
        let handle = sound_instances.insert(instance);
        Ok(handle)
    }

    /// WiiFlash Mission 40: builds the event-sound stream exactly as `start_sound` does (simple: DecoderStream; else
    /// EventSoundStream; then the resampler and the envelope), with the source stream replayed from the cache on a hit,
    /// or recorded during playback on a cacheable miss. Returns the stream and its kind (0 plain, 1 recording, 2 replay).
    fn m40_start(
        &self,
        h: SoundHandle,
        simple: bool,
        settings: &swf::SoundInfo,
        data: Cursor<ArcAsRef>,
    ) -> Result<(Box<dyn Stream>, u8), DecodeError> {
        use std::sync::atomic::Ordering::Relaxed;
        use wiiflash_m40 as c;
        enum Plan {
            Hit(Arc<PcmTrace>),
            Record(Arc<PcmToken>, usize),
            Plain,
            /// WiiFlash Mission 93: decode now (another voice of this key is still recording), then play as a hit.
            Predecode(Arc<PcmToken>, usize),
        }
        let sound = &self.sounds[h];
        let key = PcmKey {
            sound: h,
            simple,
            in_s: if simple { None } else { settings.in_sample },
            out_s: if simple { None } else { settings.out_sample },
            loops: if simple { 1 } else { settings.num_loops },
        };
        c::bump(&c::STARTS);
        let budget = c::budget() as u64;
        // Upper estimate of source frames: the sound plus MP3 padding, times the loop count (event path).
        let per_loop = sound.num_sample_frames as u64 + sound.skip_sample_frames as u64 + 2 * 1152 + 576;
        let est = per_loop * if simple { 1 } else { settings.num_loops.max(1) as u64 };
        let bpf: u64 = if sound.format.is_stereo { 4 } else { 2 };
        let comp_ok = self.pcm_all_formats
            || matches!(sound.format.compression, AudioCompression::Mp3 | AudioCompression::Nellymoser);
        let plan = {
            let mut cache = self.pcm_cache.lock().expect("pcm cache");
            let cache = &mut *cache;
            let mut failed = Vec::new();
            cache.pending.retain(|(k, tok)| {
                if Arc::strong_count(tok) > 1 {
                    return true;
                }
                if tok.failed.load(Relaxed) {
                    failed.push(*k);
                }
                false
            });
            for k in failed {
                if let Some(s) = cache.stats.iter_mut().find(|s| s.key == k) {
                    s.failed = true;
                }
            }
            let si = cache.stat(key, sound);
            cache.stats[si].plays += 1;
            if let Some(e) = cache.entries.iter_mut().find(|e| e.key == key) {
                cache.tick = cache.tick.wrapping_add(1);
                e.last = cache.tick;
                cache.stats[si].hits += 1;
                c::bump(&c::HITS);
                Plan::Hit(Arc::clone(&e.trace))
            } else if !comp_ok || est * bpf > budget / 2 || cache.stats[si].failed {
                c::bump(&c::UNCACHEABLE);
                Plan::Plain
            } else if cache.stats[si].plays >= 2
                && cache.pending.iter().any(|(k, _)| *k == key)
                && wiiflash_m93_audio::on()
                && est * bpf <= wiiflash_m93_audio::MAX_BYTES
                && c::PENDING_BYTES.load(Relaxed) as u64 + est * bpf <= budget / 2
            {
                // Mission 93: an overlapping repeat while the recording voice still plays (see wiiflash_m93_audio).
                c::bump(&c::MISSES);
                let tok = Arc::new(PcmToken { failed: std::sync::atomic::AtomicBool::new(false) });
                Plan::Predecode(tok, est as usize)
            } else if cache.stats[si].plays < 2
                || cache.pending.iter().any(|(k, _)| *k == key)
                || c::PENDING_BYTES.load(Relaxed) as u64 + est * bpf > budget / 2
            {
                // First play (only sounds played again are recorded), another voice is already recording this sound,
                // or recordings in progress would exceed half the budget.
                c::bump(&c::MISSES);
                Plan::Plain
            } else {
                c::bump(&c::MISSES);
                let tok = Arc::new(PcmToken { failed: std::sync::atomic::AtomicBool::new(false) });
                cache.pending.push((key, Arc::clone(&tok)));
                Plan::Record(tok, est as usize)
            }
        };
        let env = settings.envelope.as_deref();
        match plan {
            Plan::Hit(t) => {
                // WiiFlash Mission 41: direct mixing for cache hits without envelope (block mixer only).
                if env.is_none() && wiiflash_m39_block_mix() && self.pcm_direct.unwrap_or_else(wiiflash_m41::direct) {
                    c::bump(&wiiflash_m41::DIRECT_STARTS);
                    return Ok((Box::new(DirectReplay::new(Replay::new(t), self.output_sample_rate)), 3));
                }
                Ok((self.m40_finish(Replay::new(t), env), 2))
            }
            Plan::Plain => {
                let s = if simple {
                    self.make_stream_from_simple_event_sound(&sound.format, data)?
                } else {
                    self.make_stream_from_event_sound(sound, settings, data)?
                };
                Ok((s, 0))
            }
            Plan::Predecode(tok, cap) => {
                let t0 = std::time::Instant::now();
                let cache = Arc::clone(&self.pcm_cache);
                let mono = !sound.format.is_stereo;
                let tok_seen = Arc::clone(&tok);
                // output frames of the whole sound at the lowest SWF rate (5512 Hz) to 48 kHz, plus slack
                let max_out = (cap as u64 + 16) * (self.output_sample_rate as u64 / 5000 + 1) + 64;
                if simple {
                    let src = DecoderStream::new(decoders::make_decoder(&sound.format, data.clone())?);
                    let r = Recorder::new(src, key, cache, tok, cap, mono);
                    if r.rec.is_some() { wiiflash_m93_drain(self.make_resampler(r), max_out); } // M138: declined = no decode
                } else {
                    let decoder = Self::make_seekable_decoder(&sound.format, data.clone())?;
                    let src = EventSoundStream::new_with_settings(decoder, settings, sound.num_sample_frames, sound.skip_sample_frames);
                    let r = Recorder::new(src, key, cache, tok, cap, mono);
                    if r.rec.is_some() { wiiflash_m93_drain(self.make_resampler(r), max_out); } // M138: declined = no decode
                }
                let hit = {
                    let mut cache = self.pcm_cache.lock().expect("pcm cache");
                    let cache = &mut *cache;
                    if tok_seen.failed.load(Relaxed) {
                        // overflowed or not cacheable: never decoded at once again (M40 marks recordings the same way)
                        if let Some(s) = cache.stats.iter_mut().find(|s| s.key == key) {
                            s.failed = true;
                        }
                    }
                    cache.tick = cache.tick.wrapping_add(1);
                    let tick = cache.tick;
                    cache.entries.iter_mut().find(|e| e.key == key).map(|e| {
                        e.last = tick;
                        Arc::clone(&e.trace)
                    })
                };
                wiiflash_m93_audio::note(t0.elapsed().as_micros().min(u32::MAX as u128) as u32, hit.is_some());
                match hit {
                    Some(t) => {
                        if env.is_none() && wiiflash_m39_block_mix() && self.pcm_direct.unwrap_or_else(wiiflash_m41::direct) {
                            c::bump(&wiiflash_m41::DIRECT_STARTS);
                            return Ok((Box::new(DirectReplay::new(Replay::new(t), self.output_sample_rate)), 3));
                        }
                        Ok((self.m40_finish(Replay::new(t), env), 2))
                    }
                    None => {
                        // not cached (overflow, invalid trace or cache busy): the M40 plain voice
                        let s = if simple {
                            self.make_stream_from_simple_event_sound(&sound.format, data)?
                        } else {
                            self.make_stream_from_event_sound(sound, settings, data)?
                        };
                        Ok((s, 0))
                    }
                }
            }
            Plan::Record(tok, cap) => {
                let cache = Arc::clone(&self.pcm_cache);
                if simple {
                    let src = DecoderStream::new(decoders::make_decoder(&sound.format, data)?);
                    Ok((self.m40_finish(Recorder::new(src, key, cache, tok, cap, !sound.format.is_stereo), None), 1))
                } else {
                    let decoder = Self::make_seekable_decoder(&sound.format, data)?;
                    let src = EventSoundStream::new_with_settings(
                        decoder,
                        settings,
                        sound.num_sample_frames,
                        sound.skip_sample_frames,
                    );
                    Ok((self.m40_finish(Recorder::new(src, key, cache, tok, cap, !sound.format.is_stereo), env), 1))
                }
            }
        }
    }

    /// Resampler, then the envelope if any: the same wrapping as `make_stream_from_event_sound`.
    fn m40_finish<S: Stream + 'static>(&self, s: S, env: Option<&[swf::SoundEnvelopePoint]>) -> Box<dyn Stream> {
        let stream = self.make_resampler(s);
        if let Some(envelope) = env {
            let envelope_signal = EnvelopeSignal::new(envelope, self.output_sample_rate);
            Box::new(MulAmpStream::new(stream, envelope_signal))
        } else {
            Box::new(stream)
        }
    }

    /// WiiFlash Mission 40 (PC tools): per-key cache statistics, most played first.
    #[doc(hidden)]
    pub fn wiiflash_m40_cache_table(&self) -> Vec<String> {
        m40_table(&self.pcm_cache)
    }
}

/// WiiFlash Mission 40: the newest mixer's cache, for diagnostics (`wiiflash_m40_last_table`).
static M40_LAST: Mutex<Option<std::sync::Weak<Mutex<PcmCache>>>> = Mutex::new(None);

/// WiiFlash Mission 142 (A2): see crate::wiiflash_m142::prewarm.
pub fn m142_prewarm() {
    drop(M40_LAST.lock());
}

/// WiiFlash Mission 96: game-session boundaries. Nothing allocated while a game is loaded may stay allocated after its
/// unload: a surviving block placed above that game's SWF body keeps the freed body (often the largest block in the
/// heap) from joining the free memory around it, so the next large SWF cannot get one block (owner's M95 Super Smash
/// Flash load after Super Mario 63: "largest free block 18889 KiB" = SM63's body). Found with the lifecycle survivor
/// tracer (src/bin/lifecycle-m96.rs): M40_LAST's Weak kept the mixer cache's Arc allocation, swf::read's M62 working
/// list stayed allocated, and symphonia's lazily built MP3 tables (codec registry, Huffman codebooks) were created by
/// the first game that played an MP3.
pub mod wiiflash_m96 {
    use super::*;
    /// true = M96 session-boundary rules on (sd:/wiiflash/m96-off.txt or m96-session-off.txt = M95 behaviour).
    pub static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

    /// At unload, after the player is dropped: forget the last mixer's cache (its Weak kept the Arc's allocation) and
    /// free swf::read's working list. Returns the bytes released by the working list.
    pub fn session_end() -> usize {
        if !ON.load(std::sync::atomic::Ordering::Relaxed) {
            return 0;
        }
        if let Ok(mut l) = M40_LAST.lock() {
            *l = None;
        }
        swf::read::wiiflash_m96_release_work()
    }

    /// One MPEG-1 Layer III frame (48 kHz, 32 kbit/s, mono, 96 bytes) whose two granules each hold one Huffman pair
    /// (table 1) and one count1 quadruple (table A), all zero: decoding it is silence, but it makes symphonia build
    /// the tables it builds once per process (codec registry, big-value and quad codebooks) exactly as a game's first
    /// MP3 sound would. Built here, not taken from any file.
    pub fn silent_mp3_frame() -> [u8; 96] {
        let mut f = [0u8; 96];
        f[..4].copy_from_slice(&[0xFF, 0xFB, 0x14, 0xC0]); // sync, MPEG-1, Layer III, no CRC | 32 kbit/s, 48 kHz | mono
        // side information (17 bytes): main_data_begin 0, private 0, scfsi 0, then per granule (59 bits):
        // part2_3_length 2, big_values 1, global_gain 210, scalefac_compress 0, window_switching 0, table_select 1/0/0,
        // region0_count 0, region1_count 0, preflag 0, scalefac_scale 0, count1table_select 0
        let mut bits: Vec<(u32, u32)> = vec![(0, 9), (0, 5), (0, 4)];
        for _ in 0..2 {
            bits.extend_from_slice(&[(2, 12), (1, 9), (210, 8), (0, 4), (0, 1), (1, 5), (0, 5), (0, 5), (0, 4), (0, 3), (0, 1), (0, 1), (0, 1)]);
        }
        let mut pos = 32usize;
        for (v, n) in bits {
            for i in (0..n).rev() {
                if (v >> i) & 1 == 1 {
                    f[pos / 8] |= 0x80 >> (pos % 8);
                }
                pos += 1;
            }
        }
        debug_assert_eq!(pos, 32 + 136);
        // main data: per granule "1" (table 1 pair 0,0) + "1" (quad table A 0,0,0,0)
        f[21] = 0xF0;
        f
    }

    /// At startup, before any game: decode a few silent frames (above) with the decoder games use, so the one-time
    /// tables are allocated now (low in the heap, with the other start-up blocks) instead of during the first game.
    /// Returns the number of samples decoded (0 = the decoder refused; nothing else depends on it).
    #[cfg(feature = "mp3")]
    pub fn warm_up() -> usize {
        if !ON.load(std::sync::atomic::Ordering::Relaxed) {
            return 0;
        }
        let one = silent_mp3_frame();
        let mut data = Vec::with_capacity(one.len() * 4);
        for _ in 0..4 {
            data.extend_from_slice(&one);
        }
        match crate::backend::audio::decoders::Mp3Decoder::new(std::io::Cursor::new(data)) {
            Ok(d) => d.count(),
            Err(_) => 0,
        }
    }
}

/// WiiFlash Mission 40 (PC tools): `wiiflash_m40_cache_table` of the most recently created mixer, if it still exists.
#[doc(hidden)]
pub fn wiiflash_m40_last_table() -> Vec<String> {
    let w = M40_LAST.lock().ok().and_then(|g| g.clone());
    w.and_then(|w| w.upgrade()).map(|c| m40_table(&c)).unwrap_or_default()
}

fn m40_table(cache: &Mutex<PcmCache>) -> Vec<String> {
    {
        let c = cache.lock().expect("pcm cache");
        let mut v: Vec<&PcmStat> = c.stats.iter().collect();
        v.sort_by(|a, b| b.plays.cmp(&a.plays));
        v.iter()
            .map(|s| {
                let cached = c.entries.iter().any(|e| e.key == s.key);
                format!(
                    "{:?} comp {} rate {} nsf {} skip {} {} in {:?} out {:?} loops {} | plays {} hits {} | recorded frames {} bytes {} {}{}",
                    s.key.sound, s.comp, s.rate, s.nsf, s.skip, if s.key.simple { "simple" } else { "event" },
                    s.key.in_s, s.key.out_s, s.key.loops, s.plays, s.hits, s.frames, s.bytes,
                    if cached { "CACHED" } else { "-" }, if s.failed { " FAILED" } else { "" }
                )
            })
            .collect()
    }
}

impl AudioMixer {
    /// Starts a `Substream` backed audio stream.
    pub fn start_substream(
        &mut self,
        stream_data: Substream,
        stream_info: &SoundStreamInfo,
    ) -> Result<SoundInstanceHandle, DecodeError> {
        // The audio data for substream sounds is already de-multiplexed by the
        // caller. The substream tag reader will feed the decoder audio data
        // from each chunk.
        let stream = self.make_stream_from_buffer_substream(stream_info, stream_data)?;

        let mut sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        let handle = sound_instances.insert(SoundInstance::new_stream(stream));
        Ok(handle)
    }

    /// Stops a playing sound instance.
    pub fn stop_sound(&mut self, sound: SoundInstanceHandle) {
        let mut sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        sound_instances.remove(sound);
    }

    pub fn stop_all_sounds(&mut self) {
        let mut sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        sound_instances.clear();
    }

    /// Returns the position of a playing sound in milliseconds.
    ///
    ////// Returns `None` if the sound is no longer playing.
    pub fn get_sound_position(&self, instance: SoundInstanceHandle) -> Option<f64> {
        let sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        sound_instances.get(instance).map(|instance| {
            // Get the current sample position from the underlying audio source.
            let num_sample_frames: f64 = instance.stream.source_position().into();
            let sample_rate: f64 = instance.stream.source_sample_rate().into();
            num_sample_frames * 1000.0 / sample_rate
        })
    }

    pub fn get_sound_peak(&self, instance: SoundInstanceHandle) -> Option<[f32; 2]> {
        let sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        sound_instances.get(instance).map(|instance| instance.peak)
    }

    /// Returns the duration of a registered sound.
    ///
    /// Returns `None` if the sound is not registered or invalid.
    pub fn get_sound_duration(&self, sound: SoundHandle) -> Option<FloatDuration> {
        if let Some(sound) = self.sounds.get(sound) {
            // AS duration does not subtract `skip_sample_frames`.
            let num_sample_frames: f64 = sound.num_sample_frames.into();
            let sample_rate: f64 = sound.format.sample_rate.into();
            let ms = num_sample_frames * 1000.0 / sample_rate;
            Some(FloatDuration::from_millis(ms))
        } else {
            None
        }
    }

    pub fn get_sound_size(&self, sound: SoundHandle) -> Option<u32> {
        // WiiFlash Mission 118 (R4): a media marker reports the length of the real payload
        // WiiFlash Mission 119 (S2): a file sound reports its file length
        self.sounds.get(sound).map(|s| match &s.wiiflash_file {
            Some((r, _)) => r.len as u32,
            None => swf::wiiflash_spill::marker(s.data.as_ref()).map_or(s.data.as_ref().len() as u32, |(_, len)| len),
        })
    }

    pub fn get_sound_format(&self, sound: SoundHandle) -> Option<&swf::SoundFormat> {
        self.sounds.get(sound).map(|s| &s.format)
    }

    /// Sets the sound transform for the given playing sound.
    pub fn set_sound_transform(
        &mut self,
        instance: SoundInstanceHandle,
        transform: SoundTransform,
    ) {
        let mut sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        if let Some(instance) = sound_instances.get_mut(instance) {
            instance.left_transform = [transform.left_to_left, transform.right_to_left];
            instance.right_transform = [transform.left_to_right, transform.right_to_right];
        }
    }

    pub fn volume(&self) -> f32 {
        *self.volume.read().expect("Cannot be called reentrant")
    }

    pub fn set_volume(&mut self, volume: f32) {
        *self.volume.write().expect("Cannot be called reentrant") = volume
    }
}

/// A thread-safe proxy to the main `AudioMixer`, allowing for mixing audio from a different thread.
///
/// An `AudioMixerProxy` can be created via `AudioMixer::proxy`. The proxy can be sent to another thread
/// to perform audio mixing on a different thread.
pub struct AudioMixerProxy {
    /// The list of actively playing sound instances.
    sound_instances: Arc<Mutex<SlotMap<SoundInstanceHandle, SoundInstance>>>,

    /// The master volume of the audio from [0.0, 1.0].
    volume: Arc<RwLock<f32>>,

    /// The number of channels in the output stream. Must be 1 or 2.
    num_output_channels: u8,

    output_memory: Arc<RwLock<CircBuf>>,
}

impl AudioMixerProxy {
    /// Mixes audio into the given `output_buffer`.
    ///
    /// All playing sound instances will be sampled and mixed to fill `output_buffer`.
    /// `output_buffer` is expected to be in 2-channel interleaved format.
    pub fn mix<'a, T>(&self, output_buffer: &mut [T])
    where
        T: 'a
            + Default
            + dasp::Sample<Signed = T>
            + dasp::sample::ToSample<f32>
            + dasp::sample::FromSample<i16>,
    {
        let mut sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        let volume = *self.volume.read().expect("Cannot be called reentrant");
        let mut output_memory = self
            .output_memory
            .write()
            .expect("Cannot be called reentrant");
        AudioMixer::mix_audio::<T>(
            &mut sound_instances,
            volume,
            self.num_output_channels,
            output_buffer,
            &mut output_memory,
        )
    }

    /// WiiFlash Mission 39: `mix::<f32>`, by the block mixer when the Mission 39 switch is on (same samples, see
    /// `mix_audio_block_f32`), otherwise by the Mission 37 per-frame loop. Also records voice statistics.
    pub fn mix_f32(&self, output_buffer: &mut [f32]) {
        let mut sound_instances = self
            .sound_instances
            .lock()
            .expect("Cannot be called reentrant");
        let voices = sound_instances.values().filter(|s| s.active).count() as u32;
        wiiflash_m39_voices::record(voices, (output_buffer.len() / 2) as u32);
        let volume = *self.volume.read().expect("Cannot be called reentrant");
        let mut output_memory = self
            .output_memory
            .write()
            .expect("Cannot be called reentrant");
        if self.num_output_channels == 2 && wiiflash_m39_block_mix() {
            AudioMixer::mix_audio_block_f32(&mut sound_instances, volume, output_buffer, &mut output_memory)
        } else {
            AudioMixer::mix_audio::<f32>(
                &mut sound_instances,
                volume,
                self.num_output_channels,
                output_buffer,
                &mut output_memory,
            )
        }
    }
}

/// A dummy wrapper struct to implement `AsRef<[u8]>` for `Arc<Vec<u8>>`.
/// Not having this trait causes problems when trying to use `Cursor<Vec<u8>>`.
/// WiiFlash Mission 93: Clone (a reference-count increment) for the synchronous decode of `Plan::Predecode`.
#[derive(Clone)]
struct ArcAsRef(SoundBytes);

/// WiiFlash Mission 34: the payload of a registered sound. `Owned` is the copy made before Mission 34 (still used for
/// external MP3s and anything not inside the SWF data); `Body` references the movie's retained uncompressed SWF data.
/// Both are reference-counted, so every clone (one per playing instance) keeps the bytes alive.
#[derive(Clone)]
enum SoundBytes {
    Owned(Arc<[u8]>),
    Body(SwfSlice),
    /// WiiFlash Mission 121: bytes read from the SD card (M118 media marker, M119 whole-file read), kept in the Vec they
    /// were read into. `Arc::from(Vec)` would copy them into a new allocation of the same size while the Vec is still
    /// alive (a 2x peak: Run 3's 1,008,640 B music start failed on that copy in Dolphin). Same bytes, no copy.
    Read(Arc<Vec<u8>>),
}

impl SoundBytes {
    /// Mission 121: wraps bytes read into a Vec (no copy unless m121-nocopy-off).
    fn wiiflash_read(v: Vec<u8>) -> SoundBytes {
        if super::wiiflash_m119::M121_NOCOPY.load(std::sync::atomic::Ordering::Relaxed) {
            SoundBytes::Read(Arc::new(v))
        } else {
            SoundBytes::Owned(Arc::from(v))
        }
    }
}

impl SoundBytes {
    /// WiiFlash Mission 118 (R4): the bytes a decoder may read: a media marker is read from the SD card here (on the
    /// thread that starts the sound), never by the mixer thread. Anything else is a cheap clone.
    fn wiiflash_real(&self) -> Result<SoundBytes, decoders::Error> {
        match swf::wiiflash_spill::resolve(self.as_ref()) {
            Ok(std::borrow::Cow::Borrowed(_)) => Ok(self.clone()),
            Ok(std::borrow::Cow::Owned(v)) => Ok(SoundBytes::wiiflash_read(v)),
            Err(e) => Err(decoders::Error::WiiflashMedia(e)),
        }
    }
}

impl AsRef<[u8]> for SoundBytes {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        match self {
            SoundBytes::Owned(a) => a,
            SoundBytes::Body(s) => s.data(),
            SoundBytes::Read(v) => v,
        }
    }
}

impl AsRef<[u8]> for ArcAsRef {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
}

impl Default for ArcAsRef {
    fn default() -> Self {
        ArcAsRef(SoundBytes::Owned(Arc::new([])))
    }
}

/// A stream for event sound instances with custom envelopes, start/end point, or loop settings.
struct EventSoundStream {
    decoder: Box<dyn SeekableDecoder>,
    num_loops: u16,
    start_sample_frame: u32,
    end_sample_frame: Option<u32>,
    cur_sample_frame: u32,
    skip_sample_frames: u32,
    is_exhausted: bool,
}

impl EventSoundStream {
    fn new_with_settings(
        decoder: Box<dyn SeekableDecoder>,
        settings: &swf::SoundInfo,
        num_sample_frames: u32,
        skip_sample_frames: u16,
    ) -> Self {
        let skip_sample_frames: u32 = skip_sample_frames.into();
        let sample_divisor = 44100.0 / f64::from(decoder.sample_rate());
        let start_sample_frame = (f64::from(settings.in_sample.unwrap_or(0)) / sample_divisor)
            as u32
            + skip_sample_frames;
        let end_sample_frame = settings
            .out_sample
            .map(|n| (f64::from(n) / sample_divisor) as u32)
            .unwrap_or(num_sample_frames)
            + skip_sample_frames;

        let mut stream = Self {
            decoder,
            num_loops: settings.num_loops,
            start_sample_frame,
            end_sample_frame: Some(end_sample_frame),
            cur_sample_frame: start_sample_frame,
            skip_sample_frames,
            is_exhausted: false,
        };
        stream.next_loop();
        stream
    }

    /// Resets the decoder to the start point of the loop.
    fn next_loop(&mut self) {
        if self.num_loops > 0 {
            self.num_loops -= 1;
            self.decoder.seek_to_sample_frame(self.start_sample_frame);
            self.cur_sample_frame = self.start_sample_frame;
        } else {
            self.is_exhausted = true;
        }
    }
}

impl dasp::signal::Signal for EventSoundStream {
    type Frame = [i16; 2];

    #[inline]
    fn next(&mut self) -> Self::Frame {
        // Loop the sound if necessary, and get the next frame.
        if !self.is_exhausted {
            if let Some(frame) = self.decoder.next() {
                self.cur_sample_frame += 1;
                if let Some(end) = self.end_sample_frame
                    && self.cur_sample_frame > end
                {
                    self.next_loop();
                }
                frame
            } else {
                self.next_loop();
                self.next()
            }
        } else {
            [0, 0]
        }
    }

    #[inline]
    fn is_exhausted(&self) -> bool {
        self.is_exhausted
    }
}

impl Stream for EventSoundStream {
    #[inline]
    fn source_position(&self) -> u32 {
        self.cur_sample_frame
            .saturating_sub(self.skip_sample_frames)
    }

    #[inline]
    fn source_sample_rate(&self) -> u16 {
        self.decoder.sample_rate()
    }
}

/// A stream that converts a source stream to a different sample rate.
struct ConverterStream<S, I>(dasp::signal::interpolate::Converter<S, I>)
where
    S: Stream,
    I: dasp::interpolate::Interpolator<Frame = [i16; 2]>;

impl<S, I> Stream for ConverterStream<S, I>
where
    S: Stream,
    I: dasp::interpolate::Interpolator<Frame = [i16; 2]> + Send + Sync,
{
    #[inline]
    fn source_position(&self) -> u32 {
        self.0.source().source_position()
    }

    #[inline]
    fn source_sample_rate(&self) -> u16 {
        self.0.source().source_sample_rate()
    }
}

impl<S, I> dasp::signal::Signal for ConverterStream<S, I>
where
    S: Stream,
    I: dasp::interpolate::Interpolator<Frame = [i16; 2]> + Send + Sync,
{
    type Frame = [i16; 2];

    #[inline]
    fn next(&mut self) -> [i16; 2] {
        self.0.next()
    }

    #[inline]
    fn is_exhausted(&self) -> bool {
        self.0.is_exhausted()
    }
}

/// WiiFlash Mission 39: the resampler chosen when the sound starts (see `make_resampler`). `fill_block` matches once per
/// block, then runs the chosen converter's loop with static calls.
enum Resampled<S: Stream> {
    Cached(ConverterStream<S, CachedLinear>),
    Original(ConverterStream<S, dasp::interpolate::linear::Linear<[i16; 2]>>),
}

impl<S: Stream> Stream for Resampled<S> {
    #[inline]
    fn source_position(&self) -> u32 {
        match self {
            Resampled::Cached(s) => s.source_position(),
            Resampled::Original(s) => s.source_position(),
        }
    }

    #[inline]
    fn source_sample_rate(&self) -> u16 {
        match self {
            Resampled::Cached(s) => s.source_sample_rate(),
            Resampled::Original(s) => s.source_sample_rate(),
        }
    }

    #[inline]
    fn fill_block(&mut self, out: &mut [[i16; 2]]) -> usize {
        match self {
            Resampled::Cached(s) => s.fill_block(out),
            Resampled::Original(s) => s.fill_block(out),
        }
    }
}

impl<S: Stream> dasp::signal::Signal for Resampled<S> {
    type Frame = [i16; 2];

    #[inline]
    fn next(&mut self) -> [i16; 2] {
        match self {
            Resampled::Cached(s) => s.next(),
            Resampled::Original(s) => s.next(),
        }
    }

    #[inline]
    fn is_exhausted(&self) -> bool {
        match self {
            Resampled::Cached(s) => s.is_exhausted(),
            Resampled::Original(s) => s.is_exhausted(),
        }
    }
}

/// A stream that multiples a source stream by an amplitude stream to produce an enveloped stream.
struct MulAmpStream<S, E>
where
    S: Stream,
    E: dasp::signal::Signal<Frame = [f32; 2]> + Send + Sync,
{
    stream: S,
    envelope: E,
}

impl<S, E> MulAmpStream<S, E>
where
    S: Stream,
    E: dasp::signal::Signal<Frame = [f32; 2]> + Send + Sync,
{
    fn new(stream: S, envelope: E) -> Self {
        Self { stream, envelope }
    }
}

impl<S, E> Stream for MulAmpStream<S, E>
where
    S: Stream,
    E: dasp::signal::Signal<Frame = [f32; 2]> + Send + Sync,
{
    #[inline]
    fn source_position(&self) -> u32 {
        self.stream.source_position()
    }

    #[inline]
    fn source_sample_rate(&self) -> u16 {
        self.stream.source_sample_rate()
    }
}

impl<S, E> dasp::signal::Signal for MulAmpStream<S, E>
where
    S: Stream,
    E: dasp::signal::Signal<Frame = [f32; 2]> + Send + Sync,
{
    type Frame = [i16; 2];

    #[inline]
    fn next(&mut self) -> Self::Frame {
        dasp::frame::Frame::mul_amp(self.stream.next(), self.envelope.next())
    }

    #[inline]
    fn is_exhausted(&self) -> bool {
        self.stream.is_exhausted() || self.envelope.is_exhausted()
    }
}

/// A signal that represents the sound envelope for an event sound.
/// The sound stream gets multiplied by the envelope for volume/panning effects.
struct EnvelopeSignal {
    /// Iterator through the envelope points specified in the SWF file.
    envelope: std::vec::IntoIter<swf::SoundEnvelopePoint>,

    /// The starting envelope point.
    prev_point: swf::SoundEnvelopePoint,

    /// The ending envelope point.
    next_point: swf::SoundEnvelopePoint,

    /// The current sample index.
    cur_sample: u32,
}

impl EnvelopeSignal {
    fn new(envelope: &[swf::SoundEnvelopePoint], output_sample_rate: u32) -> Self {
        // Envelope samples are always in 44.1KHz.
        const ENVELOPE_SAMPLE_RATE: u32 = 44100;

        // Scale the envelope points from 44.1KHz to the output rate.
        let scale = f64::from(output_sample_rate) / f64::from(ENVELOPE_SAMPLE_RATE);
        let mut envelope = envelope
            .iter()
            .map(|pt| swf::SoundEnvelopePoint {
                sample: (f64::from(pt.sample) * scale) as u32,
                ..*pt
            })
            .collect::<swf::SoundEnvelope>()
            .into_iter();
        let first_point = envelope.next().unwrap_or(swf::SoundEnvelopePoint {
            sample: 0,
            left_volume: 1.0,
            right_volume: 1.0,
        });
        Self {
            // The initial volume is the first point's volume.
            prev_point: swf::SoundEnvelopePoint {
                sample: 0,
                left_volume: first_point.left_volume,
                right_volume: first_point.right_volume,
            },
            next_point: first_point,
            cur_sample: 0,
            envelope,
        }
    }
}

impl dasp::signal::Signal for EnvelopeSignal {
    type Frame = [f32; 2];

    fn next(&mut self) -> Self::Frame {
        // Calculate interpolated volume.
        let out = if self.prev_point.sample < self.next_point.sample {
            let a: f64 = (self.cur_sample - self.prev_point.sample).into();
            let b: f64 = (self.next_point.sample - self.prev_point.sample).into();
            let lerp = a / b;
            let interpolator = dasp::interpolate::linear::Linear::new(
                [self.prev_point.left_volume, self.prev_point.right_volume],
                [self.next_point.left_volume, self.next_point.right_volume],
            );
            use dasp::interpolate::Interpolator;
            interpolator.interpolate(lerp)
        } else {
            [self.next_point.left_volume, self.next_point.right_volume]
        };

        // Update envelope endpoints.
        self.cur_sample = self.cur_sample.saturating_add(1);
        while self.cur_sample > self.next_point.sample {
            self.prev_point = self.next_point.clone();
            self.next_point = self.envelope.next().unwrap_or(swf::SoundEnvelopePoint {
                sample: u32::MAX,
                left_volume: self.prev_point.left_volume,
                right_volume: self.prev_point.right_volume,
            });

            if self.prev_point.sample > self.next_point.sample {
                self.next_point.sample = self.prev_point.sample;
                tracing::error!("Invalid sound envelope; sample indices are out of order");
            }
        }

        out
    }

    fn is_exhausted(&self) -> bool {
        false
    }
}

#[macro_export]
macro_rules! impl_audio_mixer_backend {
    ($mixer:ident) => {
        #[inline]
        fn register_sound(&mut self, swf_sound: &swf::Sound) -> Result<SoundHandle, RegisterError> {
            self.$mixer.register_sound(swf_sound)
        }

        #[inline]
        fn register_sound_from_body(
            &mut self,
            swf_sound: &swf::Sound,
            body: &$crate::tag_utils::SwfSlice,
        ) -> Result<SoundHandle, RegisterError> {
            self.$mixer.register_sound_from_body(swf_sound, body)
        }

        #[inline]
        fn register_mp3(&mut self, data: &[u8]) -> Result<SoundHandle, DecodeError> {
            self.$mixer.register_mp3(data)
        }

        #[inline]
        fn wiiflash_register_mp3_file(
            &mut self,
            path: &std::path::Path,
            offset: u64,
            len: u64,
        ) -> Option<Result<SoundHandle, DecodeError>> {
            Some(self.$mixer.wiiflash_register_mp3_file(path, offset, len))
        }

        #[inline]
        fn start_stream(
            &mut self,
            clip_data: $crate::tag_utils::SwfSlice,
            stream_info: &swf::SoundStreamHead,
        ) -> Result<SoundInstanceHandle, DecodeError> {
            self.$mixer.start_stream(clip_data, stream_info)
        }

        #[inline]
        fn start_sound(
            &mut self,
            sound_handle: SoundHandle,
            settings: &swf::SoundInfo,
        ) -> Result<SoundInstanceHandle, DecodeError> {
            self.$mixer.start_sound(sound_handle, settings)
        }

        #[inline]
        fn start_substream(
            &mut self,
            stream_data: ruffle_core::backend::audio::Substream,
            stream_info: &SoundStreamInfo,
        ) -> Result<SoundInstanceHandle, DecodeError> {
            self.$mixer.start_substream(stream_data, stream_info)
        }

        #[inline]
        fn stop_sound(&mut self, sound: SoundInstanceHandle) {
            self.$mixer.stop_sound(sound)
        }

        #[inline]
        fn stop_all_sounds(&mut self) {
            self.$mixer.stop_all_sounds()
        }

        #[inline]
        fn get_sound_position(&self, instance: SoundInstanceHandle) -> Option<f64> {
            self.$mixer.get_sound_position(instance)
        }

        #[inline]
        fn get_sound_duration(&self, sound: SoundHandle) -> Option<$crate::FloatDuration> {
            self.$mixer.get_sound_duration(sound)
        }

        #[inline]
        fn get_sound_size(&self, sound: SoundHandle) -> Option<u32> {
            self.$mixer.get_sound_size(sound)
        }

        #[inline]
        fn get_sound_format(&self, sound: SoundHandle) -> Option<&swf::SoundFormat> {
            self.$mixer.get_sound_format(sound)
        }

        #[inline]
        fn set_sound_transform(
            &mut self,
            instance: SoundInstanceHandle,
            transform: SoundTransform,
        ) {
            self.$mixer.set_sound_transform(instance, transform)
        }

        #[inline]
        fn get_sound_peak(&mut self, instance: SoundInstanceHandle) -> Option<[f32; 2]> {
            self.$mixer.get_sound_peak(instance)
        }

        #[inline]
        fn volume(&self) -> f32 {
            self.$mixer.volume()
        }

        #[inline]
        fn set_volume(&mut self, volume: f32) {
            self.$mixer.set_volume(volume)
        }

        fn get_sample_history(&self) -> [[f32; 2]; 1024] {
            self.$mixer.get_sample_history()
        }
    };
}
