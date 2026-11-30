//! Mission 83 tests: pointer hover vs D-pad focus (no stale highlight, no stale activation, modal safety), compact
//! callout names fitted by their real ink size into the artwork's white boxes, the textured capsule buttons, the
//! smaller pop-up (one transform for drawing and hits, 4:3 and 16:9), preserved layouts. PC only; SoftDevice renders
//! of the real MapRenderer path in out/m83-shots (runtime renders, not photos of a Wii).
use super::*;
use crate::gamepad::Profile;
use crate::menu::{apply_choice, Choice, Present};
use wiiflash_gx::soft::SoftDevice;

const ART_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), r"\assets\mapping\art");  // SWFii repo: the owner artwork
const EDITOR: &str = r"E:\SWFii_Coordinate_Editor\projects";

fn art(name: &str) -> Vec<u8> {
    std::fs::read(format!(r"{ART_DIR}\{name}")).unwrap()
}
fn art_of(a: &MapAssets) -> Vec<u8> {
    if a.background == BACKGROUND_FILE { art("SWFii 4x3 Button mapping Horizontal.png") } else { art(a.background) }
}
fn popup() -> PopupLayout {
    parse_popup_layout(embedded_popup_layout()).unwrap()
}
fn profile(c: Choice) -> Profile {
    let mut p = Profile::default();
    apply_choice(&mut p, c, &Present { remote: true, nunchuk: c == Choice::RemoteNunchuk, ..Present::default() }, false, true);
    p
}
fn editor(kind: MapKind, wide: bool) -> MapEditor {
    let c = if kind == MapKind::Vertical { Choice::RemoteNunchuk } else { Choice::RemoteHorizontal };
    let p = profile(c);
    let ed = MapEditor::new(parse_layout(embedded_layout(&map_assets(kind, wide)), kind).unwrap(), p.clone(), p, HighlightColor::Red, "g");
    if kind == MapKind::Vertical { ed.with_popup(popup()) } else { ed }
}
fn bg(kind: MapKind, wide: bool) -> TexImage {
    let a = map_assets(kind, wide);
    background_for(&art_of(&a), a.canvas).unwrap()
}
/// As the Wii does: callout boxes measured on the artwork before it goes to the renderer.
fn measured(kind: MapKind, wide: bool) -> MapEditor {
    let mut ed = editor(kind, wide);
    ed.measure_callouts(&bg(kind, wide));
    ed
}
fn center(r: Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}
fn frame(ed: &mut MapEditor, down: u32, held: u32, p: Option<(f32, f32)>) -> MapAction {
    ed.update(&MapInput { down, held, pointer: p })
}
/// Pointer moves onto `p` from 30 px below (a deliberate move: pointer navigation takes over).
fn point(ed: &mut MapEditor, p: (f32, f32)) {
    frame(ed, 0, 0, Some((p.0, p.1 + 30.0)));
    frame(ed, 0, 0, Some(p));
}
/// A pressed with the pointer at `p` (already there), then released.
fn press_a_at(ed: &mut MapEditor, p: Option<(f32, f32)>) -> MapAction {
    let a = frame(ed, bit::A, bit::A, p);
    frame(ed, 0, 0, p);
    a
}
fn press(ed: &mut MapEditor, b: u32) -> MapAction {
    let a = frame(ed, b, b, None);
    frame(ed, 0, 0, None);
    a
}
type State = (Profile, Modal, Focus, Option<String>);
fn state(ed: &MapEditor) -> State {
    (ed.edit.clone(), ed.modal.clone(), ed.focus, ed.note.clone())
}
/// A canvas point over no main-screen control (the artwork's title area).
fn empty_main(ed: &MapEditor) -> (f32, f32) {
    let p = (24.0 + content_dx(&ed.layout), 24.0);
    assert_eq!(ed.hit(p.0, p.1), Hit::None);
    p
}
/// A pop-up point over no pop-up control (the artwork's left column, beside the row names).
fn empty_popup(ed: &MapEditor) -> (f32, f32) {
    let v = ed.popup_view.unwrap();
    let r = v.rect(Rect::new(60.0, 300.0, 10.0, 10.0));
    let p = center(r);
    assert_eq!(ed.popup_hit(p.0, p.1), Hit::None);
    p
}
/// Every main-screen control kind the spec lists, with its hit and highlight.
fn main_controls(ed: &MapEditor) -> Vec<(&'static str, (f32, f32), Focus)> {
    let l = &ed.layout;
    let mut v = vec![
        ("left arrow", center(l.rows[2].left), Focus::Arrow(2, false)),
        ("right arrow", center(l.rows[2].right), Focus::Arrow(2, true)),
        ("centre", center(l.rows[3].select), Focus::Field(3)),
        ("Back", center(l.back), Focus::Back),
        ("Reset", center(l.reset), Focus::Reset),
        ("Save", center(l.save), Focus::Save),
    ];
    if let Some(n) = l.nunchuk_button {
        v.push(("Nunchuk Mapping", center(n), Focus::Nunchuk));
    }
    v
}

// ------------------------------------------------------------------ pointer hover vs D-pad focus
#[test]
fn m83_hover_clears_when_the_pointer_leaves_and_a_on_empty_space_does_nothing() {
    for kind in [MapKind::Horizontal, MapKind::Vertical] {
        for wide in [false, true] {
            let probe = editor(kind, wide);
            for (name, p, want) in main_controls(&probe) {
                let mut ed = editor(kind, wide);
                ed.edit.map[6] = MOUSE_RIGHT; // something to Reset, so Reset would visibly act
                point(&mut ed, p);
                assert_eq!(ed.nav, Nav::Pointer, "{kind:?} {wide} {name}");
                assert_eq!(ed.main_highlight(), Some(want), "{kind:?} {wide} {name}: highlighted while pointed at");
                let e = empty_main(&ed);
                frame(&mut ed, 0, 0, Some(e));
                assert_eq!(ed.hover, Hit::None, "{name}: hover cleared");
                assert_eq!(ed.main_highlight(), None, "{kind:?} {wide} {name}: no stale highlight");
                let before = state(&ed);
                assert_eq!(press_a_at(&mut ed, Some(e)), MapAction::None, "{kind:?} {wide} {name}: A on empty space");
                assert_eq!(state(&ed), before, "{kind:?} {wide} {name}: nothing changed");
            }
        }
    }
    // Done (inside the pop-up).
    for wide in [false, true] {
        let mut ed = editor(MapKind::Vertical, wide);
        ed.open_popup();
        let d = center(ed.popup_view.unwrap().rect(ed.popup.as_ref().unwrap().done));
        point(&mut ed, d);
        assert_eq!(ed.popup_highlight(), Some(PopFocus::Done));
        let e = empty_popup(&ed);
        frame(&mut ed, 0, 0, Some(e));
        assert_eq!(ed.popup_highlight(), None, "Done no longer highlighted");
        let before = state(&ed);
        assert_eq!(press_a_at(&mut ed, Some(e)), MapAction::None);
        assert_eq!(state(&ed), before, "pop-up still open, nothing changed");
    }
}

