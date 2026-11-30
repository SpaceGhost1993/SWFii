//! Mission 86 tests: the Classic Controller Pro mapping screen (main layout, Analog Mapping and Shoulder Mapping
//! pop-ups), its callouts and stick summaries, modal / pointer behaviour, profiles, 4:3 / 16:9 geometry, alignment,
//! cost and the runtime previews in out/m86-shots. PC only: SoftDevice renders of the real MapRenderer path; 16:9 uses
//! the Wii's EFB model (640 EFB columns for 854 logical ones). Not photos of a Wii.
use super::*;
use crate::gamepad::{self, Profile, STICK_ARROWS, STICK_CUSTOM, STICK_WASD};
use crate::menu::{apply_choice, Choice, Present};
use wiiflash_gx::soft::SoftDevice;

const ART_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), r"\assets\mapping\art");  // SWFii repo: the owner artwork
const PROJECTS: &str = r"E:\SWFii_Coordinate_Editor\projects";
const WIDE_SCALE: f32 = 640.0 / 854.0;
const K: fn(u8) -> Binding = Binding::key;

fn art(name: &str) -> Vec<u8> {
    std::fs::read(format!(r"{ART_DIR}\{name}")).unwrap()
}
fn pro() -> Profile {
    let mut p = Profile::default();
    apply_choice(&mut p, Choice::ProController, &Present { remote: true, classic: true, ..Present::default() }, false, true);
    p
}
fn layout(wide: bool) -> MapLayout {
    parse_layout(embedded_layout(&map_assets(MapKind::Classic, wide)), MapKind::Classic).unwrap()
}
fn pop(kind: PopKind) -> PopupLayout {
    parse_popup_layout_for(kind.embedded_layout(), kind).unwrap()
}
fn bg(wide: bool) -> TexImage {
    let a = map_assets(MapKind::Classic, wide);
    background_for(&art(a.background), a.canvas).unwrap()
}
/// As on the Wii (controls_menu::run_mapping_screen): both pop-ups attached, callout boxes measured on the artwork.
fn editor_with(wide: bool, current: Profile, defaults: Profile) -> MapEditor {
    let mut ed = MapEditor::new(layout(wide), current, defaults, HighlightColor::Red, "g").with_popup(pop(PopKind::Analog)).with_popup(pop(PopKind::Shoulder));
    ed.measure_callouts(&bg(wide));
    ed
}
fn editor(wide: bool) -> MapEditor {
    editor_with(wide, pro(), pro())
}
fn row_of(id: &str) -> usize {
    CLASSIC_ROW_IDS.iter().position(|r| *r == id).unwrap()
}
fn center(r: Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}
fn frame(ed: &mut MapEditor, down: u32, held: u32, p: Option<(f32, f32)>) -> MapAction {
    ed.update(&MapInput { down, held, pointer: p })
}
/// A deliberate move onto `p` (from 30 px below): pointer navigation takes over.
fn point(ed: &mut MapEditor, p: (f32, f32)) {
    frame(ed, 0, 0, Some((p.0, p.1 + 30.0)));
    frame(ed, 0, 0, Some(p));
}
fn press_a_at(ed: &mut MapEditor, p: Option<(f32, f32)>) -> MapAction {
    let a = frame(ed, bit::A, bit::A, p);
    frame(ed, 0, 0, p);
    a
}
fn press(ed: &mut MapEditor, b: u32) -> MapAction {
    let p = ed.pointer;
    let a = frame(ed, b, b, p);
    frame(ed, 0, 0, p);
    a
}
/// Point at and click a main-screen pop-up button (0 Analog, 1 Shoulder).
fn open(ed: &mut MapEditor, i: usize) {
    let c = center(ed.layout.popup_buttons[i]);
    point(ed, c);
    press_a_at(ed, Some(c));
    assert!(matches!(ed.modal, Modal::Nunchuk(_)), "pop-up {i} open");
    assert_eq!(ed.pop_kind(), CLASSIC_POPUPS[i]);
}
fn pop_rect(ed: &MapEditor, r: Rect) -> Rect {
    ed.popup_view.unwrap().rect(r)
}
fn all_values() -> Vec<Value> {
    let mut v: Vec<Value> = (0..CATEGORIES.len()).flat_map(category_items).map(Value::Bind).collect();
    v.push(Value::Pointer);
    v
}
fn same_bytes(a: &str, b: &str) -> bool {
    std::fs::read(a).unwrap() == std::fs::read(b).unwrap()
}
fn manifest(rel: &str) -> String {
    format!("{}/{rel}", env!("CARGO_MANIFEST_DIR"))
}

// ------------------------------------------------------------------ layouts
#[test]
fn m86_main_layout_has_every_classic_element_in_4x3_and_16x9() {
    let want = expected_ids_for(MapKind::Classic);
    assert_eq!(want.len(), 66);
    for (wide, canvas, bgname) in [(false, (640, 480), "SWFii_4x3_Button_mapping_WiiProController.png"), (true, (854, 480), "SWFii_16x9_Button_mapping_WiiProController_layout.png")] {
        let l = layout(wide);
        assert_eq!((l.canvas, l.background_file.as_str(), l.kind), (canvas, bgname, MapKind::Classic));
        assert_eq!(l.ids.len(), 66);
        for (id, _) in &want {
            assert!(l.ids.contains(id), "{id}");
        }
        // 11 rows (HOME last, with a callout), 6 more callouts = 17 callouts, two pop-up buttons, no Nunchuk button.
        assert_eq!(l.rows.len(), 11);
        assert!(l.rows.iter().all(|r| r.callout.is_some()));
        assert_eq!(l.nunchuk_callouts.len() + l.rows.len(), 17);
        assert_eq!((l.popup_buttons.len(), l.nunchuk_button), (2, None));
        for id in ["callout_dpad_up", "callout_dpad_down", "callout_dpad_left", "callout_dpad_right", "callout_plus", "callout_minus", "callout_a", "callout_b", "callout_x", "callout_y", "callout_home", "callout_l", "callout_r", "callout_zl", "callout_zr", "callout_analog_left", "callout_analog_right"] {
            assert!(l.ids.iter().any(|i| i == id), "{id}");
        }
    }
    // The built-in copies are the Coordinate Editor exports, byte for byte (and the app folder copies come from them).
    for f in ["SWFii_4x3_Button_mapping_WiiProController_layout.json", "SWFii_16x9_Button_mapping_WiiProController_layout.json", "analog_mapping_layout.json", "shoulder_mapping_layout.json"] {
        assert!(same_bytes(&manifest(&format!("assets/mapping/{f}")), &format!(r"{PROJECTS}\{f}")), "{f}");
    }
    // Strict: other screens' layouts and broken copies are refused.
    let good = embedded_layout(&map_assets(MapKind::Classic, false));
    assert!(parse_layout(embedded_layout(&map_assets(MapKind::Vertical, false)), MapKind::Classic).is_err());
    assert!(parse_layout(good, MapKind::Vertical).is_err());
    assert!(parse_layout(&good.replace("\"callout_zr\"", "\"callout_zz\""), MapKind::Classic).is_err());
    assert!(parse_layout(&good.replace("\"button_shoulder_mapping\"", "\"button_analog_mapping\""), MapKind::Classic).is_err());
}

