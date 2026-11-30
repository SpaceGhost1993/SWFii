//! Mission 87 tests: the GameCube Controller mapping screen (main layout, the reused Analog Mapping pop-up with the
//! C-Stick as the right stick, the GameCube Shoulder Mapping pop-up), physical inputs, defaults, modal / pointer
//! behaviour, Save / Reset / Back, per-game persistence, 4:3 and 16:9 (pillarboxed) presentation, rendering, cost and
//! the runtime previews in out/m87-shots. PC only: SoftDevice renders of the real MapRenderer path; 16:9 uses the
//! Wii's EFB model (640 EFB columns for 854 logical ones). Not photos of a Wii.
use super::*;
use crate::gamepad::{self, Profile, STICK_CUSTOM};
use crate::menu::{apply_choice, profile_path, Choice, Present};
use wiiflash_gx::soft::SoftDevice;

const ART_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), r"\assets\mapping\art");  // SWFii repo: the owner artwork
const PROJECTS: &str = r"E:\SWFii_Coordinate_Editor\projects";
const WIDE_SCALE: f32 = 640.0 / 854.0;
const K: fn(u8) -> Binding = Binding::key;
const GC: MapKind = MapKind::GameCube;

fn art(name: &str) -> Vec<u8> {
    std::fs::read(format!(r"{ART_DIR}\{name}")).unwrap()
}
/// The GameCube Controller profile as the menu makes it (port `port` connected).
fn gc_on(port: u8) -> Profile {
    let mut g = [false; 4];
    g[port as usize - 1] = true;
    let mut p = Profile::default();
    apply_choice(&mut p, Choice::GameCube, &Present { remote: true, gamecube: g, ..Present::default() }, false, true);
    p
}
fn gc() -> Profile {
    gc_on(1)
}
fn layout() -> MapLayout {
    parse_layout(embedded_layout(&map_assets(GC, false)), GC).unwrap()
}
fn pop(kind: PopKind) -> PopupLayout {
    parse_popup_layout_for(kind.embedded_layout(), kind).unwrap()
}
fn bg() -> TexImage {
    let a = map_assets(GC, false);
    background_for(&art(a.background), a.canvas).unwrap()
}
/// As on the Wii (controls_menu::run_mapping_screen with MapKind::GameCube): the kind's pop-ups attached.
fn editor_with(current: Profile, defaults: Profile) -> MapEditor {
    let mut ed = MapEditor::new(layout(), current, defaults, HighlightColor::Red, "g");
    for k in GC.popups() {
        ed = ed.with_popup(pop(*k));
    }
    ed.measure_callouts(&bg());
    ed
}
fn editor() -> MapEditor {
    editor_with(gc(), gc())
}
fn row_of(id: &str) -> usize {
    GC_ROW_IDS.iter().position(|r| *r == id).unwrap()
}
fn center(r: Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}
fn frame(ed: &mut MapEditor, down: u32, held: u32, p: Option<(f32, f32)>) -> MapAction {
    ed.update(&MapInput { down, held, pointer: p })
}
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
    assert_eq!(ed.pop_kind(), GC_POPUPS[i]);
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
fn m87_gc_main_layout_has_exactly_its_41_elements() {
    let want = expected_ids_for(GC);
    assert_eq!(want.len(), 41);
    let l = layout();
    assert_eq!((l.canvas, l.background_file.as_str(), l.kind, l.ids.len()), ((640, 480), "SWFii_4x3_Button_mapping_GC_Controller.png", GC, 41));
    for (id, _) in &want {
        assert!(l.ids.contains(id), "{id}");
    }
    // Nine rows in the artwork's order; no callouts, no HOME row, no Nunchuk button; the two pop-up buttons.
    assert_eq!(l.rows.len(), 9);
    assert!(l.rows.iter().all(|r| r.callout.is_none()));
    assert!(l.nunchuk_callouts.is_empty());
    assert_eq!((l.popup_buttons.len(), l.nunchuk_button), (2, None));
    for id in ["mapping_dpad_up", "mapping_dpad_down", "mapping_dpad_left", "mapping_dpad_right", "mapping_start", "mapping_a", "mapping_b", "mapping_x", "mapping_y"] {
        assert!(l.ids.iter().any(|i| i == id), "{id}");
        let k = id.trim_start_matches("mapping_");
        for e in [format!("arrow_{k}_left"), format!("arrow_{k}_right"), format!("select_{k}")] {
            assert!(l.ids.contains(&e), "{e}");
        }
    }
    // The exact exported coordinates are used (examples from the JSON).
    assert_eq!(l.rows[row_of("start")].field.rect, Rect::new(519.0, 196.0, 58.0, 15.0));
    assert_eq!(l.rows[row_of("b")].field.rect, Rect::new(519.0, 245.5, 58.0, 15.0));
    assert_eq!(l.rows[row_of("y")].select, Rect::new(519.0, 295.0, 58.0, 16.0));
    assert_eq!(l.rows[row_of("dpad_left")].left, Rect::new(491.0, 146.5, 12.0, 12.0));
    assert_eq!(l.rows[row_of("dpad_down")].right, Rect::new(588.0, 121.5, 12.0, 12.0));
    assert_eq!(l.popup_buttons, vec![Rect::new(33.0, 335.0, 145.0, 36.0), Rect::new(190.0, 335.0, 145.0, 36.0)]);
    assert_eq!((l.back, l.reset, l.save), (Rect::new(63.0, 408.0, 168.0, 48.0), Rect::new(241.0, 408.0, 163.0, 49.0), Rect::new(413.0, 407.0, 163.0, 50.0)));
    // The built-in copies are the Coordinate Editor exports, byte for byte.
    for f in ["SWFii_4x3_Button_mapping_GC_Controller_layout.json", "Shoulder_Mapping_GC_400x330_layout.json"] {
        assert!(same_bytes(&manifest(&format!("assets/mapping/{f}")), &format!(r"{PROJECTS}\{f}")), "{f}");
    }
    // Strict: other screens' layouts and broken copies are refused, and the GameCube layout is no other screen's.
    let good = embedded_layout(&map_assets(GC, false));
    assert!(parse_layout(embedded_layout(&map_assets(MapKind::Classic, false)), GC).is_err());
    assert!(parse_layout(good, MapKind::Classic).is_err());
    assert!(parse_layout(good, MapKind::Vertical).is_err());
    assert!(parse_layout(&good.replace("\"mapping_start\"", "\"mapping_plus\""), GC).is_err());
    assert!(parse_layout(&good.replace("\"button_shoulder_mapping\"", "\"button_analog_mapping\""), GC).is_err());
    // One design: the 4:3 one, also on a 16:9 Wii (pillarboxed); no widescreen file is looked for.
    assert_eq!(asset_candidates(GC, true), vec![map_assets(GC, false)]);
    assert_eq!(asset_candidates(GC, false), vec![map_assets(GC, false)]);
    assert_eq!(map_assets(GC, true).canvas, CANVAS);
}

