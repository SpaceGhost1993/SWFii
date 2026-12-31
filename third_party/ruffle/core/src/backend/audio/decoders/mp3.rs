use crate::backend::audio::decoders::{Decoder, Mp3Metadata, SeekableDecoder};
use std::io::{Cursor, Read};
use symphonia::{
    core::{
        self, audio, codecs, errors,
        formats::{self, FormatReader},
        io,
    },
    default::formats::MpaReader as SymphoniaMpaReader,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("Couldn't decode MP3 frame: {0}")]
    FrameDecode(#[from] errors::Error),

    #[error("No default track")]
    NoDefaultTrack,

    #[error("Invalid sample rate")]
    InvalidSampleRate,

    #[error("Invalid channels")]
    InvalidChannels,

    /// WiiFlash Mission 138 (B): the decoder's state could not be allocated (memory refused): the sound is not started.
    #[error("Not enough memory for an MP3 decoder")]
    Memory,
}

/// WiiFlash Mission 138 (B): symphonia allocates the MP3 decoder's state (about 22 KiB for layer III, plus the reader's
/// and the sample buffers) infallibly. A fallible probe of that size first (freed at once, so the decoder takes the same
/// block right after) turns a refusal into `Error::Memory` (the sound does not start, counted) instead of a FATAL.
/// Switch: follows `wiiflash_m138::OPTIONAL_ON` (m138-optional-off.txt = M137 behaviour).
fn m138_room() -> Result<(), Error> {
    m138_room_of(32 << 10)
}

/// The probe for `bytes` (also used for the media stream's 64 KiB read buffer, made before the decoder).
fn m138_room_of(bytes: usize) -> Result<(), Error> {
    if !crate::wiiflash_m138::OPTIONAL_ON.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    let mut v: Vec<u8> = Vec::new();
    if v.try_reserve_exact(bytes).is_err() {
        crate::wiiflash_m138::SOUND_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Err(Error::Memory);
    }
    Ok(())
}

/// WiiFlash Mission 141 (G): the media stream with its 64 KiB ring allocated fallibly (symphonia-core-m102 try_new); a
/// refusal is a refused sound (M138/M139: AVM1 Sound objects then complete silently on time), never an abort.
fn m141_stream(source: Box<dyn io::MediaSource>) -> Result<io::MediaSourceStream, Error> {
    match io::MediaSourceStream::try_new(source, Default::default()) {
        Some(s) => Ok(s),
        None => {
            crate::wiiflash_m138::SOUND_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err(Error::Memory)
        }
    }
}

/// WiiFlash Mission 141 (G): the MP3 decoder; its 22,064 B Layer 3 state is allocated fallibly (symphonia-bundle-mp3-m139),
/// a refusal becomes Error::Memory like the stream's.
fn m141_make(codec_params: &codecs::CodecParameters) -> Result<Box<dyn codecs::Decoder>, Error> {
    match symphonia::default::get_codecs().make(codec_params, &Default::default()) {
        Ok(d) => Ok(d),
        Err(symphonia::core::errors::Error::LimitError(m)) if m.contains("WiiFlash M141") => {
            crate::wiiflash_m138::SOUND_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err(Error::Memory)
        }
        Err(e) => Err(e.into()),
    }
}

pub struct Mp3Decoder {
    reader: SymphoniaMpaReader,
    decoder: Box<dyn codecs::Decoder>,
    sample_buf: audio::SampleBuffer<i16>,
    cur_sample: usize,
    sample_rate: u16,
    num_channels: u8,
    stream_ended: bool,
}

impl Mp3Decoder {
    // MP3 frames contain 1152 samples.
    const SAMPLE_BUFFER_DURATION: u64 = 1152;