#[test]
fn m86_popup_layouts_have_exactly_their_elements() {
    let a = pop(PopKind::Analog);
    assert_eq!((a.ids.len(), a.rows.len(), a.size, a.background_file.as_str()), (33, 8, (400, 330), "analog mapping.png"));
    let s = pop(PopKind::Shoulder);
    assert_eq!((s.ids.len(), s.rows.len(), s.size, s.background_file.as_str()), (17, 4, (400, 330), "shoulder mapping.png"));
    for id in ["mapping_analog_left_up", "arrow_analog_right_right_right", "arrow_analog_left_down_left", "select_analog_right_left", "button_analog_done"] {
        assert!(a.ids.iter().any(|i| i == id), "{id}");
    }
    for id in ["mapping_shoulder_l", "arrow_shoulder_zr_left", "arrow_shoulder_r_right", "select_shoulder_zl", "button_shoulder_done"] {
        assert!(s.ids.iter().any(|i| i == id), "{id}");
    }
    assert_eq!(popup_expected_ids_for(PopKind::Analog).len(), 33);
    assert_eq!(popup_expected_ids_for(PopKind::Shoulder).len(), 17);
    // Each pop-up accepts only its own layout; the Nunchuk pop-up is unchanged.
    assert!(parse_popup_layout_for(PopKind::Analog.embedded_layout(), PopKind::Shoulder).is_err());
    assert!(parse_popup_layout_for(PopKind::Shoulder.embedded_layout(), PopKind::Analog).is_err());
    assert!(parse_popup_layout_for(embedded_popup_layout(), PopKind::Analog).is_err());
    assert_eq!(parse_popup_layout(embedded_popup_layout()).unwrap().kind, PopKind::Nunchuk);
    assert!(parse_popup_layout_for(&PopKind::Shoulder.embedded_layout().replace("\"button_shoulder_done\"", "\"button_done\""), PopKind::Shoulder).is_err());
    // Row order: Left Stick Up, Down, Left, Right, then the Right Stick (fields top to bottom).
    for w in a.rows.windows(2) {
        assert!(w[1].field.rect.y > w[0].field.rect.y);
    }
    for w in s.rows.windows(2) {
        assert!(w[1].field.rect.y > w[0].field.rect.y);
    }
}

// ------------------------------------------------------------------ input associations and defaults
#[test]
fn m86_rows_and_popups_edit_the_real_physical_classic_inputs() {
    // D-pad in its natural orientation (no sideways permutation), + 4, - 5, A 0, B 1, X 2, Y 3, HOME reserved.
    assert_eq!(MapKind::Classic.row_buttons(), [Some(10), Some(11), Some(12), Some(13), Some(4), Some(5), Some(0), Some(1), Some(2), Some(3), None]);
    assert_eq!(gamepad::BUTTONS[10..14], ["Up", "Down", "Left", "Right"]);
    for (i, b) in MapKind::Classic.row_buttons().iter().copied().enumerate() {
        let mut ed = editor(false);
        let Some(b) = b else { continue };
        ed.set_binding(i, K(30));
        assert_eq!(ed.edit.map[b], K(30), "row {}", CLASSIC_ROW_IDS[i]);
        assert_eq!(ed.edit.map.iter().filter(|x| **x == K(30)).count(), 1);
    }
    // mapping_shoulder_<x> edits physical L / R / ZL / ZR, and callout_<x> shows it.
    for (i, (bitno, callout)) in [(6usize, 0usize), (7, 1), (8, 2), (9, 3)].into_iter().enumerate() {
        let mut ed = editor(false);
        open(&mut ed, 1);
        let r = pop(PopKind::Shoulder).rows[i];
        let c = center(pop_rect(&ed, r.right));
        point(&mut ed, c);
        press_a_at(&mut ed, Some(c));
        assert_ne!(ed.edit.map[bitno], NONE, "{}", SHOULDER_IDS[i]);
        assert_eq!(ed.edit.map.iter().enumerate().filter(|(k, b)| *k != bitno && **b != pro().map[*k]).count(), 0, "only {}", SHOULDER_IDS[i]);
        let label = classic_extra_label(&ed, callout);
        assert_eq!(label, classic_label(Value::Bind(ed.edit.map[bitno])));
        assert_eq!(nunchuk_callout_display(&ed, callout), Some(label));
    }
}

#[test]
fn m86_defaults_are_the_real_profile_values_never_the_placeholders() {
    let ed = editor(false);
    let p = pro();
    assert_eq!((p.device, p.layout, p.sticks), (5, 5, [3, 0]));
    let field = |id: &str| ed.field_text(row_of(id));
    // The JSON placeholders say "Up Arrow", "Enter", "None" (Minus), "none" ...; the real defaults:
    assert_eq!(field("dpad_up"), "Up");
    assert_eq!(field("dpad_right"), "Right");
    assert_eq!(field("plus"), "Enter");
    assert_eq!(field("minus"), "Escape");
    assert_eq!(field("a"), "Mouse Left Click");
    assert_eq!(field("b"), "Mouse Right Click");
    assert_eq!(field("x"), "None");
    assert_eq!(field("home"), RESERVED);
    let callout = |id: &str| callout_display(&ed, row_of(id)).unwrap();
    assert_eq!([callout("dpad_up"), callout("dpad_down"), callout("dpad_left"), callout("dpad_right")], ["UP", "DN", "LT", "RT"]);
    assert_eq!([callout("plus"), callout("minus"), callout("a"), callout("b"), callout("x"), callout("home")], ["ENT", "ESC", "LMB", "RMB", "NONE", "RSV"]);
    let extra: Vec<String> = (0..6).map(|i| nunchuk_callout_display(&ed, i).unwrap()).collect();
    assert_eq!(extra, ["NONE", "NONE", "NONE", "NONE", "PTR", "NONE"]);
}

#[test]
fn m86_home_is_reserved_everywhere() {
    let mut ed = editor(false);
    let h = row_of("home");
    assert_eq!(ed.slots[h], Slot::Home);
    let before = ed.edit.clone();
    assert!(!ed.cycle(h, 1));
    assert!(ed.note.as_deref().unwrap().contains("reserved"));
    ed.open_list(h);
    assert_eq!(ed.modal, Modal::None);
    let c = center(ed.layout.rows[h].right);
    point(&mut ed, c);
    press_a_at(&mut ed, Some(c));
    assert_eq!(ed.edit, before);
    assert_eq!(callout_display(&ed, h).as_deref(), Some("RSV"));
}