#[test]
fn m87_gc_shoulder_popup_has_exactly_its_13_elements_at_the_exported_positions() {
    let s = pop(PopKind::ShoulderGc);
    assert_eq!((s.ids.len(), s.rows.len(), s.size, s.background_file.as_str(), s.kind), (13, 3, (400, 330), "Shoulder_Mapping_GC_400x330.png", PopKind::ShoulderGc));
    for id in ["mapping_shoulder_l", "mapping_shoulder_r", "mapping_shoulder_z", "arrow_shoulder_l_left", "arrow_shoulder_l_right", "arrow_shoulder_r_left", "arrow_shoulder_r_right", "arrow_shoulder_z_left", "arrow_shoulder_z_right", "select_shoulder_l", "select_shoulder_r", "select_shoulder_z", "button_shoulder_done"] {
        assert!(s.ids.iter().any(|i| i == id), "{id}");
    }
    assert_eq!(s.done, Rect::new(116.0, 210.0, 162.0, 32.0));
    assert_eq!((s.rows[0].field.rect, s.rows[1].field.rect, s.rows[2].field.rect), (Rect::new(254.0, 87.0, 86.0, 16.0), Rect::new(254.0, 117.5, 86.0, 16.0), Rect::new(254.0, 149.0, 86.0, 16.0)));
    assert_eq!((s.rows[0].left, s.rows[1].left, s.rows[2].left), (Rect::new(228.0, 88.0, 14.0, 14.0), Rect::new(228.0, 118.5, 14.0, 14.0), Rect::new(228.0, 149.5, 14.0, 14.0)));
    assert_eq!((s.rows[0].right, s.rows[1].right, s.rows[2].right), (Rect::new(351.0, 88.5, 14.0, 14.0), Rect::new(351.0, 119.0, 14.0, 14.0), Rect::new(351.0, 149.5, 14.0, 14.0)));
    assert_eq!((s.rows[0].select, s.rows[1].select, s.rows[2].select), (Rect::new(254.0, 87.0, 86.0, 16.0), Rect::new(254.0, 118.0, 86.0, 15.0), Rect::new(254.0, 149.0, 86.0, 16.0)));
    // Not the Wii Pro Controller's four-button layout, in either direction.
    assert!(parse_popup_layout_for(PopKind::Shoulder.embedded_layout(), PopKind::ShoulderGc).is_err());
    assert!(parse_popup_layout_for(PopKind::ShoulderGc.embedded_layout(), PopKind::Shoulder).is_err());
    assert!(parse_popup_layout_for(&PopKind::ShoulderGc.embedded_layout().replace("\"select_shoulder_z\"", "\"select_shoulder_zl\""), PopKind::ShoulderGc).is_err());
    assert_eq!(GC.popups(), [PopKind::Analog, PopKind::ShoulderGc]);
    assert_eq!((PopKind::ShoulderGc.title(), PopKind::ShoulderGc.done_id(), PopKind::ShoulderGc.done_in_art()), ("Shoulder Mapping", "button_shoulder_done", true));
    // The reused Analog Mapping pop-up is the Wii Pro Controller's, unchanged (same files, same 33 elements).
    let a = pop(PopKind::Analog);
    assert_eq!((a.ids.len(), a.background_file.as_str()), (33, "analog mapping.png"));
}

// ------------------------------------------------------------------ physical inputs and defaults
#[test]
fn m87_rows_and_popups_edit_the_real_physical_gamecube_inputs() {
    // D-pad natural, Start 4, A 0, B 1, X 2, Y 3 (host.c PAD masks; Start + Z is the SWFii menu chord, not a row).
    assert_eq!(GC.row_buttons(), [Some(10), Some(11), Some(12), Some(13), Some(4), Some(0), Some(1), Some(2), Some(3)]);
    assert_eq!(gamepad::BUTTONS[10..14], ["Up", "Down", "Left", "Right"]);
    for (i, b) in GC.row_buttons().iter().enumerate() {
        let mut ed = editor();
        let b = b.unwrap();
        ed.set_binding(i, K(30));
        assert_eq!(ed.edit.map[b], K(30), "row {}", GC_ROW_IDS[i]);
        assert_eq!(ed.edit.map.iter().filter(|x| **x == K(30)).count(), 1);
        assert_eq!(ed.slots[i], Slot::Button(b));
    }
    assert!(!ed_slots_contain_home(&editor()), "no reserved row on the GameCube screen");
    // L trigger -> BUTTONS 6, R trigger -> 7, Z -> 8 through the GameCube Shoulder Mapping pop-up's arrows.
    for (i, bitno) in [6usize, 7, 8].into_iter().enumerate() {
        let mut ed = editor();
        open(&mut ed, 1);
        let r = pop(PopKind::ShoulderGc).rows[i];
        let c = center(pop_rect(&ed, r.right));
        point(&mut ed, c);
        press_a_at(&mut ed, Some(c));
        assert_ne!(ed.edit.map[bitno], NONE, "{}", SHOULDER_GC_IDS[i]);
        assert_eq!(ed.edit.map.iter().enumerate().filter(|(k, b)| *k != bitno && **b != gc().map[*k]).count(), 0, "only {}", SHOULDER_GC_IDS[i]);
        assert_eq!(ed.pop_value(i), Value::Bind(ed.edit.map[bitno]));
    }
    // Analog Mapping: rows 0..3 = stick 0 (Control Stick: host.c stickX / stickY = axes 0, 1), rows 4..7 = stick 1
    // (C-Stick: substickX / substickY = axes 2, 3). No ninth "right analog stick" exists anywhere.
    assert_eq!(PopKind::Analog.slots(), ANALOG_SLOTS);
    for i in 0..8 {
        let mut ed = editor();
        open(&mut ed, 0);
        ed.set_slot(ANALOG_SLOTS[i], K(4));
        let (l, r) = (ed.edit.stick_bindings_of(0), ed.edit.stick_bindings_of(1));
        if i < 4 {
            assert_eq!(l.unwrap()[i], K(4), "Control Stick row {i}");
            assert_eq!(r, Some([NONE; 4]), "C-Stick untouched");
        } else {
            assert_eq!(r.unwrap()[i - 4], K(4), "C-Stick row {i}");
            assert_eq!(l, None, "the Control Stick stays the pointer");
        }
    }
}
fn ed_slots_contain_home(ed: &MapEditor) -> bool {
    ed.slots.contains(&Slot::Home)
}

