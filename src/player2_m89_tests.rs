//! Mission 89: Player 2 - physical controller identification, profile files, and two simultaneous players through the
//! shared EventMux (the exact functions the Wii game loop calls: Mapper for Player 1 as source 0, P2Input as source 2).
use super::*;
use crate::gamepad::{Binding, EventMux, Mapper, Profile, Snapshot};
use crate::keyboard;
use crate::menu::{Choice, Present};
use ruffle_core::events::{MouseButton, PhysicalKey, PlayerEvent};

const UP: u32 = 1 << 10;
const DOWN: u32 = 1 << 11;
const LEFT: u32 = 1 << 12;
const RIGHT: u32 = 1 << 13;
const A: u32 = 1 << 0;
const B: u32 = 1 << 1;

fn key(code: u8) -> PhysicalKey {
    keyboard::descriptor(code, 0, 0).unwrap().physical_key
}
fn snap(held: u32) -> Snapshot {
    Snapshot { connected: true, held, axes: [0.0; 4] }
}
fn gc_present(ports: [bool; 4]) -> Present {
    Present { gamecube: ports, ..Present::default() }
}
/// Player 2's WASD profile on a D-pad controller (GameCube layout bits).
fn wasd(mut p: Profile) -> Profile {
    for (i, k) in [26u8, 22, 4, 7].into_iter().enumerate() {
        p.map[10 + i] = Binding::key(k);
    }
    p.map[0] = Binding::key(44); // A = Space (jump)
    p
}
fn arrows_space(mut p: Profile) -> Profile {
    for (i, k) in [82u8, 81, 80, 79].into_iter().enumerate() {
        p.map[10 + i] = Binding::key(k);
    }
    p.map[0] = Binding::key(44);
    p
}

/// Player 1 and Player 2 feeding one Flash player, as in the Wii loop.
struct Rig {
    p1: Mapper,
    prof1: Profile,
    p2: P2Input,
    mux: EventMux,
    clock: f64,
}
impl Rig {
    fn new(prof1: Profile, p2: Player2) -> Self {
        let mut p1 = Mapper::default();
        p1.virtual_pointer = true; // a pointer exists (as with a Wii Remote pointing at the screen)
        Self { p1, prof1, p2: P2Input::new(&p2, snap(0)), mux: EventMux::default(), clock: 1.0 }
    }
    fn step(&mut self, s1: Snapshot, s2: Snapshot) -> Vec<PlayerEvent> {
        self.step_ir(s1, s2, None)
    }
    fn step_ir(&mut self, s1: Snapshot, s2: Snapshot, ir: Option<(f64, f64)>) -> Vec<PlayerEvent> {
        let mut out = Vec::new();
        self.clock += 1.0 / 60.0;
        let mux = &mut self.mux;
        self.p1.external_mods = mux.modifiers_except(SOURCE_P1);
        self.p1.update(&self.prof1, s1, ir, 1.0 / 60.0, self.clock, (640.0, 480.0), |e| mux.event(SOURCE_P1, e, |e| out.push(e)));
        self.p2.update(&self.p1, s2, 1.0 / 60.0, self.clock, (640.0, 480.0), &mut self.mux, |e| out.push(e));
        out
    }
}
fn downs(v: &[PlayerEvent]) -> Vec<PhysicalKey> {
    v.iter().filter_map(|e| if let PlayerEvent::KeyDown { key } = e { Some(key.physical_key) } else { None }).collect()
}
fn ups(v: &[PlayerEvent]) -> Vec<PhysicalKey> {
    v.iter().filter_map(|e| if let PlayerEvent::KeyUp { key } = e { Some(key.physical_key) } else { None }).collect()
}
fn gc_player2(port: u8, profile: Profile) -> Player2 {
    let mut profile = profile;
    profile.device = port;
    Player2 { pick: Pick { choice: Choice::GameCube, slot: port }, profile }
}

