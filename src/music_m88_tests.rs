//! Mission 88: menu music (PC tests). Fixtures: tests/m88-music (constructed MPEG-1 Layer III tones, public domain;
//! tools/make_music_fixtures_m88.py). Decoding uses the same Symphonia MP3 code the Wii build runs.
use super::*;
use std::path::PathBuf;

fn fx(name: &str) -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/m88-music")).join(name)
}
fn tmp(name: &str) -> PathBuf {
    // Mission 106: one folder per test process (two test processes at once shared and deleted each other's files)
    let d = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-test-music")).join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
/// Decode a whole file: (interleaved 48 kHz stereo output, stream).
fn decode_all(path: &Path, gain: f32) -> (Vec<i16>, Stream) {
    let mut s = Stream::open(path).unwrap();
    let mut out = Vec::new();
    let mut buf = [0i16; 960];
    loop {
        match s.fill(&mut buf, gain) {
            Fill::More(n) => out.extend_from_slice(&buf[..n * 2]),
            Fill::End(n) => {
                out.extend_from_slice(&buf[..n * 2]);
                break;
            }
            Fill::Failed(_, e) => panic!("{e}"),
        }
        assert!(out.len() < 48_000 * 2 * 10, "runaway");
    }
    (out, s)
}
fn rms(v: &[i16]) -> f64 {
    (v.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / v.len().max(1) as f64).sqrt()
}

#[test]
fn m88_music_settings_default_on_50_persist_and_old_files_get_defaults() {
    assert_eq!(MusicPrefs::default(), MusicPrefs { enabled: true, volume: 50 });
    // An M87 browser.txt (colour and theme only): defaults.
    let old = "# SWFii game browser settings\nhighlight_color = blue\ntheme = RED\n";
    assert_eq!(parse_prefs(old), MusicPrefs::default());
    for p in [MusicPrefs { enabled: false, volume: 0 }, MusicPrefs { enabled: true, volume: 100 }, MusicPrefs { enabled: true, volume: 35 }] {
        assert_eq!(parse_prefs(&format_prefs(p)), p);
        assert_eq!(parse_prefs(&format!("{old}{}", format_prefs(p))), p, "beside the other settings");
    }
    assert_eq!(parse_prefs("music = OFF\nmusic_volume = 250\n"), MusicPrefs { enabled: false, volume: 100 }, "clamped");
    assert_eq!(parse_prefs("music = maybe\nmusic_volume = loud\n"), MusicPrefs::default(), "invalid values: defaults");
    assert_eq!(parse_prefs("music_volume = 40%"), MusicPrefs { enabled: true, volume: 40 });
    // Steps of 5, never below 0 or above 100.
    let p = MusicPrefs::default();
    assert_eq!(p.stepped(true).unwrap().volume, 55);
    assert_eq!(p.stepped(false).unwrap().volume, 45);
    assert_eq!(MusicPrefs { enabled: true, volume: 100 }.stepped(true), None);
    assert_eq!(MusicPrefs { enabled: true, volume: 0 }.stepped(false), None);
    assert_eq!(MusicPrefs { enabled: true, volume: 98 }.stepped(true).unwrap().volume, 100);
    assert_eq!(MusicPrefs { enabled: true, volume: 3 }.stepped(false).unwrap().volume, 0);
}

#[test]
fn m88_playlist_finds_mp3_files_case_insensitively_in_a_fixed_order() {
    // Missing folder: an error to report, never a panic.
    assert!(scan(&PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-test-music/does-not-exist"))).is_err());
    let d = tmp("scan-empty");
    assert_eq!(scan(&d).unwrap(), Playlist::default(), "empty folder: no tracks, nothing reported as wrong");
    let d = tmp("scan-mixed");
    for n in ["Zebra.mp3", "apple.MP3", "Banana Song.Mp3", "\u{dc}n\u{ef}code t\u{eb}st.mp3", "notes.txt", "._apple.mp3", "cover.jpg", "mp3"] {
        std::fs::write(d.join(n), b"x").unwrap();
    }
    std::fs::create_dir_all(d.join("folder.mp3")).unwrap();
    std::fs::write(d.join("folder.mp3").join("inner.mp3"), b"x").unwrap();
    let pl = scan(&d).unwrap();
    let names: Vec<String> = pl.tracks.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["apple.MP3", "Banana Song.Mp3", "Zebra.mp3", "\u{dc}n\u{ef}code t\u{eb}st.mp3"]);
    assert_eq!(pl.ignored, 5, "notes.txt, ._apple.mp3, cover.jpg, mp3, the folder");
    assert!(!pl.truncated);
    assert_eq!(scan(&d).unwrap(), pl, "same order every time");
    for (n, ok) in [("a.mp3", true), ("A.MP3", true), ("song.mP3", true), (".mp3", false), ("x.mp4", false), ("._x.mp3", false), ("x.mp3.txt", false)] {
        assert_eq!(is_mp3_name(n), ok, "{n}");
    }
    assert!(!is_mp3_name(&format!("{}.mp3", "a".repeat(300))), "longer than a FAT name");
}

#[test]
fn m88_mp3_decodes_at_32_44_and_48_khz_mono_and_stereo_to_48_khz_stereo() {
    for (name, rate, ch) in [("tone_44100_mono.mp3", 44100, 1), ("tone_48000_mono.mp3", 48000, 1), ("tone_32000_mono.mp3", 32000, 1), ("tone_44100_stereo.mp3", 44100, 2)] {
        let (out, s) = decode_all(&fx(name), 1.0);
        assert_eq!((s.rate, s.channels), (rate, ch), "{name}");
        let frames = out.len() / 2;
        // Output length = decoded length converted to 48 kHz (the last source frame stays queued).
        let expect = (s.decoded as f64 * 48_000.0 / rate as f64) as i64;
        assert!((frames as i64 - expect).abs() <= 2, "{name}: {frames} vs {expect}");
        assert!(rms(&out) > 300.0, "{name}: audible ({:.0})", rms(&out));
        let (l, r): (Vec<i16>, Vec<i16>) = out.chunks_exact(2).map(|f| (f[0], f[1])).unzip();
        if ch == 1 {
            assert_eq!(l, r, "{name}: mono on both channels");
        } else {
            assert_ne!(l, r, "{name}: different tones on the two channels, kept apart");
            assert!(rms(&l) > 300.0 && rms(&r) > 300.0);
        }
        if rate == 48000 {
            assert_eq!(frames as u64, s.decoded - 1, "48 kHz: sample for sample, no resampling");
        }
        println!("{name}: {rate} Hz x{ch} -> {frames} frames at 48 kHz, rms {:.0}", rms(&out));
    }
}

#[test]
fn m88_id3_tag_is_skipped_and_damaged_files_never_crash() {
    let (plain, _) = decode_all(&fx("tone_44100_mono.mp3"), 1.0);
    let (tagged, _) = decode_all(&fx("id3_tagged_44100_mono.mp3"), 1.0);
    assert_eq!(plain, tagged, "an ID3v2 tag full of false frame syncs changes nothing");
    for bad in ["not_audio.mp3", "empty.mp3"] {
        let e = Stream::open(&fx(bad)).err().expect(bad);
        println!("{bad}: {e}");
    }
    assert!(Stream::open(&fx("no-such-file.mp3")).is_err());
    let (cut, _) = decode_all(&fx("truncated_44100_mono.mp3"), 1.0);
    assert!(cut.len() > 0 && cut.len() < plain.len(), "a cut-off file plays what it has, then ends");
}

#[test]
fn m88_resampler_is_exact_at_48k_and_converts_other_rates() {
    let mut r = Resampler::new(48_000);
    let inp: Vec<f32> = (0..200).map(|i| (i as f32 - 100.0) / 200.0).collect();
    r.push(&inp, 1);
    let mut out = [0i16; 400];
    let n = r.output(&mut out, 1.0);
    assert_eq!(n, 199);
    for i in 0..n {
        assert_eq!(out[i * 2], to_i16(inp[i]));
        assert_eq!(out[i * 2 + 1], to_i16(inp[i]));
    }
    // 24 kHz -> twice the frames; a constant stays constant; stereo channels stay apart.
    let mut r = Resampler::new(24_000);
    r.push(&[0.25, -0.5].repeat(100), 2);
    let mut out = [0i16; 1000];
    let n = r.output(&mut out, 1.0);
    assert_eq!(n, 198);
    assert!(out[..n * 2].chunks_exact(2).all(|f| f == [to_i16(0.25), to_i16(-0.5)]));
    // Saturation, never wrap-around.
    assert_eq!(to_i16(1.5), 32767);
    assert_eq!(to_i16(-1.5), -32768);
    assert_eq!(to_i16(1.0), 32767);
}

#[test]
fn m88_volume_0_50_100_and_changes_apply_to_the_next_chunk() {
    let run = |vol: u8| {
        let mut p = Player::new(vec![fx("tone_44100_mono.mp3")]);
        let mut v = vec![0i16; 48_000];
        assert_eq!(p.produce(&mut v, vol), 24_000);
        v
    };
    let (v0, v50, v100) = (run(0), run(50), run(100));
    assert!(v0.iter().all(|s| *s == 0), "0 % is silence");
    assert!(v100.iter().any(|s| *s != 0));
    assert!(v100.iter().all(|s| *s > -32768 && *s < 32767), "100 % of this tone does not clip");
    for (a, b) in v50.iter().zip(&v100) {
        assert!((*a as i32 - *b as i32 / 2).abs() <= 1, "50 % is half the amplitude: {a} vs {b}");
    }
    // A change takes effect at the next chunk (10 ms of output in the mixer thread).
    let mut p = Player::new(vec![fx("tone_44100_mono.mp3")]);
    let mut a = vec![0i16; 960];
    p.produce(&mut a, 100);
    let mut b = vec![0i16; 960];
    p.produce(&mut b, 0);
    assert!(a.iter().any(|s| *s != 0) && b.iter().all(|s| *s == 0));
}

#[test]
fn m88_tracks_advance_loop_and_broken_files_are_skipped() {
    // [broken, tone, empty]: the broken ones are skipped, the tone plays and the playlist goes round.
    let mut p = Player::new(vec![fx("not_audio.mp3"), fx("tone_44100_mono.mp3"), fx("empty.mp3")]);
    let mut chunk = [0i16; 960];
    let mut audible = 0;
    for _ in 0..350 {
        // 3.5 s
        assert_eq!(p.produce(&mut chunk, 100), 480, "no gaps");
        audible += chunk.iter().any(|s| *s != 0) as u32;
    }
    assert!(audible > 300);
    assert!(p.started >= 3, "the tone started again after the playlist wrapped ({})", p.started);
    assert!(!p.gave_up);
    let log = p.log.join("\n");
    assert!(log.contains("skipped not_audio.mp3") && log.contains("skipped empty.mp3") && log.contains("playing tone_44100_mono.mp3"), "{log}");
    // One track loops with no gap; each pass starts the file again.
    let mut p = Player::new(vec![fx("tone_48000_mono.mp3")]);
    let mut total = 0;
    for _ in 0..350 {
        total += p.produce(&mut chunk, 100);
    }
    assert_eq!(total, 350 * 480);
    assert_eq!(p.started, 4, "1 s track, 3.5 s played: 4 starts");
    // Two good tracks alternate in order.
    let mut p = Player::new(vec![fx("tone_32000_mono.mp3"), fx("tone_44100_stereo.mp3")]);
    for _ in 0..250 {
        p.produce(&mut chunk, 100);
    }
    let order: Vec<&String> = p.log.iter().filter(|l| l.starts_with("playing")).collect();
    assert!(order[0].contains("tone_32000") && order[1].contains("tone_44100_stereo") && order[2].contains("tone_32000"), "{order:?}");
}

#[test]
fn m88_a_playlist_of_only_broken_files_stops_instead_of_retrying_forever() {
    let d = tmp("broken");
    let gone = d.join("removed after the scan.mp3");
    std::fs::copy(fx("tone_44100_mono.mp3"), &gone).unwrap();
    let mut p = Player::new(vec![fx("not_audio.mp3"), gone.clone(), fx("empty.mp3")]);
    std::fs::remove_file(&gone).unwrap(); // removed between scanning and playback
    let mut chunk = [0i16; 960];
    let t = std::time::Instant::now();
    assert_eq!(p.produce(&mut chunk, 100), 0);
    assert!(p.gave_up);
    for _ in 0..1000 {
        assert_eq!(p.produce(&mut chunk, 100), 0, "no further attempts");
    }
    assert!(t.elapsed().as_millis() < 500);
    let log = p.log.join("\n");
    assert!(log.contains("removed after the scan.mp3: cannot open") && log.contains("none of the 3 MP3 file(s) could be played"), "{log}");
    assert_eq!(p.log.iter().filter(|l| l.starts_with("skipped")).count(), 3, "each broken file reported once");
    // Music Off/On (or Rescan) tries again.
    p.retry();
    assert!(!p.gave_up);
    let mut p = Player::new(Vec::new());
    assert_eq!(p.produce(&mut chunk, 100), 0, "empty playlist: silence, no error");
    assert!(p.log.is_empty());
}

/// The only test that uses the process-wide ring, session and music state.
#[test]
fn m88_menu_music_uses_the_ring_only_without_a_game_and_stops_for_games() {
    let _serial = super::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // Mission 89: shared music globals
    use crate::audio::{self, RING, TARGET_FRAMES};
    let drain = || {
        let mut b = vec![0u8; 8192 * 4];
        let mut all = Vec::new();
        loop {
            let n = unsafe { RING.fill_raw(b.as_mut_ptr(), 1024) } as usize;
            all.extend(b[..n * 4].chunks_exact(2).map(|c| i16::from_be_bytes([c[0], c[1]])));
            if n < 1024 {
                return all;
            }
        }
    };
    let mut scratch = Box::new([0i16; audio::MIX_CHUNK * 2]);
    let mut float = Box::new([0f32; audio::MIX_CHUNK * 2]);
    RING.set_flag(audio::FLAG_MUTE, false);
    drain();
    install(vec![fx("tone_44100_mono.mp3")]);
    set_prefs(MusicPrefs::default());
    // Menu not shown: nothing, no decoder.
    assert_eq!(audio::pump(&mut scratch, &mut float), 0);
    assert!(!decoder_open());
    // Menu: music fills the ring to the usual 100 ms.
    enter_menu();
    assert!(audio::pump(&mut scratch, &mut float) >= TARGET_FRAMES);
    assert!(decoder_open());
    let m = drain();
    assert!(m.iter().any(|s| *s != 0), "menu music audible");
    // Game chosen: the decoder is released (the mixer thread does it at its next step) and queued music dropped.
    MENU.store(false, Release);
    audio::pump(&mut scratch, &mut float);
    assert!(!decoder_open());
    assert!(leave_menu(Duration::from_millis(50)));
    // The game's own session: its mixer owns the ring; menu music never plays, even if the menu flag were set.
    let mixer = ruffle_core::backend::audio::AudioMixer::new(2, audio::SAMPLE_RATE);
    audio::start_session(mixer.proxy());
    MENU.store(true, Release); // an overlay over a running game must not start music
    drain();
    for _ in 0..5 {
        audio::pump(&mut scratch, &mut float);
        let g = drain();
        assert!(g.iter().all(|s| *s == 0), "only the (silent) game mixer is heard during a game");
    }
    assert!(!decoder_open(), "no decoder during a game");
    MENU.store(false, Release);
    // Back to the menu: music again, the track restarted from its beginning.
    audio::end_session();
    drain();
    enter_menu();
    assert!(audio::pump(&mut scratch, &mut float) > 0);
    assert!(drain().iter().any(|s| *s != 0));
    // Music Off: released at the next step, nothing queued.
    set_prefs(MusicPrefs { enabled: false, volume: 50 });
    assert_eq!(audio::pump(&mut scratch, &mut float), 0);
    assert!(!decoder_open());
    drain();
    assert_eq!(audio::pump(&mut scratch, &mut float), 0);
    // On again: plays.
    set_prefs(MusicPrefs { enabled: true, volume: 50 });
    assert!(audio::pump(&mut scratch, &mut float) > 0);
    assert!(status_line().contains("Menu music: on (50%), 1 MP3 file(s)"), "{}", status_line());
    let log = take_log();
    assert!(log.iter().filter(|l| l.starts_with("playing tone_44100_mono.mp3")).count() >= 3, "{log:?}");
    // Clean up the process-wide state.
    MENU.store(false, Release);
    audio::pump(&mut scratch, &mut float);
    drain();
    install(Vec::new());
}

#[test]
fn m88_music_decode_cost_and_memory_on_pc() {
    // PC measurement only (the Wii's 729 MHz Broadway is much slower; real-Wii CPU is not measured here).
    let mut p = Player::new(vec![fx("tone_44100_stereo.mp3")]);
    let mut chunk = [0i16; 960];
    let t = std::time::Instant::now();
    for _ in 0..1000 {
        p.produce(&mut chunk, 50);
    }
    let us = t.elapsed().as_micros();
    println!("PC: 10 s of 44.1 kHz stereo MP3 -> 48 kHz decoded in {us} us ({:.3} % of real time)", us as f64 / 100_000.0);
    println!(
        "buffers while playing: read buffer {} KiB, decoded packet {} KiB (f32, 1152 x 2), resampler queue {} KiB, mixer chunk {} KiB",
        STREAM_BUFFER / 1024,
        1152 * 2 * 4 / 1024,
        (1153 * 2 * 8) / 1024,
        crate::audio::MIX_CHUNK * 2 * 2 / 1024
    );
}
