//! Mission 86: Classic Controller Pro gameplay input: independent left / right stick direction mappings, shoulders,
//! profile compatibility (a4..a7 lines only with a custom right stick) and release behaviour. PC tests of the real
//! Mapper (the same code the Wii runs for device 5).
use super::*;
use ruffle_core::events::PhysicalKey as P;

/// The Classic Controller Pro on Wii Remote 1 (device 5) with the built-in defaults (preset 0, as menu::choice_defaults).
fn classic() -> Profile {
    let mut p = Profile::default();
    p.device = 5;
    p.layout = 5;
    p
}
fn snap(held: u32, axes: [f32; 4]) -> Snapshot {
    Snapshot { connected: true, held, axes }
}
fn run(m: &mut Mapper, p: &Profile, s: Snapshot) -> Vec<PlayerEvent> {
    let mut v = vec![];
    m.update(p, s, None, 1.0 / 60.0, 1.0, (640.0, 480.0), |e| v.push(e));
    v
}
fn downs(v: &[PlayerEvent]) -> Vec<P> {
    v.iter().filter_map(|e| if let PlayerEvent::KeyDown { key } = e { Some(key.physical_key) } else { None }).collect()
}
fn ups(v: &[PlayerEvent]) -> Vec<P> {
    v.iter().filter_map(|e| if let PlayerEvent::KeyUp { key } = e { Some(key.physical_key) } else { None }).collect()
}
const K: fn(u8) -> Binding = Binding::key;

#[test]
fn m86_default_classic_profile_is_the_m85_encoding() {
    // The Classic defaults (left stick = pointer, right stick off): no a-lines; the exact M85 bytes.
    let p = classic();
    let e = p.encode();
    assert!(!e.lines().any(|l| l.starts_with('a')), "{e}");
    assert!(e.starts_with("WiiFlashControls 1\ndevice=5\npreset=0\nsticks=3,0\ndeadzone=25\nspeed=500\nb0=0,0,0,0,1\nb1=0,0,0,0,2\n"), "{e}");
    assert!(e.ends_with("b19=0,0,0,0,0\nlayout=5\n"), "{e}");
    assert_eq!(Profile::decode(&e), Some(p));
}

#[test]
fn m86_right_stick_custom_round_trips_and_older_layouts_are_unchanged() {
    let mut p = classic();
    p.set_stick_bindings_of(1, [K(26), K(22), K(4), Binding { keys: [0; 4], mouse: 2 }]);
    assert_eq!(p.sticks[1], STICK_CUSTOM);
    let e = p.encode();
    for (i, l) in ["a4=26,0,0,0,0", "a5=22,0,0,0,0", "a6=4,0,0,0,0", "a7=0,0,0,0,2"].iter().enumerate() {
        assert!(e.contains(&format!("{l}\n")), "{i} {e}");
    }
    assert!(!e.contains("a0="), "stick 0 is not custom: {e}");
    assert_eq!(Profile::decode(&e), Some(p.clone()));
    // Both sticks custom: a0..a3 then a4..a7.
    p.set_stick_bindings_of(0, [K(82), K(81), K(4), K(7)]);
    let e = p.encode();
    let a: Vec<&str> = e.lines().filter(|l| l.starts_with('a')).collect();
    assert_eq!(a, ["a0=82,0,0,0,0", "a1=81,0,0,0,0", "a2=4,0,0,0,0", "a3=7,0,0,0,0", "a4=26,0,0,0,0", "a5=22,0,0,0,0", "a6=4,0,0,0,0", "a7=0,0,0,0,2"]);
    assert_eq!(Profile::decode(&e), Some(p.clone()));
    // Classic modes stay classic (no a-lines): arrows and WASD on the right stick.
    let mut q = classic();
    q.set_stick_bindings_of(1, STICK_ARROWS.map(K));
    assert_eq!((q.sticks[1], q.rstick_map), (1, [Binding::default(); 4]));
    q.set_stick_bindings_of(1, STICK_WASD.map(K));
    assert_eq!(q.sticks[1], 2);
    q.set_stick_bindings_of(1, [Binding::default(); 4]);
    assert_eq!(q.sticks[1], 0);
    assert!(!q.encode().contains("\na"));
    // An M82..M85 profile (left stick custom only) decodes exactly as before.
    let mut m82 = Profile::default();
    m82.set_stick_bindings(STICK_ARROWS.map(K).map(|b| if b == K(80) { K(4) } else { b }));
    assert_eq!(m82.sticks, [STICK_CUSTOM, 0]);
    let old = m82.encode();
    assert!(!old.contains("a4="));
    assert_eq!(Profile::decode(&old), Some(m82));
}