// ------------------------------------------------------------------ sticks
#[test]
fn m86_left_and_right_sticks_are_independent_with_pointer_available() {
    let mut ed = editor(false);
    open(&mut ed, 0);
    // Left stick starts as Pointer (all four directions), right stick unassigned.
    assert_eq!((0..4).map(|i| ed.pop_value(i)).collect::<Vec<_>>(), vec![Value::Pointer; 4]);
    assert_eq!((4..8).map(|i| ed.pop_value(i)).collect::<Vec<_>>(), vec![Value::Bind(NONE); 4]);
    // Right stick Up -> step right once from None (the arrows' cycle), the left stick stays the pointer.
    let up_r = pop(PopKind::Analog).rows[4];
    let c = center(pop_rect(&ed, up_r.right));
    point(&mut ed, c);
    press_a_at(&mut ed, Some(c));
    assert_eq!(ed.edit.sticks, [3, STICK_CUSTOM]);
    assert_eq!(ed.edit.rstick_map[0], K(82));
    assert_eq!(ed.edit.stick_bindings_of(0), None);
    // Left stick Left: leaving Pointer makes the left stick's other directions None; right stick untouched.
    // (Arrow cycle of a Classic stick direction: Pointer, None, then the quick inputs.)
    let left_l = pop(PopKind::Analog).rows[2];
    let c = center(pop_rect(&ed, left_l.right));
    point(&mut ed, c);
    press_a_at(&mut ed, Some(c)); // Pointer -> None: the whole left stick is now unassigned
    assert_eq!(ed.edit.stick_bindings_of(0), Some([NONE; 4]));
    press_a_at(&mut ed, Some(c)); // None -> the next quick input, on Left only
    let l = ed.edit.stick_bindings_of(0).unwrap();
    assert_eq!((l[0], l[1], l[3]), (NONE, NONE, NONE));
    assert_eq!(l[2], quick_inputs()[1]);
    assert_eq!(ed.edit.rstick_map[0], K(82));
    // Pointer is in the arrows' cycle of a stick direction: stepping LEFT from None selects it (whole stick).
    let c = center(pop_rect(&ed, pop(PopKind::Analog).rows[5].left));
    point(&mut ed, c);
    press_a_at(&mut ed, Some(c)); // right stick Down: None -> Pointer
    assert_eq!(ed.edit.sticks[1], 3);
    assert_eq!((4..8).map(|i| ed.pop_value(i)).collect::<Vec<_>>(), vec![Value::Pointer; 4]);
    assert_eq!(ed.edit.rstick_map, [NONE; 4]);
    // The full list offers Pointer (first category) for a stick direction, and choosing it sets the stick mode.
    ed.open_list_in(6, true);
    let Modal::List(m) = ed.modal.clone() else { panic!() };
    assert!(m.pointer && m.in_items && m.cat == 0);
    assert_eq!(list_items(0, true)[m.item], POINTER_ITEM, "the current value (Pointer) is marked");
    assert_eq!(list_category_name(0, true), "None / Pointer");
    // Never stored: the working profile never holds the marker.
    let mut q = ed.edit.clone();
    q.preset = 4;
    assert!(Profile::decode(&q.encode()).is_some());
    assert!(!q.encode().contains("128"));
}

#[test]
fn m86_nunchuk_popup_and_other_screens_do_not_get_pointer_or_new_behaviour() {
    let mut p = Profile::default();
    apply_choice(&mut p, Choice::RemoteNunchuk, &Present { remote: true, nunchuk: true, ..Present::default() }, false, true);
    let mut ed = MapEditor::new(parse_layout(embedded_layout(&map_assets(MapKind::Vertical, false)), MapKind::Vertical).unwrap(), p.clone(), p, HighlightColor::Red, "g")
        .with_popup(parse_popup_layout(embedded_popup_layout()).unwrap());
    assert_eq!(ed.pop_kind(), PopKind::Nunchuk);
    assert_eq!(ed.popup_view, Some(PopupView::new(ed.layout.canvas, (1024, 690))), "M83 Nunchuk placement");
    assert!(!ed.pointer_ok(Slot::Stick(0)));
    ed.open_list_in(0, true);
    let Modal::List(m) = ed.modal.clone() else { panic!() };
    assert!(!m.pointer);
    assert_eq!(list_items(0, false), category_items(0));
    // The Vertical / Horizontal layouts gain nothing.
    assert!(ed.layout.popup_buttons.is_empty());
    let h = parse_layout(embedded_layout(&map_assets(MapKind::Horizontal, false)), MapKind::Horizontal).unwrap();
    assert!(h.popup_buttons.is_empty() && h.nunchuk_callouts.is_empty() && h.rows[8].callout.is_none());
    assert_eq!(MapKind::Vertical.popups(), [PopKind::Nunchuk]);
    assert!(MapKind::Horizontal.popups().is_empty());
}

#[test]
fn m86_stick_summaries_are_exact() {
    let mut p = pro();
    assert_eq!((stick_summary(&p, 0), stick_summary(&p, 1)), ("PTR", "NONE"));
    p.set_stick_bindings_of(0, STICK_ARROWS.map(K));
    p.set_stick_bindings_of(1, STICK_WASD.map(K));
    assert_eq!((stick_summary(&p, 0), stick_summary(&p, 1)), ("DIR", "WASD"));
    // Same keys in another order, a missing direction, an extra mouse button, a chord: MIX.
    for b in [[K(81), K(82), K(80), K(79)], [K(82), K(81), K(80), NONE], [K(82), K(81), K(80), Binding { keys: [79, 0, 0, 0], mouse: 1 }], [K(26), K(22), K(4), K(8)]] {
        p.set_stick_bindings_of(1, b);
        assert_eq!(stick_summary(&p, 1), "MIX", "{b:?}");
    }
    p.set_stick_bindings_of(1, [NONE; 4]);
    assert_eq!(stick_summary(&p, 1), "NONE");
    p.set_stick_pointer(1);
    assert_eq!(stick_summary(&p, 1), "PTR");
    // Immediate update of the main-screen callouts from the pop-up.
    let mut ed = editor(false);
    open(&mut ed, 0);
    for (i, k) in STICK_WASD.into_iter().enumerate() {
        ed.set_slot(ANALOG_SLOTS[4 + i], K(k));
    }
    assert_eq!(nunchuk_callout_display(&ed, 5).as_deref(), Some("WASD"));
    ed.set_slot(ANALOG_SLOTS[4], K(44));
    assert_eq!(nunchuk_callout_display(&ed, 5).as_deref(), Some("MIX"));
}