#[test]
fn m83_moving_from_one_control_to_another_activates_only_the_last() {
    for wide in [false, true] {
        let mut ed = editor(MapKind::Horizontal, wide);
        let l = ed.layout.clone();
        let (r0, r1) = (ed.edit.map[ROW_BUTTON[0].unwrap()], ed.edit.map[ROW_BUTTON[1].unwrap()]);
        point(&mut ed, center(l.rows[0].right));
        assert_eq!(ed.main_highlight(), Some(Focus::Arrow(0, true)));
        frame(&mut ed, 0, 0, Some(center(l.rows[1].left)));
        assert_eq!(ed.main_highlight(), Some(Focus::Arrow(1, false)), "only B is highlighted");
        press_a_at(&mut ed, Some(center(l.rows[1].left)));
        assert_eq!(ed.edit.map[ROW_BUTTON[0].unwrap()], r0, "A never acts on the control the pointer left");
        assert_ne!(ed.edit.map[ROW_BUTTON[1].unwrap()], r1, "B stepped");
        // Save -> Reset: only Reset acts (Save is not returned).
        point(&mut ed, center(l.save));
        frame(&mut ed, 0, 0, Some(center(l.reset)));
        assert_eq!(press_a_at(&mut ed, Some(center(l.reset))), MapAction::Redraw);
        assert_eq!(ed.edit.map, ed.defaults.map, "Reset acted");
    }
}

#[test]
fn m83_losing_ir_never_activates_or_keeps_a_stale_target() {
    for kind in [MapKind::Horizontal, MapKind::Vertical] {
        for wide in [false, true] {
            let probe = editor(kind, wide);
            for (name, p, _) in main_controls(&probe) {
                let mut ed = editor(kind, wide);
                ed.edit.map[6] = MOUSE_RIGHT;
                point(&mut ed, p);
                frame(&mut ed, 0, 0, None); // IR lost
                assert_eq!(ed.main_highlight(), None, "{name}: no highlight without IR");
                let before = state(&ed);
                assert_eq!(press_a_at(&mut ed, None), MapAction::None, "{kind:?} {wide} {name}: A without IR");
                assert_eq!(state(&ed), before);
                // IR comes back over the same control: anchored, it does not steal anything by itself...
                frame(&mut ed, 0, 0, Some(p));
                // ...and in pointer mode the live target is highlighted again (a live target, not a remembered one).
                assert_eq!(ed.main_highlight().is_some(), ed.nav == Nav::Pointer);
            }
        }
    }
    // In the pop-up too.
    let mut ed = editor(MapKind::Vertical, false);
    ed.open_popup();
    let v = ed.popup_view.unwrap();
    let a = center(v.rect(ed.popup.as_ref().unwrap().rows[0].right));
    point(&mut ed, a);
    frame(&mut ed, 0, 0, None);
    let before = state(&ed);
    assert_eq!(press_a_at(&mut ed, None), MapAction::None);
    assert_eq!(state(&ed), before);
}

#[test]
fn m83_directional_navigation_works_without_ir() {
    for kind in [MapKind::Horizontal, MapKind::Vertical] {
        let mut ed = editor(kind, false);
        assert_eq!(ed.nav, Nav::Directional);
        assert_eq!(ed.main_highlight(), Some(Focus::Field(0)), "focus shown at start");
        press(&mut ed, bit::DOWN);
        press(&mut ed, bit::DOWN);
        assert_eq!(ed.main_highlight(), Some(Focus::Field(2)));
        let before = ed.edit.clone();
        press(&mut ed, bit::RIGHT);
        assert_ne!(ed.edit, before, "RIGHT changes the focused row");
        press(&mut ed, bit::A);
        assert!(matches!(ed.modal, Modal::List(ListModal { row: 2, .. })), "A opens the focused row's list");
        press(&mut ed, bit::DOWN);
        let chosen = if let Modal::List(m) = &ed.modal { category_items(m.cat)[m.item] } else { unreachable!() };
        press(&mut ed, bit::A);
        assert_eq!(ed.modal, Modal::None);
        assert_eq!(ed.binding(2), Some(chosen), "list choice applied with the D-pad only");
        // Down to Save (past the Nunchuk Mapping button on Vertical): A saves.
        for _ in 0..20 {
            if ed.focus == Focus::Save {
                break;
            }
            press(&mut ed, bit::DOWN);
        }
        assert_eq!(ed.focus, Focus::Save);
        assert!(matches!(press(&mut ed, bit::A), MapAction::Save(_)));
    }
    // Pop-up with the D-pad only.
    let mut ed = editor(MapKind::Vertical, true);
    for _ in 0..11 {
        press(&mut ed, bit::DOWN);
    }
    assert_eq!(ed.focus, Focus::Nunchuk);
    press(&mut ed, bit::A);
    assert_eq!(ed.popup_highlight(), Some(PopFocus::Field(0)), "the opening press did not act on row 0");
    for _ in 0..6 {
        press(&mut ed, bit::DOWN);
    }
    assert_eq!(ed.popup_highlight(), Some(PopFocus::Done));
    press(&mut ed, bit::A);
    assert_eq!(ed.modal, Modal::None);
    assert_eq!(ed.main_highlight(), Some(Focus::Nunchuk));
}