#[test]
fn m86_right_stick_lines_are_strict() {
    let mut p = classic();
    // (W S B D: not exactly WASD, so the right stick is custom and writes a4..a7.)
    p.set_stick_bindings_of(1, [K(26), K(22), K(5), K(7)]);
    let good = p.encode();
    assert!(good.contains("sticks=3,4
") && good.contains("a6=5,0,0,0,0
"), "{good}");
    // a4..a7 without stick mode 4, a missing line, an a8, a duplicate, a bad key: all rejected (caller uses defaults).
    for bad in [
        good.replace("sticks=3,4", "sticks=3,0"),
        good.replace("a7=7,0,0,0,0\n", ""),
        good.replace("a7=7,0,0,0,0\n", "a7=7,0,0,0,0\na8=7,0,0,0,0\n"),
        good.replace("a7=7,0,0,0,0\n", "a6=7,0,0,0,0\n"),
        good.replace("a5=22,0,0,0,0", "a5=300,0,0,0,0"),
        good.replace("a5=22,0,0,0,0", "a5=22,0,0,0,9"),
        good.replace("sticks=3,4", "sticks=3,5"),
    ] {
        assert!(Profile::decode(&bad).is_none(), "{bad}");
    }
    assert!(Profile::decode(&good).is_some());
}

#[test]
fn m86_left_and_right_sticks_send_their_own_keys_independently() {
    let mut p = classic();
    p.set_stick_bindings_of(0, STICK_WASD.map(K));
    p.set_stick_bindings_of(1, [K(82), K(81), K(80), K(79)].map(|b| b)); // arrows: classic mode 1
    p.set_stick_bindings_of(1, [K(12), K(14), K(13), K(15)]); // I K J L
    let mut m = Mapper::default();
    // Right stick up only.
    let v = run(&mut m, &p, snap(0, [0.0, 0.0, 0.0, 0.9]));
    assert_eq!(downs(&v), [P::KeyI]);
    // Left stick left + right stick up: A joins, I stays held (no repeat KeyDown, no release).
    let v = run(&mut m, &p, snap(0, [-0.9, 0.0, 0.0, 0.9]));
    assert_eq!((downs(&v), ups(&v)), (vec![P::KeyA], vec![]));
    // Right stick swings to down: I released, K pressed; A untouched.
    let v = run(&mut m, &p, snap(0, [-0.9, 0.0, 0.0, -0.9]));
    assert_eq!((downs(&v), ups(&v)), (vec![P::KeyK], vec![P::KeyI]));
    // Both back to neutral: everything released, nothing stuck.
    let v = run(&mut m, &p, snap(0, [0.0, 0.0, 0.0, 0.0]));
    let mut u = ups(&v);
    u.sort_by_key(|k| *k as u32);
    assert_eq!(u, [P::KeyA, P::KeyK]);
    assert!(run(&mut m, &p, snap(0, [0.0; 4])).is_empty());
    // A diagonal on the right stick sends both directions; disconnect releases both.
    let v = run(&mut m, &p, snap(0, [0.0, 0.0, 0.8, 0.8]));
    assert_eq!(downs(&v).len(), 2);
    let v = run(&mut m, &p, Snapshot::default());
    assert_eq!(ups(&v).len(), 2);
}

#[test]
fn m86_same_key_on_both_sticks_is_held_until_both_return() {
    let mut p = classic();
    p.set_stick_bindings_of(0, [K(44), K(0), K(0), K(0)].map(|b| b));
    p.set_stick_bindings_of(1, [K(44), K(0), K(0), K(0)].map(|b| b));
    let mut m = Mapper::default();
    assert_eq!(downs(&run(&mut m, &p, snap(0, [0.0, 0.9, 0.0, 0.0]))), [P::Space]);
    assert!(run(&mut m, &p, snap(0, [0.0, 0.9, 0.0, 0.9])).is_empty(), "second stick: no second KeyDown");
    assert!(ups(&run(&mut m, &p, snap(0, [0.0, 0.0, 0.0, 0.9]))).is_empty(), "first stick back: still held by the other");
    assert_eq!(ups(&run(&mut m, &p, snap(0, [0.0; 4]))), [P::Space]);
}

#[test]
fn m86_deadzone_hysteresis_and_quarantine_apply_to_the_right_stick() {
    let mut p = classic();
    p.set_stick_bindings_of(1, [K(26), K(22), K(4), K(7)]);
    let mut m = Mapper::default();
    assert!(run(&mut m, &p, snap(0, [0.0, 0.0, 0.0, 0.2])).is_empty(), "inside the 25 % dead zone");
    assert_eq!(downs(&run(&mut m, &p, snap(0, [0.0, 0.0, 0.0, 0.3]))), [P::KeyW]);
    assert!(run(&mut m, &p, snap(0, [0.0, 0.0, 0.0, 0.2])).is_empty(), "hysteresis keeps it held above 75 % of the dead zone");
    assert_eq!(ups(&run(&mut m, &p, snap(0, [0.0, 0.0, 0.0, 0.1]))), [P::KeyW]);
    // A stick still pushed when the menu closes is ignored until it has returned to rest.
    m.release(|_| {});
    let held = snap(0, [0.0, 0.0, 0.0, 0.9]);
    m.quarantine(held);
    assert!(downs(&run(&mut m, &p, held)).is_empty());
    run(&mut m, &p, snap(0, [0.0; 4]));
    assert_eq!(downs(&run(&mut m, &p, held)), [P::KeyW]);
}

#[test]
fn m86_right_stick_pointer_mode_moves_the_cursor_and_left_stick_keys_still_work() {
    let mut p = classic();
    p.set_stick_pointer(1);
    p.set_stick_bindings_of(0, STICK_ARROWS.map(K));
    assert_eq!(p.sticks, [1, 3]);
    assert_eq!(p.stick_bindings_of(1), None);
    let mut m = Mapper::default();
    m.virtual_pointer = true;
    let x0 = m.cursor.0;
    let v = run(&mut m, &p, snap(0, [0.9, 0.0, 0.9, 0.0]));
    assert!(m.cursor.0 > x0, "right stick moves the pointer");
    assert_eq!(downs(&v), [P::ArrowRight]);
}

#[test]
fn m86_classic_buttons_and_shoulders_reach_the_game_and_home_is_not_a_game_button() {
    // host.c classic_buttons: A 0, B 1, X 2, Y 3, + 4, - 5, L 6, R 7, ZL 8, ZR 9, D-pad 10..13; HOME is never a
    // gameplay bit (it opens SWFii's menu).
    let mut p = classic();
    for (bit, code) in [(2usize, 27u8), (3, 28), (6, 15), (7, 21), (8, 29), (9, 6)] {
        p.map[bit] = K(code);
    }
    let mut m = Mapper::default();
    let all = (1u32 << 2) | (1 << 3) | (1 << 6) | (1 << 7) | (1 << 8) | (1 << 9);
    let mut d = downs(&run(&mut m, &p, snap(all, [0.0; 4])));
    d.sort_by_key(|k| *k as u32);
    let mut want = vec![P::KeyX, P::KeyY, P::KeyL, P::KeyR, P::KeyZ, P::KeyC];
    want.sort_by_key(|k| *k as u32);
    assert_eq!(d, want);
    assert_eq!(ups(&run(&mut m, &p, snap(0, [0.0; 4]))).len(), 6);
    assert_eq!(crate::gamepad::BUTTONS[6..10], ["L", "R", "Z/ZL", "ZR"]);
}