// ------------------------------------------------------------------ modal and pointer behaviour
#[test]
fn m86_popups_are_modal_and_one_press_never_acts_twice() {
    for i in 0..2 {
        let mut ed = editor(false);
        let before = ed.edit.clone();
        // The opening press is held over a spot that, in the pop-up, is a value arrow: nothing changes.
        let p = pop(CLASSIC_POPUPS[i]);
        let v = PopupView::for_popup(ed.layout.canvas, &p);
        let btn = center(ed.layout.popup_buttons[i]);
        point(&mut ed, btn);
        frame(&mut ed, bit::A, bit::A, Some(btn));
        assert!(matches!(ed.modal, Modal::Nunchuk(_)));
        let arrow = center(v.rect(p.rows[0].right));
        for _ in 0..30 {
            frame(&mut ed, 0, bit::A, Some(arrow));
        }
        assert_eq!(ed.edit, before, "held opening A never edits the pop-up");
        // Only the pop-up is hit-testable: Back / Save / rows / the other pop-up button behind it are unreachable.
        for target in [center(ed.layout.back), center(ed.layout.save), center(ed.layout.rows[0].select), center(ed.layout.popup_buttons[1 - i])] {
            let h = ed.hit_at(Some(target));
            assert!(matches!(h, Hit::None | Hit::PopArrow(..) | Hit::PopSelect(_) | Hit::PopDone), "{h:?}");
            assert!(ed.main_highlight().is_none(), "no main-screen highlight under a pop-up");
        }
        frame(&mut ed, 0, 0, Some(arrow));
        // A over empty pop-up space does nothing; over the backdrop outside the pop-up nothing either.
        for empty in [(v.ox + 10.0, v.oy + 2.0), (2.0, 2.0)] {
            frame(&mut ed, 0, 0, Some(empty));
            assert_eq!(press_a_at(&mut ed, Some(empty)), MapAction::None);
            assert!(matches!(ed.modal, Modal::Nunchuk(_)));
        }
        // Done (the artwork's button) closes, keeps the working profile, focus back on this pop-up's button.
        let done = center(v.rect(p.done));
        point(&mut ed, done);
        press_a_at(&mut ed, Some(done));
        assert_eq!(ed.modal, Modal::None);
        assert_eq!(ed.focus, Focus::PopButton(i));
        // B closes too; HOME inside a pop-up only closes it (never the screen).
        open(&mut ed, i);
        press(&mut ed, bit::B);
        assert_eq!(ed.modal, Modal::None);
        open(&mut ed, i);
        assert_eq!(press(&mut ed, bit::HOME), MapAction::Redraw);
        assert_eq!(ed.modal, Modal::None);
    }
}

#[test]
fn m86_pointer_hover_is_transient_on_the_main_screen_and_in_the_popups() {
    let mut ed = editor(false);
    let c = center(ed.layout.rows[0].select);
    point(&mut ed, c);
    assert_eq!(ed.main_highlight(), Some(Focus::Field(0)));
    // Move to empty space inside the illustration: no highlight, A does nothing.
    frame(&mut ed, 0, 0, Some((330.0, 395.0)));
    assert_eq!(ed.hover, Hit::None);
    assert_eq!(ed.main_highlight(), None);
    let st = (ed.edit.clone(), ed.modal.clone());
    assert_eq!(press_a_at(&mut ed, Some((330.0, 395.0))), MapAction::None);
    assert_eq!((ed.edit.clone(), ed.modal.clone()), st);
    // IR lost: hover cleared, A does nothing.
    let c0 = center(ed.layout.popup_buttons[0]);
    point(&mut ed, c0);
    assert_eq!(ed.main_highlight(), Some(Focus::PopButton(0)));
    frame(&mut ed, 0, 0, None);
    assert_eq!(ed.main_highlight(), None);
    assert_eq!(press_a_at(&mut ed, None), MapAction::None);
    assert_eq!(ed.modal, Modal::None);
    // Same inside the shoulder pop-up.
    open(&mut ed, 1);
    let r = pop_rect(&ed, pop(PopKind::Shoulder).rows[2].select);
    point(&mut ed, center(r));
    assert_eq!(ed.popup_highlight(), Some(PopFocus::Field(2)));
    frame(&mut ed, 0, 0, None);
    assert_eq!(ed.popup_highlight(), None);
    let before = ed.edit.clone();
    press_a_at(&mut ed, None);
    assert_eq!((ed.edit.clone(), matches!(ed.modal, Modal::Nunchuk(_))), (before, true));
}

#[test]
fn m86_dpad_reaches_every_control_including_both_popup_buttons() {
    let mut ed = editor(false);
    // Rows 0..10, then the pop-up button row, then the bottom buttons (UP wraps).
    for _ in 0..11 {
        press(&mut ed, bit::DOWN);
    }
    assert_eq!(ed.focus, Focus::PopButton(0));
    press(&mut ed, bit::RIGHT);
    assert_eq!(ed.focus, Focus::PopButton(1));
    press(&mut ed, bit::RIGHT);
    assert_eq!(ed.focus, Focus::PopButton(0));
    press(&mut ed, bit::LEFT);
    assert_eq!(ed.focus, Focus::PopButton(1));
    press(&mut ed, bit::A);
    assert!(matches!(ed.modal, Modal::Nunchuk(PopFocus::Field(0))));
    assert_eq!(ed.pop_kind(), PopKind::Shoulder);
    // In the pop-up: four rows, then Done; RIGHT on a row changes it.
    press(&mut ed, bit::RIGHT);
    assert_eq!(ed.edit.map[6], quick_inputs()[1]);
    for _ in 0..4 {
        press(&mut ed, bit::DOWN);
    }
    assert_eq!(ed.modal, Modal::Nunchuk(PopFocus::Done));
    press(&mut ed, bit::A);
    assert_eq!((ed.modal.clone(), ed.focus), (Modal::None, Focus::PopButton(1)));
    press(&mut ed, bit::DOWN);
    assert_eq!(ed.focus, Focus::Save);
    press(&mut ed, bit::UP);
    assert_eq!(ed.focus, Focus::PopButton(0));
}

// ------------------------------------------------------------------ Done, Save, Reset, Back, profiles
fn customise(ed: &mut MapEditor) {
    ed.set_binding(row_of("dpad_up"), K(26));
    ed.set_binding(row_of("plus"), K(44));
    ed.set_binding(row_of("x"), K(27));
    ed.set_binding(row_of("y"), MOUSE_RIGHT);
    open(ed, 1);
    for (i, k) in [15u8, 21, 29, 6].into_iter().enumerate() {
        ed.set_slot(SHOULDER_SLOTS[i], K(k));
    }
    press(ed, bit::B);
    open(ed, 0);
    for (i, k) in [82u8, 81, 80, 79, 12, 14, 13, 15].into_iter().enumerate() {
        ed.set_slot(ANALOG_SLOTS[i], K(k));
    }
    let done = center(ed.popup_view.unwrap().rect(ed.popup.as_ref().unwrap().done));
    point(ed, done);
    press_a_at(ed, Some(done));
    assert_eq!(ed.modal, Modal::None);
}