#[test]
fn m83_switching_modality_is_deliberate_and_jitter_never_steals_focus() {
    for wide in [false, true] {
        let mut ed = editor(MapKind::Vertical, wide);
        let l = ed.layout.clone();
        press(&mut ed, bit::DOWN); // directional, focus row 1
        // The Remote rests over Save with 3 px of jitter: the D-pad focus stays, Save is NOT highlighted / actionable.
        let s = center(l.save);
        for k in 0..60 {
            let j = [(0.0, 0.0), (3.0, -2.0), (-2.5, 3.0), (2.0, 2.0)][k % 4];
            frame(&mut ed, 0, 0, Some((s.0 + j.0, s.1 + j.1)));
            assert_eq!(ed.nav, Nav::Directional);
            assert_eq!(ed.main_highlight(), Some(Focus::Field(1)));
        }
        // IR flicker (lost, back 30 px away): re-anchored, still directional.
        frame(&mut ed, 0, 0, None);
        frame(&mut ed, 0, 0, Some((s.0 - 30.0, s.1)));
        assert_eq!(ed.nav, Nav::Directional, "IR coming back does not switch by itself");
        // A acts on the D-pad focus, never on the control under the resting pointer.
        let r = press_a_at(&mut ed, Some((s.0 - 30.0, s.1)));
        assert_eq!(r, MapAction::Redraw);
        assert!(matches!(ed.modal, Modal::List(ListModal { row: 1, .. })), "{:?}", ed.modal);
        press(&mut ed, bit::B);
        // A deliberate move switches to the pointer.
        point(&mut ed, center(l.back));
        assert_eq!(ed.nav, Nav::Pointer);
        assert_eq!(ed.main_highlight(), Some(Focus::Back));
        assert_eq!(ed.focus, Focus::Field(1), "the D-pad focus is kept, unhighlighted");
        // First D-pad press: switch, focus starts on the hovered control, nothing moves.
        let before = ed.edit.clone();
        frame(&mut ed, bit::RIGHT, bit::RIGHT, Some(center(l.back)));
        frame(&mut ed, 0, 0, Some(center(l.back)));
        assert_eq!(ed.nav, Nav::Directional);
        assert_eq!(ed.main_highlight(), Some(Focus::Back), "revealed on the hovered control");
        assert_eq!(ed.edit, before, "the switching press changed nothing");
        frame(&mut ed, bit::RIGHT, bit::RIGHT, Some(center(l.back)));
        frame(&mut ed, 0, 0, Some(center(l.back)));
        assert_eq!(ed.main_highlight(), Some(Focus::Reset), "the next press moves");
        // Pointer mode again after a real move; pointing at a row centre then pressing RIGHT only reveals it.
        point(&mut ed, center(l.rows[4].select));
        assert_eq!(ed.nav, Nav::Pointer);
        let before = ed.edit.clone();
        frame(&mut ed, bit::RIGHT, bit::RIGHT, Some(center(l.rows[4].select)));
        assert_eq!(ed.edit, before, "no value change on the switching press");
        assert_eq!(ed.focus, Focus::Field(4));
    }
}

#[test]
fn m83_popup_is_modal_and_no_press_acts_twice() {
    for wide in [false, true] {
        let mut ed = editor(MapKind::Vertical, wide);
        let l = ed.layout.clone();
        let nb = center(l.nunchuk_button.unwrap());
        point(&mut ed, nb);
        // Opening press held for many frames: the pop-up opens, its first row is not activated.
        frame(&mut ed, bit::A, bit::A, Some(nb));
        assert!(matches!(ed.modal, Modal::Nunchuk(_)));
        let v = ed.popup_view.unwrap();
        let p = ed.popup.clone().unwrap();
        for _ in 0..30 {
            frame(&mut ed, 0, bit::A, Some(center(v.rect(p.rows[0].select))));
        }
        assert!(matches!(ed.modal, Modal::Nunchuk(_)), "held A never opened row 0's list");
        frame(&mut ed, 0, 0, Some(center(v.rect(p.rows[0].select))));
        // The main screen under the pop-up cannot be reached: Save / Back / Reset positions, and outside the pop-up.
        let before = state(&ed);
        for q in [center(l.save), center(l.back), center(l.reset), (5.0, 5.0), empty_popup(&ed)] {
            frame(&mut ed, 0, 0, Some((q.0, q.1 + 40.0)));
            frame(&mut ed, 0, 0, Some(q));
            if ed.popup_hit(q.0, q.1) == Hit::None {
                assert_eq!(ed.popup_highlight(), None, "{q:?}");
                assert_eq!(press_a_at(&mut ed, Some(q)), MapAction::None, "{q:?}");
                assert_eq!(state(&ed).0, before.0, "{q:?}: nothing edited");
                assert!(matches!(ed.modal, Modal::Nunchuk(_)), "{q:?}: still open");
            }
        }
        // A pop-up arrow acts.
        let c_right = center(v.rect(p.rows[4].right));
        point(&mut ed, c_right);
        let c = ed.nunchuk_value(4);
        press_a_at(&mut ed, Some(c_right));
        assert_ne!(ed.nunchuk_value(4), c);
        // Done closes; the closing press (held) never reaches the main screen control beneath / nearby.
        let d = center(v.rect(p.done));
        point(&mut ed, d);
        let edited = ed.edit.clone();
        frame(&mut ed, bit::A, bit::A, Some(d));
        assert_eq!(ed.modal, Modal::None, "Done closed the pop-up");
        for _ in 0..20 {
            frame(&mut ed, 0, bit::A, Some(nb)); // held, even over the Nunchuk Mapping button
        }
        frame(&mut ed, 0, 0, Some(nb));
        assert_eq!(ed.modal, Modal::None, "the Done press did not reopen anything");
        assert_eq!(ed.edit, edited, "edits kept, nothing else changed");
        assert_eq!(ed.focus, Focus::Nunchuk);
    }
}