    pub fn new<R: 'static + Read + Send + Sync>(reader: R) -> Result<Self, Error> {
        let source = Box::new(io::ReadOnlySource::new(reader)) as Box<dyn io::MediaSource>;
        m138_room_of(64 << 10)?; // WiiFlash Mission 138: the stream's 64 KiB read buffer
        let source = m141_stream(source)?;
        let reader = SymphoniaMpaReader::try_new(source, &Default::default())?;
        let track = reader.default_track().ok_or(Error::NoDefaultTrack)?;
        let codec_params = track.codec_params.clone();
        m138_room()?;
        let decoder = m141_make(&codec_params)?;
        let sample_rate = codec_params.sample_rate.ok_or(Error::InvalidSampleRate)?;
        let channels = codec_params.channels.ok_or(Error::InvalidChannels)?;
        Ok(Mp3Decoder {
            reader,
            decoder,
            sample_buf: audio::SampleBuffer::new(0, audio::SignalSpec::new(sample_rate, channels)),
            cur_sample: 0,
            num_channels: channels
                .count()
                .try_into()
                .map_err(|_| Error::InvalidChannels)?,
            sample_rate: sample_rate.try_into().map_err(|_| Error::InvalidChannels)?,
            stream_ended: false,
        })
    }

    pub fn new_seekable<R: 'static + AsRef<[u8]> + Send + Sync>(
        reader: Cursor<R>,
    ) -> Result<Self, Error> {
        let source = Box::new(reader) as Box<dyn io::MediaSource>;
        m138_room_of(64 << 10)?; // WiiFlash Mission 138: the stream's 64 KiB read buffer
        let source = m141_stream(source)?;
        let reader = SymphoniaMpaReader::try_new(source, &Default::default())?;
        let track = reader.default_track().ok_or(Error::NoDefaultTrack)?;
        let codec_params = track.codec_params.clone();
        m138_room()?;
        let decoder = m141_make(&codec_params)?;
        let sample_rate = codec_params.sample_rate.ok_or(Error::InvalidSampleRate)?;
        let channels = codec_params.channels.ok_or(Error::InvalidChannels)?;
        Ok(Mp3Decoder {
            reader,
            decoder,
            sample_buf: audio::SampleBuffer::new(
                Self::SAMPLE_BUFFER_DURATION,
                audio::SignalSpec::new(sample_rate, channels),
            ),
            cur_sample: 0,
            num_channels: channels.count() as u8,
            sample_rate: sample_rate as u16,
            stream_ended: false,
        })
    }

    /// WiiFlash Mission 119 (S2): the seekable decoder of `new_seekable`, over any media source (an MP3 file on the SD
    /// card read in pieces) instead of bytes in memory. Same reader, decoder and buffers, so the same samples.
    pub fn new_from_source(source: Box<dyn io::MediaSource>) -> Result<Self, Error> {
        m138_room_of(64 << 10)?; // WiiFlash Mission 138: the stream's 64 KiB read buffer
        let source = m141_stream(source)?;
        let reader = SymphoniaMpaReader::try_new(source, &Default::default())?;
        let track = reader.default_track().ok_or(Error::NoDefaultTrack)?;
        let codec_params = track.codec_params.clone();
        m138_room()?;
        let decoder = m141_make(&codec_params)?;
        let sample_rate = codec_params.sample_rate.ok_or(Error::InvalidSampleRate)?;
        let channels = codec_params.channels.ok_or(Error::InvalidChannels)?;
        Ok(Mp3Decoder {
            reader,
            decoder,
            sample_buf: audio::SampleBuffer::new(
                Self::SAMPLE_BUFFER_DURATION,
                audio::SignalSpec::new(sample_rate, channels),
            ),
            cur_sample: 0,
            num_channels: channels.count() as u8,
            sample_rate: sample_rate as u16,
            stream_ended: false,
        })
    }

    fn next_frame(&mut self) {
        if self.stream_ended {
            return;
        }

        self.cur_sample = 0;
        while let Ok(packet) = self.reader.next_packet() {
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    if self.sample_buf.capacity() < decoded.capacity() {
                        // Ensure our buffer has enough space for the decoded samples.
                        self.sample_buf = audio::SampleBuffer::new(
                            decoded.capacity() as core::units::Duration,
                            *decoded.spec(),
                        );
                    }
                    self.sample_buf.copy_interleaved_ref(decoded);
                    return;
                }
                // Decode errors are not fatal.
                Err(errors::Error::DecodeError(_)) => (),
                Err(_) => break,
            }
        }
        // EOF reached.
        self.stream_ended = true;
    }
}

