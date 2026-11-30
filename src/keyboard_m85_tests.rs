//! Mission 85: USB keyboard translation of the newly detected keys, and per-key remapping during gameplay.
use super::*;
use crate::gamepad::{Binding, EventMux, Profile};

fn t0() -> Instant {
    Instant::now()
}
fn downs(v: &[PlayerEvent]) -> Vec<PhysicalKey> {
    v.iter().filter_map(|e| if let PlayerEvent::KeyDown { key } = e { Some(key.physical_key) } else { None }).collect()
}
fn ups(v: &[PlayerEvent]) -> Vec<PhysicalKey> {
    v.iter().filter_map(|e| if let PlayerEvent::KeyUp { key } = e { Some(key.physical_key) } else { None }).collect()
}
fn texts(v: &[PlayerEvent]) -> String {
    v.iter().filter_map(|e| if let PlayerEvent::TextInput { codepoint } = e { Some(*codepoint) } else { None }).collect()
}
fn remapped(map: &[(u8, Binding)]) -> Keyboard {
    let mut k = Keyboard::default();
    k.set_map(map);
    k
}

#[test]
fn m85_number_pad_is_its_own_keys_and_follows_num_lock() {
    for code in 84..=99u8 {
        let d = descriptor(code, 0, NUMLOCK).unwrap();
        assert_eq!(d.key_location, KeyLocation::Numpad, "code {code}");
        assert_ne!(d.physical_key, descriptor(30, 0, 0).unwrap().physical_key);
    }
    assert_eq!(descriptor(89, 0, NUMLOCK).unwrap().logical_key, LogicalKey::Character('1'));
    assert_eq!(descriptor(98, 0, NUMLOCK).unwrap().logical_key, LogicalKey::Character('0'));
    assert_eq!(descriptor(99, 0, NUMLOCK).unwrap().logical_key, LogicalKey::Character('.'));
    assert_eq!(descriptor(96, 0, 0).unwrap().logical_key, LogicalKey::Named(NamedKey::ArrowUp));
    assert_eq!(descriptor(89, 0, 0).unwrap().logical_key, LogicalKey::Named(NamedKey::End));
    assert_eq!(descriptor(93, 0, 0).unwrap().logical_key, LogicalKey::Named(NamedKey::Clear));
    assert_eq!(descriptor(88, 0, 0).unwrap().physical_key, PhysicalKey::NumpadEnter);
    assert!(matches!(text_event(descriptor(88, 0, 0).unwrap(), 0), Some(PlayerEvent::TextControl { code: TextControlCode::Enter })));
    assert_eq!(descriptor(87, 0, 0).unwrap().logical_key, LogicalKey::Character('+'));
}

#[test]
fn m85_new_keys_are_detected_with_correct_sides() {
    for (code, p) in [(70, PhysicalKey::PrintScreen), (71, PhysicalKey::ScrollLock), (72, PhysicalKey::Pause), (83, PhysicalKey::NumLock), (101, PhysicalKey::ContextMenu), (227, PhysicalKey::SuperLeft), (231, PhysicalKey::SuperRight)] {
        assert_eq!(descriptor(code, 0, 0).unwrap().physical_key, p, "code {code}");
    }
    assert_eq!(descriptor(227, 0, 0).unwrap().key_location, KeyLocation::Left);
    assert_eq!(descriptor(231, 0, 0).unwrap().key_location, KeyLocation::Right);
    assert_eq!(descriptor(224, 0, 0).unwrap().key_location, KeyLocation::Left);
    assert_eq!(descriptor(228, 0, 0).unwrap().key_location, KeyLocation::Right);
    // every key on the mapping screen is translated (no key is offered that the translator drops)
    for k in crate::usb_keys::USB_KEYS.iter() {
        assert!(descriptor(k.code, 0, 0).is_some(), "{} ({}) not translated", k.name, k.code);
    }
    // the lock keys never auto-repeat
    let mut kb = Keyboard::default();
    let mut v = Vec::new();
    kb.event(2, 83, 0, 0, t0(), |e| v.push(e));
    kb.tick(t0() + Duration::from_secs(3), |e| v.push(e));
    assert_eq!(downs(&v).len(), 1);
}