#[test]
fn m83_lists_and_the_question_follow_the_same_rules() {
    for wide in [false, true] {
        let mut ed = editor(MapKind::Horizontal, wide);
        let dx = content_dx(&ed.layout);
        let sel = center(ed.layout.rows[0].select);
        point(&mut ed, sel);
        press_a_at(&mut ed, Some(sel));
        let Modal::List(m0) = ed.modal.clone() else { panic!("list") };
        // Hover an entry, move off to the panel's title (empty), A: nothing is chosen, the list stays open.
        let item = (center(list_item_rect(1)).0 + dx, center(list_item_rect(1)).1);
        frame(&mut ed, 0, 0, Some(item));
        assert_eq!(ed.hover, Hit::ModalItem(m0.top + 1));
        let title = (LIST_PANEL.x + 40.0 + dx, LIST_PANEL.y + 12.0);
        frame(&mut ed, 0, 0, Some(title));
        assert_eq!(ed.hover, Hit::None);
        let b = ed.binding(0);
        assert_eq!(press_a_at(&mut ed, Some(title)), MapAction::None);
        assert!(matches!(ed.modal, Modal::List(_)), "still open");
        assert_eq!(ed.binding(0), b, "nothing chosen");
        assert_eq!(ed.modal, Modal::List(m0.clone()), "hovering did not move the list selection");
        // No IR: A does nothing either.
        frame(&mut ed, 0, 0, None);
        assert_eq!(press_a_at(&mut ed, None), MapAction::None);
        // Hover an entry and A: exactly that entry.
        frame(&mut ed, 0, 0, Some(item));
        press_a_at(&mut ed, Some(item));
        assert_eq!(ed.modal, Modal::None);
        assert_eq!(ed.binding(0), Some(category_items(m0.cat)[m0.top + 1]));
        // The question: hover Save, move off, A: nothing; hover Discard: A discards.
        press(&mut ed, bit::B);
        assert!(matches!(ed.modal, Modal::Unsaved(_)));
        let save_c = (center(unsaved_rect(0)).0 + dx, center(unsaved_rect(0)).1);
        let disc = (center(unsaved_rect(1)).0 + dx, center(unsaved_rect(1)).1);
        point(&mut ed, save_c);
        frame(&mut ed, 0, 0, Some((UNSAVED_PANEL.x + 20.0 + dx, UNSAVED_PANEL.y + 10.0)));
        assert_eq!(press_a_at(&mut ed, Some((UNSAVED_PANEL.x + 20.0 + dx, UNSAVED_PANEL.y + 10.0))), MapAction::None);
        assert!(matches!(ed.modal, Modal::Unsaved(_)), "not saved");
        frame(&mut ed, 0, 0, Some(disc));
        assert_eq!(press_a_at(&mut ed, Some(disc)), MapAction::Exit);
    }
    // A list opened from the pop-up: closing with an entry returns to the pop-up; the press does not act there.
    let mut ed = editor(MapKind::Vertical, false);
    ed.open_popup();
    let v = ed.popup_view.unwrap();
    let p = ed.popup.clone().unwrap();
    let s = center(v.rect(p.rows[5].select));
    point(&mut ed, s);
    press_a_at(&mut ed, Some(s));
    assert!(matches!(ed.modal, Modal::List(ListModal { popup: true, row: 5, .. })));
    let item = center(list_item_rect(0));
    frame(&mut ed, 0, 0, Some(item));
    frame(&mut ed, bit::A, bit::A, Some(item));
    assert!(matches!(ed.modal, Modal::Nunchuk(_)), "back in the pop-up");
    for _ in 0..10 {
        frame(&mut ed, 0, bit::A, Some(item));
    }
    frame(&mut ed, 0, 0, Some(item));
    assert!(matches!(ed.modal, Modal::Nunchuk(_)), "held press did not act in the pop-up");
}

// ------------------------------------------------------------------ callouts
fn all_values() -> Vec<Value> {
    let mut v: Vec<Value> = (0..CATEGORIES.len()).flat_map(category_items).map(Value::Bind).collect();
    v.push(Value::Pointer);
    v
}
/// Every callout box of a measured editor: (index, name, box).
fn boxes(ed: &MapEditor) -> Vec<(usize, String, Rect)> {
    let n = ed.layout.rows.len();
    (0..n + ed.layout.nunchuk_callouts.len())
        .filter_map(|i| {
            let name = if i < n { ROW_IDS[i].to_string() } else { format!("nunchuk_{}", NUNCHUK_IDS[i - n]) };
            ed.callout_rect(i).map(|r| (i, name, r))
        })
        .collect()
}

#[test]
fn m83_callout_boxes_are_the_artworks_white_boxes_around_the_layout_regions() {
    for kind in [MapKind::Horizontal, MapKind::Vertical] {
        for wide in [false, true] {
            let ed = measured(kind, wide);
            let dx = content_dx(&ed.layout);
            let n = ed.layout.rows.len();
            for (i, name, b) in boxes(&ed) {
                assert!(ed.callout_boxes[i].is_some(), "{kind:?} {wide} {name}: white box found in the artwork");
                let region = if i < n { ed.layout.rows[i].callout.unwrap().rect } else { ed.layout.nunchuk_callouts[i - n].rect };
                assert!(b.contains(region.x + region.w / 2.0, region.y + region.h / 2.0), "{name}: box holds the region's centre");
                assert!(b.w >= 12.0 && b.h >= 5.0 && b.h <= 26.0, "{kind:?} {name}: {b:?}");
            }
            assert!(ed.layout.rows[HOME_ROW].callout.is_none(), "HOME: no callout (its artwork box stays empty)");
            if kind == MapKind::Vertical {
                // The Vertical boxes are smaller than the editor regions (that is why M82 text spilled out).
                let dd = ed.callout_rect(row_of("dpad_down")).unwrap();
                assert_eq!((dd.x - dx, dd.y, dd.w, dd.h), (194.0, 188.0, 16.0, 5.0), "{wide}");
            }
        }
    }
}
fn row_of(id: &str) -> usize {
    ROW_IDS.iter().position(|r| *r == id).unwrap()
}

