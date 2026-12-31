use std::any::Any;

use crate::{
    avm1::{NativeObject, Object as Avm1Object},
    avm2::{Avm2, EventObject as Avm2EventObject, SoundChannelObject},
    context::UpdateContext,
    display_object::{self, DisplayObject, MovieClip, TDisplayObject},
    string::AvmString,
};
use gc_arena::Collect;
pub use ruffle_common::buffer::Substream;
use ruffle_common::duration::FloatDuration;
use slotmap::{Key, SlotMap, new_key_type};

#[cfg(feature = "audio")]
pub mod decoders;
pub mod swf {
    pub use swf::{
        AudioCompression, CharacterId, Sound, SoundEnvelope, SoundEnvelopePoint, SoundEvent,
        SoundFormat, SoundInfo, SoundStreamHead, read,
    };
}

#[cfg(feature = "audio")]
mod mixer;
#[cfg(feature = "audio")]
pub use mixer::*;
/// WiiFlash Mission 119 (S2-S5): external MP3 files streamed from the SD card.
#[cfg(feature = "audio")]
pub mod wiiflash_m119;

/// WiiFlash Mission 142 (A2): the mixer's lazily made lock made at boot (see crate::wiiflash_m142::prewarm).
pub fn wiiflash_m142_prewarm() {
    mixer::m142_prewarm();
}

#[cfg(not(feature = "audio"))]
mod decoders {
    #[derive(Debug, thiserror::Error)]
    pub enum Error {
        #[error("Too many sounds are playing")]
        TooManySounds,
    }
}

use crate::swf::{CharacterId, SoundInfo};
use thiserror::Error;
use web_time::Duration;

new_key_type! {
    pub struct SoundHandle;
    pub struct SoundInstanceHandle;
}

pub type DecodeError = decoders::Error;

#[derive(Eq, PartialEq, Clone, Copy, Debug)]
pub enum SoundStreamWrapping {
    /// Sound is being streamed from an SWF.
    ///
    /// MP3 chunks within SWFs are wrapped in a header that lists the number of
    /// samples in the chunk.
    Swf,

    /// Sound is being streamed from an unwrapped bitstream.
    ///
    /// Container formats that expose unwrapped bitstreams - that is, without
    /// needing additional unwrapping - may also use `Unwrapped`.
    Unwrapped,
}

#[derive(Eq, PartialEq, Clone, Debug)]
pub struct SoundStreamInfo {
    pub wrapping: SoundStreamWrapping,
    pub stream_format: swf::SoundFormat,
    pub num_samples_per_block: u16,
    pub latency_seek: i16,

    /// Codec-specific configuration data ("decoder specific info"), demuxed out
    /// of the container ahead of the audio data itself, if any.
    ///
    /// For AAC this holds the `AudioSpecificConfig` (from an FLV AAC sequence
    /// header, or an MP4 `esds` box). Codecs that don't need it leave it `None`.
    pub extra_data: Option<Box<[u8]>>,
}

impl From<swf::SoundStreamHead> for SoundStreamInfo {
    fn from(swfhead: swf::SoundStreamHead) -> SoundStreamInfo {
        SoundStreamInfo {
            wrapping: SoundStreamWrapping::Swf,
            stream_format: swfhead.stream_format,
            num_samples_per_block: swfhead.num_samples_per_block,
            latency_seek: swfhead.latency_seek,
            extra_data: None,
        }
    }
}

#[derive(Debug, Error)]
pub enum RegisterError {
    #[error("MP3 sound is too short")]
    ShortMp3,
}

pub trait AudioBackend: Any {
    fn play(&mut self);
    fn pause(&mut self);

    /// Registers an sound embedded in an SWF.
    fn register_sound(&mut self, swf_sound: &swf::Sound) -> Result<SoundHandle, RegisterError>;

    /// WiiFlash Mission 34: registers a sound embedded in an SWF whose payload was read from `body` (the movie's
    /// uncompressed SWF data, which the movie keeps anyway). A backend may keep a reference into `body` instead of
    /// copying the payload; `body` holds the data through an `Arc`, so such a reference cannot outlive it. A payload
    /// that does not lie inside `body` must be copied. The default copies, exactly like `register_sound`.
    fn register_sound_from_body(
        &mut self,
        swf_sound: &swf::Sound,
        body: &crate::tag_utils::SwfSlice,
    ) -> Result<SoundHandle, RegisterError> {
        let _ = body;
        self.register_sound(swf_sound)
    }

    /// Registers MP3 audio from an external source.
    fn register_mp3(&mut self, data: &[u8]) -> Result<SoundHandle, DecodeError>;

    /// WiiFlash Mission 119 (S2): registers the MP3 in `len` bytes from `offset` of a local file, to be played from the
    /// file without holding its bytes. None = this backend cannot (the caller loads the whole file as before).
    fn wiiflash_register_mp3_file(
        &mut self,
        path: &std::path::Path,
        offset: u64,
        len: u64,
    ) -> Option<Result<SoundHandle, DecodeError>> {
        let _ = (path, offset, len);
        None
    }

    /// Plays a sound.
    fn start_sound(
        &mut self,
        sound: SoundHandle,
        settings: &swf::SoundInfo,
    ) -> Result<SoundInstanceHandle, DecodeError>;

    /// Starts playing a "stream" sound, which is an audio stream that is distributed
    /// among the frames of a Flash MovieClip.
    fn start_stream(
        &mut self,
        clip_data: crate::tag_utils::SwfSlice,
        handle: &swf::SoundStreamHead,
    ) -> Result<SoundInstanceHandle, DecodeError>;

    /// Starts playing a "stream" sound, which is an audio stream that is
    /// distributed among multiple chunks of a larger data stream such as a
    /// Flash MovieClip or video container format.
    ///
    /// The `handle` parameter should refer to an actual SWF `SoundStreamHead`
    /// tag for SWF-wrapped audio. Other container formats will need to have
    /// their data converted to an equivalent SWF tag.
    ///
    /// MP3 data within the substream is expected to have sample count and
    /// seek offset data at the head of each chunk (SWF19 p.184). This is used
    /// to allow MP3 data to be buffered across multiple chunks or frames as
    /// necessary for playback.
    ///
    /// The sound instance constructed by this function explicitly supports
    /// streaming additional data to it by appending chunks to the underlying
    /// `Substream`, if the sound is still playing.
    fn start_substream(
        &mut self,
        stream_data: Substream,
        stream_info: &SoundStreamInfo,
    ) -> Result<SoundInstanceHandle, DecodeError>;

