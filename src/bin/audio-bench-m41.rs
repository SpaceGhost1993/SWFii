//! Mission 41 PC audio benchmark and exactness check for direct mixing (not part of the Wii build).
//! Same scenarios as audio-bench-m40, but the two columns are cached = M40 path (cache on, direct mixing off) and
//! direct = M41 (cache on, direct mixing on). Panned scenarios give every voice a non-identity transform.
//!
//! usage: audio-bench-m41 <file.swf> <label> [seconds-per-run] [reps]
//!
//! The SWF's own DefineSound data, Ruffle's AudioMixer at 48 kHz stereo, the M39 block mixer, 480-frame mix calls.
//! Every run uses a freshly built mixer (fresh cache). Modes: fast = M39 (cache off), cached = M40 (cache on).
//! 1. sound survey: per sound rate, frames, skip, decoded size, decoder creation + first-frames time (start cost).
//! 2. mix: N voices (1, 4, 8, 16, 24) playing the sounds in turn, restarted when they end; mixer time, start_sound time,
//!    output hash (must be identical), cache counters, peak heap.
//! 3. same: every voice plays the same short sound. evict: all sounds with a 256 KiB budget (forces eviction).
//! 4. variety: loops, in/out points, envelopes, transforms, stops, volume change, uneven call sizes, run twice in one
//!    mixer (second pass replays the cache); positions, peaks and sample history hashed.
use ruffle_core::backend::audio::{AudioMixer, SoundHandle, SoundTransform, swf, wiiflash_m40, wiiflash_m41, wiiflash_set_m39_block_mix};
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
    start_secs: f64,
    hash: u64,
    starts: u32,
    peak_heap: usize,
    c: [u32; 14],
}

/// `direct` false = M40 path (cache on, direct off), true = M41 (cache on, direct on).
fn build(list: &[&swf::Sound], direct: bool) -> (AudioMixer, Vec<SoundHandle>) {
    let mut m = AudioMixer::new(2, 48_000);
    m.wiiflash_m40_set_local(Some(true), false);
    m.wiiflash_m41_set_local(Some(direct));
    let h = list.iter().filter_map(|s| m.register_sound(s).ok()).collect();
    (m, h)
}

fn diff(a: [u32; 14], b: [u32; 14]) -> [u32; 14] {
    let mut d = b;
    for i in 0..9 {
        d[i] = b[i].wrapping_sub(a[i]);
    }
    d
}

fn mix_run(list: &[&swf::Sound], pick: &[usize], voices: usize, frames: usize, cache: bool, first: usize, panned: bool) -> Run {
    let (mut m0, sounds) = build(list, cache);
    let (m, sounds) = (&mut m0, &sounds[..]);
    let proxy = m.proxy();
    let simple = swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: None };
    let c0 = wiiflash_m40::get();
    let mut next = first;
    let mut starts = 0;
    let mut start_secs = 0f64;
    let base = g::heap_current();
    g::reset_heap_peak();
    let start = |m: &mut AudioMixer, next: &mut usize, starts: &mut u32, start_secs: &mut f64| {
        let h = sounds[pick[*next % pick.len()]];
        *next += 1;
        *starts += 1;
        let t = Instant::now();
        let r = m.start_sound(h, &simple).ok();
        *start_secs += t.elapsed().as_secs_f64();
        if panned {
            if let Some(i) = r {
                // Flash panning: pan p in [-1, 1] -> left/right gains, as Chronotron's sound transforms do.
                let p = ((*next * 37) % 21) as f32 / 10.0 - 1.0;
                let (lg, rg) = (if p > 0.0 { 1.0 - p } else { 1.0 }, if p < 0.0 { 1.0 + p } else { 1.0 });
                m.set_sound_transform(i, SoundTransform { left_to_left: lg, left_to_right: 0.0, right_to_left: 0.0, right_to_right: rg });
            }
        }
        r
    };
    let mut playing: Vec<_> = (0..voices).map(|_| start(m, &mut next, &mut starts, &mut start_secs)).collect();
    let mut buf = vec![0f32; 480 * 2];
    let mut hash = 0xcbf29ce484222325u64;
    let mut spent = 0f64;
    let mut done = 0;
    while done < frames {
        let t = Instant::now();
        proxy.mix_f32(&mut buf);
        spent += t.elapsed().as_secs_f64();
        fnv(&mut hash, &buf);
        done += 480;
        for i in 0..playing.len() {
            if playing[i].is_none_or(|h| m.get_sound_position(h).is_none()) {
                playing[i] = start(m, &mut next, &mut starts, &mut start_secs);
            }
        }
    }
    let peak = g::heap_peak().saturating_sub(base);
    let c = diff(c0, wiiflash_m40::get());
    m.stop_all_sounds();
    Run { secs: spent, start_secs, hash, starts, peak_heap: peak, c }
}