#[test]
fn m86_done_keeps_pending_changes_and_save_commits_the_complete_profile() {
    let mut ed = editor(false);
    customise(&mut ed);
    assert!(ed.changed());
    // The main screen shows the pop-ups' values at once.
    assert_eq!((0..6).map(|i| nunchuk_callout_display(&ed, i).unwrap()).collect::<Vec<_>>(), ["L", "R", "Z", "C", "DIR", "MIX"]);
    let c0 = center(ed.layout.save);
    point(&mut ed, c0);
    let c0 = center(ed.layout.save);
    let MapAction::Save(saved) = press_a_at(&mut ed, Some(c0)) else { panic!("Save") };
    assert_eq!((saved.map[10], saved.map[4], saved.map[2], saved.map[3]), (K(26), K(44), K(27), MOUSE_RIGHT));
    assert_eq!((saved.map[6], saved.map[7], saved.map[8], saved.map[9]), (K(15), K(21), K(29), K(6)));
    assert_eq!(saved.sticks, [1, STICK_CUSTOM]);
    assert_eq!(saved.rstick_map, [K(12), K(14), K(13), K(15)]);
    assert_eq!((saved.device, saved.layout), (5, 5));
    // Persisted and reloaded (the same file functions as the Wii's per-game, per-controller profile).
    let dir = std::env::temp_dir().join(format!("swfii-m86-{}", std::process::id()));
    let path = dir.join("game.pro_controller.txt");
    gamepad::save_profile(&path, &saved).unwrap();
    let back = gamepad::load_profile(&path).unwrap();
    assert_eq!(back, saved);
    // Reopened with the saved profile: everything shows again, nothing counts as changed.
    let ed2 = editor_with(false, back.clone(), pro());
    assert!(!ed2.changed());
    assert_eq!(ed2.field_text(row_of("dpad_up")), "W");
    assert_eq!(nunchuk_callout_display(&ed2, 5).as_deref(), Some("MIX"));
    for p in [path.clone(), path.with_extension("bak")] {
        let _ = std::fs::remove_file(p);
    }
    let _ = std::fs::remove_dir(dir);
}

#[test]
fn m86_reset_restores_every_classic_default_including_sticks_and_shoulders() {
    let mut ed = editor(false);
    customise(&mut ed);
    let c0 = center(ed.layout.reset);
    point(&mut ed, c0);
    let c0 = center(ed.layout.reset);
    press_a_at(&mut ed, Some(c0));
    let d = pro();
    assert_eq!((ed.edit.map, ed.edit.sticks, ed.edit.stick_map, ed.edit.rstick_map), (d.map, d.sticks, d.stick_map, d.rstick_map));
    assert!(!ed.changed());
    assert!(ed.note.as_deref().unwrap().contains("restored"));
    assert_eq!((0..6).map(|i| nunchuk_callout_display(&ed, i).unwrap()).collect::<Vec<_>>(), ["NONE", "NONE", "NONE", "NONE", "PTR", "NONE"]);
    open(&mut ed, 0);
    assert_eq!(popup_field_display(&ed, 0).as_deref(), Some("Pointer"));
    assert_eq!(popup_field_display(&ed, 4).as_deref(), Some("None"));
}

#[test]
fn m86_back_asks_before_dropping_changes_and_leaves_directly_without_them() {
    let mut ed = editor(false);
    assert_eq!(press(&mut ed, bit::B), MapAction::Exit);
    let mut ed = editor(false);
    customise(&mut ed);
    assert_eq!(press(&mut ed, bit::B), MapAction::Redraw);
    assert_eq!(ed.modal, Modal::Unsaved(2));
    // Discard (the pointer is the active navigation after customise: point at it)
    let d = center(unsaved_rect(1));
    point(&mut ed, d);
    assert_eq!(press_a_at(&mut ed, Some(d)), MapAction::Exit);
    assert_eq!(ed.edit, ed.baseline);
}

#[test]
fn m86_older_profiles_open_unchanged_and_save_byte_identically() {
    // A pro_controller profile as M79..M85 wrote it (preset 4, both sticks in classic modes).
    let mut old = pro();
    old.preset = 4;
    old.sticks = [2, 1];
    old.map[2] = K(27);
    old.map[6] = K(15);
    let bytes = old.encode();
    assert!(!bytes.contains("\na"));
    let loaded = Profile::decode(&bytes).unwrap();
    let mut ed = editor_with(false, loaded.clone(), pro());
    assert!(!ed.changed());
    assert_eq!((stick_summary(&ed.edit, 0), stick_summary(&ed.edit, 1)), ("WASD", "DIR"));
    assert_eq!(nunchuk_callout_display(&ed, 0).as_deref(), Some("L"));
    let c0 = center(ed.layout.save);
    point(&mut ed, c0);
    let c0 = center(ed.layout.save);
    let MapAction::Save(saved) = press_a_at(&mut ed, Some(c0)) else { panic!() };
    assert_eq!(saved.encode(), bytes, "unchanged = the same bytes");
}

// ------------------------------------------------------------------ geometry 4:3 / 16:9
#[test]
fn m86_widescreen_layout_is_the_4x3_layout_moved_by_107_and_popups_follow() {
    let (a, b) = (layout(false), layout(true));
    let mv = |r: Rect| Rect::new(r.x + 107.0, r.y, r.w, r.h);
    for (x, y) in a.rows.iter().zip(&b.rows) {
        assert_eq!((mv(x.field.rect), mv(x.select), mv(x.left), mv(x.right), x.callout.map(|c| mv(c.rect))), (y.field.rect, y.select, y.left, y.right, y.callout.map(|c| c.rect)));
    }
    for (x, y) in a.nunchuk_callouts.iter().zip(&b.nunchuk_callouts) {
        assert_eq!(mv(x.rect), y.rect);
    }
    for (x, y) in a.popup_buttons.iter().zip(&b.popup_buttons) {
        assert_eq!(mv(*x), *y);
    }
    assert_eq!((mv(a.back), mv(a.reset), mv(a.save)), (b.back, b.reset, b.save));
    // The 16:9 artwork = the 4:3 artwork at x 107 between black bars (decoded pixels).
    let (n, w) = (bg(false), bg(true));
    for (x, y) in [(0u32, 0u32), (320, 240), (639, 479), (52, 155), (500, 100)] {
        assert_eq!(wiiflash_gx::texels::tiled_texel(n.data.as_slice(), 640, x, y), wiiflash_gx::texels::tiled_texel(w.data.as_slice(), 854, x + 107, y));
    }
    assert_eq!(wiiflash_gx::texels::tiled_texel(w.data.as_slice(), 854, 50, 240)[..3], [0, 0, 0]);
    // Pop-ups: the same scale on both, moved by exactly 107 (no double pillarboxing, no stretch).
    for k in CLASSIC_POPUPS {
        let p = pop(k);
        let (v4, v16) = (PopupView::for_popup((640, 480), &p), PopupView::for_popup((854, 480), &p));
        assert_eq!((v16.s, v16.ox - v4.ox, v16.oy), (v4.s, 107.0, v4.oy), "{k:?}");
    }
    // Editors on both: every hitbox of the 16:9 screen is the 4:3 one moved by 107.
    let (e4, e16) = (editor(false), editor(true));
    for (x, y) in (0..11).map(|i| (center(e4.layout.rows[i].select), center(e16.layout.rows[i].select))) {
        assert_eq!(e16.hit(y.0, y.1), e4.hit(x.0, x.1));
    }
}