    /// Stops a playing sound instance.
    /// No-op if the sound is not playing.
    fn stop_sound(&mut self, sound: SoundInstanceHandle);

    /// Good ol' stopAllSounds() :-)
    fn stop_all_sounds(&mut self);

    /// Get the position of a sound instance in milliseconds.
    /// Returns `None` if the sound is not/no longer playing
    fn get_sound_position(&self, instance: SoundInstanceHandle) -> Option<f64>;

    /// Get the duration of a sound.
    /// Returns `None` if the sound is not registered.
    fn get_sound_duration(&self, sound: SoundHandle) -> Option<FloatDuration>;

    /// Get the size of the data stored within a given sound.
    ///
    /// This is specifically measured in compressed bytes.
    fn get_sound_size(&self, sound: SoundHandle) -> Option<u32>;

    /// Get the sound format that a given sound was added with.
    fn get_sound_format(&self, sound: SoundHandle) -> Option<&swf::SoundFormat>;

    /// Set the volume transform for a sound instance.
    fn set_sound_transform(&mut self, instance: SoundInstanceHandle, transform: SoundTransform);

    fn get_sound_peak(&mut self, instance: SoundInstanceHandle) -> Option<[f32; 2]>;

    /// Allows the audio backend to update.
    ///
    /// Runs once per event loop iteration.
    fn tick(&mut self) {}

    /// Inform the audio backend of the current stage frame rate.
    ///
    /// This is only necessary if your particular audio backend needs to know
    /// what the stage frame rate is. Otherwise, you are free to avoid
    /// implementing it.
    fn set_frame_rate(&mut self, _frame_rate: f64) {}

    /// The approximate interval that this backend updates a sound's position value. `None` if the
    /// value is unknown.
    ///
    /// This determines the time threshold for syncing embedded audio streams to the animation.
    fn position_resolution(&self) -> Option<Duration> {
        None
    }

    /// Returns the master volume of the audio backend.
    fn volume(&self) -> f32;

    /// Sets the master volume of the audio backend.
    fn set_volume(&mut self, volume: f32);

    /// Returns the last whole window of output samples.
    fn get_sample_history(&self) -> [[f32; 2]; 1024];

    /// Determine if a sound is still playing.
    fn is_sound_playing(&self, instance: SoundInstanceHandle) -> bool {
        self.get_sound_position(instance).is_some()
    }
}

/// Information about a sound provided to `NullAudioBackend`.
struct NullSound {
    /// The duration of the sound.
    duration: FloatDuration,

    /// The compressed size of the sound data, excluding MP3 latency seek data.
    size: u32,

    /// The stated format of the sound data.
    format: swf::SoundFormat,
}

/// Audio backend that ignores all audio.
pub struct NullAudioBackend {
    sounds: SlotMap<SoundHandle, NullSound>,
    volume: f32,
}

impl NullAudioBackend {
    pub fn new() -> NullAudioBackend {
        NullAudioBackend {
            sounds: SlotMap::with_key(),
            volume: 1.0,
        }
    }
}

impl AudioBackend for NullAudioBackend {
    fn play(&mut self) {}
    fn pause(&mut self) {}
    fn register_sound(&mut self, sound: &swf::Sound) -> Result<SoundHandle, RegisterError> {
        // Slice off latency seek for MP3 data.
        let data = if sound.format.compression == swf::AudioCompression::Mp3 {
            sound.data.get(2..).ok_or(RegisterError::ShortMp3)?
        } else {
            sound.data
        };

        // AS duration does not subtract `skip_sample_frames`.
        let num_sample_frames: f64 = sound.num_samples.into();
        let sample_rate: f64 = sound.format.sample_rate.into();
        let duration = FloatDuration::from_millis(num_sample_frames * 1000.0 / sample_rate);

        Ok(self.sounds.insert(NullSound {
            duration,
            size: data.len() as u32,
            format: sound.format.clone(),
        }))
    }

    fn register_mp3(&mut self, _data: &[u8]) -> Result<SoundHandle, DecodeError> {
        Ok(self.sounds.insert(NullSound {
            size: 0,
            duration: FloatDuration::ZERO,
            format: swf::SoundFormat {
                compression: swf::AudioCompression::Mp3,
                sample_rate: 44100,
                is_stereo: true,
                is_16_bit: true,
            },
        }))
    }

    fn start_sound(
        &mut self,
        _sound: SoundHandle,
        _sound_info: &swf::SoundInfo,
    ) -> Result<SoundInstanceHandle, DecodeError> {
        Ok(SoundInstanceHandle::null())
    }

    fn start_stream(
        &mut self,
        _clip_data: crate::tag_utils::SwfSlice,
        _handle: &swf::SoundStreamHead,
    ) -> Result<SoundInstanceHandle, DecodeError> {
        Ok(SoundInstanceHandle::null())
    }

    fn start_substream(
        &mut self,
        _stream_data: Substream,
        _handle: &SoundStreamInfo,
    ) -> Result<SoundInstanceHandle, DecodeError> {
        Ok(SoundInstanceHandle::null())
    }

    fn stop_sound(&mut self, _sound: SoundInstanceHandle) {}

    fn stop_all_sounds(&mut self) {}
    fn get_sound_position(&self, _instance: SoundInstanceHandle) -> Option<f64> {
        Some(0.0)
    }
    fn get_sound_duration(&self, sound: SoundHandle) -> Option<FloatDuration> {
        if let Some(sound) = self.sounds.get(sound) {
            Some(sound.duration)
        } else {
            None
        }
    }
    fn get_sound_size(&self, sound: SoundHandle) -> Option<u32> {
        if let Some(sound) = self.sounds.get(sound) {
            Some(sound.size)
        } else {
            None
        }
    }

    fn get_sound_format(&self, sound: SoundHandle) -> Option<&swf::SoundFormat> {
        self.sounds.get(sound).map(|s| &s.format)
    }

    fn set_sound_transform(&mut self, _instance: SoundInstanceHandle, _transform: SoundTransform) {}

    fn get_sound_peak(&mut self, _instance: SoundInstanceHandle) -> Option<[f32; 2]> {
        None
    }