#[test]
fn m85_default_passthrough_is_unchanged() {
    let mut a = Keyboard::default();
    let mut b = remapped(&[]);
    let (mut va, mut vb) = (Vec::new(), Vec::new());
    for (kind, code, sym, mods) in [(2, 225, 0, SHIFT), (2, 4, 65, SHIFT), (3, 4, 65, SHIFT), (3, 225, 0, 0), (2, 44, 32, 0), (3, 44, 32, 0)] {
        a.event(kind, code, sym, mods, t0(), |e| va.push(e));
        b.event(kind, code, sym, mods, t0(), |e| vb.push(e));
    }
    assert_eq!(format!("{va:?}"), format!("{vb:?}"));
    assert_eq!(texts(&va), "A ");
}

#[test]
fn m85_remap_sends_target_without_original_character() {
    let mut k = remapped(&[(26, Binding::key(82))]); // W -> Up Arrow
    let mut v = Vec::new();
    k.event(2, 26, b'w' as u16, 0, t0(), |e| v.push(e));
    assert_eq!(downs(&v), vec![PhysicalKey::ArrowUp]);
    assert_eq!(texts(&v), "", "no stray w");
    v.clear();
    k.event(3, 26, b'w' as u16, 0, t0(), |e| v.push(e));
    assert_eq!(ups(&v), vec![PhysicalKey::ArrowUp]);
}

#[test]
fn m85_none_disables_and_release_is_clean() {
    let mut k = remapped(&[(41, Binding::default())]); // Esc -> None
    let mut v = Vec::new();
    k.event(2, 41, 27, 0, t0(), |e| v.push(e));
    k.tick(t0() + Duration::from_secs(2), |e| v.push(e));
    k.event(3, 41, 27, 0, t0(), |e| v.push(e));
    assert!(v.is_empty(), "{v:?}");
}

#[test]
fn m85_two_keys_to_one_output_are_reference_counted() {
    let mut k = remapped(&[(26, Binding::key(82))]); // W -> Up, and Up itself
    let mut v = Vec::new();
    k.event(2, 26, 0, 0, t0(), |e| v.push(e));
    k.event(2, 82, 0, 0, t0(), |e| v.push(e));
    assert_eq!(downs(&v), vec![PhysicalKey::ArrowUp], "one KeyDown");
    k.event(3, 26, 0, 0, t0(), |e| v.push(e));
    assert!(ups(&v).is_empty(), "Up still held by the real Up key");
    k.event(3, 82, 0, 0, t0(), |e| v.push(e));
    assert_eq!(ups(&v), vec![PhysicalKey::ArrowUp]);
}

#[test]
fn m85_swapped_keys_do_not_recurse() {
    let mut k = remapped(&[(4, Binding::key(7)), (7, Binding::key(4))]); // A <-> D
    let mut v = Vec::new();
    k.event(2, 4, 0, 0, t0(), |e| v.push(e));
    assert_eq!(downs(&v), vec![PhysicalKey::KeyD]);
    k.event(2, 7, 0, 0, t0(), |e| v.push(e));
    assert_eq!(downs(&v), vec![PhysicalKey::KeyD, PhysicalKey::KeyA]);
    k.event(3, 4, 0, 0, t0(), |e| v.push(e));
    k.event(3, 7, 0, 0, t0(), |e| v.push(e));
    assert_eq!(ups(&v), vec![PhysicalKey::KeyD, PhysicalKey::KeyA]);
}