#[test]
fn m89_physical_controllers_are_identified_by_slot_and_port() {
    // Ten entries, each a distinct (entry, slot); labels name the Wii Remote number or the GameCube port.
    assert_eq!(PICKS.len(), 10);
    for (i, a) in PICKS.iter().enumerate() {
        for b in &PICKS[i + 1..] {
            assert!(a != b);
        }
    }
    let labels: Vec<String> = PICKS.iter().map(|p| p.label()).collect();
    assert_eq!(labels[0], "Wii Remote 2: Wiimote (Vertical)");
    assert_eq!(labels[2], "Wii Remote 2: Wii Pro Controller");
    assert_eq!(labels[4], "GameCube Controller (port 2)");
    assert_eq!(labels[7], "Wii Remote 1: Wiimote (Vertical)");
    // Units: Wii Remote 1 = slots 0 and 5 (its Classic Controller), Wii Remote 2 = 7 and 8, each GameCube port its own.
    assert_eq!(unit(0), unit(5));
    assert_eq!(unit(7), unit(8));
    assert_ne!(unit(0), unit(7));
    for a in 1..=4u8 {
        for b in 1..=4u8 {
            assert_eq!(unit(a) == unit(b), a == b);
        }
    }
    // Profile devices: Wii Remote 2 is a Wii Remote, its Classic a Classic, a GameCube port its port.
    assert_eq!(Pick { choice: Choice::RemoteVertical, slot: 7 }.device(), 0);
    assert_eq!(Pick { choice: Choice::ProController, slot: 8 }.device(), 5);
    assert_eq!(Pick { choice: Choice::GameCube, slot: 3 }.device(), 3);
}

#[test]
fn m89_a_physical_controller_is_never_both_players() {
    let p = Present { remote: true, nunchuk: false, classic: true, gamecube: [true, true, false, false], usb_keyboard: true };
    let p2 = Present2 { remote: true, nunchuk: true, classic: false };
    let gc = |n| Pick { choice: Choice::GameCube, slot: n };
    // Player 1 on GameCube port 1: port 2 is free, port 1 is Player 1's, ports 3 and 4 are not connected.
    assert!(blocked(gc(2), 1, &p, &p2).is_none());
    assert!(blocked(gc(1), 1, &p, &p2).unwrap().contains("Player 1"));
    assert!(blocked(gc(3), 1, &p, &p2).unwrap().contains("not connected"));
    // Player 1 on Wii Remote 1: neither Wii Remote 1 entry nor its Classic Controller; Wii Remote 2 is fine.
    for k in PICKS.iter().filter(|k| unit(k.slot) == Some(Unit::Remote(1))) {
        assert!(blocked(*k, 0, &p, &p2).unwrap().contains("Player 1"), "{k:?}");
        assert!(blocked(*k, 5, &p, &p2).unwrap().contains("Player 1"), "{k:?} vs Classic on Remote 1");
    }
    assert!(blocked(PICKS[0], 0, &p, &p2).is_none(), "Wii Remote 2 vertical while Player 1 uses Wii Remote 1");
    assert!(blocked(PICKS[2], 0, &p, &p2).unwrap().contains("not connected"), "no Classic on Wii Remote 2");
    // Player 1 on a GameCube controller: Wii Remote 1 can be Player 2.
    assert!(blocked(PICKS[7], 1, &p, &p2).is_none());
    // Player 1 on the USB keyboard: Wii Remote 1 stays Player 1's pointer and menu remote.
    assert!(blocked(PICKS[7], 6, &p, &p2).unwrap().contains("USB keyboard"));
    assert!(blocked(PICKS[0], 6, &p, &p2).is_none());
    // Wii Remote 2 disconnected: its entries are blocked.
    let none2 = Present2::default();
    assert!(blocked(PICKS[0], 1, &p, &none2).unwrap().contains("not connected"));
}