    fn volume(&self) -> f32 {
        self.volume
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = volume;
    }

    fn get_sample_history(&self) -> [[f32; 2]; 1024] {
        [[0.0f32; 2]; 1024]
    }
}

impl Default for NullAudioBackend {
    fn default() -> Self {
        NullAudioBackend::new()
    }
}

#[derive(Collect)]
#[collect(no_drop)]
pub struct AudioManager<'gc> {
    /// The list of actively playing sounds.
    sounds: Vec<SoundInstance<'gc>>,

    /// The global sound transform applied to all sounds.
    #[collect(require_static)]
    global_sound_transform: display_object::SoundTransform,

    /// The number of seconds that a timeline audio stream should buffer before playing.
    ///
    /// This is returned by `_soundbuftime` in AVM1 and `SoundMixer.bufferTime` in AVM2.
    /// Currently unused by Ruffle.
    /// [ActionScript 3.0: SoundMixer.bufferTime](https://help.adobe.com/en_US/FlashPlatform/reference/actionscript/3/flash/media/SoundMixer.html#bufferTime)
    stream_buffer_time: i32,

    /// Whether a sound transform has been changed.
    transforms_dirty: bool,
}

/// WiiFlash Mission 93: event-sound start statistics (32-bit wrapping counters, read by the frontend's Measure Gameplay
/// and the PC harness). Counting only; no behaviour changes.
pub mod wiiflash_m93_sound {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    /// AudioManager::start_sound calls (timeline StartSound tags, AVM1 Sound.start, AVM2 Sound.play).
    pub static REQUESTS: AtomicU32 = AtomicU32::new(0);
    /// Of them: not started because MAX_SOUNDS (32) sound instances were already registered.
    pub static CAP_DROPS: AtomicU32 = AtomicU32::new(0);
    /// Of them: refused by the audio backend (decoder error).
    pub static BACKEND_FAILS: AtomicU32 = AtomicU32::new(0);
    /// Largest number of registered sound instances seen (since the counters were last reset).
    pub static MAX_LIVE: AtomicU32 = AtomicU32::new(0);
    /// Stream sounds (timeline streams, substreams) not started because of MAX_SOUNDS.
    pub static STREAM_CAP_DROPS: AtomicU32 = AtomicU32::new(0);
    pub fn snapshot() -> [u32; 5] {
        [REQUESTS.load(Relaxed), CAP_DROPS.load(Relaxed), BACKEND_FAILS.load(Relaxed), MAX_LIVE.load(Relaxed), STREAM_CAP_DROPS.load(Relaxed)]
    }
    pub fn reset_max() {
        MAX_LIVE.store(0, Relaxed);
    }
    pub(crate) fn bump(c: &AtomicU32) {
        c.store(c.load(Relaxed).wrapping_add(1), Relaxed);
    }
    pub(crate) fn live(n: usize) {
        MAX_LIVE.fetch_max(n as u32, Relaxed);
    }
    /// PC only: WIIFLASH_M93_SOUND_TRACE=1 prints every refused start with the sounds that fill the slots.
    #[cfg(not(target_os = "rvl-ios"))]
    pub fn trace() -> bool {
        static E: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *E.get_or_init(|| std::env::var_os("WIIFLASH_M93_SOUND_TRACE").is_some())
    }
}

