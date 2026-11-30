//! Mission 39 PC audio benchmark and exactness check (not part of the Wii build).
//!
//! usage: audio-bench-m39 <file.swf> <label> [seconds-per-run] [reps]
//!
//! Uses the SWF's own DefineSound data with Ruffle's AudioMixer at 48 kHz stereo, as WiiFlash does.
//! 1. decode: every sound decoded to the end with the decoder the mixer uses (ns per source frame).
//! 2. resample: decoder + resampler, frames pulled one by one (original) or in blocks (M39), no mixing.
//! 3. mix: N voices (1, 4, 8, 16, 24) of the sounds in turn, each restarted when it ends, mixed in 480-frame calls
//!    by `mix_f32` with the M39 switch off (Mission 37 loop) and on. The same run with the sounds pre-decoded to
//!    16-bit PCM separates MP3 decoding from resampling + mixing.
//! 4. exactness: original vs M39 output bytes for every N, and a mixed scenario with loops, in/out points,
//!    envelopes, sound transforms (including cross-channel and zero) and uneven call sizes.
use ruffle_core::backend::audio::{AudioMixer, SoundHandle, SoundTransform, swf, wiiflash_set_m39_block_mix};
use std::time::Instant;
use wiiflash_memory_player as g;

fn fnv(h: &mut u64, d: &[f32]) {
    for v in d {
        for b in v.to_bits().to_le_bytes() {
            *h ^= b as u64;
            *h = h.wrapping_mul(0x100000001b3);
        }
    }
}

struct Run {
    secs: f64,
    hash: u64,
    starts: u32,
    peak_heap: usize,
}

/// Mixes `frames` output frames with `voices` voices playing the sounds in turn.
/// A new mixer with `list` registered in order (fresh slot map and output history for every run).
fn build(list: &[&swf::Sound]) -> (AudioMixer, Vec<SoundHandle>) {
    let mut m = AudioMixer::new(2, 48_000);
    let h = list.iter().filter_map(|s| m.register_sound(s).ok()).collect();
    (m, h)
}

fn mix_run(list: &[&swf::Sound], voices: usize, frames: usize, fast: bool, first: usize) -> Run {
    wiiflash_set_m39_block_mix(fast);
    let (mut m0, sounds) = build(list);
    let (m, sounds) = (&mut m0, &sounds[..]);
    let proxy = m.proxy();
    let simple = swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: None };
    let mut next = first;
    let mut starts = 0;
    let mut playing: Vec<_> = (0..voices)
        .map(|_| {
            let h = sounds[next % sounds.len()];
            next += 1;
            starts += 1;
            m.start_sound(h, &simple).ok()
        })
        .collect();
    let mut buf = vec![0f32; 480 * 2];
    let mut hash = 0xcbf29ce484222325u64;
    let mut spent = 0f64;
    let base = g::heap_current();
    g::reset_heap_peak();
    let mut done = 0;
    while done < frames {
        let t = Instant::now();
        proxy.mix_f32(&mut buf);
        spent += t.elapsed().as_secs_f64();
        fnv(&mut hash, &buf);
        done += 480;
        for p in playing.iter_mut() {
            if p.is_none_or(|h| m.get_sound_position(h).is_none()) {
                let h = sounds[next % sounds.len()];
                next += 1;
                starts += 1;
                *p = m.start_sound(h, &simple).ok();
            }
        }
    }
    let peak = g::heap_peak().saturating_sub(base);
    m.stop_all_sounds();
    Run { secs: spent, hash, starts, peak_heap: peak }
}

