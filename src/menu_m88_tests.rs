//! Mission 88: "Wiimote (Vertical)" with an optional Nunchuk replaces the separate "Wiimote & Nunchuck" entry (PC tests:
//! the real controller list, profile resolution, profile files and the real gameplay Mapper).
use super::*;
use crate::gamepad::{self, Binding, Mapper, Snapshot};
use ruffle_core::events::{PhysicalKey as P, PlayerEvent};
use std::path::PathBuf;

fn dir(case: &str) -> PathBuf {
    // Mission 106: one folder per test process (two test processes at once used to share and delete each other's files)
    let d = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-test-profiles")).join(format!("{case}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn base(d: &PathBuf, game: &str) -> String {
    d.join(game).to_string_lossy().into_owned()
}
fn remote() -> Present {
    Present { remote: true, ..Present::default() }
}
fn defaults_for(c: Choice, p: &Present) -> Profile {
    let mut x = Profile::default();
    apply_choice(&mut x, c, p, false, true);
    x
}
fn run(m: &mut Mapper, p: &Profile, held: u32, axes: [f32; 4], connected: bool) -> Vec<PlayerEvent> {
    let mut v = vec![];
    m.update(p, Snapshot { connected, held, axes }, None, 1.0 / 60.0, 1.0, (640.0, 480.0), |e| v.push(e));
    v
}
fn downs(v: &[PlayerEvent]) -> Vec<P> {
    v.iter().filter_map(|e| if let PlayerEvent::KeyDown { key } = e { Some(key.physical_key) } else { None }).collect()
}
fn ups(v: &[PlayerEvent]) -> Vec<P> {
    v.iter().filter_map(|e| if let PlayerEvent::KeyUp { key } = e { Some(key.physical_key) } else { None }).collect()
}
fn sorted(mut v: Vec<P>) -> Vec<P> {
    v.sort_by_key(|k| *k as u32);
    v
}

#[test]
fn m88_controller_list_has_five_entries_and_no_separate_nunchuk_entry() {
    assert_eq!(PICKER_CHOICES, [Choice::RemoteVertical, Choice::RemoteHorizontal, Choice::UsbKeyboard, Choice::ProController, Choice::GameCube]);
    let all = Present { remote: true, nunchuk: true, classic: true, gamecube: [true, false, false, false], usb_keyboard: true };
    let k = Picker::new(&all, None, "Back");
    let lines: Vec<String> = k.lines("Game", &all).iter().map(|l| l.text.clone()).collect();
    let entries: Vec<&String> = lines.iter().filter(|l| l.len() > 2 && l.as_bytes()[0].is_ascii_digit() && &l[1..3] == ". ").collect();
    assert_eq!(entries, ["1. Wiimote (Vertical)", "2. Wiimote (Horizontal)", "3. USB Keyboard", "4. Wii Pro Controller", "5. GameCube Controller"]);
    assert!(!lines.iter().any(|l| l.contains("Nunchuck")), "{lines:?}");
    assert!(Choice::RemoteVertical.help().contains("Nunchuk is optional"));
    // With a Nunchuk connected the highlight is Wiimote (Vertical) (the first row), not a missing entry.
    assert_eq!(detect_default(&all), Choice::ProController);
    assert_eq!(detect_default(&Present { remote: true, nunchuk: true, ..Present::default() }), Choice::RemoteVertical);
    assert_eq!(Picker::new(&Present { remote: true, nunchuk: true, ..Present::default() }, None, "Back").sel, 0);
    // A highlight remembered as the old entry (a profile of layout 3) lands on Wiimote (Vertical).
    assert_eq!(Picker::new(&all, Some(Choice::RemoteNunchuk), "Back").sel, 0);
    // Navigation: 5 rows, wrapping both ways; every row confirms its own entry.
    let mut k = Picker::new(&all, Some(Choice::RemoteVertical), "Back");
    for i in 1..=5 {
        k.handle(bit::DOWN, bit::DOWN, &all);
        k.handle(0, 0, &all);
        assert_eq!(k.sel, i % 5);
    }
    k.handle(bit::UP, bit::UP, &all);
    k.handle(0, 0, &all);
    assert_eq!(k.sel, 4, "UP from the first row wraps to the last");
    for (i, c) in PICKER_CHOICES.iter().enumerate() {
        let mut k = Picker::new(&all, None, "Back");
        k.sel = i;
        assert!(matches!(k.handle(bit::A, bit::A, &all), PickerResult::Confirm(x) if x == *c), "{c:?}");
    }
    // Wiimote (Vertical) is confirmable with no Nunchuk at all.
    let mut k = Picker::new(&remote(), None, "Back");
    assert_eq!(k.sel, 0);
    assert!(matches!(k.handle(bit::A, bit::A, &remote()), PickerResult::Confirm(Choice::RemoteVertical)));
    // Layout numbers are unchanged (old profile files keep their meaning).
    assert_eq!(CHOICES.map(|c| c.layout()), [1, 2, 3, 4, 5, 6]);
    assert_eq!(choice_of(&Profile { layout: 3, ..Profile::default() }, &remote()), Choice::RemoteVertical);
    assert_eq!(choice_of(&Profile { layout: 0, ..Profile::default() }, &Present { remote: true, nunchuk: true, ..Present::default() }), Choice::RemoteVertical);
    assert!(Choice::RemoteVertical.graphical_mapping(0), "the upright screen with its Nunchuk pop-up stays available");
}

#[test]
fn m88_unified_defaults_are_the_nunchuk_defaults_and_change_nothing_for_a_remote_alone() {
    let v = defaults_for(Choice::RemoteVertical, &remote());
    let old_nunchuk = defaults_for(Choice::RemoteNunchuk, &Present { remote: true, nunchuk: true, ..Present::default() });
    assert_eq!(v.map, old_nunchuk.map);
    assert_eq!((v.sticks, v.stick_map, v.layout, v.device), (old_nunchuk.sticks, old_nunchuk.stick_map, 1, 0));
    assert_eq!((v.map[16], v.map[17], v.sticks[0]), (Binding::key(225), Binding::key(44), 1), "C = Shift, Z = Space, stick = arrows");
    // Every Wii Remote button keeps the M87 Wiimote (Vertical) default.
    let m87 = Profile::default();
    // Mission 132 (GitHub #2): except button 1 (index 14), now R by default.
    for b in (0..20).filter(|b| !crate::menu::NUNCHUK_BUTTONS.contains(b) && *b != 14) {
        assert_eq!(v.map[b], m87.map[b], "button {b}");
    }
    assert_eq!(v.map[14], Binding::key(21), "M132: button 1 = R");
    // The sideways Remote is untouched.
    let h = defaults_for(Choice::RemoteHorizontal, &remote());
    assert_eq!((h.map[10], h.map[11], h.map[12], h.map[13], h.map[15], h.map[14]), (Binding::key(80), Binding::key(79), Binding::key(81), Binding::key(82), Binding::key(44), Binding::key(29)));
    assert_eq!(h.sticks, [3, 0]);
}

#[test]
fn m88_profile_files_unified_for_vertical_and_unchanged_for_every_other_controller() {
    let b = "sd:/wiiflash/config/controls/abc";
    let name = |c| profile_path(b, c).to_string_lossy().into_owned();
    assert_eq!(name(Choice::RemoteVertical), "sd:/wiiflash/config/controls/abc.wiimote_vertical_nunchuk.txt");
    assert_eq!(name(Choice::RemoteNunchuk), name(Choice::RemoteVertical));
    assert_eq!(name(Choice::RemoteHorizontal), "sd:/wiiflash/config/controls/abc.wiimote_horizontal.txt");
    assert_eq!(name(Choice::UsbKeyboard), "sd:/wiiflash/config/controls/abc.usb_keyboard.txt");
    assert_eq!(name(Choice::ProController), "sd:/wiiflash/config/controls/abc.pro_controller.txt");
    assert_eq!(name(Choice::GameCube), "sd:/wiiflash/config/controls/abc.gamecube.txt");
    let [v, n] = legacy_remote_paths(b);
    assert_eq!((v.to_string_lossy().into_owned(), n.to_string_lossy().into_owned()),
               ("sd:/wiiflash/config/controls/abc.wiimote_vertical.txt".to_string(), "sd:/wiiflash/config/controls/abc.wiimote_nunchuck.txt".to_string()));
}

#[test]
fn m88_earlier_vertical_and_nunchuk_profiles_are_kept_read_and_merged_without_being_changed() {
    let d = dir("legacy");
    let p = remote();
    let load = |x: &std::path::Path| gamepad::load_profile(x);
    // An M87 Wiimote (Vertical) profile (layout 1): A = key A, Nunchuk stick left as the pointer (M87 default).
    let mut old_v = Profile::default();
    old_v.layout = 1;
    old_v.map[0] = Binding::key(4);
    old_v.map[17] = Binding::key(5); // never reachable in M87's Vertical entry without the Nunchuk screen; overridden below
    // An M87 Wiimote & Nunchuck profile (layout 3): A = key C, C = key D, Z = key E, custom stick, dead zone 40.
    let mut old_n = defaults_for(Choice::RemoteNunchuk, &Present { remote: true, nunchuk: true, ..Present::default() });
    old_n.map[0] = Binding::key(6);
    old_n.map[16] = Binding::key(7);
    old_n.map[17] = Binding::key(8);
    old_n.set_stick_bindings([Binding::key(26), Binding::key(22), Binding::key(4), Binding::key(7)]);
    old_n.deadzone = 40;
    old_n.layout = 3; // as M79-M87 saved it (M88 resolves the old entry to layout 1)

    // 1. Only the Vertical file: used as it is.
    let g1 = base(&d, "g1");
    gamepad::save_profile(&legacy_remote_paths(&g1)[0], &old_v).unwrap();
    let (got, text) = load_saved_profile(&g1, Choice::RemoteVertical, load).unwrap();
    assert_eq!(got, old_v);
    assert!(text.contains("Wiimote (Vertical) profile saved by an earlier SWFii"));
    // 2. Only the Nunchuk file: used as it is, now for the Wiimote (Vertical) entry.
    let g2 = base(&d, "g2");
    gamepad::save_profile(&legacy_remote_paths(&g2)[1], &old_n).unwrap();
    let (got, _) = load_saved_profile(&g2, Choice::RemoteVertical, load).unwrap();
    assert_eq!(got, Profile { layout: 1, ..old_n.clone() });
    // 3. Both: Remote buttons from Vertical, Nunchuk C / Z / stick / dead zone / speed from Wiimote & Nunchuck.
    let g3 = base(&d, "g3");
    let [pv, pn] = legacy_remote_paths(&g3);
    gamepad::save_profile(&pv, &old_v).unwrap();
    gamepad::save_profile(&pn, &old_n).unwrap();
    let before = (std::fs::read(&pv).unwrap(), std::fs::read(&pn).unwrap());
    let (m, text) = load_saved_profile(&g3, Choice::RemoteVertical, load).unwrap();
    assert!(text.contains("merged"));
    assert_eq!(m.map[0], Binding::key(4), "Remote button from the Vertical profile");
    assert_eq!((m.map[16], m.map[17]), (Binding::key(7), Binding::key(8)), "Nunchuk C / Z from the Nunchuk profile");
    assert_eq!((m.sticks[0], m.stick_map, m.deadzone), (old_n.sticks[0], old_n.stick_map, 40));
    assert_eq!((m.layout, m.device, m.preset), (1, 0, 4));
    for b in (0..20).filter(|b| !crate::menu::NUNCHUK_BUTTONS.contains(b)) {
        assert_eq!(m.map[b], old_v.map[b]);
    }
    // Deterministic.
    assert_eq!(load_saved_profile(&g3, Choice::RemoteVertical, load).unwrap().0, m);
    // The launch resolution treats it as saved controls (no "configure first?" question) for Wiimote (Vertical).
    let (launch, src) = resolve_launch_profile(Choice::RemoteVertical, &p, Some(m.clone()), None, &Profile::default(), false);
    assert_eq!((src, launch.layout), (ProfileSource::Saved, 1));
    assert!(!needs_setup_prompt(src));
    assert_eq!(launch.map, m.map);
    // 4. Save writes only the unified file; both earlier files stay byte-identical, and the unified file wins afterwards.
    let mut edited = launch.clone();
    edited.map[17] = Binding::key(9);
    gamepad::save_profile(&profile_path(&g3, choice_of(&edited, &p)), &edited).unwrap();
    assert_eq!((std::fs::read(&pv).unwrap(), std::fs::read(&pn).unwrap()), before, "earlier profiles never rewritten");
    let (again, text) = load_saved_profile(&g3, Choice::RemoteVertical, load).unwrap();
    assert_eq!((again, text), (edited.clone(), "saved for this game and controller"), "after a restart: the unified file");
    // 5. No leaks: another game has no profile (defaults), and the sideways Remote never reads the upright files.
    let g4 = base(&d, "g4");
    assert!(load_saved_profile(&g4, Choice::RemoteVertical, load).is_none());
    let (dflt, src) = resolve_launch_profile(Choice::RemoteVertical, &p, None, None, &Profile::default(), false);
    assert_eq!((src, dflt.map), (ProfileSource::Defaults, defaults_for(Choice::RemoteVertical, &p).map));
    assert!(load_saved_profile(&g3, Choice::RemoteHorizontal, load).is_none());
    let mut hz = defaults_for(Choice::RemoteHorizontal, &p);
    hz.map[15] = Binding::key(10);
    gamepad::save_profile(&profile_path(&g3, Choice::RemoteHorizontal), &hz).unwrap();
    assert_eq!(load_saved_profile(&g3, Choice::RemoteHorizontal, load).unwrap().0, hz);
    assert_eq!(load_saved_profile(&g3, Choice::RemoteVertical, load).unwrap().0, edited, "horizontal save does not touch Vertical");
    // 6. A foreign profile under an earlier name (e.g. a GameCube profile) is ignored, not merged.
    let g5 = base(&d, "g5");
    let mut gc = Profile::default();
    gc.device = 1;
    gc.layout = 6;
    gamepad::save_profile(&legacy_remote_paths(&g5)[1], &gc).unwrap();
    assert!(load_saved_profile(&g5, Choice::RemoteVertical, load).is_none());
    // 7. A layout-3 profile applied to Wiimote (Vertical) keeps its mappings (it is the same controller now).
    let mut k = old_n.clone();
    apply_choice(&mut k, Choice::RemoteVertical, &p, false, false);
    assert_eq!((k.map, k.layout), (old_n.map, 1));
}

#[test]
fn m88_vertical_works_with_and_without_a_nunchuk_and_unplugging_releases_everything() {
    let p = defaults_for(Choice::RemoteVertical, &remote());
    let mut m = Mapper::default();
    // Wii Remote alone (no Nunchuk: bits 16/17 never set, stick axes 0): its buttons work as in M87.
    let v = run(&mut m, &p, 1 << 10, [0.0; 4], true);
    assert_eq!(downs(&v), [P::ArrowUp]);
    assert_eq!(ups(&run(&mut m, &p, 0, [0.0; 4], true)), [P::ArrowUp]);
    let v = run(&mut m, &p, 1 << 15, [0.0; 4], true);
    assert_eq!(downs(&v), [P::Space], "2 = Space");
    run(&mut m, &p, 0, [0.0; 4], true);
    // Nunchuk connected: C = Shift, Z = Space, stick = arrow keys, together with the Remote's buttons.
    let v = run(&mut m, &p, (1 << 16) | (1 << 12), [0.0, 1.0, 0.0, 0.0], true);
    assert_eq!(sorted(downs(&v)), sorted(vec![P::ShiftLeft, P::ArrowLeft, P::ArrowUp]));
    let v = run(&mut m, &p, 1 << 17, [1.0, 0.0, 0.0, 0.0], true);
    assert_eq!(sorted(downs(&v)), sorted(vec![P::Space, P::ArrowRight]));
    assert_eq!(sorted(ups(&v)), sorted(vec![P::ShiftLeft, P::ArrowLeft, P::ArrowUp]));
    // The Nunchuk is unplugged while Z and the stick are held (host.c stops reporting it; the Remote stays): released.
    let v = run(&mut m, &p, 0, [0.0; 4], true);
    assert_eq!(sorted(ups(&v)), sorted(vec![P::Space, P::ArrowRight]));
    assert!(run(&mut m, &p, 0, [0.0; 4], true).is_empty(), "nothing stale afterwards");
    // Plugged in again: works at once.
    assert_eq!(downs(&run(&mut m, &p, 1 << 16, [0.0; 4], true)), [P::ShiftLeft]);
    // The whole Remote disconnects while C is held: released.
    assert_eq!(ups(&run(&mut m, &p, 1 << 16, [0.0; 4], false)), [P::ShiftLeft]);
    // A custom Nunchuk stick (from the Nunchuk pop-up) and custom Remote buttons in the same profile.
    let mut c = p.clone();
    c.map[0] = Binding::key(4);
    c.set_stick_bindings([Binding::key(26), Binding::key(22), Binding::key(4), Binding::key(7)]);
    let mut m = Mapper::default();
    let v = run(&mut m, &c, 0, [0.0, -1.0, 0.0, 0.0], true);
    assert_eq!(downs(&v), [P::KeyS]);
    let v = run(&mut m, &c, 1, [0.0; 4], true);
    assert_eq!((downs(&v), ups(&v)), (vec![P::KeyA], vec![P::KeyS]));
}