impl Iterator for Mp3Decoder {
    type Item = [i16; 2];

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.cur_sample >= self.sample_buf.len() {
            self.next_frame();
            if self.stream_ended {
                return None;
            }
        }

        let sample_buf = self.sample_buf.samples();
        if self.num_channels == 2 {
            let samples: [i16; 2] = [sample_buf[self.cur_sample], sample_buf[self.cur_sample + 1]];
            self.cur_sample += 2;
            Some(samples)
        } else {
            let sample = sample_buf[self.cur_sample];
            self.cur_sample += 1;
            Some([sample, sample])
        }
    }
}

impl SeekableDecoder for Mp3Decoder {
    #[inline]
    fn reset(&mut self) {
        self.seek_to_sample_frame(0);
    }

    #[inline]
    fn seek_to_sample_frame(&mut self, frame: u32) {
        // Seek to the desired position,
        let seek_result = self.reader.seek(
            formats::SeekMode::Accurate,
            formats::SeekTo::TimeStamp {
                track_id: 0,
                ts: frame.into(),
            },
        );
        self.sample_buf.clear();
        self.decoder.reset();
        self.cur_sample = 0;
        self.stream_ended = false;
        // Seeking isn't exact, so we may end up slightly before our desired position.
        // Pump samples until we get to the exact position.
        let samples_remaining =
            seek_result.map_or(0, |seek| seek.required_ts.saturating_sub(seek.actual_ts));
        for _ in 0..samples_remaining {
            self.next();
        }
    }
}

impl Decoder for Mp3Decoder {
    #[inline]
    fn num_channels(&self) -> u8 {
        self.num_channels
    }

    #[inline]
    fn sample_rate(&self) -> u16 {
        self.sample_rate
    }
}

/// WiiFlash Mission 119 (S2): `mp3_metadata` (plus the channel count) from any media source. With a seekable source
/// that reports its length, symphonia reads exactly what it reads from a `Cursor` over the same bytes (the first frame,
/// a Xing/Info/VBRI header or 16 frame headers for the bitrate estimate), so the length is the same.
pub fn mp3_metadata_from_source(source: Box<dyn io::MediaSource>) -> Result<(Mp3Metadata, u8), Error> {
    let source = m141_stream(source)?;
    let reader = SymphoniaMpaReader::try_new(source, &Default::default())?;
    let track = reader.default_track().ok_or(Error::NoDefaultTrack)?;
    let num_sample_frames = track.codec_params.n_frames.unwrap_or_default() as u32;
    let sample_rate = track
        .codec_params
        .sample_rate
        .ok_or(Error::InvalidSampleRate)? as u16;
    let channels = track.codec_params.channels.ok_or(Error::InvalidChannels)?.count() as u8;
    Ok((
        Mp3Metadata {
            num_sample_frames,
            sample_rate,
        },
        channels,
    ))
}

/// Returns the sample rate and length of the given MP3.
pub fn mp3_metadata(data: &std::sync::Arc<[u8]>) -> Result<Mp3Metadata, Error> {
    let source =
        m141_stream(Box::new(Cursor::new(data.clone())))?;
    let reader = SymphoniaMpaReader::try_new(source, &Default::default())?;
    let track = reader.default_track().ok_or(Error::NoDefaultTrack)?;
    let num_sample_frames = track.codec_params.n_frames.unwrap_or_default() as u32;
    let sample_rate = track
        .codec_params
        .sample_rate
        .ok_or(Error::InvalidSampleRate)? as u16;
    Ok(Mp3Metadata {
        num_sample_frames,
        sample_rate,
    })
}