#[test]
fn m83_every_input_fits_every_callout_box_by_its_rendered_ink_and_stays_distinct() {
    let values = all_values();
    assert_eq!(values.len(), 86, "every supported input (85 keys / mouse buttons / None, and Pointer)");
    for kind in [MapKind::Horizontal, MapKind::Vertical] {
        for wide in [false, true] {
            let ed = measured(kind, wide);
            for (_, name, b) in boxes(&ed) {
                let mut seen: Vec<(String, Value)> = Vec::new();
                for v in &values {
                    let t = fit_callout(&callout_names(*v), b).unwrap_or_else(|| panic!("{kind:?} {name}: {v:?} has no label"));
                    assert!(!t.clipped, "{kind:?} {wide} {name}: {v:?} needed clipping ({})", t.text);
                    // One font per screen: the 8 px font on Horizontal (only the 14 px wide B box falls back to the
                    // pixel font for names that cannot fit it), the 5 px pixel font in the 5-6 px Vertical boxes.
                    match kind {
                        MapKind::Vertical => assert_eq!(t.font, 5, "{name} {v:?}"),
                        MapKind::Horizontal if name != "b" => {
                            // Unless no form fits the 8 px font at all (capital Q's tail descends: 'Q' in the 7-8 px
                            // tall D-pad Left / Right boxes).
                            let fits8 = callout_names(*v).iter().flat_map(|n| [n.clone(), n.to_uppercase()]).any(|n| {
                                ink_bounds(callout_font(), &n).is_some_and(|(x0, y0, x1, y1)| ((y1 - y0 + 1) as f32) <= b.h && ((x1 - x0 + 1) as f32) <= b.w - 2.0)
                            });
                            assert_eq!(t.font == 1, fits8, "{wide} {name} {v:?} '{}'", t.text);
                        }
                        _ => {}
                    }
                    // Real ink inside the white box, and centred (at most 1 px off either way).
                    assert!(t.ink.x >= b.x && t.ink.right() <= b.right() && t.ink.y >= b.y && t.ink.bottom() <= b.bottom(), "{kind:?} {name} {v:?} '{}': ink {:?} box {b:?}", t.text, t.ink);
                    let (l, r) = (t.ink.x - b.x, b.right() - t.ink.right());
                    let (u, d) = (t.ink.y - b.y, b.bottom() - t.ink.bottom());
                    assert!((l - r).abs() <= 1.0 && (u - d).abs() <= 1.0, "{name} '{}': {l} {r} {u} {d}", t.text);
                    // The ink is measured from the glyphs the renderer draws.
                    let (img, w, _) = font_of(t.font).rasterize(&t.text);
                    let cols: Vec<u32> = (0..w).filter(|x| img.chunks(4).skip(*x as usize).step_by(w as usize).any(|p| p[3] > 24)).collect();
                    assert_eq!((cols.last().unwrap() - cols[0] + 1) as f32, t.ink.w, "'{}' width", t.text);
                    // Distinct: no two inputs show the same label in the same box (the pixel font is capitals only).
                    let key = if t.font == 5 { t.text.to_uppercase() } else { t.text.clone() };
                    if let Some((_, other)) = seen.iter().find(|(k, _)| *k == key) {
                        panic!("{kind:?} {name}: {v:?} and {other:?} both show '{key}'");
                    }
                    seen.push((key, *v));
                }
            }
        }
    }
}

#[test]
fn m83_long_names_use_the_compact_callout_forms_but_values_are_unchanged() {
    let ed = measured(MapKind::Vertical, false);
    let b = ed.callout_rect(row_of("dpad_down")).unwrap();
    let key = |c: u8| Value::Bind(Binding::key(c));
    let label = |v: Value| fit_callout(&callout_names(v), b).unwrap().text;
    for (v, want) in [
        (key(41), "Esc"),
        (key(40), "Ent"),
        (key(44), "Spc"),
        (Value::Bind(MOUSE_LEFT), "LMB"),
        (Value::Bind(MOUSE_RIGHT), "RMB"),
        (key(42), "Bksp"),
        (Value::Pointer, "Ptr"),
        (key(82), "Up"),
        (key(81), "Dn"),
        (key(80), "Left"), // fits the 16 px box (15 px); "Lt" is its fallback
        (key(79), "Rt"),
        (key(225), "Shf"),
        (key(229), "RShf"),
        (key(224), "Ctrl"),
        (key(76), "Del"),
        (key(73), "Ins"),
        (key(75), "PgUp"),
        (key(78), "PgDn"),
        (key(43), "Tab"),
        (key(0), "--"),
        (key(4), "A"),
        (key(30), "1"),
        (key(69), "F12"),
    ] {
        assert_eq!(label(v), want, "{v:?}");
        assert_eq!(fit_callout(&callout_names(v), b).unwrap().font, 5, "{v:?}: the 5 px pixel font in a 5 px box");
    }
    // Horizontal boxes have room for the longer forms in the 8 px font.
    let h = measured(MapKind::Horizontal, false);
    let hb = h.callout_rect(row_of("plus")).unwrap();
    let t = fit_callout(&callout_names(key(41)), hb).unwrap();
    assert_eq!((t.text.as_str(), t.font), ("Escape", 1));
    // Display only: the stored mapping and the full names are untouched.
    let mut e = editor(MapKind::Vertical, false);
    e.set_binding(row_of("a"), Binding::key(41));
    assert_eq!(e.binding(row_of("a")), Some(Binding::key(41)));
    assert_eq!(e.field_text(row_of("a")), "Escape");
    assert_eq!(binding_names(Binding::key(41)).0, "Escape");
}

#[test]
fn m83_nunchuk_callouts_follow_the_popup_and_home_stays_reserved() {
    let mut ed = measured(MapKind::Vertical, false);
    ed.open_popup();
    ed.set_nunchuk_binding(0, Binding::key(41));
    ed.set_nunchuk_binding(5, MOUSE_LEFT);
    ed.close_popup();
    assert_eq!(nunchuk_callout_display(&ed, 0).as_deref(), Some("ESC"), "M84: canonical label");
    assert_eq!(nunchuk_callout_display(&ed, 5).as_deref(), Some("LMB"));
    assert_eq!(ed.edit.stick_bindings().unwrap()[0], Binding::key(41), "stored value unchanged");
    // HOME: reserved, no callout, arrows and list refuse.
    for kind in [MapKind::Horizontal, MapKind::Vertical] {
        let mut e = measured(kind, false);
        assert_eq!(callout_text(&e, HOME_ROW), None);
        assert_eq!(e.field_text(HOME_ROW), RESERVED);
        assert!(!e.cycle(HOME_ROW, 1));
        e.open_list(HOME_ROW);
        assert_eq!(e.modal, Modal::None);
        let r = e.layout.rows[HOME_ROW];
        point(&mut e, center(r.right));
        press_a_at(&mut e, Some(center(r.right)));
        assert_eq!(e.field_text(HOME_ROW), RESERVED);
    }
}

