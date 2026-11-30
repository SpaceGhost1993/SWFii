//! Mission 89: Music Player (PC tests): shuffle cycles with controlled seeds, Previous / Next / select, Shuffle on/off
//! while playing, the user's pause versus the game stop, persistence (music_shuffle), track names.
use super::*;
use std::path::PathBuf;

fn fx(name: &str) -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/m88-music")).join(name)
}
fn names(n: usize) -> Vec<PathBuf> {
    (0..n).map(|i| PathBuf::from(format!("track{i:02}.mp3"))).collect()
}
/// The track order heard after `start`, `count` advances long.
fn heard(p: &mut Player, count: usize) -> Vec<usize> {
    let mut v = vec![p.cur];
    for _ in 1..count {
        p.next();
        v.push(p.cur);
    }
    v
}

#[test]
fn m89_fisher_yates_is_a_permutation_and_the_seed_controls_it() {
    for n in [0usize, 1, 2, 3, 10, 57] {
        let mut r = Rng::new(42);
        let mut v = shuffled(n, &mut r);
        v.sort();
        assert_eq!(v, (0..n).collect::<Vec<_>>());
    }
    assert_eq!(shuffled(20, &mut Rng::new(7)), shuffled(20, &mut Rng::new(7)), "same seed, same order (tests)");
    assert_ne!(shuffled(20, &mut Rng::new(7)), shuffled(20, &mut Rng::new(8)), "another seed, another order");
    // Uniform enough: each of 4 tracks starts a cycle roughly 1/4 of the time (40,000 draws).
    let mut first = [0u32; 4];
    let mut r = Rng::new(123);
    for _ in 0..40_000 {
        first[shuffled(4, &mut r)[0]] += 1;
    }
    for c in first {
        assert!((9_400..10_600).contains(&c), "{first:?}");
    }
    // below() never leaves its range.
    let mut r = Rng::new(1);
    for n in 1..50 {
        for _ in 0..200 {
            assert!(r.below(n) < n);
        }
    }
}

#[test]
fn m89_seeds_differ_between_launches() {
    // The Wii mixes its timebase ticks and real-time clock: different values give different seeds and first tracks.
    let a = mix_seed(&[123_456_789, 1_700_000_000]);
    let b = mix_seed(&[123_456_790, 1_700_000_000]);
    let c = mix_seed(&[123_456_789, 1_700_000_001]);
    assert!(a != b && a != c && b != c);
    let firsts: std::collections::BTreeSet<usize> = (0..64u64).map(|t| Player::with_shuffle(names(10), true, mix_seed(&[t, 99])).cur).collect();
    assert!(firsts.len() >= 6, "random start track across launches: {firsts:?}");
}

#[test]
fn m89_shuffle_plays_every_track_once_per_cycle_and_never_repeats_at_the_boundary() {
    for seed in 0..200u64 {
        let n = 2 + (seed as usize % 9);
        let mut p = Player::with_shuffle(names(n), true, seed);
        let order = heard(&mut p, n * 5);
        for cycle in order.chunks(n) {
            let mut c = cycle.to_vec();
            c.sort();
            assert_eq!(c, (0..n).collect::<Vec<_>>(), "seed {seed}: each cycle is every track once");
        }
        for w in order.windows(2) {
            assert_ne!(w[0], w[1], "seed {seed}: the same track twice in a row: {order:?}");
        }
    }
    // One track: it loops (no panic, no other index).
    let mut p = Player::with_shuffle(names(1), true, 5);
    assert_eq!(heard(&mut p, 4), [0, 0, 0, 0]);
    // No tracks: nothing happens.
    let mut p = Player::with_shuffle(Vec::new(), true, 5);
    p.next();
    p.previous();
    assert!(!p.select(0));
    assert_eq!(p.cur, 0);
}

#[test]
fn m89_shuffle_off_is_alphabetical_and_loops() {
    let mut p = Player::with_shuffle(names(4), false, 9);
    assert_eq!(heard(&mut p, 9), [0, 1, 2, 3, 0, 1, 2, 3, 0]);
    p.previous();
    assert_eq!(p.cur, 3);
    p.previous();
    p.previous();
    p.previous();
    assert_eq!(p.cur, 0);
    p.previous();
    assert_eq!(p.cur, 3, "Previous from the first wraps to the last");
}