/// Mixed scenario, played twice in one mixer; returns the hash of each pass and the cache counters.
fn variety(list: &[&swf::Sound], cache: bool) -> (u64, u64, [u32; 14]) {
    let (mut m0, sounds) = build(list, cache);
    let (m, sounds) = (&mut m0, &sounds[..]);
    let proxy = m.proxy();
    let c0 = wiiflash_m40::get();
    let env = |pts: &[(u32, f32, f32)]| Some(pts.iter().map(|&(s, l, r)| swf::SoundEnvelopePoint { sample: s, left_volume: l, right_volume: r }).collect::<Vec<_>>());
    let settings = [
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 3, envelope: None },
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: Some(2000), out_sample: Some(30000), num_loops: 2, envelope: None },
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: env(&[(0, 0.0, 1.0), (20000, 1.0, 0.2), (60000, 0.5, 0.5)]) },
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: Some(500), out_sample: None, num_loops: 4, envelope: env(&[(0, 1.0, 1.0), (10000, 0.0, 0.0)]) },
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: None },
        swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 0, envelope: None },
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
    let mut out = [0u64; 2];
    for (pass, o) in out.iter_mut().enumerate() {
        let mut hash = 0xcbf29ce484222325u64;
        let mut handles = Vec::new();
        let mut k = 0usize;
        m.set_volume(1.0);
        for step in 0..1500 {
            if step % 7 == 0 {
                let h = sounds[k % sounds.len()];
                if let Ok(i) = m.start_sound(h, &settings[k % settings.len()]) {
                    m.set_sound_transform(i, transforms[k % transforms.len()].clone());
                    handles.push(i);
                }
                k += 1;
            }
            if step % 23 == 11 && handles.len() > 6 {
                let i = handles.remove(0);
                m.stop_sound(i);
            }
            if step % 13 == 5 {
                if let Some(&i) = handles.last() {
                    m.set_sound_transform(i, transforms[(step / 13) % transforms.len()].clone());
                }
            }
            if step == 700 {
                m.set_volume(0.6);
            }
            let n = sizes[step % sizes.len()];
            let mut buf = vec![0f32; n * 2];
            proxy.mix_f32(&mut buf);
            fnv(&mut hash, &buf);
            handles.retain(|&i| m.get_sound_position(i).is_some());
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
        // Let everything finish so the first pass's recordings are inserted.
        for _ in 0..4000 {
            let mut buf = vec![0f32; 480 * 2];
            proxy.mix_f32(&mut buf);
            fnv(&mut hash, &buf);
        }
        let _ = pass;
        *o = hash;
    }
    let c = diff(c0, wiiflash_m40::get());
    m.set_volume(1.0);
    m.stop_all_sounds();
    (out[0], out[1], c)
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn cstr(c: &[u32; 14]) -> String {
    format!("hits {} misses {} uncacheable {} inserts {} evictions {} failed {} early {} skipped {} | cache {} KiB in {} sounds",
        c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[8], c[9] / 1024, c[11])
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let path = &a[1];
    let label = a.get(2).cloned().unwrap_or_else(|| "swf".into());
    let secs: f64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(10.0);
    let reps: usize = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(3);
    wiiflash_set_m39_block_mix(true);
    wiiflash_m40::set_cache(true, 2 << 20);
    wiiflash_m41::set_fpu(std::env::var_os("WIIFLASH_M41_FPU").is_some());
    println!("m41bench {label} direct conversions: {}", if wiiflash_m41::fpu() { "FPU-only (direct_fpu = yes)" } else { "as casts (default)" });
    let bytes = std::fs::read(path).expect("read swf");
    let buf = ::swf::decompress_swf(&bytes[..]).expect("decompress");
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
    let list: Vec<&swf::Sound> = defs.iter().collect();
    // 1. survey
    let (m, hs) = build(&list, false);
    let mut short = Vec::new();
    let mut tot_bytes = 0u64;
    let mut n_mp3 = 0;
    for (i, s) in defs.iter().enumerate() {
        let Some(&h) = hs.get(i) else { continue };
        let skip = if s.format.compression == swf::AudioCompression::Mp3 && s.data.len() >= 2 { u16::from_le_bytes([s.data[0], s.data[1]]) } else { 0 };
        let t = Instant::now();
        let n = m.wiiflash_m39_decode_all(h);
        let dt = t.elapsed().as_secs_f64();
        let secs_audio = s.num_samples as f64 / s.format.sample_rate.max(1) as f64;
        let bytes = n * if s.format.is_stereo { 4 } else { 2 };
        if s.format.compression == swf::AudioCompression::Mp3 {
            n_mp3 += 1;
            tot_bytes += bytes;
        }
        if s.format.compression == swf::AudioCompression::Mp3 && secs_audio <= 3.0 {
            short.push(i);
        }
        println!("m41bench {label} sound {i}: {:?} {} Hz {} frames {:.2} s skip {skip} | decoded {n} frames = {} KiB as PCM ({}) | full decode {:.2} ms",
            s.format.compression, s.format.sample_rate, s.num_samples, secs_audio, bytes / 1024, if s.format.is_stereo { "stereo" } else { "mono" }, dt * 1e3);
    }
    println!("m41bench {label} survey: {} sounds, {n_mp3} MP3, {} MP3 of 3 s or less; all MP3 decoded = {} KiB of PCM", defs.len(), short.len(), tot_bytes / 1024);
    // start cost (decoder creation + resampler priming = what the game thread pays in start_sound)
    let simple = swf::SoundInfo { event: swf::SoundEvent::Event, in_sample: None, out_sample: None, num_loops: 1, envelope: None };
    for cache in [false, true] {
        let (mut m, hs) = build(&list, cache);
        let p = m.proxy();
        // play every sound once to the end so the cached mixer has them
        let mut times = Vec::new();
        for round in 0..2 {
            let mut t_round = 0f64;
            let mut n = 0;
            for &h in &hs {
                let t = Instant::now();
                let r = m.start_sound(h, &simple);
                t_round += t.elapsed().as_secs_f64();
                n += r.is_ok() as u32;
                let mut buf = vec![0f32; 4800 * 2];
                if let Ok(i) = r {
                    for _ in 0..2000 {
                        p.mix_f32(&mut buf);
                        if m.get_sound_position(i).is_none() {
                            break;
                        }
                    }
                }
                m.stop_all_sounds();
                let mut buf = vec![0f32; 8];
                p.mix_f32(&mut buf);
            }
            let _ = round;
            times.push(t_round * 1e6 / n.max(1) as f64);
        }
        println!("m41bench {label} start_sound cost {}: first play {:.1} us/start, second play {:.1} us/start", if cache { "direct" } else { "cached" }, times[0], times[1]);
    }
    let all: Vec<usize> = (0..hs.len()).collect();
    let frames = (secs * 48_000.0) as usize / 480 * 480;
    let mut scen: Vec<(String, Vec<usize>, usize, u32, bool)> = Vec::new();
    for v in [1usize, 4, 8, 16, 24] {
        scen.push((format!("all-sounds voices {v:2}"), all.clone(), v, 2048, false));
    }
    if !short.is_empty() {
        for v in [1usize, 4, 8, 16, 24] {
            scen.push((format!("short-sounds voices {v:2}"), short.clone(), v, 2048, false));
        }
        for v in [8usize, 16] {
            scen.push((format!("short-panned voices {v:2}"), short.clone(), v, 2048, true));
        }
    }
    if let Some(&s) = short.iter().max_by_key(|&&i| defs[i].num_samples) {
        scen.push(("same-sound voices  8".into(), vec![s], 8, 2048, false));
        scen.push(("same-panned voices 8".into(), vec![s], 8, 2048, true));
    }
    scen.push(("evict-256KiB voices 8".into(), all.clone(), 8, 256, false));
    for (name, pick, voices, kib, panned) in &scen {
        wiiflash_m40::set_cache(true, kib * 1024);
        let mut t = [Vec::new(), Vec::new()];
        let mut st = [Vec::new(), Vec::new()];
        let mut same = true;
        let mut info: [Option<Run>; 2] = [None, None];
        for r in 0..reps {
            let order = if r % 2 == 0 { [false, true] } else { [true, false] };
            let mut hashes = [0u64; 2];
            for cache in order {
                let run = mix_run(&list, pick, *voices, frames, cache, r, *panned);
                hashes[cache as usize] = run.hash;
                t[cache as usize].push(run.secs);
                st[cache as usize].push(run.start_secs);
                info[cache as usize] = Some(run);
            }
            same &= hashes[0] == hashes[1];
        }
        let (f, c) = (median(&mut t[0]), median(&mut t[1]));
        let (sf, sc) = (median(&mut st[0]), median(&mut st[1]));
        let (i0, i1) = (info[0].take().unwrap(), info[1].take().unwrap());
        let per = |x: f64| x * 1e9 / (frames * voices) as f64;
        println!("m41bench {label} {name} budget {kib} KiB: cached {:.2} ms/s ({:.1} ns/voice-frame) | direct {:.2} ms/s ({:.1} ns/voice-frame) | speed-up x{:.2} | start_sound total cached {:.2} ms direct {:.2} ms for {}/{} starts | identical {same} | peak heap KiB cached {} direct {} | {} | direct starts {}",
            f * 1e3 / secs, per(f), c * 1e3 / secs, per(c), f / c, sf * 1e3, sc * 1e3, i0.starts, i1.starts, i0.peak_heap / 1024, i1.peak_heap / 1024, cstr(&i1.c), wiiflash_m41::DIRECT_STARTS.load(std::sync::atomic::Ordering::Relaxed));
    }
    wiiflash_m40::set_cache(true, 2 << 20);
    let (a0, a1, _) = variety(&list, false);
    let (b0, b1, c) = variety(&list, true);
    println!("m41bench {label} variety: cached pass1 {a0:016x} pass2 {a1:016x} | direct pass1 {b0:016x} pass2 {b1:016x} | identical {} | {}",
        a0 == b0 && a1 == b1, cstr(&c));
    wiiflash_m40::set_cache(true, 64 * 1024);
    let (b0, b1, c) = variety(&list, true);
    println!("m41bench {label} variety-64KiB: direct pass1 {b0:016x} pass2 {b1:016x} | identical {} | {}", a0 == b0 && a1 == b1, cstr(&c));
    wiiflash_m40::set_cache(true, 2 << 20);
    let t = Instant::now();
    let bad = wiiflash_m41::selfcheck();
    println!("m41bench {label} conversion self-check: {bad} mismatches ({:.1} s)", t.elapsed().as_secs_f64());
}