#[test]
fn m89_menus_see_player_2s_own_remote_and_never_its_buttons() {
    let p = Present { remote: true, nunchuk: false, ..Present::default() };
    let p2 = Present2 { remote: true, nunchuk: true, classic: true };
    let seen = present_for(&p, &p2, SLOT_REMOTE2);
    assert!(seen.remote && seen.nunchuk && seen.classic, "Wii Remote 2's Nunchuk / Classic, not Remote 1's");
    assert_eq!(present_for(&p, &p2, 2), p, "a GameCube slot sees the normal Present");
    assert_eq!(menu_exclude_mask(0), 1 | (1 << 5), "Wii Remote 1 and its Classic Controller");
    assert_eq!(menu_exclude_mask(5), 1 | (1 << 5));
    assert_eq!(menu_exclude_mask(2), 1 << 2, "only GameCube port 2");
    assert_eq!(menu_exclude_mask(7) & 0x7f, 0, "Wii Remote 2 never touches the menu slots 0-6");
}

#[test]
fn m89_player2_files_are_separate_per_game_and_never_player_1s() {
    let base = "sd:/wiiflash/config/controls/abc";
    for c in crate::menu::CHOICES {
        let p2 = profile_path(base, c);
        assert_ne!(p2, crate::menu::profile_path(base, c), "{c:?}");
        assert!(p2.to_string_lossy().ends_with(".p2.txt"));
        // .bak / .tmp siblings used by save_profile are distinct from Player 1's too.
        assert_ne!(p2.with_extension("bak"), crate::menu::profile_path(base, c).with_extension("bak"));
        assert_ne!(profile_path("sd:/wiiflash/config/controls/other", c), p2, "other games isolated");
    }
    assert_eq!(profile_path(base, Choice::RemoteVertical).to_string_lossy(), "sd:/wiiflash/config/controls/abc.wiimote_vertical_nunchuk.p2.txt");
    assert_eq!(profile_path(base, Choice::GameCube).to_string_lossy(), "sd:/wiiflash/config/controls/abc.gamecube.p2.txt");
    assert_eq!(state_path(base).to_string_lossy(), "sd:/wiiflash/config/controls/abc.player2.txt");
    // State: strict, only known controllers.
    for k in PICKS {
        assert_eq!(decode_state(&encode_state(k)), Some(k));
    }
    assert_eq!(decode_state("SWFiiPlayer2 1\nlayout=6\nslot=6\n"), None, "USB keyboard is not a Player 2 controller");
    assert_eq!(decode_state("SWFiiPlayer2 2\nlayout=6\nslot=2\n"), None);
    assert_eq!(decode_state("SWFiiPlayer2 1\nlayout=6\nslot=2\nslot=3\n"), None);
    assert_eq!(decode_state("damaged"), None);
}