#[test]
fn m89_previous_retraces_the_shuffled_order() {
    let mut p = Player::with_shuffle(names(6), true, 77);
    let fwd = heard(&mut p, 4);
    p.previous();
    assert_eq!(p.cur, fwd[2]);
    p.previous();
    assert_eq!(p.cur, fwd[1]);
    p.next();
    assert_eq!(p.cur, fwd[2], "Next after Previous goes forward in the same order");
}

#[test]
fn m89_selected_track_plays_now_and_the_cycle_continues_with_the_unplayed_tracks() {
    let mut p = Player::with_shuffle(names(8), true, 4242);
    let played = heard(&mut p, 3);
    // Pick a track not yet played in this cycle.
    let pick = (0..8).find(|t| !played.contains(t)).unwrap();
    assert!(p.select(pick));
    assert_eq!(p.cur, pick);
    // Rest of the cycle: exactly the tracks not yet heard, each once; then a new full cycle.
    let mut rest = Vec::new();
    for _ in 0..(8 - 4) {
        p.next();
        rest.push(p.cur);
    }
    let mut expect: Vec<usize> = (0..8).filter(|t| !played.contains(t) && *t != pick).collect();
    rest.sort();
    expect.sort();
    assert_eq!(rest, expect, "no track repeats inside the cycle after a manual pick");
    let mut next_cycle = heard(&mut p, 9)[1..].to_vec();
    next_cycle.sort();
    assert_eq!(next_cycle, (0..8).collect::<Vec<_>>());
    // Picking an already-played track: it plays now (it is moved, never duplicated in the order).
    let mut p = Player::with_shuffle(names(5), true, 1);
    let first = p.cur;
    p.next();
    p.next();
    assert!(p.select(first));
    let mut o = p.order().to_vec();
    o.sort();
    assert_eq!(o, (0..5).collect::<Vec<_>>());
    // Shuffle off: alphabetical continues after the pick.
    let mut p = Player::with_shuffle(names(5), false, 1);
    assert!(p.select(3));
    assert_eq!(heard(&mut p, 4), [3, 4, 0, 1]);
    assert!(!p.select(5), "out of range");
}

#[test]
fn m89_switching_shuffle_keeps_the_current_track() {
    let mut p = Player::with_shuffle(names(6), false, 3);
    p.select(2);
    p.set_shuffle(true);
    assert_eq!((p.cur, p.order()[0]), (2, 2), "on: the current track heads a new random cycle");
    let order = heard(&mut p, 6);
    let mut s = order.clone();
    s.sort();
    assert_eq!(s, (0..6).collect::<Vec<_>>());
    let now = p.cur;
    p.set_shuffle(false);
    assert_eq!(p.cur, now);
    p.next();
    assert_eq!(p.cur, (now + 1) % 6, "off: alphabetical after the current track");
}

#[test]
fn m89_next_starts_the_new_track_from_its_beginning() {
    // Real decoding: two fixtures, Next during the first plays the second from the start.
    let mut p = Player::with_shuffle(vec![fx("tone_32000_mono.mp3"), fx("tone_44100_stereo.mp3")], false, 0);
    let mut chunk = [0i16; 960];
    for _ in 0..20 {
        p.produce(&mut chunk, 100);
    }
    p.next();
    for _ in 0..5 {
        p.produce(&mut chunk, 100);
    }
    let order: Vec<&String> = p.log.iter().filter(|l| l.starts_with("playing")).collect();
    assert!(order.len() == 2 && order[1].contains("tone_44100_stereo"), "{order:?}");
    p.previous();
    p.produce(&mut chunk, 100);
    assert!(p.log.last().unwrap().contains("tone_32000"), "{:?}", p.log);
}