#[test]
fn m87_defaults_are_the_real_gamecube_profile_never_the_editor_text() {
    let p = gc();
    assert_eq!((p.device, p.layout, p.sticks, p.preset), (1, Choice::GameCube.layout(), [3, 0], 0));
    assert_eq!(Choice::GameCube.layout(), 6);
    for port in 1..=4u8 {
        assert_eq!(gc_on(port).device, port, "the connected port is the device");
    }
    let ed = editor();
    let field = |id: &str| ed.field_text(row_of(id));
    assert_eq!([field("dpad_up"), field("dpad_down"), field("dpad_left"), field("dpad_right")], ["Up", "Down", "Left", "Right"]);
    assert_eq!(field("start"), "Enter");
    assert_eq!(field("a"), "Mouse Left Click");
    assert_eq!(field("b"), "Mouse Right Click");
    assert_eq!([field("x"), field("y")], ["None", "None"]);
    // Shown on the screen exactly as drawn.
    assert_eq!(field_display(&ed, row_of("start")), "Enter");
    // Shoulders: none; Control Stick: the pointer; C-Stick: off.
    assert_eq!((ed.edit.map[6], ed.edit.map[7], ed.edit.map[8]), (NONE, NONE, NONE));
    let mut ed = ed;
    open(&mut ed, 0);
    assert_eq!((0..4).map(|i| ed.pop_value(i)).collect::<Vec<_>>(), vec![Value::Pointer; 4]);
    assert_eq!((4..8).map(|i| ed.pop_value(i)).collect::<Vec<_>>(), vec![Value::Bind(NONE); 4]);
    assert_eq!(popup_field_display(&ed, 0).as_deref(), Some("Pointer"));
    ed.close_popup();
    open(&mut ed, 1);
    assert_eq!((0..3).map(|i| popup_field_display(&ed, i).unwrap()).collect::<Vec<_>>(), ["None", "None", "None"]);
}

#[test]
fn m87_c_stick_and_control_stick_are_independent_with_pointer_available() {
    let mut ed = editor();
    open(&mut ed, 0);
    // C-Stick Up: one step right from None (the arrows' cycle) -> the first quick input; Control Stick stays Pointer.
    let c = center(pop_rect(&ed, pop(PopKind::Analog).rows[4].right));
    point(&mut ed, c);
    press_a_at(&mut ed, Some(c));
    assert_eq!(ed.edit.sticks, [3, STICK_CUSTOM]);
    assert_eq!(ed.edit.rstick_map[0], K(82));
    assert_eq!(ed.edit.stick_bindings_of(0), None);
    // Pointer is offered for the C-Stick too (whole stick), and in the full list.
    let c = center(pop_rect(&ed, pop(PopKind::Analog).rows[5].left));
    point(&mut ed, c);
    press_a_at(&mut ed, Some(c));
    assert_eq!(ed.edit.sticks[1], 3);
    ed.open_list_in(6, true);
    let Modal::List(m) = ed.modal.clone() else { panic!() };
    assert!(m.pointer && m.in_items && m.cat == 0);
    assert_eq!(list_items(0, true)[m.item], POINTER_ITEM);
    // Pointer never offered for buttons (main rows or shoulders).
    assert!(!ed.pointer_ok(Slot::Button(6)) && !ed.pointer_ok(Slot::Button(4)));
    assert!(ed.pointer_ok(Slot::Stick(0)) && ed.pointer_ok(Slot::Stick(7)));
}

// ------------------------------------------------------------------ modal, pointer, navigation
#[test]
fn m87_popups_are_modal_and_one_press_never_acts_twice() {
    for i in 0..2 {
        let mut ed = editor();
        let before = ed.edit.clone();
        let p = pop(GC_POPUPS[i]);
        let v = PopupView::for_popup(ed.layout.canvas, &p);
        let btn = center(ed.layout.popup_buttons[i]);
        point(&mut ed, btn);
        frame(&mut ed, bit::A, bit::A, Some(btn));
        assert!(matches!(ed.modal, Modal::Nunchuk(_)));
        assert_eq!(ed.pop_kind(), GC_POPUPS[i]);
        let arrow = center(v.rect(p.rows[0].right));
        for _ in 0..30 {
            frame(&mut ed, 0, bit::A, Some(arrow));
        }
        assert_eq!(ed.edit, before, "held opening A never edits the pop-up");
        for target in [center(ed.layout.back), center(ed.layout.save), center(ed.layout.rows[0].select), center(ed.layout.popup_buttons[1 - i])] {
            let h = ed.hit_at(Some(target));
            assert!(matches!(h, Hit::None | Hit::PopArrow(..) | Hit::PopSelect(_) | Hit::PopDone), "{h:?}");
            assert!(ed.main_highlight().is_none());
        }
        frame(&mut ed, 0, 0, Some(arrow));
        for empty in [(v.ox + 10.0, v.oy + 2.0), (2.0, 2.0)] {
            frame(&mut ed, 0, 0, Some(empty));
            assert_eq!(press_a_at(&mut ed, Some(empty)), MapAction::None);
            assert!(matches!(ed.modal, Modal::Nunchuk(_)));
        }
        // An edit, then Done (the artwork's button): closed, the edit kept, focus back on this pop-up's button.
        press_a_at(&mut ed, Some(arrow));
        assert_ne!(ed.edit, before);
        let kept = ed.edit.clone();
        let done = center(v.rect(p.done));
        point(&mut ed, done);
        press_a_at(&mut ed, Some(done));
        assert_eq!(ed.modal, Modal::None);
        assert_eq!(ed.focus, Focus::PopButton(i));
        assert_eq!(ed.edit, kept, "Done keeps the changes");
        assert!(ed.changed(), "kept as unsaved until Save");
        // B closes too; HOME (Start + Z on a GameCube pad) only closes the pop-up.
        open(&mut ed, i);
        press(&mut ed, bit::B);
        assert_eq!(ed.modal, Modal::None);
        open(&mut ed, i);
        assert_eq!(press(&mut ed, bit::HOME), MapAction::Redraw);
        assert_eq!(ed.modal, Modal::None);
        assert_eq!(ed.edit, kept);
    }
}