#[test]
fn m85_modifier_targets_and_disabled_shift() {
    // Caps Lock -> Left Ctrl: Ctrl state follows the output
    let mut k = remapped(&[(57, Binding::key(224))]);
    let mut v = Vec::new();
    k.event(2, 57, 0, CAPS, t0(), |e| v.push(e));
    k.event(2, 4, 97, CAPS, t0(), |e| v.push(e));
    assert!(matches!(v.last(), Some(PlayerEvent::TextControl { code: TextControlCode::SelectAll })), "{v:?}");
    // Left Shift disabled: letters stay lower case
    let mut k = remapped(&[(225, Binding::default())]);
    let mut v = Vec::new();
    // (libogc reports MOD_SHIFT_L = 1 while Left Shift is held)
    k.event(2, 225, 0, 1, t0(), |e| v.push(e));
    k.event(2, 4, 97, 1, t0(), |e| v.push(e));
    assert_eq!(texts(&v), "a");
    // Caps Lock remapped: the driver still toggles its Caps Lock state (and LED), but letters ignore it
    let mut k = remapped(&[(57, Binding::key(44))]);
    let mut v = Vec::new();
    k.event(2, 57, 0, CAPS, t0(), |e| v.push(e));
    k.event(3, 57, 0, CAPS, t0(), |e| v.push(e));
    k.event(2, 4, 97, CAPS, t0(), |e| v.push(e));
    assert_eq!(texts(&v), " a");
    // a key remapped to Shift shifts the real keys
    let mut k = remapped(&[(57, Binding::key(225))]);
    let mut v = Vec::new();
    k.event(2, 57, 0, CAPS, t0(), |e| v.push(e));
    k.event(2, 30, 0, CAPS, t0(), |e| v.push(e));
    assert_eq!(texts(&v), "!");
}

#[test]
fn m85_map_change_while_held_releases_what_was_pressed() {
    let mut k = remapped(&[(26, Binding::key(82))]);
    let mut v = Vec::new();
    k.event(2, 26, 0, 0, t0(), |e| v.push(e));
    k.set_map(&[]);
    k.event(3, 26, 0, 0, t0(), |e| v.push(e));
    assert_eq!(ups(&v), vec![PhysicalKey::ArrowUp]);
}

#[test]
fn m85_mouse_targets_and_release_all() {
    let mut k = remapped(&[(44, Binding { keys: [0; 4], mouse: 1 }), (40, Binding { keys: [0; 4], mouse: 1 })]);
    k.cursor = (100.0, 50.0);
    let mut v = Vec::new();
    k.event(2, 44, 0, 0, t0(), |e| v.push(e));
    k.event(2, 40, 0, 0, t0(), |e| v.push(e));
    let n_down = v.iter().filter(|e| matches!(e, PlayerEvent::MouseDown { x, y, .. } if (*x, *y) == (100.0, 50.0))).count();
    assert_eq!(n_down, 1);
    k.tick(t0() + Duration::from_secs(2), |e| v.push(e));
    assert_eq!(v.len(), 1, "mouse buttons never auto-repeat");
    k.release_all(|e| v.push(e));
    assert_eq!(v.iter().filter(|e| matches!(e, PlayerEvent::MouseUp { .. })).count(), 1);
    k.release_all(|e| v.push(e));
    assert_eq!(v.len(), 2, "release_all twice sends nothing more");
}

#[test]
fn m85_chord_target_order_and_disconnect() {
    let mut k = remapped(&[(4, Binding { keys: [29, 225, 0, 0], mouse: 0 })]); // A -> Shift+Z
    let mut v = Vec::new();
    k.event(2, 4, 0, 0, t0(), |e| v.push(e));
    assert_eq!(downs(&v), vec![PhysicalKey::ShiftLeft, PhysicalKey::KeyZ]);
    assert_eq!(texts(&v), "Z");
    k.event(1, 0, 0, 0, t0(), |e| v.push(e));
    assert_eq!(ups(&v), vec![PhysicalKey::KeyZ, PhysicalKey::ShiftLeft], "keys before modifiers on disconnect");
}

