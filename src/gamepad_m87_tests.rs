//! Mission 87: GameCube Controller gameplay input with the mappings the new screen edits: Control Stick = stick 0,
//! C-Stick = stick 1 (host.c puts substickX / substickY in axes 2 and 3), L / R triggers (digital click or analog
//! >= 160 -> BUTTONS 6 / 7 in host.c), Z (8), Start (4), A B X Y, D-pad. PC tests of the real Mapper (the same code the
//! Wii runs for devices 1..=4); the snapshot values are built exactly as host.c / controls_menu::controller_snapshot do.
use super::*;
use ruffle_core::events::PhysicalKey as P;

/// The GameCube Controller on port 1 with the built-in defaults (preset 0, as menu::choice_defaults; layout 6).
fn gamecube() -> Profile {
    let mut p = Profile::default();
    p.device = 1;
    p.layout = 6;
    p
}
/// host.c: controllers[port][2..5] = stickX, stickY, substickX, substickY * 1000 / 128; controller_snapshot / 1000.
fn pad(held: u32, stick: (i8, i8), cstick: (i8, i8)) -> Snapshot {
    let a = |v: i8| ((v as i32) * 1000 / 128) as f32 / 1000.0;
    Snapshot { connected: true, held, axes: [a(stick.0), a(stick.1), a(cstick.0), a(cstick.1)] }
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
fn m87_c_stick_sends_the_right_stick_mapping_and_the_control_stick_the_left() {
    let mut p = gamecube();
    p.set_stick_bindings_of(0, [K(26), K(22), K(4), K(8)]); // W S A E: custom Control Stick
    p.set_stick_bindings_of(1, [K(12), K(14), K(13), K(15)]); // I K J L: custom C-Stick
    assert_eq!(p.sticks, [STICK_CUSTOM, STICK_CUSTOM]);
    let mut m = Mapper::default();
    // C-Stick pushed up (substickY +100): I only.
    let v = run(&mut m, &p, pad(0, (0, 0), (0, 100)));
    assert_eq!((downs(&v), ups(&v)), (vec![P::KeyI], vec![]));
    // Control Stick right as well: E joins; C-Stick swings left: I released, J pressed.
    let v = run(&mut m, &p, pad(0, (100, 0), (-100, 0)));
    let mut d = downs(&v);
    d.sort_by_key(|k| *k as u32);
    let mut want = vec![P::KeyE, P::KeyJ];
    want.sort_by_key(|k| *k as u32);
    assert_eq!((d, ups(&v)), (want, vec![P::KeyI]));
    // C-Stick down-right diagonal: K and L together.
    run(&mut m, &p, pad(0, (0, 0), (0, 0)));
    let v = run(&mut m, &p, pad(0, (0, 0), (90, -90)));
    let mut d = downs(&v);
    d.sort_by_key(|k| *k as u32);
    let mut want = vec![P::KeyK, P::KeyL];
    want.sort_by_key(|k| *k as u32);
    assert_eq!(d, want);
    // Neutral releases everything; a disconnect too.
    let v = run(&mut m, &p, pad(0, (0, 0), (0, 0)));
    assert_eq!(ups(&v).len(), 2);
    run(&mut m, &p, pad(0, (0, 0), (100, 0)));
    let v = run(&mut m, &p, Snapshot::default());
    assert_eq!(ups(&v), [P::KeyL]);
    // A small C-Stick drift inside the dead zone (25 %) sends nothing.
    assert!(run(&mut m, &p, pad(0, (0, 0), (20, -20))).is_empty());
}

#[test]
fn m87_default_control_stick_moves_the_pointer_and_c_stick_is_off() {
    let p = gamecube();
    assert_eq!(p.sticks, [3, 0]);
    let mut m = Mapper::default();
    m.virtual_pointer = true;
    let c0 = m.cursor;
    let v = run(&mut m, &p, pad(0, (100, 0), (100, 100)));
    assert!(m.cursor.0 > c0.0, "Control Stick moves the pointer");
    assert!(downs(&v).is_empty(), "C-Stick sends nothing by default");
}

#[test]
fn m87_triggers_z_start_and_face_buttons_send_their_mappings() {
    let mut p = gamecube();
    p.map[6] = K(15); // L trigger -> L
    p.map[7] = K(21); // R trigger -> R
    p.map[8] = K(29); // Z -> Z
    p.map[2] = K(27); // X -> X
    p.map[3] = K(28); // Y -> Y
    let mut m = Mapper::default();
    for (bitno, key) in [(6u32, P::KeyL), (7, P::KeyR), (8, P::KeyZ), (2, P::KeyX), (3, P::KeyY), (4, P::Enter), (10, P::ArrowUp), (11, P::ArrowDown), (12, P::ArrowLeft), (13, P::ArrowRight)] {
        let v = run(&mut m, &p, pad(1 << bitno, (0, 0), (0, 0)));
        assert_eq!(downs(&v), [key], "bit {bitno}");
        let v = run(&mut m, &p, pad(0, (0, 0), (0, 0)));
        assert_eq!(ups(&v), [key], "bit {bitno} released");
    }
    // L and R held together with Z: three keys, all released together.
    let v = run(&mut m, &p, pad((1 << 6) | (1 << 7) | (1 << 8), (0, 0), (0, 0)));
    assert_eq!(downs(&v).len(), 3);
    assert_eq!(ups(&run(&mut m, &p, pad(0, (0, 0), (0, 0)))).len(), 3);
    // Bits 5 and 9 do not exist on a GameCube pad (host.c masks 0): nothing the screen shows depends on them.
    assert_eq!(crate::browser::mapping::GC_ROW_BUTTON.iter().flatten().filter(|b| **b == 5 || **b == 9).count(), 0);
}

#[test]
fn m87_gamecube_profiles_round_trip_and_older_ones_are_unchanged() {
    let p = gamecube();
    let e = p.encode();
    assert!(!e.lines().any(|l| l.starts_with('a')), "{e}");
    assert!(e.starts_with("WiiFlashControls 1\ndevice=1\npreset=0\nsticks=3,0\n"), "{e}");
    assert_eq!(Profile::decode(&e), Some(p.clone()));
    let mut q = p.clone();
    q.preset = 4;
    q.set_stick_bindings_of(1, [K(12), K(14), K(13), K(15)]);
    q.map[8] = K(29);
    let e = q.encode();
    let a: Vec<&str> = e.lines().filter(|l| l.starts_with('a')).collect();
    assert_eq!(a, ["a4=12,0,0,0,0", "a5=14,0,0,0,0", "a6=13,0,0,0,0", "a7=15,0,0,0,0"]);
    assert_eq!(Profile::decode(&e), Some(q));
    // A GameCube profile on port 3 keeps its port.
    let mut r = gamecube();
    r.device = 3;
    assert_eq!(Profile::decode(&r.encode()).unwrap().device, 3);
}