/// Alpha bounding box of a PNG at a threshold (inclusive bounds).
fn alpha_box(png: &[u8], thr: u8) -> (u32, u32, u32, u32, u32, u32) {
    let bmp = ruffle_render::utils::decode_define_bits_jpeg(png, None).unwrap();
    let (w, h) = (bmp.width(), bmp.height());
    let d = bmp.data();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if d[((y * w + x) * 4 + 3) as usize] >= thr {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
    }
    (w, h, x0, y0, x1, y1)
}

#[test]
fn m86_popup_size_and_position_come_from_the_visible_artwork() {
    for k in CLASSIC_POPUPS {
        let png = art(k.art_file());
        let (w, h, x0, y0, x1, y1) = alpha_box(&png, 32);
        let vis = k.visible().unwrap();
        assert_eq!((w, h), (400, 330), "{k:?}");
        assert_eq!((vis.x, vis.y, vis.right() - 1.0, vis.bottom() - 1.0), (x0 as f32, y0 as f32, x1 as f32, y1 as f32), "{k:?} visible bounds");
        // The faint pixels below alpha 32 are only a thin fringe (ignored on purpose).
        let (_, _, fx0, fy0, fx1, fy1) = alpha_box(&png, 1);
        assert!(x0 - fx0 <= 5 && y0 - fy0 <= 15 && fx1 - x1 <= 3 && fy1 - y1 <= 10, "{k:?}");
        for canvas in [(640u32, 480u32), (854, 480)] {
            let v = PopupView::for_popup(canvas, &pop(k));
            let r = v.rect(vis);
            // 1:1, whole pixels, the visible panel centred (half a pixel at most), inside a safe margin.
            assert_eq!(v.s, 1.0);
            assert_eq!((v.ox.fract(), v.oy.fract()), (0.0, 0.0));
            assert!(((r.x + r.w / 2.0) - canvas.0 as f32 / 2.0).abs() <= 0.5 && ((r.y + r.h / 2.0) - canvas.1 as f32 / 2.0).abs() <= 0.5, "{k:?} {r:?}");
            let dx = (canvas.0 as f32 - 640.0) / 2.0;
            assert!(r.x >= dx + 32.0 && r.right() <= dx + 608.0 && r.y >= 24.0 && r.bottom() <= 456.0, "{k:?} {r:?} in the safe area");
        }
    }
    // The shoulder pop-up keeps its shorter natural height (never scaled to the analog pop-up's).
    let (a, s) = (PopKind::Analog.visible().unwrap(), PopKind::Shoulder.visible().unwrap());
    assert!(s.h < a.h - 30.0);
    let (va, vs) = (PopupView::for_popup((640, 480), &pop(PopKind::Analog)), PopupView::for_popup((640, 480), &pop(PopKind::Shoulder)));
    assert_eq!(va.s, vs.s);
    // Proportionate to the corrected Nunchuk pop-up (its visible 961 x 608 px at 0.4297): within 10 %.
    let n = PopupView::new((640, 480), (1024, 690));
    let nunchuk_w = 961.0 * n.s;
    assert!((a.w / nunchuk_w - 1.0).abs() < 0.1, "{} vs {nunchuk_w}", a.w);
}

// ------------------------------------------------------------------ text, callouts, buttons
#[test]
fn m86_every_callout_label_fits_its_box_in_one_readable_font_without_overlap() {
    for wide in [false, true] {
        let ed = editor(wide);
        let n = ed.layout.rows.len() + ed.layout.nunchuk_callouts.len();
        assert_eq!(n, 17);
        let boxes: Vec<Rect> = (0..n).map(|i| ed.callout_rect(i).unwrap()).collect();
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[i + 1..] {
                assert!(a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y, "callout boxes overlap: {a:?} {b:?}");
            }
        }
        let mut labels: Vec<String> = all_values().into_iter().map(classic_label).collect();
        labels.extend(["PTR", "DIR", "WASD", "NONE", "MIX", "RSV"].map(String::from));
        for bx in &boxes {
            for s in &labels {
                let t = classic_callout(s, *bx).unwrap_or_else(|| panic!("{s} in {bx:?}"));
                assert!(!t.clipped && t.font == 1, "{s} in {bx:?}: font {} clipped {}", t.font, t.clipped);
                assert!(t.ink.x >= bx.x && t.ink.right() <= bx.right() && t.ink.y >= bx.y && t.ink.bottom() <= bx.bottom(), "{s}: {:?} in {bx:?}", t.ink);
            }
        }
        // Consistent directional abbreviations (never LEFT next to RT).
        assert_eq!(["UP", "DN", "LT", "RT"].map(String::from).to_vec(), [82u8, 81, 80, 79].map(|k| classic_label(Value::Bind(K(k)))).to_vec());
        assert_eq!(classic_label(Value::Bind(MOUSE_LEFT)), "LMB");
        assert_eq!(classic_label(Value::Bind(K(44))), "SPC");
    }
}

#[test]
fn m86_popup_values_and_button_labels_stay_inside_their_boxes() {
    for wide in [false, true] {
        let mut ed = editor(wide);
        for k in CLASSIC_POPUPS {
            ed.open_popup_kind(k);
            let (p, v) = (ed.popup.clone().unwrap(), ed.popup_view.unwrap());
            for (i, row) in p.rows.iter().enumerate() {
                let fr = v.rect(row.field.rect);
                for val in all_values() {
                    if val == Value::Pointer && !ed.pointer_ok(ed.pop_slots()[i]) {
                        continue;
                    }
                    let s = fit_names(font_of(popup_value_font_for(k, fr)), &value_names(val), (fr.w as u32).saturating_sub(8));
                    let (x0, y0, x1, y1) = ink_bounds(font_of(0), &s).unwrap();
                    // text_in: x by the field's alignment, y = r.y + (r.h - height) / 2 rounded
                    let f = font_of(0);
                    let tw = f.width(&s) as f32;
                    let tx = match row.field.align {
                        0 => fr.x,
                        2 => fr.right() - tw,
                        _ => fr.x + (fr.w - tw) / 2.0,
                    }
                    .round()
                        - 1.0;
                    let ty = (fr.y + (fr.h - f.height() as f32) / 2.0).round();
                    assert!(tx + x0 as f32 >= fr.x && tx + x1 as f32 <= fr.right(), "{k:?} {s} x in {fr:?}");
                    assert!(ty + y0 as f32 >= fr.y - 1.0 && ty + y1 as f32 <= fr.bottom() + 1.0, "{k:?} {s} y in {fr:?}");
                }
            }
            ed.close_popup();
        }
        // Both pop-up buttons: one font, labels inside the capsules clear of the round ends.
        let font = classic_button_font(&ed.layout);
        assert!(font >= 6, "a bold font");
        for (r, t) in ed.layout.popup_buttons.iter().zip(CLASSIC_BUTTON_LABELS) {
            let (x, y) = button_label_pos(t, font, *r);
            let (x0, y0, x1, y1) = ink_bounds(font_of(font), t).unwrap();
            assert!(x + x0 as f32 >= r.x + 0.3 * r.h - 1.0 && x + x1 as f32 <= r.right() - 0.3 * r.h + 1.0, "{t}");
            assert!(y + y0 as f32 >= r.y && y + y1 as f32 <= r.bottom(), "{t}");
        }
        // The pop-up buttons do not overlap any callout box or each other.
        let n = ed.layout.rows.len() + ed.layout.nunchuk_callouts.len();
        for b in &ed.layout.popup_buttons {
            for i in 0..n {
                let c = ed.callout_rect(i).unwrap();
                assert!(b.right() <= c.x || c.right() <= b.x || b.bottom() <= c.y || c.bottom() <= b.y, "{b:?} {c:?}");
            }
        }
        assert!(ed.layout.popup_buttons[0].right() <= ed.layout.popup_buttons[1].x);
    }
}