// ------------------------------------------------------------------ buttons and pop-up geometry
#[test]
fn m83_dynamic_buttons_keep_the_owner_rectangles_and_use_the_capsule_texture() {
    let v43 = parse_layout(embedded_layout(&map_assets(MapKind::Vertical, false)), MapKind::Vertical).unwrap();
    let v169 = parse_layout(embedded_layout(&map_assets(MapKind::Vertical, true)), MapKind::Vertical).unwrap();
    assert_eq!(v43.nunchuk_button, Some(Rect::new(196.0, 323.0, 142.0, 43.0)), "from the owner's JSON");
    assert_eq!(v169.nunchuk_button, Some(Rect::new(303.0, 323.0, 142.0, 43.0)));
    assert_eq!(popup().done, Rect::new(363.0, 623.0, 380.0, 62.0));
    let skins = ButtonSkin::embedded();
    assert_eq!(skins.iter().map(|s| (s.w, s.h)).collect::<Vec<_>>(), [(160, 48), (96, 28)]);
    for (name, r) in [("Nunchuk Mapping", v43.nunchuk_button.unwrap()), ("Done", PopupView::new(CANVAS, (1024, 690)).rect(popup().done))] {
        let pr = button_pixel_rect(r);
        assert!((pr.x - r.x).abs() <= 0.5 && (pr.y - r.y).abs() <= 0.5 && (pr.right() - r.right()).abs() <= 0.5 && (pr.bottom() - r.bottom()).abs() <= 0.5, "{name}: texture on the hitbox {pr:?} {r:?}");
        let (w, h) = (pr.w as u32, pr.h as u32);
        let img = button_image(&skins, w, h).unwrap();
        assert_eq!(img.len(), (w * h * 4) as usize);
        let a = |x: u32, y: u32| img[((y * w + x) * 4 + 3) as usize];
        assert_eq!(a(0, 0), 0, "{name}: transparent corner");
        assert_eq!(a(w - 1, h - 1), 0);
        assert_eq!(a(w / 2, h / 2), 255, "{name}: opaque body");
        assert!(a(0, h / 2) > 0 && a(w - 1, h / 2) > 0, "{name}: capsule reaches both ends");
        // Round ends never stretched: the left and right caps mirror each other; the middle is uniform along x.
        for y in 0..h {
            assert!((a(1, y) as i32 - a(w - 2, y) as i32).abs() <= 24, "{name} row {y}: caps symmetric");
            let m = &img[((y * w + w / 2) * 4) as usize..][..4];
            assert_eq!(&img[((y * w + w / 2 + 3) * 4) as usize..][..4], m, "{name} row {y}: uniform middle");
        }
        // A dark outline inside the edge; lighter body; light top.
        let rgb = |x: u32, y: u32| &img[((y * w + x) * 4) as usize..][..3];
        assert!(rgb(w / 2, 1).iter().chain(rgb(w / 2, 2)).any(|c| *c < 80), "{name}: dark outline");
        assert!(rgb(w / 2, h / 4).iter().all(|c| *c > 220), "{name}: light upper body");
        // Label: bold, inside the capsule away from the round ends, capitals <= 42 % of the height.
        let f = button_label_font(name, r);
        assert!((6..=8).contains(&f), "{name}: bold font, got {f}");
        let (x, y) = button_label_pos(name, f, r);
        let (x0, y0, x1, y1) = ink_bounds(font_of(f), name).unwrap();
        let ink = Rect::new(x + x0 as f32, y + y0 as f32, (x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
        assert!(ink.x >= r.x + 0.3 * r.h - 1.0 && ink.right() <= r.right() - 0.3 * r.h + 1.0, "{name}: {ink:?} in {r:?}");
        assert!(ink.y >= r.y + 2.0 && ink.bottom() <= r.bottom() - 2.0, "{name}: {ink:?} in {r:?}");
    }
    assert_eq!(button_label_font("Nunchuk Mapping", v43.nunchuk_button.unwrap()), button_label_font("Done", PopupView::new(CANVAS, (1024, 690)).rect(popup().done)), "one label size for both buttons");
}

#[test]
fn m83_popup_is_440_wide_centred_proportional_and_hits_where_drawn() {
    let p = popup();
    let s = 440.0 / 1024.0;
    for (canvas, lw) in [(CANVAS, 640.0f32), (WIDE, 854.0)] {
        let v = PopupView::new(canvas, p.size);
        assert_eq!(v.s, s, "uniform scale 0.4296875");
        let b = v.bounds(p.size);
        assert_eq!(b.w, 440.0);
        assert!((b.h - 690.0 * s).abs() < 1e-3, "height from the picture's own proportions: {}", b.h);
        assert!((b.x + b.w / 2.0 - lw / 2.0).abs() <= 0.5 && (b.y + b.h / 2.0 - 240.0).abs() <= 0.5, "centred on the {lw} canvas: {b:?}");
        assert!(b.w / lw < 0.70 || lw > 640.0, "about 69 % of the 640 artwork");
        assert_eq!(v.texture_size(p.size), (440, 296));
        // Same physical size on 4:3 and 16:9 (design pixels are square in both).
        assert_eq!((b.w, b.h), (PopupView::new(CANVAS, p.size).bounds(p.size).w, PopupView::new(CANVAS, p.size).bounds(p.size).h));
        let d = v.rect(p.done);
        assert!(d.bottom() <= b.bottom() && d.y >= v.rect(p.rows[5].select).bottom(), "Done below the Z row, inside the pop-up");
        // Every control: drawn rect centre -> hit; inverse transform exact.
        let mut ed = MapEditor::new(parse_layout(embedded_layout(&map_assets(MapKind::Vertical, canvas == WIDE)), MapKind::Vertical).unwrap(), Profile::default(), Profile::default(), HighlightColor::Red, "g").with_popup(p.clone());
        ed.open_popup();
        for (i, r) in p.rows.iter().enumerate() {
            for (lr, want) in [(r.left, Hit::PopArrow(i, false)), (r.right, Hit::PopArrow(i, true)), (r.select, Hit::PopSelect(i))] {
                let c = center(v.rect(lr));
                assert_eq!(ed.hit(c.0, c.1), want);
                let (lx, ly) = v.to_local(c.0, c.1);
                assert!((lx - (lr.x + lr.w / 2.0)).abs() < 1e-3 && (ly - (lr.y + lr.h / 2.0)).abs() < 1e-3);
            }
        }
        let c = center(d);
        assert_eq!(ed.hit(c.0, c.1), Hit::PopDone);
        // The area just outside the pop-up's controls is not a hit.
        assert_eq!(ed.hit(b.x - 2.0, b.y + b.h / 2.0), Hit::None);
    }
}

#[test]
fn m83_pointer_alignment_in_4x3_and_16x9_through_the_drawing_transform() {
    for (dev_w, wide_design) in [(640u32, false), (854, true), (854, false)] {
        let mut dev = SoftDevice::new(dev_w, 480);
        let a = map_assets(MapKind::Vertical, wide_design);
        let r = MapRenderer::with_canvas(&mut dev, None, a.canvas);
        let mut ed = editor(MapKind::Vertical, wide_design);
        let view = r.view();
        // A logical IR position over a control centre maps (inverse of the drawing View) onto that control.
        for (name, p, want) in main_controls(&ed) {
            let (lx, ly) = view.to_logical(p.0, p.1);
            let d = view.to_design(lx, ly);
            assert!((d.0 - p.0).abs() < 1e-3 && (d.1 - p.1).abs() < 1e-3);
            assert_eq!(hit_focus(ed.hit(d.0, d.1)), Some(want), "{dev_w} {wide_design} {name}");
        }
        ed.open_popup();
        let v = ed.popup_view.unwrap();
        let done = center(v.rect(ed.popup.as_ref().unwrap().done));
        let (lx, ly) = view.to_logical(done.0, done.1);
        let d = view.to_design(lx, ly);
        assert_eq!(ed.hit(d.0, d.1), Hit::PopDone, "{dev_w} {wide_design}");
        // The pop-up's physical centre is the screen centre in every mode (no extra widescreen offset).
        let b = v.bounds((1024, 690));
        let (cx, _) = view.to_logical(b.x + b.w / 2.0, b.y + b.h / 2.0);
        assert!((cx - dev_w as f32 / 2.0).abs() <= 0.5, "{dev_w} {wide_design}: {cx}");
    }
}

#[test]
fn m83_owner_layouts_and_artwork_are_unchanged() {
    // FNV-1a 64 of each file (no hashing crate in the test build; tools/validate_assets_m83.py checks SHA-256 too,
    // these files match the M82 SHA-256 records a69b3130.., 884e47e8.., 09583651.., 1d6701a9.., 1e837d08..,
    // d850debf.., ef2928ce.., 6dad9a13.., e05b2f50..).
    let fnv = |p: &str| std::fs::read(p).unwrap().iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3));
    for (p, want) in [
        (format!(r"{ART_DIR}\SWFii 4x3 Button mapping Horizontal.png"), 0x8c5ca5b3198ec493u64 /* M88: owner re-saved 2026-11-20 (Reset icon); M87 0xdbf270eb0d054a30 */),
        (format!(r"{ART_DIR}\SWFii 16x9 Button mapping Horizontal.png"), 0x45e0d809bc4ee8cb /* M88: owner re-saved 2026-11-20 (Reset icon); M87 0x17c0cdf2874b28ac */),
        (format!(r"{ART_DIR}\SWFii 4x3 Button mapping Vertical+Nun_Chuck.png"), 0xc788a4ce7d848815 /* M88: owner re-saved 2026-11-20 (Reset icon); M87 0xc1b7d9fcde642e17 */),
        (format!(r"{ART_DIR}\SWFii 16x9 Button mapping Vertical+Nun_Chuck.png"), 0x107ddf846fbdf21d /* M88: owner re-saved 2026-11-20 (Reset icon); M87 0x8a948ba5094bf843 */),
        (format!(r"{ART_DIR}\Nunchuk_Mapping_Transparent.png"), 0x35e3ef54d8e9cd17),
        (format!(r"{EDITOR}\SWFii_16x9_Button_mapping_Horizontal_layout.json"), 0xc6d4c0f20e8b9774),
        (format!(r"{EDITOR}\SWFii_4x3_Button_mapping_Vertical_Nunchuk_layout.json"), 0xf21fb160996ec2c2),
        (format!(r"{EDITOR}\SWFii_16x9_Button_mapping_Vertical_Nunchuk_layout.json"), 0x9b84e373f0a5f8a5),
        (format!(r"{EDITOR}\SWFii_Nunchuk_Mapping_Popup_layout.json"), 0xf4209b0ea20cac9b),
    ] {
        assert_eq!(fnv(&p), want, "{p} changed");
    }
    for (kind, wide, n) in [(MapKind::Horizontal, false, 57), (MapKind::Horizontal, true, 57), (MapKind::Vertical, false, 64), (MapKind::Vertical, true, 64)] {
        let l = parse_layout(embedded_layout(&map_assets(kind, wide)), kind).unwrap();
        assert_eq!(l.ids.len(), n, "{kind:?} {wide}");
    }
    assert_eq!(popup().ids.len(), 25);
}