#[test]
fn m87_pointer_hover_is_transient_and_hits_every_control() {
    let mut ed = editor();
    // Every row's three controls and every button are hit where the layout says.
    for (i, r) in ed.layout.rows.clone().iter().enumerate() {
        assert_eq!(ed.hit_at(Some(center(r.select))), Hit::Select(i));
        assert_eq!(ed.hit_at(Some(center(r.left))), Hit::Arrow(i, false));
        assert_eq!(ed.hit_at(Some(center(r.right))), Hit::Arrow(i, true));
    }
    assert_eq!(ed.hit_at(Some(center(ed.layout.popup_buttons[0]))), Hit::PopButton(0));
    assert_eq!(ed.hit_at(Some(center(ed.layout.popup_buttons[1]))), Hit::PopButton(1));
    assert_eq!((ed.hit_at(Some(center(ed.layout.back))), ed.hit_at(Some(center(ed.layout.reset))), ed.hit_at(Some(center(ed.layout.save)))), (Hit::Back, Hit::Reset, Hit::Save));
    // The controller picture and the labels around it are not controls.
    for p in [(150.0, 220.0), (60.0, 170.0), (300.0, 250.0)] {
        assert_eq!(ed.hit_at(Some(p)), Hit::None, "{p:?}");
    }
    let c = center(ed.layout.rows[0].select);
    point(&mut ed, c);
    assert_eq!(ed.main_highlight(), Some(Focus::Field(0)));
    frame(&mut ed, 0, 0, Some((150.0, 220.0)));
    assert_eq!(ed.main_highlight(), None);
    let st = ed.edit.clone();
    assert_eq!(press_a_at(&mut ed, Some((150.0, 220.0))), MapAction::None);
    frame(&mut ed, 0, 0, None);
    assert_eq!(press_a_at(&mut ed, None), MapAction::None);
    assert_eq!((ed.edit.clone(), ed.modal.clone()), (st, Modal::None));
    // Inside the GameCube shoulder pop-up as well.
    open(&mut ed, 1);
    let r = pop_rect(&ed, pop(PopKind::ShoulderGc).rows[2].select);
    point(&mut ed, center(r));
    assert_eq!(ed.popup_highlight(), Some(PopFocus::Field(2)));
    frame(&mut ed, 0, 0, None);
    assert_eq!(ed.popup_highlight(), None);
    // No magnifier on this screen.
    ed.close_popup();
    point(&mut ed, (150.0, 220.0));
    assert!(ed.lens().is_none());
    assert!(illustration_panel(&ed.layout).is_none());
}

#[test]
fn m87_dpad_reaches_every_control_including_both_popup_buttons() {
    let mut ed = editor();
    assert_eq!(ed.focus, Focus::Field(0));
    for i in 1..9 {
        press(&mut ed, bit::DOWN);
        assert_eq!(ed.focus, Focus::Field(i));
    }
    press(&mut ed, bit::DOWN);
    assert_eq!(ed.focus, Focus::PopButton(0));
    press(&mut ed, bit::RIGHT);
    assert_eq!(ed.focus, Focus::PopButton(1));
    press(&mut ed, bit::RIGHT);
    assert_eq!(ed.focus, Focus::PopButton(0));
    press(&mut ed, bit::LEFT);
    assert_eq!(ed.focus, Focus::PopButton(1));
    press(&mut ed, bit::A);
    assert_eq!((ed.modal.clone(), ed.pop_kind()), (Modal::Nunchuk(PopFocus::Field(0)), PopKind::ShoulderGc));
    // Three rows, then Done; RIGHT changes the focused row (L trigger).
    press(&mut ed, bit::RIGHT);
    assert_eq!(ed.edit.map[6], quick_inputs()[1]);
    for _ in 0..3 {
        press(&mut ed, bit::DOWN);
    }
    assert_eq!(ed.modal, Modal::Nunchuk(PopFocus::Done));
    press(&mut ed, bit::DOWN);
    assert_eq!(ed.modal, Modal::Nunchuk(PopFocus::Field(0)), "wraps");
    press(&mut ed, bit::UP);
    press(&mut ed, bit::A);
    assert_eq!((ed.modal.clone(), ed.focus), (Modal::None, Focus::PopButton(1)));
    press(&mut ed, bit::DOWN);
    assert_eq!(ed.focus, Focus::Save);
    press(&mut ed, bit::LEFT);
    assert_eq!(ed.focus, Focus::Reset);
    press(&mut ed, bit::LEFT);
    assert_eq!(ed.focus, Focus::Back);
    press(&mut ed, bit::UP);
    assert_eq!(ed.focus, Focus::PopButton(0));
    press(&mut ed, bit::UP);
    assert_eq!(ed.focus, Focus::Field(8));
    // The Analog pop-up: eight rows then Done.
    ed.focus = Focus::PopButton(0);
    press(&mut ed, bit::A);
    assert_eq!(ed.pop_kind(), PopKind::Analog);
    for _ in 0..8 {
        press(&mut ed, bit::DOWN);
    }
    assert_eq!(ed.modal, Modal::Nunchuk(PopFocus::Done));
    press(&mut ed, bit::A);
    assert_eq!(ed.focus, Focus::PopButton(0));
    // Wrap from the first row upwards to the bottom buttons, and from them down to the first row.
    ed.focus = Focus::Field(0);
    press(&mut ed, bit::UP);
    assert_eq!(ed.focus, Focus::Save);
    press(&mut ed, bit::DOWN);
    assert_eq!(ed.focus, Focus::Field(0));
}