#[test]
fn m89_player2_mappings_save_reload_and_leave_player_1_files_unchanged() {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-test-player2")).join(format!("files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = dir.join("gameA").to_string_lossy().into_owned();
    let other = dir.join("gameB").to_string_lossy().into_owned();
    // Player 1's saved GameCube profile.
    let mut p1 = arrows_space(Profile::default());
    p1.device = 1;
    p1.layout = Choice::GameCube.layout();
    crate::gamepad::save_profile(&crate::menu::profile_path(&base, Choice::GameCube), &p1).unwrap();
    let p1_bytes = std::fs::read(crate::menu::profile_path(&base, Choice::GameCube)).unwrap();
    // Player 2 on GameCube port 2 with WASD, saved like the menu does (mapping file + controller).
    let mut q = wasd(Profile::default());
    q.device = 2;
    q.layout = Choice::GameCube.layout();
    let pick = Pick { choice: Choice::GameCube, slot: 2 };
    crate::gamepad::save_profile(&profile_path(&base, Choice::GameCube), &q).unwrap();
    save_state(&base, pick).unwrap();
    assert_eq!(std::fs::read(crate::menu::profile_path(&base, Choice::GameCube)).unwrap(), p1_bytes, "Player 1's file unchanged");
    // "Restart SWFii": reload.
    assert_eq!(load_state(&base), Some(pick));
    let saved = crate::gamepad::load_profile(&profile_path(&base, Choice::GameCube));
    let pres = gc_present([true, true, false, false]);
    let (got, was_saved) = resolve(pick, saved, &Profile::default(), &pres, &Present2::default(), false);
    assert!(was_saved);
    assert_eq!(got.map[10..14], q.map[10..14], "WASD restored");
    assert_eq!(got.device, 2, "port 2 kept");
    // Player 1's launch lookup still finds its own profile (arrows), never Player 2's.
    let p1_loaded = crate::menu::load_saved_profile(&base, Choice::GameCube, |p| crate::gamepad::load_profile(p)).unwrap().0;
    assert_eq!(p1_loaded.map[10..14], p1.map[10..14]);
    // Another game: nothing for Player 2 (defaults), no state.
    assert_eq!(load_state(&other), None);
    let (d, was_saved) = resolve(pick, crate::gamepad::load_profile(&profile_path(&other, Choice::GameCube)), &Profile::default(), &pres, &Present2::default(), false);
    assert!(!was_saved);
    assert_eq!(d.device, 2);
    // Player 2 is never activated by these files: activation is only the menu's Add Player 2 (nothing here returns a
    // Player2 by itself; see the menu tests for launch behaviour).
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn m89_two_gamecube_ports_hold_different_keys_at_the_same_time() {
    let mut r = Rig::new(arrows_space(Profile::default()), gc_player2(2, wasd(Profile::default())));
    r.step(snap(0), snap(0));
    // Player 1 holds Right + A (jump), Player 2 holds D + A (jump) in the same frame.
    let v = r.step(snap(RIGHT | A), snap(RIGHT | A));
    let d = downs(&v);
    assert!(d.contains(&key(79)) && d.contains(&key(7)), "Right Arrow and D both down: {d:?}");
    assert_eq!(d.iter().filter(|k| **k == key(44)).count(), 1, "Space is shared: one KeyDown");
    // Player 1 releases everything: Right Arrow up, Space stays held by Player 2.
    let v = r.step(snap(0), snap(RIGHT | A));
    assert_eq!(ups(&v), vec![key(79)]);
    // Player 2 releases: D and Space up.
    let v = r.step(snap(0), snap(0));
    let u = ups(&v);
    assert!(u.contains(&key(7)) && u.contains(&key(44)) && u.len() == 2, "{u:?}");
}

#[test]
fn m89_shared_key_released_only_by_its_last_holder_either_order() {
    let mut r = Rig::new(arrows_space(Profile::default()), gc_player2(2, arrows_space(Profile::default())));
    r.step(snap(0), snap(0));
    // Both map Left to Left Arrow.
    let v = r.step(snap(LEFT), snap(0));
    assert_eq!(downs(&v), vec![key(80)]);
    let v = r.step(snap(LEFT), snap(LEFT));
    assert!(downs(&v).is_empty(), "no duplicate KeyDown");
    let v = r.step(snap(LEFT), snap(0));
    assert!(ups(&v).is_empty(), "Player 2's release does not release Player 1's held key");
    // Player 1 lets go in the same frame Player 2 presses (Player 1 is processed first): a release, then Player 2's
    // own new press, both in this frame; the key ends held.
    let v = r.step(snap(0), snap(LEFT));
    assert_eq!((ups(&v), downs(&v)), (vec![key(80)], vec![key(80)]));
    assert!(matches!(v.iter().rev().find(|e| matches!(e, PlayerEvent::KeyDown { .. } | PlayerEvent::KeyUp { .. })), Some(PlayerEvent::KeyDown { .. })));
    let v = r.step(snap(0), snap(0));
    assert_eq!(ups(&v), vec![key(80)]);
}

#[test]
fn m89_shared_mouse_button_ownership_and_one_pointer() {
    let mut p1 = arrows_space(Profile::default());
    p1.map[1] = Binding { keys: [0; 4], mouse: 1 }; // B = left mouse button
    let mut p2prof = wasd(Profile::default());
    p2prof.map[1] = Binding { keys: [0; 4], mouse: 1 };
    p2prof.sticks = [3, 3]; // Player 2's sticks set to Pointer: not used during play
    let mut r = Rig::new(p1, gc_player2(2, p2prof));
    r.step_ir(snap(0), snap(0), Some((100.0, 120.0)));
    let mouse = |v: &[PlayerEvent]| v.iter().filter(|e| matches!(e, PlayerEvent::MouseDown { .. } | PlayerEvent::MouseUp { .. })).cloned().collect::<Vec<_>>();
    let v = r.step_ir(snap(B), snap(0), Some((100.0, 120.0)));
    assert!(matches!(mouse(&v)[..], [PlayerEvent::MouseDown { button: MouseButton::Left, .. }]));
    let v = r.step_ir(snap(B), snap(B), Some((100.0, 120.0)));
    assert!(mouse(&v).is_empty(), "second holder: no second MouseDown");
    let v = r.step_ir(snap(0), snap(B), Some((100.0, 120.0)));
    assert!(mouse(&v).is_empty(), "Player 1's release does not cancel Player 2's held button");
    // Player 2's stick (Pointer in its profile) never moves the one pointer; Player 2 never sends MouseMove.
    let mut s2 = snap(B);
    s2.axes = [1.0, 1.0, 1.0, 1.0];
    let v = r.step_ir(snap(0), s2, Some((100.0, 120.0)));
    assert!(!v.iter().any(|e| matches!(e, PlayerEvent::MouseMove { .. })));
    assert_eq!(r.p1.cursor, (100.0, 120.0));
    let v = r.step_ir(snap(0), snap(0), Some((100.0, 120.0)));
    match mouse(&v)[..] {
        [PlayerEvent::MouseUp { x, y, button: MouseButton::Left }] => assert_eq!((x, y), (100.0, 120.0), "at Player 1's pointer"),
        ref other => panic!("{other:?}"),
    }
    // Player 2 alone clicks at the pointer, which follows Player 1's Wii Remote.
    r.step_ir(snap(0), snap(0), Some((300.0, 50.0)));
    let v = r.step_ir(snap(0), snap(B), Some((300.0, 50.0)));
    assert!(matches!(mouse(&v)[..], [PlayerEvent::MouseDown { x, y, .. }] if (x, y) == (300.0, 50.0)));
}

#[test]
fn m89_two_wii_remotes_and_mixed_controllers_work_independently() {
    let present = Present { remote: true, nunchuk: true, gamecube: [true, false, false, false], ..Present::default() };
    let p2r = Present2 { remote: true, nunchuk: true, classic: false };
    // Player 1: Wii Remote 1 (Vertical, defaults: Nunchuk stick = arrows). Player 2: Wii Remote 2 (Vertical) with WASD stick.
    let (p1, _) = crate::menu::resolve_launch_profile(Choice::RemoteVertical, &present, None, None, &Profile::default(), false);
    let pick = PICKS[0];
    let (mut q, saved) = resolve(pick, None, &Profile::default(), &present, &p2r, false);
    assert!(!saved);
    assert_eq!((q.device, q.layout), (0, Choice::RemoteVertical.layout()), "Wii Remote 2 uses the Wii Remote screens and defaults");
    q.set_stick_bindings(crate::gamepad::STICK_WASD.map(Binding::key));
    let mut r = Rig::new(p1, Player2 { pick, profile: q });
    r.step(snap(0), snap(0));
    // Both push their Nunchuk sticks up-right (diagonal) at once.
    let mut s = snap(0);
    s.axes = [0.6, 0.6, 0.0, 0.0];
    let v = r.step(s, s);
    let d = downs(&v);
    for k in [82u8, 79, 26, 7] {
        assert!(d.contains(&key(k)), "diagonals of both players ({k}): {d:?}");
    }
    // Player 2 drifts inside the hysteresis band: nothing released; Player 1 back to rest: only its arrows released.
    let mut s2 = s;
    s2.axes = [0.22, 0.22, 0.0, 0.0];
    let v = r.step(snap(0), s2);
    let u = ups(&v);
    assert!(u.contains(&key(82)) && u.contains(&key(79)) && u.len() == 2, "{u:?}");
    // Mixed: Player 1 GameCube port 1, Player 2 Wii Remote 1 (allowed when Player 1 is not on Wii Remote 1).
    assert!(blocked(PICKS[7], 1, &present, &p2r).is_none());
}

#[test]
fn m89_disconnect_releases_only_that_controllers_inputs() {
    let mut r = Rig::new(arrows_space(Profile::default()), gc_player2(2, wasd(Profile::default())));
    r.step(snap(0), snap(0));
    r.step(snap(RIGHT | A), snap(UP | A));
    // Player 2's controller is unplugged: W released; Space still held by Player 1; Right Arrow untouched.
    let v = r.step(snap(RIGHT | A), Snapshot::default());
    assert_eq!(ups(&v), vec![key(26)]);
    // Reconnected while UP is held: quarantined until released (no stale key).
    let v = r.step(snap(RIGHT | A), snap(UP));
    assert!(downs(&v).is_empty());
    r.step(snap(RIGHT | A), snap(0));
    let v = r.step(snap(RIGHT | A), snap(UP));
    assert_eq!(downs(&v), vec![key(26)]);
    // Player 1's controller is unplugged: only Player 1's keys go (Space stays? Player 2 does not hold it now).
    let v = r.step(Snapshot::default(), snap(UP));
    let u = ups(&v);
    assert!(u.contains(&key(79)) && u.contains(&key(44)) && !u.contains(&key(26)), "{u:?}");
}

#[test]
fn m89_removing_player_2_releases_only_player_2_and_player_1_keeps_playing() {
    let mut r = Rig::new(arrows_space(Profile::default()), gc_player2(2, arrows_space(Profile::default())));
    r.step(snap(0), snap(0));
    r.step(snap(LEFT | A), snap(LEFT | DOWN));
    let mut out = Vec::new();
    r.p2.release(&mut r.mux, |e| out.push(e));
    assert_eq!(ups(&out), vec![key(81)], "Down Arrow (Player 2 only) released; shared Left Arrow still held by Player 1");
    // Player 1 continues: releasing Left now sends its KeyUp; pressing Right works.
    let mut out = Vec::new();
    let mux = &mut r.mux;
    r.p1.update(&r.prof1, snap(RIGHT | A), None, 1.0 / 60.0, 9.0, (640.0, 480.0), |e| mux.event(SOURCE_P1, e, |e| out.push(e)));
    assert_eq!(ups(&out), vec![key(80)]);
    assert_eq!(downs(&out), vec![key(79)]);
}

#[test]
fn m89_player2_starts_quarantined_and_modifiers_are_shared() {
    // Buttons held while the menu closes do not reach the game until released.
    let p2 = gc_player2(2, wasd(Profile::default()));
    let mut p2in = P2Input::new(&p2, snap(UP));
    let (p1, mut mux) = (Mapper::default(), EventMux::default());
    let mut out = Vec::new();
    p2in.update(&p1, snap(UP), 0.016, 1.0, (640.0, 480.0), &mut mux, |e| out.push(e));
    assert!(downs(&out).is_empty());
    p2in.update(&p1, snap(0), 0.016, 1.1, (640.0, 480.0), &mut mux, |e| out.push(e));
    p2in.update(&p1, snap(UP), 0.016, 1.2, (640.0, 480.0), &mut mux, |e| out.push(e));
    assert_eq!(downs(&out), vec![key(26)]);
    // Player 2 holds Shift (mapped to Y); Player 1's letter key becomes upper case text.
    let mut q = wasd(Profile::default());
    q.map[3] = Binding::key(225);
    let mut p1prof = Profile::default();
    p1prof.map[2] = Binding::key(4); // X = A key
    let mut r = Rig::new(p1prof, gc_player2(2, q));
    r.step(snap(0), snap(0));
    r.step(snap(0), snap(1 << 3));
    let v = r.step(snap(1 << 2), snap(1 << 3));
    assert!(v.iter().any(|e| matches!(e, PlayerEvent::TextInput { codepoint: 'A' })), "{v:?}");
}

#[test]
fn m89_play_profile_and_pause_edge() {
    let mut p = Profile::default();
    p.sticks = [3, 1];
    assert_eq!(play_profile(&p).sticks, [0, 1], "pointer stick disabled for Player 2, others kept");
    let mut e = Edge::default();
    assert_eq!([e.update(true), e.update(true), e.update(false), e.update(true)], [true, false, false, true], "one pause per press");
}