/// Loops, in/out points, envelopes, transforms, uneven call sizes; returns the output hash.
fn variety(list: &[&swf::Sound], fast: bool) -> u64 {
    wiiflash_set_m39_block_mix(fast);
    let (mut m0, sounds) = build(list);
    let (m, sounds) = (&mut m0, &sounds[..]);
    let proxy = m.proxy();
    let env = |pts: &[(u32, f32, f32)]| Some(pts.iter().map(|&(s, l, r)| swf::SoundEnvelopePoint { sample: s, left_volume: l, right_volume: r }).collect::<Vec<_>>());
    let settings = [
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 3, envelope: None },
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: Some(2000), out_sample: Some(30000), num_loops: 2, envelope: None },
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: env(&[(0, 0.0, 1.0), (20000, 1.0, 0.2), (60000, 0.5, 0.5)]) },
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: Some(500), out_sample: None, num_loops: 4, envelope: env(&[(0, 1.0, 1.0), (10000, 0.0, 0.0)]) },
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: None },
    ];
    let transforms = [
        SoundTransform { left_to_left: 1.0, left_to_right: 0.0, right_to_left: 0.0, right_to_right: 1.0 },
        SoundTransform { left_to_left: 0.5, left_to_right: 0.25, right_to_left: 0.3, right_to_right: 0.7 },
        SoundTransform { left_to_left: 0.0, left_to_right: 0.0, right_to_left: 0.0, right_to_right: 0.0 },
        SoundTransform { left_to_left: 1.0, left_to_right: 1.0, right_to_left: 1.0, right_to_right: 1.0 },
        SoundTransform { left_to_left: 0.0, left_to_right: 1.0, right_to_left: 1.0, right_to_right: 0.0 },
        SoundTransform { left_to_left: 0.123, left_to_right: -0.4, right_to_left: 0.0, right_to_right: 0.9 },
    ];
    let sizes = [37usize, 480, 1600, 1, 1023, 256, 2049, 5];
    let mut hash = 0xcbf29ce484222325u64;
    let mut handles = Vec::new();
    let mut k = 0usize;
    for step in 0..400 {
        if step % 7 == 0 {
            let h = sounds[k % sounds.len()];
            if let Ok(i) = m.start_sound(h, &settings[k % settings.len()]) {
                m.set_sound_transform(i, transforms[k % transforms.len()].clone());
                handles.push(i);
            }
            k += 1;
        }
        if step % 23 == 11 && !handles.is_empty() {
            let i = handles.remove(0);
            m.stop_sound(i);
        }
        if step % 13 == 5 {
            if let Some(&i) = handles.last() {
                m.set_sound_transform(i, transforms[(step / 13) % transforms.len()].clone());
            }
        }
        if step == 200 {
            m.set_volume(0.6);
        }
        let n = sizes[step % sizes.len()];
        let mut buf = vec![0f32; n * 2];
        proxy.mix_f32(&mut buf);
        fnv(&mut hash, &buf);
        for &i in &handles {
            if let Some(p) = m.get_sound_peak(i) {
                fnv(&mut hash, &p);
            }
            if let Some(p) = m.get_sound_position(i) {
                fnv(&mut hash, &[p as f32]);
            }
        }
        fnv(&mut hash, &m.get_sample_history().concat());
    }
    m.set_volume(1.0);
    m.stop_all_sounds();
    hash
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let path = &a[1];
    let label = a.get(2).cloned().unwrap_or_else(|| "swf".into());
    let secs: f64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(10.0);
    let reps: usize = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(3);
    let bytes = std::fs::read(path).expect("read swf");
    let buf = ::swf::decompress_swf(&bytes[..]).expect("decompress");
    // Top-level tags read one by one (DefineSound is always top level); other tags are skipped unparsed, so a
    // malformed tag elsewhere (Stick RPG has one) does not stop the benchmark.
    let (data, ver) = (&buf.data[..], buf.header.version());
    let mut defs: Vec<swf::Sound> = Vec::new();
    let mut p = 0usize;
    while p + 2 <= data.len() {
        let cl = u16::from_le_bytes([data[p], data[p + 1]]);
        p += 2;
        let (code, mut len) = ((cl >> 6) as usize, (cl & 63) as usize);
        if len == 63 {
            len = u32::from_le_bytes(data[p..p + 4].try_into().unwrap()) as usize;
            p += 4;
        }
        let end = (p + len).min(data.len());
        if code == 0 {
            break;
        }
        if code == 14 {
            if let Ok(s) = ::swf::read::Reader::new(&data[p..end], ver).read_define_sound() {
                defs.push(s);
            }
        }
        p = end;
    }
    let mut m = AudioMixer::new(2, 48_000);
    let mut sounds = Vec::new();
    let mut fmts = Vec::new();
    for s in &defs {
        {
            if let Ok(h) = m.register_sound(s) {
                sounds.push(h);
                fmts.push(format!("{:?}/{}/{}", s.format.compression, s.format.sample_rate, if s.format.is_stereo { "st" } else { "mo" }));
            }
        }
    }
    println!("m39bench {label}: {} sounds", sounds.len());
    // 1. decode
    let mut dec_frames = 0u64;
    let mut dec_secs = 0f64;
    let mut src_secs = 0f64;
    for _ in 0..2 {
        // warm-up pass then measured pass
        dec_frames = 0;
        dec_secs = 0.0;
        src_secs = 0.0;
        for (i, &h) in sounds.iter().enumerate() {
            let t = Instant::now();
            let n = m.wiiflash_m39_decode_all(h);
            dec_secs += t.elapsed().as_secs_f64();
            dec_frames += n;
            let rate: f64 = fmts[i].split('/').nth(1).unwrap().parse().unwrap();
            src_secs += n as f64 / rate;
        }
    }
    println!("m39bench {label} decode: {dec_frames} source frames ({src_secs:.1} s of audio) in {:.1} ms = {:.1} ns/source frame, {:.3} ms per second of audio",
        dec_secs * 1e3, dec_secs * 1e9 / dec_frames.max(1) as f64, dec_secs * 1e3 / src_secs.max(1e-9));
    // PCM copies
    let pcm_data: Vec<_> = sounds.iter().filter_map(|&h| m.wiiflash_m39_decoded_pcm(h)).collect();
    let pcm_sounds: Vec<swf::Sound> = pcm_data.iter().map(|(rate, stereo, n, data)| swf::Sound { id: 0, format: swf::SoundFormat { compression: swf::AudioCompression::Uncompressed, sample_rate: *rate, is_stereo: *stereo, is_16_bit: true }, num_samples: *n, data: &data[..] }).collect();
    let mut pcm = Vec::new();
    for s in &pcm_sounds {
        if let Ok(p) = m.register_sound(s) {
            pcm.push(p);
        }
    }
    let orig_list: Vec<&swf::Sound> = defs.iter().collect();
    let pcm_list: Vec<&swf::Sound> = pcm_sounds.iter().collect();
    // 2. resample only (decoder + resampler), output frames = all
    for (name, set) in [("mp3/orig", &sounds), ("pcm16", &pcm)] {
        for (mode, fast, block) in [("original", false, false), ("m39", true, true)] {
            let mut times = Vec::new();
            let mut frames = 0usize;
            for _ in 0..reps.max(2) {
                wiiflash_set_m39_block_mix(fast);
                frames = 0;
                let t = Instant::now();
                for &h in set.iter() {
                    frames += m.wiiflash_m39_resample(h, usize::MAX, block);
                }
                times.push(t.elapsed().as_secs_f64());
            }
            let t = median(&mut times);
            println!("m39bench {label} resample {name} {mode}: {frames} output frames, {:.1} ns/output frame", t * 1e9 / frames.max(1) as f64);
        }
    }
    // 3. mix
    let frames = (secs * 48_000.0) as usize / 480 * 480;
    for (name, set) in [("mp3/orig", &orig_list), ("pcm16", &pcm_list)] {
        for voices in [1usize, 4, 8, 16, 24] {
            let mut t_orig = Vec::new();
            let mut t_fast = Vec::new();
            let mut same = true;
            let mut info = (0, 0, 0usize, 0usize);
            for r in 0..reps {
                let order = if r % 2 == 0 { [false, true] } else { [true, false] };
                let mut hashes = [0u64; 2];
                for fast in order {
                    let run = mix_run(set, voices, frames, fast, r);
                    hashes[fast as usize] = run.hash;
                    if fast { t_fast.push(run.secs); info.1 = run.starts; info.3 = run.peak_heap; } else { t_orig.push(run.secs); info.0 = run.starts; info.2 = run.peak_heap; }
                }
                same &= hashes[0] == hashes[1];
            }
            let (o, f) = (median(&mut t_orig), median(&mut t_fast));
            let per = |t: f64| t * 1e9 / (frames * voices) as f64;
            println!("m39bench {label} mix {name} voices {voices:2}: original {:.2} ms/s of audio ({:.1} ns/voice-frame, {:.1} us per 480-frame call) | m39 {:.2} ms/s ({:.1} ns/voice-frame, {:.1} us/call) | speed-up x{:.2} | output identical {} | starts {}/{} | peak heap KiB {}/{}",
                o * 1e3 / secs, per(o), o * 1e6 / (frames / 480) as f64, f * 1e3 / secs, per(f), f * 1e6 / (frames / 480) as f64, o / f, same, info.0, info.1, info.2 / 1024, info.3 / 1024);
        }
    }
    // 4. variety exactness
    for set in [&orig_list, &pcm_list] {
        let a = variety(set, false);
        let b = variety(set, true);
        let c = variety(set, false);
        println!("m39bench {label} variety: original {a:016x} m39 {b:016x} original-again {c:016x} identical {}", a == b && a == c);
    }
    wiiflash_set_m39_block_mix(true);
}
