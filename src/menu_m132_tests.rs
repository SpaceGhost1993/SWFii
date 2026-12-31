//! Mission 132 (community request, GitHub issue #2 by BenoitAdam): Wiimote (Vertical) button 1 = keyboard R.
use super::*;
use crate::gamepad::{self, Binding, Mapper, Snapshot};
use ruffle_core::events::{KeyCode, PhysicalKey, PlayerEvent};

fn remote() -> Present {
    Present { remote: true, ..Present::default() }
}

fn feed(m: &mut Mapper, p: &Profile, held: u32) -> Vec<PlayerEvent> {
    let mut v = Vec::new();
    m.update(p, Snapshot { connected: true, held, axes: [0.0; 4] }, None, 0.016, 0.0, (640.0, 480.0), |e| v.push(e));
    v
}

#[test]
fn vertical_default_button_1_is_r_with_flash_key_code_82() {
    let (pr, src) = resolve_launch_profile(Choice::RemoteVertical, &remote(), None, None, &Profile::default(), false);
    assert_eq!(src, ProfileSource::Defaults);
    assert_eq!(pr.map[14], Binding::key(21), "button 1 = R (USB HID 21)");
    let d = crate::keyboard::descriptor(21, 0, 0).unwrap();
    assert_eq!(d.physical_key, PhysicalKey::KeyR);
    // core input.rs map_to_key_code_physical: PhysicalKey::KeyR -> KeyCode::R (Flash keyCode 82)
    assert_eq!(KeyCode::R.value(), 82, "Flash keyCode of R");
    // Everything else of the upright defaults is unchanged: A/B mouse, 2 = Space, C = Shift, Z = Space, stick = arrows.
    assert_eq!((pr.map[0].mouse, pr.map[1].mouse), (1, 2));
    assert_eq!(pr.map[15], Binding::key(44));
    assert_eq!((pr.map[16], pr.map[17]), (Binding::key(225), Binding::key(44)));
    assert_eq!(pr.sticks, [1, 0]);
}

#[test]
fn vertical_button_1_sends_r_down_held_up() {
    let (pr, _) = resolve_launch_profile(Choice::RemoteVertical, &remote(), None, None, &Profile::default(), false);
    let mut m = Mapper::default();
    let down = feed(&mut m, &pr, 1 << 14);
    let downs: Vec<_> = down.iter().filter_map(|e| if let PlayerEvent::KeyDown { key } = e { Some(key.physical_key) } else { None }).collect();
    assert_eq!(downs, vec![PhysicalKey::KeyR]);
    // Held: no repeat events and no release while the button stays down.
    for _ in 0..5 {
        let held = feed(&mut m, &pr, 1 << 14);
        assert!(!held.iter().any(|e| matches!(e, PlayerEvent::KeyUp { .. } | PlayerEvent::KeyDown { .. })));
    }
    let up = feed(&mut m, &pr, 0);
    let ups: Vec<_> = up.iter().filter_map(|e| if let PlayerEvent::KeyUp { key } = e { Some(key.physical_key) } else { None }).collect();
    assert_eq!(ups, vec![PhysicalKey::KeyR]);
}

#[test]
fn sideways_and_other_controllers_unchanged() {
    let (h, _) = resolve_launch_profile(Choice::RemoteHorizontal, &remote(), None, None, &Profile::default(), false);
    assert_eq!((h.map[14], h.map[15]), (Binding::key(29), Binding::key(44)), "sideways: 1 = Z, 2 = Space");
    let p = Present { classic: true, remote: true, ..Present::default() };
    let (c, _) = resolve_launch_profile(Choice::ProController, &p, None, None, &Profile::default(), false);
    let mut base = Profile::default();
    choice_defaults(&mut base, Choice::ProController);
    assert_eq!(c.map, base.map);
    assert_eq!(c.map[14], Binding::default(), "the Classic Controller has no button 1 binding");
}

#[test]
fn saved_vertical_profile_is_never_changed() {
    // A profile saved by an earlier SWFii with button 1 unassigned (or anything else) stays as saved.
    let mut saved = Profile::default();
    saved.layout = Choice::RemoteVertical.layout();
    saved.map[14] = Binding::default();
    let (pr, src) = resolve_launch_profile(Choice::RemoteVertical, &remote(), Some(saved.clone()), None, &Profile::default(), false);
    assert_eq!(src, ProfileSource::Saved);
    assert_eq!(pr.map[14], Binding::default());
    saved.map[14] = Binding::key(4);
    let (pr, _) = resolve_launch_profile(Choice::RemoteVertical, &remote(), Some(saved), None, &Profile::default(), false);
    assert_eq!(pr.map[14], Binding::key(4), "an intentional user assignment is kept");
}

#[test]
fn reset_restores_r_and_game_controls_txt_wins() {
    let mut cur = Profile::default();
    cur.layout = Choice::RemoteVertical.layout();
    cur.map[14] = Binding::key(4);
    let r = reset_profile(&Profile::default(), &cur, &remote(), false);
    assert_eq!(r.map[14], Binding::key(21), "Reset gives the new default");
    // A game with its own controls.txt mappings (keep_mappings) keeps those on reset, as before.
    let mut game = Profile::default();
    game.map[14] = Binding::key(9);
    let r = reset_profile(&game, &cur, &remote(), true);
    assert_eq!(r.map[14], Binding::key(9));
}

#[test]
fn diagnostics_chord_still_blocks_button_1() {
    let (pr, _) = resolve_launch_profile(Choice::RemoteVertical, &remote(), None, None, &Profile::default(), false);
    let mut m = Mapper::default();
    m.block(gamepad::DIAG_CHORD);
    let v = feed(&mut m, &pr, gamepad::DIAG_CHORD);
    assert!(!v.iter().any(|e| matches!(e, PlayerEvent::KeyDown { .. })), "the 1+2+Down+B chord never reaches the game");
}

#[test]
fn help_text_names_the_reload_button() {
    assert!(Choice::RemoteVertical.help().contains("1 = R"));
    assert!(Choice::RemoteVertical.help().contains("Nunchuk is optional"));
}