/// WiiFlash Mission 95: bounded voice-lifecycle statistics (fixed-size table, no allocation after the first use, no I/O;
/// game thread only: start, natural end and every stop path of AudioManager). Counting only; no behaviour changes.
/// Lifetimes are counted in Flash frames (update_sounds runs once per frame) and in wall-clock time.
pub mod wiiflash_m95_voice {
    use std::sync::Mutex;
    /// Logical sounds tracked separately; the rest is added up in `other`.
    pub const N: usize = 8;
    /// Lifetime histogram (natural ends) upper bounds, in Flash-time milliseconds; the last bucket is open.
    pub const HIST_MS: [u32; 6] = [250, 500, 1000, 2000, 4000, u32::MAX];
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Row {
        /// Slot-map key of the sound (0 = unused row); `ms` its declared length (sample count / rate).
        pub key: u64,
        pub ms: u32,
        pub requests: u32,
        pub accepted: u32,
        pub refused_cap: u32,
        pub refused_decoder: u32,
        /// Voices that ended by themselves / were stopped (Sound.stop, stopAllSounds, clip removal, ...).
        pub ended: u32,
        pub stopped: u32,
        /// Sum and maximum of the voices' lifetimes (natural ends) in Flash-time ms (frames * 1000 / frame rate).
        pub life_ms_sum: u64,
        pub life_ms_max: u32,
        /// Sum of the expected lengths of the voices that ended (declared length of the played part times loops).
        pub expect_ms_sum: u64,
        /// Voices that lived more than 2 frames + 50 ms beyond their expected length.
        pub over_long: u32,
        pub loops_max: u16,
        pub with_envelope: u32,
        pub with_in_out: u32,
        /// Mission 97: of `ended` / `stopped`, voices that had started before the window began (so a window can show more
        /// ends than starts).
        pub ended_before: u32,
        pub stopped_before: u32,
    }
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Snapshot {
        pub rows: [Row; N],
        pub other: Row,
        pub hist: [u32; 6],
        /// Voices still registered when the snapshot was taken, and the oldest of them (Flash-time ms).
        pub live: u32,
        pub oldest_live_ms: u32,
        /// Wall-clock lifetime of natural ends, largest (ms).
        pub wall_max_ms: u32,
        /// Mission 97: voices registered when the window began; the largest wall-clock lifetime of natural ends of voices
        /// started inside the window (a voice started before it can include the time the HOME menu was open, which
        /// pauses the game and the mixer).
        pub live_at_start: u32,
        pub wall_max_in_ms: u32,
    }
    struct T {
        s: Snapshot,
        frame: u32,
        /// Mission 97: frame counter value when the window began.
        window_frame: u32,
    }
    static TAB: Mutex<T> = Mutex::new(T { s: Snapshot { rows: [Row { key: 0, ms: 0, requests: 0, accepted: 0, refused_cap: 0, refused_decoder: 0, ended: 0, stopped: 0, life_ms_sum: 0, life_ms_max: 0, expect_ms_sum: 0, over_long: 0, loops_max: 0, with_envelope: 0, with_in_out: 0, ended_before: 0, stopped_before: 0 }; N], other: Row { key: 0, ms: 0, requests: 0, accepted: 0, refused_cap: 0, refused_decoder: 0, ended: 0, stopped: 0, life_ms_sum: 0, life_ms_max: 0, expect_ms_sum: 0, over_long: 0, loops_max: 0, with_envelope: 0, with_in_out: 0, ended_before: 0, stopped_before: 0 }, hist: [0; 6], live: 0, oldest_live_ms: 0, wall_max_ms: 0, live_at_start: 0, wall_max_in_ms: 0 }, frame: 0, window_frame: 0 });
    fn with<R>(f: impl FnOnce(&mut T) -> R) -> R {
        let mut g = match TAB.lock() { Ok(g) => g, Err(p) => p.into_inner() };
        f(&mut g)
    }
    fn row(t: &mut T, key: u64, ms: u32) -> &mut Row {
        if let Some(i) = t.s.rows.iter().position(|r| r.key == key) {
            return &mut t.s.rows[i];
        }
        if let Some(i) = t.s.rows.iter().position(|r| r.key == 0) {
            t.s.rows[i] = Row { key, ms, ..Row::default() };
            return &mut t.s.rows[i];
        }
        &mut t.s.other
    }
    /// The frame counter (Flash frames since start).
    pub fn frame() -> u32 {
        with(|t| t.frame)
    }
    pub(crate) fn tick() {
        with(|t| t.frame = t.frame.wrapping_add(1));
    }
    pub(crate) fn request(key: u64, ms: u32, outcome: u8, loops: u16, envelope: bool, in_out: bool) {
        with(|t| {
            let r = row(t, key, ms);
            r.requests += 1;
            match outcome {
                0 => {
                    r.accepted += 1;
                    r.loops_max = r.loops_max.max(loops);
                    r.with_envelope += envelope as u32;
                    r.with_in_out += in_out as u32;
                }
                1 => r.refused_cap += 1,
                _ => r.refused_decoder += 1,
            }
        });
    }
    /// A voice left the manager: `natural` = it ended by itself; `life_ms` Flash-time lifetime; `expect_ms` its
    /// expected length (0 = unknown); `wall_ms` wall-clock lifetime.
    /// Mission 97: `start_frame` = the frame counter when the voice started (window semantics).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn end(key: u64, ms: u32, natural: bool, life_ms: u32, expect_ms: u32, wall_ms: u32, frame_ms: u32, start_frame: u32) {
        with(|t| {
            // started before the window: its start frame lies before the window's first frame (wrapping counters)
            let before = t.frame.wrapping_sub(start_frame) > t.frame.wrapping_sub(t.window_frame);
            if natural {
                let k = HIST_MS.iter().position(|&b| life_ms < b).unwrap_or(HIST_MS.len() - 1);
                t.s.hist[k] += 1;
                t.s.wall_max_ms = t.s.wall_max_ms.max(wall_ms);
                if !before {
                    t.s.wall_max_in_ms = t.s.wall_max_in_ms.max(wall_ms);
                }
            }
            let r = row(t, key, ms);
            r.ended_before += (natural && before) as u32;
            r.stopped_before += (!natural && before) as u32;
            if natural {
                r.ended += 1;
                r.life_ms_sum += life_ms as u64;
                r.life_ms_max = r.life_ms_max.max(life_ms);
                r.expect_ms_sum += expect_ms as u64;
                if expect_ms > 0 && life_ms > expect_ms + 2 * frame_ms + 50 {
                    r.over_long += 1;
                }
            } else {
                r.stopped += 1;
            }
        });
    }
    pub(crate) fn live(n: u32, oldest_ms: u32) {
        with(|t| { t.s.live = n; t.s.oldest_live_ms = oldest_ms; });
    }
    pub fn snapshot() -> Snapshot {
        with(|t| t.s)
    }
    /// Start of a measurement window: the table starts empty again (the frame counter keeps running). Mission 97: keeps
    /// the number of voices registered now and the window's first frame.
    pub fn reset() {
        with(|t| {
            let live = t.s.live;
            t.s = Snapshot { live_at_start: live, live, ..Snapshot::default() };
            t.window_frame = t.frame;
        });
    }
    /// PC only: WIIFLASH_M95_SOUND_TRACE=1 prints one line per start / refusal / end.
    #[cfg(not(target_os = "rvl-ios"))]
    pub fn trace() -> bool {
        static E: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *E.get_or_init(|| std::env::var_os("WIIFLASH_M95_SOUND_TRACE").is_some())
    }
}

impl<'gc> AudioManager<'gc> {
    /// The maximum number of sound instances that can play at once.
    pub const MAX_SOUNDS: usize = 32;

    /// The default timeline stream buffer time in seconds.
    pub const DEFAULT_STREAM_BUFFER_TIME: i32 = 5;

    /// The threshold in seconds where an audio stream is considered too out-of-sync and will be stopped.
    pub const STREAM_RESTART_THRESHOLD: f64 = 1.0;

    /// The minimum audio syncing threshold in seconds.
    ///
    /// The player will adjust animation speed to stay within this many seconds of the audio track.
    pub const STREAM_DEFAULT_SYNC_THRESHOLD: f64 = 0.2;

    pub fn new() -> Self {
        Self {
            sounds: Vec::with_capacity(Self::MAX_SOUNDS),
            global_sound_transform: Default::default(),
            stream_buffer_time: Self::DEFAULT_STREAM_BUFFER_TIME,
            transforms_dirty: false,
        }
    }