// ------------------------------------------------------------------ Done, Save, Reset, Back, persistence
fn customise(ed: &mut MapEditor) {
    ed.set_binding(row_of("dpad_up"), K(26));
    ed.set_binding(row_of("start"), K(44));
    ed.set_binding(row_of("x"), K(27));
    ed.set_binding(row_of("y"), MOUSE_RIGHT);
    open(ed, 1);
    for (i, k) in [15u8, 21, 29].into_iter().enumerate() {
        ed.set_slot(SHOULDER_GC_SLOTS[i], K(k));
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
fn m87_save_commits_both_popups_and_the_main_screen_per_game() {
    let mut ed = editor();
    customise(&mut ed);
    assert!(ed.changed());
    let c0 = center(ed.layout.save);
    point(&mut ed, c0);
    let MapAction::Save(saved) = press_a_at(&mut ed, Some(c0)) else { panic!("Save") };
    assert_eq!((saved.map[10], saved.map[4], saved.map[2], saved.map[3]), (K(26), K(44), K(27), MOUSE_RIGHT));
    assert_eq!((saved.map[6], saved.map[7], saved.map[8]), (K(15), K(21), K(29)));
    assert_eq!(saved.sticks, [1, STICK_CUSTOM], "Control Stick = arrow keys (classic mode), C-Stick custom");
    assert_eq!(saved.rstick_map, [K(12), K(14), K(13), K(15)]);
    assert_eq!((saved.device, saved.layout), (1, 6));
    // Per game, per controller: <game>.gamecube.txt beside the other controllers' files (existing format).
    let dir = std::env::temp_dir().join(format!("swfii-m87-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (game_a, game_b) = (dir.join("aaaa").to_string_lossy().to_string(), dir.join("bbbb").to_string_lossy().to_string());
    let path_a = profile_path(&game_a, Choice::GameCube);
    assert!(path_a.to_string_lossy().ends_with("aaaa.gamecube.txt"));
    // Another controller's file for the same game is there before and untouched after.
    let pro_path = profile_path(&game_a, Choice::ProController);
    let mut pro = Profile::default();
    apply_choice(&mut pro, Choice::ProController, &Present { classic: true, ..Present::default() }, false, true);
    pro.map[0] = K(9);
    gamepad::save_profile(&pro_path, &pro).unwrap();
    let pro_bytes = std::fs::read(&pro_path).unwrap();
    gamepad::save_profile(&path_a, &saved).unwrap();
    assert_eq!(std::fs::read(&pro_path).unwrap(), pro_bytes, "the Wii Pro Controller profile is not overwritten");
    assert_eq!(gamepad::load_profile(&path_a).unwrap(), saved, "returning to the game restores its mappings");
    // Another game has no GameCube profile: it gets the defaults, not game A's mappings.
    assert!(gamepad::load_profile(&profile_path(&game_b, Choice::GameCube)).is_none());
    let (b, src) = crate::menu::resolve_launch_profile(Choice::GameCube, &Present { gamecube: [true, false, false, false], ..Present::default() }, None, None, &gc(), false);
    assert_eq!((b.map, b.sticks, src), (gc().map, gc().sticks, crate::menu::ProfileSource::Defaults));
    // Game A launches with its saved profile (and keeps it on another port).
    let (a, src) = crate::menu::resolve_launch_profile(Choice::GameCube, &Present { gamecube: [false, false, true, false], ..Present::default() }, gamepad::load_profile(&path_a), None, &gc(), false);
    assert_eq!((a.map, a.sticks, a.rstick_map, a.device, src), (saved.map, saved.sticks, saved.rstick_map, 3, crate::menu::ProfileSource::Saved));
    // Reopened: everything shows again, nothing counts as changed.
    let mut ed2 = editor_with(gamepad::load_profile(&path_a).unwrap(), gc());
    assert!(!ed2.changed());
    assert_eq!(ed2.field_text(row_of("dpad_up")), "W");
    open(&mut ed2, 1);
    assert_eq!(popup_field_display(&ed2, 2).as_deref(), Some("Z"));
    for p in [path_a.clone(), path_a.with_extension("bak"), pro_path.clone(), pro_path.with_extension("bak")] {
        let _ = std::fs::remove_file(p);
    }
    let _ = std::fs::remove_dir(dir);
}

#[test]
fn m87_reset_restores_every_gamecube_default_including_sticks_and_triggers() {
    let mut ed = editor();
    customise(&mut ed);
    let c0 = center(ed.layout.reset);
    point(&mut ed, c0);
    press_a_at(&mut ed, Some(c0));
    let d = gc();
    assert_eq!((ed.edit.map, ed.edit.sticks, ed.edit.stick_map, ed.edit.rstick_map), (d.map, d.sticks, d.stick_map, d.rstick_map));
    assert!(!ed.changed());
    assert!(ed.note.as_deref().unwrap().contains("restored"));
    // The note sits in the empty top of the illustration panel (not over the controller picture or the buttons).
    let t = toast_rect(&ed.layout);
    assert!(t.bottom() <= 160.0 && t.y >= 95.0 && t.x >= 20.0 && t.right() <= 345.0, "{t:?}");
    // Reset only touches the working copy: the controller (port) is kept.
    let mut on3 = editor_with(gc_on(3), gc_on(3));
    customise(&mut on3);
    on3.reset();
    assert_eq!((on3.edit.device, on3.edit.layout), (3, 6));
}

#[test]
fn m87_back_asks_before_dropping_changes_and_leaves_directly_without_them() {
    let mut ed = editor();
    assert_eq!(press(&mut ed, bit::B), MapAction::Exit);
    let mut ed = editor();
    customise(&mut ed);
    assert_eq!(press(&mut ed, bit::B), MapAction::Redraw);
    assert_eq!(ed.modal, Modal::Unsaved(2));
    let d = center(unsaved_rect(1));
    point(&mut ed, d);
    assert_eq!(press_a_at(&mut ed, Some(d)), MapAction::Exit);
    assert_eq!(ed.edit, ed.baseline);
    // Continue Editing keeps the edits; Save from the question saves the complete profile.
    let mut ed = editor();
    customise(&mut ed);
    ed.back();
    ed.nav = Nav::Directional;
    frame(&mut ed, 0, 0, None);
    assert_eq!(press(&mut ed, bit::A), MapAction::Redraw);
    assert!(ed.changed() && ed.modal == Modal::None);
    ed.back();
    ed.modal = Modal::Unsaved(0);
    let MapAction::Save(s) = press(&mut ed, bit::A) else { panic!() };
    assert_eq!(s.rstick_map, [K(12), K(14), K(13), K(15)]);
}

#[test]
fn m87_older_gamecube_profiles_open_unchanged_and_save_byte_identically() {
    // A gamecube profile as M79..M86 wrote it from the text list (preset 4, classic stick modes, L / Z mapped).
    let mut old = gc_on(2);
    old.preset = 4;
    old.sticks = [2, 1];
    old.map[6] = K(15);
    old.map[8] = K(29);
    let bytes = old.encode();
    assert!(!bytes.lines().any(|l| l.starts_with('a')));
    let loaded = Profile::decode(&bytes).unwrap();
    let mut ed = editor_with(loaded, gc_on(2));
    assert!(!ed.changed());
    let c0 = center(ed.layout.save);
    point(&mut ed, c0);
    let MapAction::Save(saved) = press_a_at(&mut ed, Some(c0)) else { panic!() };
    assert_eq!(saved.encode(), bytes, "unchanged = the same bytes");
    // The default GameCube profile has no a-lines (as every earlier build wrote it).
    assert!(!gc().encode().lines().any(|l| l.starts_with('a')));
}

// ------------------------------------------------------------------ geometry: pop-ups, 4:3 and 16:9
#[test]
fn m87_popup_placement_comes_from_the_visible_artwork_and_matches_the_pro_screen() {
    let png = art(PopKind::ShoulderGc.art_file());
    let bmp = ruffle_render::utils::decode_define_bits_jpeg(&png, None).unwrap();
    let (w, h, d) = (bmp.width(), bmp.height(), bmp.data());
    assert_eq!((w, h), (400, 330));
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if d[((y * w + x) * 4 + 3) as usize] >= 32 {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
    }
    let vis = PopKind::ShoulderGc.visible().unwrap();
    assert_eq!((vis.x, vis.y, vis.right() - 1.0, vis.bottom() - 1.0), (x0 as f32, y0 as f32, x1 as f32, y1 as f32));
    let ed = editor();
    for (k, want) in [(PopKind::Analog, (121.0, 76.0)), (PopKind::ShoulderGc, (124.0, 97.0))] {
        let v = PopupView::for_popup(ed.layout.canvas, &pop(k));
        assert_eq!((v.s, v.ox, v.oy), (1.0, want.0, want.1), "{k:?}");
        let r = v.rect(k.visible().unwrap());
        assert!(((r.x + r.w / 2.0) - 320.0).abs() <= 0.5 && ((r.y + r.h / 2.0) - 240.0).abs() <= 0.5, "{k:?} centred");
        assert!(r.x >= 32.0 && r.right() <= 608.0 && r.y >= 24.0 && r.bottom() <= 456.0, "{k:?} safe area");
        // Every control of the pop-up is inside its visible panel.
        let p = pop(k);
        for c in p.rows.iter().flat_map(|r| [r.left, r.right, r.select, r.field.rect]).chain([p.done]) {
            let c = v.rect(c);
            assert!(c.x >= r.x && c.right() <= r.right() && c.y >= r.y && c.bottom() <= r.bottom(), "{k:?} {c:?}");
        }
    }
    // The GameCube shoulder pop-up sits exactly where the Pro Controller's does (same outline, same rule).
    assert_eq!(PopupView::for_popup((640, 480), &pop(PopKind::ShoulderGc)), PopupView::for_popup((640, 480), &pop(PopKind::Shoulder)));
}

fn device(wide: bool) -> SoftDevice {
    let mut d = SoftDevice::new(640, 480);
    if wide {
        d.x_scale = WIDE_SCALE;
    }
    d
}
fn renderer<D: GxDevice>(dev: &mut D, ed: &MapEditor) -> MapRenderer {
    let mut r = MapRenderer::with_canvas(dev, Some(bg()), map_assets(GC, false).canvas);
    for (p, v) in &ed.popups {
        r.set_popup_for(dev, p.kind, Some(popup_texture(&art(p.kind.art_file()), p.size, v).unwrap()));
    }
    r
}
fn render(ed: &MapEditor, wide: bool) -> Vec<u8> {
    let mut dev = device(wide);
    let mut r = renderer(&mut dev, ed);
    r.draw(&mut dev, ed);
    dev.rgb_bytes()
}
fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * w + x) * 3) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

#[test]
fn m87_16x9_shows_the_4x3_design_pillarboxed_with_the_same_hitboxes() {
    // The established M81/M82 fallback presentation: the 640 x 480 design centred in the 854 x 480 logical screen,
    // scale 1 (never stretched), black bars.
    let ed = editor();
    let mut d = SoftDevice::new(854, 480);
    let mut r = renderer(&mut d, &ed);
    assert_eq!(r.view(), View { s: 1.0, ox: 107.0, oy: 0.0 });
    r.draw(&mut d, &ed);
    let wide = d.rgb_bytes();
    let narrow = render(&ed, false);
    let mut diff = 0;
    for y in 0..480 {
        for x in 0..640 {
            diff += (px(&wide, 854, x + 107, y) != px(&narrow, 640, x, y)) as usize;
        }
    }
    assert_eq!(diff, 0, "the 16:9 picture is the 4:3 picture moved by 107");
    for (x, y) in [(5u32, 240u32), (100, 10), (848, 470)] {
        assert_eq!(px(&wide, 854, x, y), [0, 0, 0], "bars");
    }
    // The pointer: screen -> design through the same view, so every hitbox lines up with the artwork.
    for (i, row) in ed.layout.rows.iter().enumerate() {
        let (cx, cy) = center(row.select);
        let (dx, dy) = r.view().to_design(cx + 107.0, cy);
        assert_eq!(ed.hit(dx, dy), Hit::Select(i));
    }
    // The pop-ups are placed on the design canvas: the same size and place relative to the artwork on both TVs.
    for k in GC_POPUPS {
        let v = PopupView::for_popup(ed.layout.canvas, &pop(k));
        assert_eq!(v.s, 1.0);
    }
    // On the Wii's EFB model (854 logical -> 640 EFB columns) the frame renders without a rejected draw (cost test)
    // and the bars stay black.
    let efb = render(&ed, true);
    assert_eq!(px(&efb, 640, 3, 240), [0, 0, 0]);
    assert_eq!(px(&efb, 640, 636, 240), [0, 0, 0]);
}

// ------------------------------------------------------------------ text and drawing
#[test]
fn m87_every_value_fits_its_field_and_the_buttons_match() {
    let mut ed = editor();
    let font = font_of(0);
    let check = |s: &str, fr: Rect, align: u8, what: &str| {
        let (x0, y0, x1, y1) = ink_bounds(font, s).unwrap_or((0, 0, 0, 0));
        let tw = font.width(s) as f32;
        let tx = match align {
            0 => fr.x,
            2 => fr.right() - tw,
            _ => fr.x + (fr.w - tw) / 2.0,
        }
        .round()
            - 1.0;
        let ty = (fr.y + (fr.h - font.height() as f32) / 2.0).round();
        assert!(tx + x0 as f32 >= fr.x - 1.0 && tx + x1 as f32 <= fr.right() + 1.0, "{what} {s} x in {fr:?}");
        assert!(ty + y0 as f32 >= fr.y - 1.0 && ty + y1 as f32 <= fr.bottom() + 1.0, "{what} {s} y in {fr:?}");
    };
    for i in 0..9 {
        let row = ed.layout.rows[i];
        for val in all_values().into_iter().filter(|v| *v != Value::Pointer) {
            let Value::Bind(b) = val else { continue };
            ed.set_binding(i, b);
            check(&field_display(&ed, i), row.field.rect, row.field.align, GC_ROW_IDS[i]);
        }
    }
    for k in GC_POPUPS {
        ed.open_popup_kind(k);
        let (p, v) = (ed.popup.clone().unwrap(), ed.popup_view.unwrap());
        for (i, row) in p.rows.iter().enumerate() {
            let fr = v.rect(row.field.rect);
            for val in all_values() {
                if val == Value::Pointer && !ed.pointer_ok(ed.pop_slots()[i]) {
                    continue;
                }
                let s = fit_names(font_of(popup_value_font_for(k, fr)), &value_names(val), (fr.w as u32).saturating_sub(8));
                check(&s, fr, row.field.align, &format!("{k:?}"));
            }
        }
        ed.close_popup();
    }
    // Both pop-up buttons: the same labels and one bold font, inside the capsules.
    let bf = classic_button_font(&ed.layout);
    assert!(bf >= 6);
    for (r, t) in ed.layout.popup_buttons.iter().zip(CLASSIC_BUTTON_LABELS) {
        let (x, y) = button_label_pos(t, bf, *r);
        let (x0, y0, x1, y1) = ink_bounds(font_of(bf), t).unwrap();
        assert!(x + x0 as f32 >= r.x + 0.3 * r.h - 1.0 && x + x1 as f32 <= r.right() - 0.3 * r.h + 1.0, "{t}");
        assert!(y + y0 as f32 >= r.y && y + y1 as f32 <= r.bottom(), "{t}");
    }
    assert!(ed.layout.popup_buttons[0].right() <= ed.layout.popup_buttons[1].x);
}

#[test]
fn m87_main_screen_draws_only_values_and_the_two_buttons_over_the_artwork() {
    let mut ed = editor();
    ed.nav = Nav::Pointer; // nothing highlighted
    let img = render(&ed, false);
    let b = bg();
    let art_px = |x: u32, y: u32| {
        let t = wiiflash_gx::texels::tiled_texel(b.data.as_slice(), 640, x, y);
        [t[0], t[1], t[2]]
    };
    // The illustration (controller picture and its printed labels) is the artwork unchanged: no placeholder text,
    // no callouts, no duplicate labels. Only the two pop-up buttons are drawn there.
    let buttons = &ed.layout.popup_buttons;
    let mut same = 0;
    for y in 96..330u32 {
        for x in 22..344u32 {
            if buttons.iter().any(|r| r.inset(-6.0, -6.0).contains(x as f32, y as f32)) {
                continue;
            }
            assert_eq!(px(&img, 640, x, y), art_px(x, y), "({x},{y})");
            same += 1;
        }
    }
    assert!(same > 60000, "{same}");
    // The pop-up buttons are drawn by SWFii (not in the artwork) and the value fields carry text.
    for r in buttons {
        let c = center(*r);
        assert_ne!(px(&img, 640, c.0 as u32, (r.y + 4.0) as u32), art_px(c.0 as u32, (r.y + 4.0) as u32));
    }
    let fr = ed.layout.rows[row_of("start")].field.rect;
    let dark = (fr.y as u32..fr.bottom() as u32).flat_map(|y| (fr.x as u32..fr.right() as u32).map(move |x| (x, y))).filter(|&(x, y)| px(&img, 640, x, y)[0] < 100).count();
    assert!(dark > 10, "Enter drawn in the Start/Pause field ({dark})");
    // With a pop-up open, the screen behind is dimmed.
    ed.open_popup_kind(PopKind::ShoulderGc);
    let dim = render(&ed, false);
    let (a, b) = (px(&img, 640, 560, 380), px(&dim, 640, 560, 380));
    assert!(b.iter().zip(a).all(|(d, s)| *d < s || s < 10), "{a:?} -> {b:?}");
}

#[test]
fn m87_gc_shoulder_artwork_is_drawn_1_to_1_with_its_own_done_button() {
    let mut ed = editor();
    ed.open_popup_kind(PopKind::ShoulderGc);
    ed.modal = Modal::Nunchuk(PopFocus::Field(0));
    let img = render(&ed, false);
    let (p, v) = (ed.popup.clone().unwrap(), ed.popup_view.unwrap());
    let bmp = ruffle_render::utils::decode_define_bits_jpeg(&art(PopKind::ShoulderGc.art_file()), None).unwrap();
    let d = bmp.data();
    let mut checked = 0;
    // Inside Done, the "Shoulder Mapping" title and the row labels: the artwork unchanged (no second Done, no
    // SWFii-drawn duplicate labels).
    for r in [p.done, Rect::new(10.0, 42.0, 150.0, 18.0), Rect::new(14.0, p.rows[0].field.rect.y, 100.0, 14.0), Rect::new(14.0, p.rows[2].field.rect.y, 100.0, 14.0)] {
        for y in r.y as u32 + 2..(r.bottom() as u32).saturating_sub(2) {
            for x in r.x as u32 + 2..(r.right() as u32).saturating_sub(2) {
                let i = ((y * 400 + x) * 4) as usize;
                if d[i + 3] >= 251 {
                    let s = px(&img, 640, (v.ox + x as f32) as u32, (v.oy + y as f32) as u32);
                    let a = [d[i], d[i + 1], d[i + 2]];
                    assert!(s.iter().zip(a).all(|(p, q)| (*p as i32 - q as i32).abs() <= 4), "({x},{y}) {s:?} vs {a:?}");
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 1500, "{checked}");
    // The three values are drawn in their fields.
    for row in &p.rows {
        let fr = v.rect(row.field.rect);
        let dark = (fr.y as u32..fr.bottom() as u32).flat_map(|y| (fr.x as u32..fr.right() as u32).map(move |x| (x, y))).filter(|&(x, y)| px(&img, 640, x, y)[0] < 100).count();
        assert!(dark > 5, "{fr:?}");
    }
    // Focus on Done: only a glow at its edge.
    ed.modal = Modal::Nunchuk(PopFocus::Done);
    let lit = render(&ed, false);
    let dr = v.rect(p.done);
    let c = center(dr);
    assert_eq!(px(&lit, 640, c.0 as u32, c.1 as u32), px(&img, 640, c.0 as u32, c.1 as u32));
    assert_ne!(px(&lit, 640, dr.x as u32 + 2, c.1 as u32), px(&img, 640, dr.x as u32 + 2, c.1 as u32));
}

// ------------------------------------------------------------------ other screens are unchanged
#[test]
fn m87_other_screens_keep_their_rows_popups_and_assets() {
    assert_eq!(MapKind::Classic.row_buttons(), CLASSIC_ROW_BUTTON);
    assert_eq!(MapKind::Classic.row_ids(), CLASSIC_ROW_IDS);
    assert_eq!(MapKind::Classic.popups(), [PopKind::Analog, PopKind::Shoulder]);
    assert_eq!(MapKind::Vertical.row_buttons(), VERTICAL_ROW_BUTTON);
    assert_eq!(MapKind::Horizontal.row_buttons(), ROW_BUTTON);
    assert_eq!((MapKind::Horizontal.row_ids(), MapKind::Vertical.row_labels()), (&ROW_IDS[..], &ROW_LABELS[..]));
    assert_eq!(PopKind::Shoulder.slots(), SHOULDER_SLOTS);
    assert_eq!(asset_candidates(MapKind::Classic, true).len(), 2, "the Pro screen keeps its native 16:9 design");
    assert_eq!(asset_candidates(MapKind::Vertical, true).len(), 2);
    // The Pro screen's Shoulder pop-up still edits L, R, ZL, ZR; the GameCube one L, R, Z.
    assert_eq!(PopKind::ShoulderGc.slots(), [Slot::Button(6), Slot::Button(7), Slot::Button(8)]);
    // Pointer is still never offered on the Vertical screen's Nunchuk pop-up.
    let mut p = Profile::default();
    apply_choice(&mut p, Choice::RemoteNunchuk, &Present { remote: true, nunchuk: true, ..Present::default() }, false, true);
    let v = MapEditor::new(parse_layout(embedded_layout(&map_assets(MapKind::Vertical, false)), MapKind::Vertical).unwrap(), p.clone(), p, HighlightColor::Red, "g");
    assert!(!v.pointer_ok(Slot::Stick(0)));
    assert_eq!(v.slots.len(), 11);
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
fn m87_cost_per_frame_and_memory() {
    for wide in [false, true] {
        let mut ed = editor();
        customise(&mut ed);
        let mut dev = Counting { inner: device(wide), draws: 0, verts: 0, flushes: 0 };
        let mut r = renderer(&mut dev, &ed);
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
        ed.open_popup_kind(PopKind::ShoulderGc);
        let shoulder = cost(&ed, &mut r, &mut dev);
        println!("m87 cost {}: main {main:?} analog {analog:?} shoulder {shoulder:?} (draws, vertices, uploads); textures {} KiB", if wide { "16:9" } else { "4:3" }, r.bytes() / 1024);
        for c in [main, analog, shoulder] {
            assert_eq!(c.2, 0, "no texture made or uploaded per frame");
            assert!(c.0 <= 80 && c.1 <= 8000, "{c:?}");
        }
        assert!(r.bytes() < 6 << 20, "{}", r.bytes());
    }
}

// ------------------------------------------------------------------ previews (out/m87-shots)
fn save_png(name: &str, rgb: &[u8], w: u32, h: u32) {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m87-suite"));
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
    for wide in [false, true] {
        let img = render(ed, wide);
        let name = format!("gc_{}_{name}.png", if wide { "16x9" } else { "4x3" });
        if wide {
            save_png(&name.replace(".png", "_efb640.png"), &img, 640, 480);
            save_png(&name, &tv(&img), 854, 480);
        } else {
            save_png(&name, &img, 640, 480);
        }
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

#[test]
fn m87_runtime_previews() {
    let mut ed = editor();
    shot("main_default", &ed);
    let c0 = center(ed.layout.popup_buttons[1]);
    point(&mut ed, c0);
    shot("main_hover_shoulder_button", &ed);
    let c0 = center(ed.layout.rows[row_of("start")].right);
    point(&mut ed, c0);
    shot("main_hover_start_right_arrow", &ed);
    frame(&mut ed, 0, 0, Some((150.0, 220.0)));
    shot("main_pointer_over_controller_picture", &ed);
    let mut c = editor();
    customise(&mut c);
    shot("main_customised", &c);
    c.nav = Nav::Directional;
    c.focus = Focus::Field(row_of("start"));
    shot("main_dpad_focus_start", &c);
    c.focus = Focus::PopButton(0);
    shot("main_dpad_focus_analog_button", &c);
    let mut a = editor();
    open(&mut a, 0);
    shot("analog_popup_default", &a);
    open_and(&mut c, 0);
    shot("analog_popup_customised", &c);
    c.modal = Modal::Nunchuk(PopFocus::Done);
    shot("analog_popup_focus_done", &c);
    c.close_popup();
    open_and(&mut c, 1);
    shot("shoulder_popup_customised", &c);
    c.modal = Modal::Nunchuk(PopFocus::Done);
    shot("shoulder_popup_focus_done", &c);
    let mut s = editor();
    open(&mut s, 1);
    shot("shoulder_popup_default", &s);
    let r = center(pop_rect(&s, pop(PopKind::ShoulderGc).rows[2].right));
    point(&mut s, r);
    shot("shoulder_popup_hover_z_arrow", &s);
    let mut l = editor();
    open(&mut l, 1);
    l.open_list_in(0, true);
    shot("shoulder_list", &l);
    let mut u = editor();
    customise(&mut u);
    u.back();
    shot("unsaved_question", &u);
    let mut z = editor();
    customise(&mut z);
    z.reset();
    shot("reset_note", &z);
}