#[test]
fn m85_remapped_number_pad_target_is_a_digit() {
    let mut k = remapped(&[(4, Binding::key(89))]); // A -> Numpad 1 (Num Lock off on the keyboard)
    let mut v = Vec::new();
    k.event(2, 4, 0, 0, t0(), |e| v.push(e));
    let PlayerEvent::KeyDown { key } = v[0] else { panic!() };
    assert_eq!((key.physical_key, key.logical_key, key.key_location), (PhysicalKey::Numpad1, LogicalKey::Character('1'), KeyLocation::Numpad));
}

#[test]
fn m85_usb_and_wiimote_share_outputs_without_stuck_keys() {
    // W -> Up on the keyboard while the Wii Remote also presses Up; then both mouse sources press Left.
    let mut mux = EventMux::default();
    let mut k = remapped(&[(26, Binding::key(82)), (44, Binding { keys: [0; 4], mouse: 1 })]);
    let up = descriptor(82, 0, 0).unwrap();
    let mut out = Vec::new();
    mux.event(0, PlayerEvent::KeyDown { key: up }, |e| out.push(e));
    k.event(2, 26, 0, 0, t0(), |e| mux.event(1, e, |e| out.push(e)));
    mux.event(0, PlayerEvent::KeyUp { key: up }, |e| out.push(e));
    assert!(ups(&out).is_empty(), "Up stays down while W holds it");
    k.event(3, 26, 0, 0, t0(), |e| mux.event(1, e, |e| out.push(e)));
    assert_eq!((downs(&out).len(), ups(&out).len()), (1, 1));
    out.clear();
    let (x, y) = (1.0, 2.0);
    mux.event(0, PlayerEvent::MouseDown { x, y, button: MouseButton::Left, index: None }, |e| out.push(e));
    k.event(2, 44, 0, 0, t0(), |e| mux.event(1, e, |e| out.push(e)));
    mux.event(0, PlayerEvent::MouseUp { x, y, button: MouseButton::Left }, |e| out.push(e));
    assert_eq!(out.len(), 1, "one MouseDown, no early MouseUp: {out:?}");
    k.release_all(|e| mux.event(1, e, |e| out.push(e)));
    assert!(matches!(out.last(), Some(PlayerEvent::MouseUp { .. })));
    assert_eq!(out.len(), 2);
}

#[test]
fn m85_profile_u_lines_roundtrip_and_validation() {
    let mut p = Profile::default();
    p.device = 6;
    let plain = p.encode();
    assert!(!plain.contains("\nu"), "no u-lines without overrides (byte-identical to M84)");
    p.set_usb_override(26, Some(Binding::key(82)));
    p.set_usb_override(4, Some(Binding::default()));
    p.set_usb_override(44, Some(Binding { keys: [0; 4], mouse: 1 }));
    p.set_usb_override(7, Some(Binding::key(7))); // identity = default, not stored
    assert_eq!(p.usb_map.iter().map(|(c, _)| *c).collect::<Vec<_>>(), vec![4, 26, 44]);
    let text = p.encode();
    assert!(text.contains("u26=82,0,0,0,0\n") && text.contains("u4=0,0,0,0,0\n") && text.contains("u44=0,0,0,0,1\n"), "{text}");
    assert_eq!(Profile::decode(&text), Some(p.clone()));
    p.set_usb_override(26, None);
    assert_eq!(p.usb_override(26), None);
    // malformed values are rejected (the caller falls back to defaults)
    for bad in ["u26=82,0,0,0\n", "u26=999,0,0,0,0\n", "u200=82,0,0,0,0\n", "u26=82,0,0,0,9\n", "u26=26,0,0,0,0\n", "ux=1,0,0,0,0\n"] {
        let t = plain.clone() + bad;
        assert!(Profile::decode(&t).is_none(), "accepted {bad:?}");
    }
    let dup = plain.clone() + "u26=82,0,0,0,0\nu26=81,0,0,0,0\n";
    assert!(Profile::decode(&dup).is_none(), "duplicate key accepted");
    // older profiles without u-lines read unchanged
    assert_eq!(Profile::decode(&plain).map(|p| p.usb_map.len()), Some(0));
}