#[test]
fn m89_shuffle_setting_persists_default_on_and_keeps_other_keys() {
    assert!(parse_shuffle(""), "missing: on");
    assert!(parse_shuffle("music = off\nmusic_volume = 20\n"), "M88 file: on");
    assert!(!parse_shuffle("music_shuffle = off"));
    assert!(!parse_shuffle("MUSIC_SHUFFLE = OFF"));
    assert!(parse_shuffle("music_shuffle = maybe"), "invalid: on");
    assert!(parse_shuffle("# music_shuffle = off\n"), "comment ignored");
    assert!(!parse_shuffle(&format_shuffle(false)) && parse_shuffle(&format_shuffle(true)));
    let d = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-test-music")).join(format!("prefs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("browser.txt");
    use crate::browser::{load_music_prefs, load_music_shuffle, save_prefs, save_prefs_with, HighlightColor};
    assert!(load_music_shuffle(&path), "no file: on");
    let m = MusicPrefs { enabled: true, volume: 70 };
    save_prefs_with(&path, HighlightColor::Blue, Some("Dark"), Some(m), Some(false)).unwrap();
    assert!(!load_music_shuffle(&path));
    // The inherited save (colour / theme / music changes) keeps Shuffle off and every other key.
    save_prefs(&path, HighlightColor::Gold, Some("Dark"), Some(MusicPrefs { enabled: false, volume: 30 })).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!load_music_shuffle(&path), "{text}");
    assert_eq!(load_music_prefs(&path), MusicPrefs { enabled: false, volume: 30 });
    assert_eq!(crate::browser::parse_prefs(&text), HighlightColor::Gold);
    assert!(text.contains("theme = Dark"));
    assert_eq!(text.matches("music_shuffle =").count(), 1, "{text}");
    // A file without the key stays without it (default on) when saved the old way.
    let p2 = d.join("old.txt");
    std::fs::write(&p2, "highlight_color = red\nmusic = on\nmusic_volume = 50\n").unwrap();
    save_prefs(&p2, HighlightColor::Red, None, Some(MusicPrefs::default())).unwrap();
    assert!(!std::fs::read_to_string(&p2).unwrap().contains("music_shuffle"));
    assert!(load_music_shuffle(&p2));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn m89_track_names_drop_the_extension() {
    assert_eq!(display_name(Path::new("sd:/wiiflash/music/My Song.MP3")), "My Song");
    assert_eq!(display_name(Path::new("a.mp3")), "a");
}

/// Process-wide state: user pause versus the game stop, Next / select lift the pause, nothing plays over a game.
#[test]
fn m89_user_pause_is_kept_apart_from_the_game_stop() {
    let _serial = super::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
    set_shuffle(false);
    install(vec![fx("tone_32000_mono.mp3"), fx("tone_44100_stereo.mp3")]);
    assert_eq!(track_names(), ["tone_32000_mono", "tone_44100_stereo"]);
    set_prefs(MusicPrefs::default());
    set_paused(false);
    enter_menu();
    assert!(audio::pump(&mut scratch, &mut float) >= TARGET_FRAMES);
    assert!(drain().iter().any(|s| *s != 0));
    assert_eq!(now_playing(), Some(0));
    // User pause: silence, the decoder kept.
    set_paused(true);
    drain();
    for _ in 0..5 {
        assert_eq!(audio::pump(&mut scratch, &mut float), 0);
    }
    assert!(drain().iter().all(|s| *s == 0));
    assert!(decoder_open(), "pause keeps the position");
    assert!(status_line().contains("paused"), "{}", status_line());
    // A game starts while paused: decoder released; after the game, still paused (the user's choice survives).
    MENU.store(false, Release);
    audio::pump(&mut scratch, &mut float);
    assert!(!decoder_open());
    enter_menu();
    assert_eq!(audio::pump(&mut scratch, &mut float), 0);
    assert!(paused());
    // Next: lifts the pause and plays the next track at once.
    assert_eq!(next(), Some(1));
    assert!(!paused());
    drain();
    assert!(audio::pump(&mut scratch, &mut float) > 0);
    assert!(take_log().iter().any(|l| l.starts_with("playing tone_44100_stereo")));
    // Select while paused: plays the chosen one (the ring was full: the interrupt drops it, as request_clear asks).
    set_paused(true);
    assert!(select(0));
    assert!(!paused());
    drain();
    assert!(audio::pump(&mut scratch, &mut float) > 0);
    assert!(take_log().iter().any(|l| l.starts_with("playing tone_32000_mono")));
    assert!(!select(9));
    // A game session: menu music never plays, whatever the controls say.
    MENU.store(false, Release);
    audio::pump(&mut scratch, &mut float);
    let mixer = ruffle_core::backend::audio::AudioMixer::new(2, audio::SAMPLE_RATE);
    audio::start_session(mixer.proxy());
    MENU.store(true, Release);
    let _ = next();
    set_paused(false);
    drain();
    for _ in 0..5 {
        audio::pump(&mut scratch, &mut float);
        assert!(drain().iter().all(|s| *s == 0));
    }
    assert!(!decoder_open());
    MENU.store(false, Release);
    audio::end_session();
    // Shuffle status in the diagnostics line; clean up.
    set_shuffle(true);
    assert!(status_line().contains("shuffle on"), "{}", status_line());
    audio::pump(&mut scratch, &mut float);
    drain();
    install(Vec::new());
    assert_eq!(now_playing(), None);
    assert_eq!(next(), None);
    set_paused(false);
}