// ------------------------------------------------------------------ runtime renders (SoftDevice)
fn save_png(name: &str, rgb: &[u8], w: u32, h: u32) {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m83-suite"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(dir.join(name)).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgb).unwrap();
}
fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * w + x) * 3) as usize;
    [img[i], img[i + 1], img[i + 2]]
}
fn render(ed: &MapEditor, kind: MapKind, wide: bool) -> (Vec<u8>, u32) {
    let w = if wide { 854 } else { 640 };
    let mut dev = SoftDevice::new(w, 480);
    let mut r = MapRenderer::with_canvas(&mut dev, Some(bg(kind, wide)), map_assets(kind, wide).canvas);
    if let Some(v) = ed.popup_view {
        r.set_popup(&mut dev, Some(popup_texture(&art(POPUP_FILE), (1024, 690), &v).unwrap()));
    }
    r.draw(&mut dev, ed);
    (dev.rgb_bytes(), w)
}
fn accent_pixels(img: &[u8], w: u32, r: Rect) -> usize {
    let c = HighlightColor::Red.rgb();
    (r.y.max(0.0) as u32..(r.bottom() as u32).min(480))
        .flat_map(|y| (r.x.max(0.0) as u32..(r.right() as u32).min(w)).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let p = px(img, w, x, y);
            (p[0] as i32 - c[0] as i32).abs() < 40 && p[1] < 110 && p[2] < 110 && p[0] > 150
        })
        .count()
}
/// The stress profile: long names on every callout.
fn stress(ed: &mut MapEditor) {
    let v = [Binding::key(41), Binding::key(40), Binding::key(44), MOUSE_LEFT, MOUSE_RIGHT, Binding::key(42), Binding::key(82), Binding::key(81), Binding::key(80), Binding::key(79), Binding::key(229)];
    for i in 0..ed.layout.rows.len() {
        if ed.slots[i] != Slot::Home {
            ed.set_binding(i, v[i % v.len()]);
        }
    }
    if ed.layout.kind == MapKind::Vertical {
        ed.edit.sticks[0] = 3; // the stick moves the pointer: "Ptr" on the four direction callouts
        ed.set_nunchuk_binding(4, Binding::key(42));
        ed.set_nunchuk_binding(5, Binding::key(41));
    }
}