#[test]
fn m86_no_magnifier_on_the_classic_screen() {
    let mut ed = editor(false);
    for p in [(150.0, 230.0), (100.0, 300.0), (250.0, 200.0)] {
        point(&mut ed, p);
        assert!(ed.lens().is_none(), "{p:?}");
    }
    assert!(illustration_panel(&ed.layout).is_none());
}

// ------------------------------------------------------------------ rendering
fn device(wide: bool) -> SoftDevice {
    let mut d = SoftDevice::new(640, 480);
    if wide {
        d.x_scale = WIDE_SCALE;
    }
    d
}
fn renderer<D: GxDevice>(dev: &mut D, ed: &MapEditor, wide: bool) -> MapRenderer {
    let mut r = MapRenderer::with_canvas(dev, Some(bg(wide)), map_assets(MapKind::Classic, wide).canvas);
    for (p, v) in &ed.popups {
        r.set_popup_for(dev, p.kind, Some(popup_texture(&art(p.kind.art_file()), p.size, v).unwrap()));
    }
    r
}
fn render(ed: &MapEditor, wide: bool) -> Vec<u8> {
    let mut dev = device(wide);
    let mut r = renderer(&mut dev, ed, wide);
    r.draw(&mut dev, ed);
    dev.rgb_bytes()
}
fn px(img: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * 640 + x) * 3) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