    /// Update state of active sounds. Should be called once per frame.
    pub fn update_sounds(context: &mut UpdateContext<'gc>) {
        let mc = context.gc();
        wiiflash_m95_voice::tick();
        let m95_now = wiiflash_m95_voice::frame();
        let m95_fps: f64 = if *context.frame_rate > 0.0 { *context.frame_rate } else { 24.0 };
        let m95_frame_ms = (1000.0 / m95_fps).round() as u32;

        // We can't use 'context' to construct an event inside the
        // 'retain()' closure, so we queue the events up here, and fire
        // them after running 'retain()'
        let mut event_targets = Vec::new();

        // Update the position of sounds, and remove any completed sounds.
        context.audio_manager.sounds.retain(|sound| {
            // WiiFlash Mission 139 (A): a silent stand-in (null handle) for a Sound.start refused for want of memory plays
            // "silently" for its expected length (frames at the movie's rate), then completes like a real sound.
            if sound.instance == SoundInstanceHandle::default() && sound.avm1_object.is_some() {
                let elapsed_ms = (m95_now.wrapping_sub(sound.wiiflash_m95.0) as f64 * 1000.0 / m95_fps) as u32;
                if elapsed_ms < sound.wiiflash_m95.2 {
                    if let Some(object) = sound.avm1_object
                        && let NativeObject::Sound(s) = object.native()
                    {
                        s.set_position(elapsed_ms);
                    }
                    return true;
                }
                crate::wiiflash_m139::SILENT[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            if let Some(pos) = context.audio.get_sound_position(sound.instance) {
                // Sounds still playing; update position for AVM1 sounds.
                // AVM2 sounds do not update position and instead grab the position on demand.

                if let Some(object) = sound.avm1_object
                    && let NativeObject::Sound(sound) = object.native()
                {
                    sound.set_position(pos.round() as u32);
                }
                true
            } else {
                // Sound ended.
                Self::m95_left(context.audio, sound, true, m95_now, m95_fps, m95_frame_ms);
                let duration = sound
                    .sound
                    .and_then(|sound| context.audio.get_sound_duration(sound))
                    .unwrap_or_default();
                if let Some(object) = sound.avm1_object {
                    if let NativeObject::Sound(sound) = object.native() {
                        sound.set_position(duration.as_millis().round() as u32);
                    }

                    // Fire soundComplete event.
                    crate::wiiflash_m139::PROGRESS[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed); // WiiFlash M139 G3
                    if let Some(root) = context.stage.root_clip() {
                        let method_name = AvmString::new_ascii_static(mc, b"onSoundComplete");

                        context.action_queue.queue_action(
                            root,
                            crate::context::ActionType::Method {
                                object,
                                name: method_name,
                                args: vec![],
                            },
                            false,
                        );
                    }
                }

                if let Some(object) = sound.avm2_object {
                    event_targets.push(object);
                }

                false
            }
        });

        for target in event_targets {
            let event = Avm2EventObject::bare_default_event(context, "soundComplete");
            Avm2::dispatch_event(context, event, target.into());
        }

        // Update sound transforms, if dirty.
        context.audio_manager.update_sound_transforms(context.audio);
        let oldest = context.audio_manager.sounds.iter().map(|s| m95_now.wrapping_sub(s.wiiflash_m95.0)).max().unwrap_or(0);
        wiiflash_m95_voice::live(context.audio_manager.sounds.len() as u32, (oldest as f64 * 1000.0 / m95_fps).round() as u32);
    }

    /// WiiFlash Mission 95: record a voice leaving the manager (natural end or a stop).
    fn m95_left(audio: &dyn AudioBackend, s: &SoundInstance<'gc>, natural: bool, now: u32, fps: f64, frame_ms: u32) {
        let key = s.sound.map(|h| h.data().as_ffi()).unwrap_or(u64::MAX);
        let ms = s.sound.and_then(|h| audio.get_sound_duration(h)).map(|d| d.as_millis().round() as u32).unwrap_or(0);
        let life = (now.wrapping_sub(s.wiiflash_m95.0) as f64 * 1000.0 / fps).round() as u32;
        let wall = s.wiiflash_m95.1.elapsed().as_millis().min(u32::MAX as u128) as u32;
        wiiflash_m95_voice::end(key, ms, natural, life, s.wiiflash_m95.2, wall, frame_ms, s.wiiflash_m95.0);
        #[cfg(not(target_os = "rvl-ios"))]
        if wiiflash_m95_voice::trace() {
            println!("m95voice {} f{} {:?} life {} ms ({} frames) expect {} ms", if natural { "END" } else { "STOP" }, now, s.sound, life,
                now.wrapping_sub(s.wiiflash_m95.0), s.wiiflash_m95.2);
        }
    }

    /// WiiFlash Mission 95: a stop outside update_sounds (only the "stopped" count uses it; 30 fps assumed for the trace).
    fn m95_stopped(audio: &dyn AudioBackend, s: &SoundInstance<'gc>) {
        Self::m95_left(audio, s, false, wiiflash_m95_voice::frame(), 30.0, 33);
    }

    /// Starts a sound and optionally associates it with a Display Object.
    /// Sounds associated with DOs are an AVM1/Timeline concept and should not be called from AVM2 scripts.
    pub fn start_sound(
        &mut self,
        audio: &mut dyn AudioBackend,
        sound: SoundHandle,
        settings: &swf::SoundInfo,
        transform: Option<display_object::SoundTransform>,
        display_object: Option<DisplayObject<'gc>>,
        avm1_object: Option<Avm1Object<'gc>>,
    ) -> Option<SoundInstanceHandle> {
        wiiflash_m93_sound::bump(&wiiflash_m93_sound::REQUESTS);
        // WiiFlash Mission 95: the sound's declared length and the expected length of this voice (played part x loops).
        let m95_key = sound.data().as_ffi();
        let m95_ms = audio.get_sound_duration(sound).map(|d| d.as_millis().round() as u32).unwrap_or(0);
        let m95_expect = {
            let from = settings.in_sample.map(|s| s as f64 / 44.1).unwrap_or(0.0);
            let to = settings.out_sample.map(|s| s as f64 / 44.1).unwrap_or(m95_ms as f64).min(m95_ms as f64);
            ((to - from).max(0.0) * settings.num_loops.max(1) as f64).round() as u32
        };
        if self.sounds.len() < Self::MAX_SOUNDS {
            let m139_refused = crate::wiiflash_m138::SOUND_REFUSED.load(std::sync::atomic::Ordering::Relaxed);
            let handle = match audio.start_sound(sound, settings) {
                Ok(h) => h,
                // WiiFlash Mission 139 (A): refused for want of memory (M138 decoder probe) on an AVM1 Sound object: Flash
                // would have played it, and games chain on onSoundComplete (music intro -> loop, cut-scenes). A silent
                // stand-in with the expected length keeps that timing (audio missing, events exact) instead of a
                // Sound that never completes. Timeline sounds and AVM2 keep the M138 behaviour (nothing waits on them /
                // AVM2 gets null as when no channel is free).
                Err(_) if avm1_object.is_some()
                    && crate::wiiflash_m139::silent_on()
                    && crate::wiiflash_m138::SOUND_REFUSED.load(std::sync::atomic::Ordering::Relaxed) != m139_refused =>
                {
                    wiiflash_m93_sound::bump(&wiiflash_m93_sound::BACKEND_FAILS);
                    crate::wiiflash_m139::SILENT[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.sounds.push(SoundInstance {
                        sound: Some(sound),
                        instance: SoundInstanceHandle::default(),
                        display_object,
                        transform: transform.unwrap_or_default(),
                        avm1_object,
                        avm2_object: None,
                        stream_start_frame: None,
                        wiiflash_m95: (wiiflash_m95_voice::frame(), std::time::Instant::now(), m95_expect),
                    });
                    wiiflash_m93_sound::live(self.sounds.len());
                    return Some(SoundInstanceHandle::default());
                }
                Err(e) => {
                    wiiflash_m93_sound::bump(&wiiflash_m93_sound::BACKEND_FAILS);
                    wiiflash_m95_voice::request(m95_key, m95_ms, 2, settings.num_loops, settings.envelope.is_some(), false);
                    tracing::warn!("Cannot start sound: {e}");
                    return None;
                }
            };
            let m95_inout = settings.in_sample.is_some() || settings.out_sample.is_some();
            wiiflash_m95_voice::request(m95_key, m95_ms, 0, settings.num_loops, settings.envelope.is_some(), m95_inout);
            #[cfg(not(target_os = "rvl-ios"))]
            if wiiflash_m95_voice::trace() {
                println!("m95voice START f{} {:?} decl {} ms expect {} ms loops {} in {:?} out {:?} env {} live {} by {}", wiiflash_m95_voice::frame(),
                    sound, m95_ms, m95_expect, settings.num_loops, settings.in_sample, settings.out_sample, settings.envelope.is_some(), self.sounds.len() + 1,
                    display_object.map(|d| d.path().to_string()).unwrap_or_else(|| if avm1_object.is_some() { "Sound object".into() } else { "-".into() }));
            }
            let mut instance = SoundInstance {
                sound: Some(sound),
                instance: handle,
                display_object,
                transform: display_object::SoundTransform::default(),
                avm1_object,
                avm2_object: None,
                stream_start_frame: None,
                wiiflash_m95: (wiiflash_m95_voice::frame(), std::time::Instant::now(), m95_expect),
            };

            if let Some(transform) = transform {
                instance.transform = transform;
            }

            audio.set_sound_transform(handle, self.transform_for_sound(&instance));
            self.sounds.push(instance);
            wiiflash_m93_sound::live(self.sounds.len());
            Some(handle)
        } else {
            wiiflash_m93_sound::bump(&wiiflash_m93_sound::CAP_DROPS);
            wiiflash_m95_voice::request(m95_key, m95_ms, 1, settings.num_loops, settings.envelope.is_some(), false);
            // Mission 97 (PC only): the refusals in the M95 voice trace too, so a trace shows the whole start schedule.
            #[cfg(not(target_os = "rvl-ios"))]
            if wiiflash_m95_voice::trace() {
                println!("m95voice REFUSED f{} {:?} decl {} ms live {} by {}", wiiflash_m95_voice::frame(), sound, m95_ms, self.sounds.len(),
                    display_object.map(|d| d.path().to_string()).unwrap_or_else(|| if avm1_object.is_some() { "Sound object".into() } else { "-".into() }));
            }
            #[cfg(not(target_os = "rvl-ios"))]
            if wiiflash_m93_sound::trace() {
                let mut live: Vec<String> = self.sounds.iter().map(|s| {
                    let id = s.sound.map(|h| format!("{h:?}")).unwrap_or_else(|| "stream".into());
                    let pos = audio.get_sound_position(s.instance).map(|p| (p / 1000.0) as f32).unwrap_or(-1.0);
                    let who = s.display_object.map(|d| d.path().to_string()).unwrap_or_else(|| if s.avm1_object.is_some() { "Sound object".into() } else { "-".into() });
                    format!("{id}@{pos:.1}s {who}")
                }).collect();
                live.sort();
                println!("m93sound DROP {:?} (32 playing): {}", sound, live.join(" | "));
            }
            None
        }
    }

    pub fn attach_avm2_sound_channel(
        &mut self,
        instance: SoundInstanceHandle,
        avm2_object: SoundChannelObject<'gc>,
    ) {
        if let Some(i) = self
            .sounds
            .iter()
            .position(|other| other.instance == instance)
        {
            let instance = &mut self.sounds[i];
            instance.avm2_object = Some(avm2_object);
        }
    }

    pub fn stop_sound(&mut self, audio: &mut dyn AudioBackend, instance: SoundInstanceHandle) {
        if let Some(i) = self
            .sounds
            .iter()
            .position(|other| other.instance == instance)
        {
            let instance = &self.sounds[i];
            audio.stop_sound(instance.instance);
            Self::m95_stopped(audio, instance);
            self.sounds.swap_remove(i);
        }
    }

    pub fn stop_sounds_with_handle(&mut self, audio: &mut dyn AudioBackend, sound: SoundHandle) {
        self.sounds.retain(move |other| {
            if other.sound == Some(sound) {
                audio.stop_sound(other.instance);
                Self::m95_stopped(audio, other);
                false
            } else {
                true
            }
        });
    }

    /// Stops any sound associated with the given Display Object.
    /// Sounds associated with DOs are an AVM1/Timeline concept and should not be called from AVM2 scripts.
    pub fn stop_sounds_with_display_object(
        &mut self,
        audio: &mut dyn AudioBackend,
        display_object: DisplayObject<'gc>,
    ) {
        self.sounds.retain(move |sound| {
            if let Some(other) = sound.display_object {
                // [NA] This may or may not be correct, Flash is very inconsistent here
                // If you make 50 movies with the same path and attach sounds to one of them,
                // they all stop when you stop one of the movies.
                // However, it also stops (some of?) them when they've changed their name too...

                // Path can be expensive, so do the cheap checks first
                if DisplayObject::ptr_eq(other, display_object)
                    || (other.name() == display_object.name()
                        && other.path() == display_object.path())
                {
                    audio.stop_sound(sound.instance);
                    Self::m95_stopped(audio, sound);
                    return false;
                }
            }
            true
        });
    }

    /// Stops any sound associated with the given Display Object and its children. The DO must represent the parent.
    /// Sounds associated with DOs are an AVM1/Timeline concept and should not be called from AVM2 scripts.
    pub fn stop_sounds_on_parent_and_children(
        &mut self,
        audio: &mut dyn AudioBackend,
        display_object: DisplayObject<'gc>,
    ) {
        self.sounds.retain(move |sound| {
            let mut other = sound.display_object;
            while let Some(other_do) = other {
                if DisplayObject::ptr_eq(other_do, display_object) {
                    audio.stop_sound(sound.instance);
                    Self::m95_stopped(audio, sound);
                    return false;
                }
                other = other_do.parent();
            }
            true
        });
    }

    pub fn stop_all_sounds(&mut self, audio: &mut dyn AudioBackend) {
        for s in &self.sounds {
            Self::m95_stopped(audio, s);
        }
        self.sounds.clear();
        audio.stop_all_sounds();
    }

    pub fn is_sound_playing(&self, sound: SoundInstanceHandle) -> bool {
        self.sounds.iter().any(|other| other.instance == sound)
    }

    pub fn is_sound_playing_with_handle(&self, sound: SoundHandle) -> bool {
        self.sounds.iter().any(|other| other.sound == Some(sound))
    }

    pub fn start_stream(
        &mut self,
        audio: &mut dyn AudioBackend,
        movie_clip: MovieClip<'gc>,
        clip_frame: u16,
        data: crate::tag_utils::SwfSlice,
        stream_info: &swf::SoundStreamHead,
    ) -> Option<SoundInstanceHandle> {
        if self.sounds.len() < Self::MAX_SOUNDS {
            let handle = audio.start_stream(data, stream_info).ok()?;
            let instance = SoundInstance {
                sound: None,
                instance: handle,
                display_object: Some(movie_clip.into()),
                transform: display_object::SoundTransform::default(),
                avm1_object: None,
                avm2_object: None,
                stream_start_frame: Some(clip_frame),
                wiiflash_m95: (wiiflash_m95_voice::frame(), std::time::Instant::now(), 0),
            };
            audio.set_sound_transform(handle, self.transform_for_sound(&instance));
            self.sounds.push(instance);
            wiiflash_m93_sound::live(self.sounds.len());
            Some(handle)
        } else {
            wiiflash_m93_sound::bump(&wiiflash_m93_sound::STREAM_CAP_DROPS);
            None
        }
    }

    pub fn start_substream(
        &mut self,
        audio: &mut dyn AudioBackend,
        stream_data: Substream,
        movie_clip: MovieClip<'gc>,
        stream_info: &SoundStreamInfo,
    ) -> Result<SoundInstanceHandle, DecodeError> {
        if self.sounds.len() < Self::MAX_SOUNDS {
            let handle = audio.start_substream(stream_data, stream_info)?;
            let instance = SoundInstance {
                sound: None,
                instance: handle,
                display_object: Some(movie_clip.into()),
                transform: display_object::SoundTransform::default(),
                avm1_object: None,
                avm2_object: None,
                stream_start_frame: None,
                wiiflash_m95: (wiiflash_m95_voice::frame(), std::time::Instant::now(), 0),
            };
            audio.set_sound_transform(handle, self.transform_for_sound(&instance));
            self.sounds.push(instance);
            wiiflash_m93_sound::live(self.sounds.len());
            Ok(handle)
        } else {
            wiiflash_m93_sound::bump(&wiiflash_m93_sound::STREAM_CAP_DROPS);
            Err(DecodeError::TooManySounds)
        }
    }

    /// Returns the difference in seconds between the primary audio stream's time and the player's time.
    pub fn audio_skew_time(&mut self, audio: &mut dyn AudioBackend, offset_ms: f64) -> f64 {
        // Consider the first playing "stream" sound to be the primary audio track.
        // Needs research: It's not clear how Flash handles the case of multiple stream sounds.
        let (i, skew) = self
            .sounds
            .iter()
            .enumerate()
            .find_map(|(i, instance)| {
                let start_frame = instance.stream_start_frame?;
                let clip = instance
                    .display_object
                    .and_then(|clip| clip.as_movie_clip())?;
                let stream_pos = audio.get_sound_position(instance.instance)?;
                let frame_rate = clip.movie().frame_rate().to_f64();

                // Calculate the difference in time between the owning movie clip and its audio track.
                // If the difference is beyond some threshold, inform the player to adjust playback speed.
                let timeline_pos = f64::from(clip.current_frame().saturating_sub(start_frame))
                    / frame_rate
                    + offset_ms / 1000.0;

                Some((i, stream_pos / 1000.0 - timeline_pos))
            })
            .unwrap_or_default();

        // Calculate the syncing threshold based on the audio backend's frequency in updating sound position.
        let sync_threshold = audio
            .position_resolution()
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(Self::STREAM_DEFAULT_SYNC_THRESHOLD);

        if skew.abs() >= Self::STREAM_RESTART_THRESHOLD {
            // Way out of sync, let's stop the entire stream.
            // The movie clip will probably restart it naturally on the next frame.
            let instance = &self.sounds[i];
            audio.stop_sound(instance.instance);
            Self::m95_stopped(audio, instance);
            self.sounds.swap_remove(i);
            0.0
        } else if skew.abs() >= sync_threshold {
            // Slightly out of sync, adjust player speed to compensate.
            skew
        } else {
            // More or less in sync, no adjustment.
            0.0
        }
    }

    pub fn global_sound_transform(&self) -> &display_object::SoundTransform {
        &self.global_sound_transform
    }

    pub fn set_global_sound_transform(&mut self, sound_transform: display_object::SoundTransform) {
        self.global_sound_transform = sound_transform;
        self.transforms_dirty = true;
    }

    /// Get the local sound transform of a single sound instance.
    pub fn local_sound_transform(
        &self,
        instance: SoundInstanceHandle,
    ) -> Option<&display_object::SoundTransform> {
        if let Some(i) = self
            .sounds
            .iter()
            .position(|other| other.instance == instance)
        {
            let instance = &self.sounds[i];
            Some(&instance.transform)
        } else {
            None
        }
    }

    /// Set the local sound transform of a single sound instance.
    pub fn set_local_sound_transform(
        &mut self,
        instance: SoundInstanceHandle,
        sound_transform: display_object::SoundTransform,
    ) {
        if let Some(i) = self
            .sounds
            .iter()
            .position(|other| other.instance == instance)
        {
            let instance = &mut self.sounds[i];

            instance.transform = sound_transform;
            self.transforms_dirty = true;
        }
    }

    pub fn set_sound_transform_with_handle(
        &mut self,
        sound: SoundHandle,
        sound_transform: display_object::SoundTransform,
    ) {
        let mut changed = false;

        for other in &mut self.sounds {
            if other.sound == Some(sound) {
                other.transform = sound_transform;
                changed = true;
            }
        }

        if changed {
            self.transforms_dirty = true;
        }
    }

    /// Returns the number of seconds that a timeline audio stream should buffer before playing.
    ///
    /// Currently unused by Ruffle.
    pub fn stream_buffer_time(&self) -> i32 {
        self.stream_buffer_time
    }

    /// Sets the number of seconds that a timeline audio stream should buffer before playing.
    ///
    /// Currently unused by Ruffle.
    pub fn set_stream_buffer_time(&mut self, stream_buffer_time: i32) {
        self.stream_buffer_time = stream_buffer_time;
    }

    pub fn set_sound_transforms_dirty(&mut self) {
        self.transforms_dirty = true;
    }

    fn transform_for_sound(&self, sound: &SoundInstance<'gc>) -> SoundTransform {
        let mut transform = sound.transform;
        let mut parent = sound.display_object;
        while let Some(display_object) = parent {
            transform = transform.concat(display_object.base().sound_transform());
            parent = display_object.parent();
        }
        transform.concat(self.global_sound_transform).into()
    }

    /// Update the sound transforms for all sounds.
    /// This should be called whenever a sound transform changes on a display object.
    fn update_sound_transforms(&mut self, audio: &mut dyn AudioBackend) {
        // This updates the sound transform for all sounds, even though the transform has
        // only changed on a single display object. There are only a small amount
        // of sounds playing at any time, so this shouldn't be a big deal.
        if self.transforms_dirty {
            for sound in &self.sounds {
                let transform = self.transform_for_sound(sound);
                audio.set_sound_transform(sound.instance, transform);
            }
            self.transforms_dirty = false;
        }
    }

    pub fn perform_sound_event(
        display_object: DisplayObject<'gc>,
        context: &mut UpdateContext<'gc>,
        character_id: CharacterId,
        sound_info: &SoundInfo,
    ) {
        if let Some(handle) = context
            .library
            .library_for_movie_mut(display_object.movie())
            .get_sound(character_id)
        {
            use swf::SoundEvent;
            // The sound event type is controlled by the "Sync" setting in the Flash IDE.
            match sound_info.event {
                // "Event" sounds always play, independent of the timeline.
                SoundEvent::Event => {
                    let _ =
                        context.start_sound(handle, sound_info, None, Some(display_object), None);
                }

                // "Start" sounds only play if an instance of the same sound is not already playing.
                SoundEvent::Start => {
                    if !context.is_sound_playing_with_handle(handle) {
                        let _ = context.start_sound(
                            handle,
                            sound_info,
                            None,
                            Some(display_object),
                            None,
                        );
                    }
                }

                // "Stop" stops any active instances of a given sound.
                SoundEvent::Stop => context.stop_sounds_with_handle(handle),
            }
        }
    }
}

impl Default for AudioManager<'_> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Collect)]
#[collect(no_drop)]
pub struct SoundInstance<'gc> {
    /// The handle to the sound instance in the audio backend.
    #[collect(require_static)]
    instance: SoundInstanceHandle,

    /// The handle to the sound definition in the audio backend.
    /// This will be `None` for stream sounds.
    #[collect(require_static)]
    sound: Option<SoundHandle>,

    /// The display object that this sound is playing in, if any.
    /// Used for volume mixing and `Sound.stop()`.
    display_object: Option<DisplayObject<'gc>>,

    /// The local sound transform of this sound.
    ///
    /// AVM2 sounds only have a local sound transform. In AVM1, sound instances
    /// have a local transform if they have loaded a sound with `loadSound()`,
    /// otherwise they get the sound transform of the display object
    /// they're associated with.
    #[collect(require_static)]
    transform: display_object::SoundTransform,

    /// The AVM1 `Sound` object associated with this sound, if any.
    avm1_object: Option<Avm1Object<'gc>>,

    /// The AVM2 `SoundChannel` object associated with this sound, if any.
    avm2_object: Option<SoundChannelObject<'gc>>,

    stream_start_frame: Option<u16>,

    /// WiiFlash Mission 95: (Flash frame at the start, wall-clock start, expected length in ms (0 = unknown)).
    #[collect(require_static)]
    wiiflash_m95: (u32, std::time::Instant, u32),
}

/// A sound transform for a playing sound, for use by audio backends.
/// This differs from `display_object::SoundTransform` by being
/// already converted to `f32` and having `volume` baked in.
#[derive(Debug, PartialEq, Clone)]
pub struct SoundTransform {
    pub left_to_left: f32,
    pub left_to_right: f32,
    pub right_to_left: f32,
    pub right_to_right: f32,
}

impl From<display_object::SoundTransform> for SoundTransform {
    /// Converts from a `display_object::SoundTransform` to a `backend::audio::SoundTransform`.
    fn from(other: display_object::SoundTransform) -> Self {
        const SCALE: f32 = display_object::SoundTransform::MAX_VOLUME.pow(2) as f32;

        // The volume multiplication wraps around at `u32::MAX`.
        Self {
            left_to_left: other.left_to_left.wrapping_mul(other.volume) as f32 / SCALE,
            left_to_right: other.left_to_right.wrapping_mul(other.volume) as f32 / SCALE,
            right_to_left: other.right_to_left.wrapping_mul(other.volume) as f32 / SCALE,
            right_to_right: other.right_to_right.wrapping_mul(other.volume) as f32 / SCALE,
        }
    }
}

impl Default for SoundTransform {
    fn default() -> Self {
        Self {
            left_to_left: 1.0,
            left_to_right: 0.0,
            right_to_left: 0.0,
            right_to_right: 1.0,
        }
    }
}