#[test]
fn m83_runtime_previews_and_pixel_checks() {
    for kind in [MapKind::Horizontal, MapKind::Vertical] {
        for wide in [false, true] {
            let k = if kind == MapKind::Vertical { "v" } else { "h" };
            let tag = if wide { "16x9" } else { "4x3" };
            // Main screen (pointer mode, pointer over empty space: nothing highlighted).
            let mut ed = measured(kind, wide);
            let (main, w) = render(&ed, kind, wide);
            save_png(&format!("runtime_{k}_{tag}_main.png"), &main, w, 480);
            // Callout stress test: every drawn pixel stays inside its white box (ring around each box unchanged).
            let bare = {
                let mut e = measured(kind, wide);
                for i in 0..e.layout.rows.len() {
                    e.layout.rows[i].callout = None;
                }
                e.layout.nunchuk_callouts.clear();
                render(&e, kind, wide).0
            };
            stress(&mut ed);
            let (s, _) = render(&ed, kind, wide);
            save_png(&format!("runtime_{k}_{tag}_callout_stress_test.png"), &s, w, 480);
            for (_, name, b) in boxes(&ed) {
                let mut inside = 0;
                let mut outside = 0;
                for y in (b.y as i32 - 3)..(b.bottom() as i32 + 3) {
                    for x in (b.x as i32 - 3)..(b.right() as i32 + 3) {
                        let changed = px(&s, w, x as u32, y as u32) != px(&bare, w, x as u32, y as u32);
                        if b.contains(x as f32 + 0.5, y as f32 + 0.5) {
                            inside += changed as usize;
                        } else {
                            outside += changed as usize;
                        }
                    }
                }
                assert!(inside >= 4, "{kind:?} {tag} {name}: text drawn ({inside})");
                assert_eq!(outside, 0, "{kind:?} {tag} {name}: no text pixel outside the white box");
            }
        }
    }
    let ed0 = measured(MapKind::Vertical, false);
    let l = ed0.layout.clone();
    // Focus on the Nunchuk Mapping button (directional), red glow around the capsule.
    let mut ed = measured(MapKind::Vertical, false);
    ed.focus = Focus::Nunchuk;
    let (f, w) = render(&ed, MapKind::Vertical, false);
    save_png("runtime_v_4x3_focus_nunchuk_button.png", &f, w, 480);
    let nb = l.nunchuk_button.unwrap();
    assert!(accent_pixels(&f, w, nb.inset(-8.0, -8.0)) > 60, "red focus around the button");
    // The button: silver body, dark bold label, inside its rectangle.
    let c = px(&f, w, (nb.x + nb.w / 2.0) as u32, (nb.y + 6.0) as u32);
    assert!(c.iter().all(|v| *v > 200), "light body {c:?}");
    // Pointer hovered Save, then moved to empty space: no red highlight anywhere near any control.
    let mut ed = measured(MapKind::Vertical, false);
    point(&mut ed, center(l.save));
    let (hov, _) = render(&ed, MapKind::Vertical, false);
    assert!(accent_pixels(&hov, w, l.save.inset(-8.0, -8.0)) > 60, "Save lit while hovered");
    let e = empty_main(&ed);
    frame(&mut ed, 0, 0, Some(e));
    let (emp, _) = render(&ed, MapKind::Vertical, false);
    save_png("runtime_v_4x3_pointer_empty_space.png", &emp, w, 480);
    save_png("runtime_v_4x3_pointer_hover_save.png", &hov, w, 480);
    let art_only = {
        let mut e = measured(MapKind::Vertical, false);
        e.nav = Nav::Pointer;
        render(&e, MapKind::Vertical, false).0
    };
    let mut controls: Vec<Rect> = vec![l.back, l.reset, l.save, nb];
    for r in &l.rows {
        controls.extend([r.left, r.right, r.select]);
    }
    for r in controls {
        let g = r.inset(-8.0, -8.0);
        assert_eq!(accent_pixels(&emp, w, g), accent_pixels(&art_only, w, g), "no stale highlight at {r:?}");
    }
    // The pop-up (4:3 and 16:9), Done focus, hover on an arrow.
    for wide in [false, true] {
        let tag = if wide { "16x9" } else { "4x3" };
        let mut ed = measured(MapKind::Vertical, wide);
        ed.open_popup();
        let (p, pw) = render(&ed, MapKind::Vertical, wide);
        save_png(&format!("runtime_v_{tag}_popup.png"), &p, pw, 480);
        let v = ed.popup_view.unwrap();
        let b = v.bounds((1024, 690));
        // The main screen is visible, dimmed, around the pop-up (the artwork's light left panel).
        let (lx, ly) = ((b.x - 40.0) as u32, (b.y + b.h / 2.0) as u32);
        let main = render(&measured(MapKind::Vertical, wide), MapKind::Vertical, wide).0;
        let lum = |c: [u8; 3]| c.iter().map(|v| *v as u32).sum::<u32>();
        let (m0, p0) = (px(&main, pw, lx, ly), px(&p, pw, lx, ly));
        assert!(lum(p0) < lum(m0) && lum(p0) > 90, "dimmed, not black: {m0:?} -> {p0:?}");
        ed.modal = Modal::Nunchuk(PopFocus::Done);
        let (d, _) = render(&ed, MapKind::Vertical, wide);
        save_png(&format!("runtime_v_{tag}_focus_done_button.png"), &d, pw, 480);
        let dr = v.rect(ed.popup.as_ref().unwrap().done);
        assert!(accent_pixels(&d, pw, dr.inset(-8.0, -8.0)) > 40, "red focus around Done");
        let arrow = center(v.rect(ed.popup.as_ref().unwrap().rows[1].right));
        point(&mut ed, arrow);
        save_png(&format!("runtime_v_{tag}_popup_hover_arrow.png"), &render(&ed, MapKind::Vertical, wide).0, pw, 480);
        let e = empty_popup(&ed);
        frame(&mut ed, 0, 0, Some(e));
        save_png(&format!("runtime_v_{tag}_popup_pointer_empty_space.png"), &render(&ed, MapKind::Vertical, wide).0, pw, 480);
        // Every value row legible: dark text pixels inside each scaled field.
        let pl = ed.popup.clone().unwrap();
        for (i, r) in pl.rows.iter().enumerate() {
            let fr = v.rect(r.field.rect);
            let darkish = (fr.y as u32..fr.bottom() as u32).flat_map(|y| (fr.x as u32..fr.right() as u32).map(move |x| (x, y))).filter(|&(x, y)| px(&p, pw, x, y).iter().all(|c| *c < 100)).count();
            assert!(darkish > 12, "pop-up value {i}: {darkish}");
        }
    }
}