#[test]
fn m86_popup_artwork_is_drawn_1_to_1_with_its_own_done_button_not_a_second_one() {
    let mut ed = editor(false);
    for k in CLASSIC_POPUPS {
        ed.open_popup_kind(k);
        ed.modal = Modal::Nunchuk(PopFocus::Field(0));
        let img = render(&ed, false);
        let (p, v) = (ed.popup.clone().unwrap(), ed.popup_view.unwrap());
        let bmp = ruffle_render::utils::decode_define_bits_jpeg(&art(k.art_file()), None).unwrap();
        let d = bmp.data();
        // Inside the Done button (and a label row), every opaque artwork pixel is on screen unchanged: no SWFii
        // capsule or text over it.
        let mut checked = 0;
        for r in [p.done, Rect::new(10.0, p.rows[0].field.rect.y, 100.0, 12.0)] {
            for y in r.y as u32 + 2..(r.bottom() as u32).saturating_sub(2) {
                for x in r.x as u32 + 2..(r.right() as u32).saturating_sub(2) {
                    let i = ((y * 400 + x) * 4) as usize;
                    // (The shoulder artwork's panel is 251..254 alpha, i.e. almost opaque: 1-2 % of the dimmed
                    // screen shows through, as the artwork intends.)
                    if d[i + 3] >= 251 {
                        let s = px(&img, (v.ox + x as f32) as u32, (v.oy + y as f32) as u32);
                        let a = [d[i], d[i + 1], d[i + 2]];
                        assert!(s.iter().zip(a).all(|(p, q)| (*p as i32 - q as i32).abs() <= 4), "{k:?} ({x},{y}) {s:?} vs {a:?}");
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 1000, "{k:?} {checked}");
        // Focus on Done adds only the glow around it.
        ed.modal = Modal::Nunchuk(PopFocus::Done);
        let lit = render(&ed, false);
        let dr = v.rect(p.done);
        let c = center(dr);
        assert_eq!(px(&lit, c.0 as u32, c.1 as u32), px(&img, c.0 as u32, c.1 as u32), "Done's middle unchanged under the glow");
        assert_ne!(px(&lit, dr.x as u32 + 2, c.1 as u32), px(&img, dr.x as u32 + 2, c.1 as u32), "the glow shows at the edge");
        ed.close_popup();
    }
}

#[test]
fn m86_main_screen_draws_buttons_values_and_dimmed_popup() {
    let mut ed = editor(false);
    let base = render(&ed, false);
    let art_px = |x: u32, y: u32| wiiflash_gx::texels::tiled_texel(bg(false).data.as_slice(), 640, x, y);
    // The pop-up buttons are drawn by SWFii (not in the artwork).
    for r in &ed.layout.popup_buttons {
        let c = center(*r);
        let a = art_px(c.0 as u32, (r.y + 4.0) as u32);
        assert_ne!(px(&base, c.0 as u32, (r.y + 4.0) as u32), [a[0], a[1], a[2]]);
    }
    // A callout's text is drawn (dark ink inside the D-pad Up box) and changes with its mapping at once.
    let bx = ed.callout_rect(row_of("dpad_up")).unwrap();
    let ink = |img: &[u8]| (bx.y as u32..bx.bottom() as u32).flat_map(|y| (bx.x as u32..bx.right() as u32).map(move |x| (x, y))).filter(|&(x, y)| px(img, x, y)[0] < 120).count();
    let n0 = ink(&base);
    assert!(n0 > 5);
    ed.set_binding(row_of("dpad_up"), K(44));
    let changed = render(&ed, false);
    assert_ne!(ink(&changed), 0);
    assert_ne!(
        (bx.y as u32..bx.bottom() as u32).flat_map(|y| (bx.x as u32..bx.right() as u32).map(move |x| (x, y))).map(|(x, y)| px(&base, x, y)).collect::<Vec<_>>(),
        (bx.y as u32..bx.bottom() as u32).flat_map(|y| (bx.x as u32..bx.right() as u32).map(move |x| (x, y))).map(|(x, y)| px(&changed, x, y)).collect::<Vec<_>>()
    );
    // With a pop-up open the main screen is dimmed (darker) outside the pop-up.
    ed.open_popup_kind(PopKind::Shoulder);
    let dim = render(&ed, false);
    let (a, b) = (px(&base, 560, 300), px(&dim, 560, 300));
    assert!(b.iter().zip(a).all(|(d, s)| *d < s || s < 10), "{a:?} -> {b:?}");
}

// ------------------------------------------------------------------ cost
struct Counting {
    inner: SoftDevice,
    draws: u32,
    verts: u32,
    flushes: u32,
}
impl GxDevice for Counting {
    fn dims(&self) -> (u32, u32) {
        self.inner.dims()
    }
    fn pixel_scale_x(&self) -> f32 {
        self.inner.pixel_scale_x()
    }
    fn flush(&mut self, buf: &wiiflash_gx::device::AlignedBuf) {
        self.flushes += 1;
        self.inner.flush(buf)
    }
    fn begin_frame(&mut self, clear: [u8; 4]) {
        self.inner.begin_frame(clear)
    }
    fn draw(&mut self, p: &DrawParams, v: Verts<'_>) {
        assert_eq!(wiiflash_gx::device::reject_reason(p, &v), None, "a draw the Wii would reject");
        self.draws += 1;
        self.verts += match v {
            Verts::Direct(q) => q.len() as u32,
            Verts::Indexed { idx, .. } => idx.len() as u32,
        };
        self.inner.draw(p, v)
    }
    fn end_frame(&mut self) {
        self.inner.end_frame()
    }
}

#[test]
fn m86_cost_per_frame_and_memory() {
    for wide in [false, true] {
        let mut ed = editor(wide);
        customise(&mut ed);
        let mut dev = Counting { inner: device(wide), draws: 0, verts: 0, flushes: 0 };
        let mut r = renderer(&mut dev, &ed, wide);
        let cost = |ed: &MapEditor, r: &mut MapRenderer, dev: &mut Counting| {
            r.draw(dev, ed);
            r.draw(dev, ed);
            let (d0, v0, f0) = (dev.draws, dev.verts, dev.flushes);
            r.draw(dev, ed);
            (dev.draws - d0, dev.verts - v0, dev.flushes - f0)
        };
        let main = cost(&ed, &mut r, &mut dev);
        ed.open_popup_kind(PopKind::Analog);
        let analog = cost(&ed, &mut r, &mut dev);
        ed.open_popup_kind(PopKind::Shoulder);
        let shoulder = cost(&ed, &mut r, &mut dev);
        println!("m86 cost {}: main {main:?} analog {analog:?} shoulder {shoulder:?} (draws, vertices, uploads); textures {} KiB", if wide { "16:9" } else { "4:3" }, r.bytes() / 1024);
        for c in [main, analog, shoulder] {
            assert_eq!(c.2, 0, "no texture made or uploaded per frame");
            assert!(c.0 <= 80 && c.1 <= 8000, "{c:?}");
        }
        // Two 400 x 330 RGBA pop-up textures (1:1) besides the background.
        assert!(r.bytes() < 6 << 20, "{}", r.bytes());
    }
}

// ------------------------------------------------------------------ previews (out/m86-shots)
fn save_png(name: &str, rgb: &[u8], w: u32, h: u32) {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m86-suite"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(dir.join(name)).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgb).unwrap();
}
/// 16:9 as the TV shows it: the 640-column EFB stretched back to 854 (linear, like the analogue scaling).
fn tv(efb: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 854 * 480 * 3];
    for y in 0..480usize {
        for x in 0..854usize {
            let s = ((x as f32 + 0.5) * WIDE_SCALE - 0.5).clamp(0.0, 639.0);
            let (i, a) = (s.floor() as usize, s - s.floor());
            let j = (i + 1).min(639);
            for c in 0..3 {
                let v = efb[(y * 640 + i) * 3 + c] as f32 * (1.0 - a) + efb[(y * 640 + j) * 3 + c] as f32 * a;
                out[(y * 854 + x) * 3 + c] = v.round() as u8;
            }
        }
    }
    out
}
fn shot(name: &str, ed: &MapEditor) {
    let wide = ed.layout.canvas == WIDE;
    let img = render(ed, wide);
    let name = format!("cc_{}_{name}.png", if wide { "16x9" } else { "4x3" });
    if wide {
        save_png(&name.replace(".png", "_efb640.png"), &img, 640, 480);
        save_png(&name, &tv(&img), 854, 480);
    } else {
        save_png(&name, &img, 640, 480);
    }
}

#[test]
fn m86_runtime_previews() {
    for wide in [false, true] {
        let dx = if wide { 107.0 } else { 0.0 };
        let mut ed = editor(wide);
        shot("main_default", &ed);
        let c0 = center(ed.layout.popup_buttons[0]);
        point(&mut ed, c0);
        shot("main_hover_analog_button", &ed);
        let c0 = center(ed.layout.rows[row_of("x")].right);
        point(&mut ed, c0);
        shot("main_hover_x_right_arrow", &ed);
        frame(&mut ed, 0, 0, Some((330.0 + dx, 395.0)));
        shot("main_pointer_over_empty_space", &ed);
        let mut c = editor(wide);
        customise(&mut c);
        shot("main_customised", &c);
        press(&mut c, bit::DOWN);
        shot("main_dpad_focus_field", &c);
        for _ in 0..11 {
            press(&mut c, bit::DOWN);
        }
        press(&mut c, bit::RIGHT);
        shot("main_dpad_focus_shoulder_button", &c);
        let mut a = editor(wide);
        open(&mut a, 0);
        shot("analog_popup_default", &a);
        open_and(&mut c, 0);
        shot("analog_popup_customised", &c);
        let rr = center(pop_rect(&c, pop(PopKind::Analog).rows[5].right));
        point(&mut c, rr);
        shot("analog_popup_hover_arrow", &c);
        c.modal = Modal::Nunchuk(PopFocus::Done);
        c.nav = Nav::Directional;
        shot("analog_popup_focus_done", &c);
        c.close_popup();
        open_and(&mut c, 1);
        shot("shoulder_popup_customised", &c);
        let mut s = editor(wide);
        open(&mut s, 1);
        shot("shoulder_popup_default", &s);
        let r = center(pop_rect(&s, pop(PopKind::Shoulder).rows[2].select));
        point(&mut s, r);
        shot("shoulder_popup_hover_zl", &s);
        let mut l = editor(wide);
        open(&mut l, 0);
        l.open_list_in(4, true);
        shot("analog_list_pointer_option", &l);
        let mut u = editor(wide);
        customise(&mut u);
        u.back();
        shot("unsaved_question", &u);
        let mut z = editor(wide);
        customise(&mut z);
        z.reset();
        shot("reset_note", &z);
    }
}
/// Open pop-up `i` with the D-pad (focus on its button, A), keeping the editor's values.
fn open_and(ed: &mut MapEditor, i: usize) {
    ed.modal = Modal::None;
    ed.nav = Nav::Directional;
    ed.focus = Focus::PopButton(i);
    frame(ed, 0, 0, None);
    press(ed, bit::A);
    assert!(matches!(ed.modal, Modal::Nunchuk(_)));
}
