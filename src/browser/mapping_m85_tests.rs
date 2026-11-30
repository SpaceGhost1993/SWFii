//! Mission 85 tests: the graphical USB keyboard mapping screen (layout from the six Coordinate Editor regions, key
//! geometry, legends, hit testing = drawing, tabs, selection by pointer / D-pad / physical key, values, list, Reset,
//! Back, hover safety, rendering states, sheet caching and GX validity, cost) and the runtime previews in
//! out/m85-shots. PC only: SoftDevice renders of the real MapRenderer path; 16:9 uses the Wii EFB model (640 EFB
//! columns for 854 logical ones). Not photos of a Wii.
use super::*;
use crate::controls::bit;
use crate::gamepad::Profile;
use crate::usb_keys::{self as uk, Section, SECTIONS, USB_KEYS};
use wiiflash_gx::soft::SoftDevice;

const ART_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), r"\assets\mapping\art");  // SWFii repo: the owner artwork
const WIDE_SCALE: f32 = 640.0 / 854.0;

fn assets(wide: bool) -> KbAssets {
    kb_asset_candidates(wide)[0]
}
fn layout(wide: bool) -> KbLayout {
    parse_kb_layout(kb_embedded_layout(&assets(wide))).unwrap()
}
fn usb_profile() -> Profile {
    let mut p = Profile::default();
    p.device = 6;
    p
}
fn editor(wide: bool) -> KbEditor {
    let p = usb_profile();
    KbEditor::new(layout(wide), p.clone(), p, HighlightColor::Red, "g")
}
fn center(r: Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}
fn frame(ed: &mut KbEditor, down: u32, held: u32, p: Option<(f32, f32)>) -> MapAction {
    ed.update(&MapInput { down, held, pointer: p })
}
/// A deliberate move onto `p` (from 30 px below): pointer navigation takes over.
fn point(ed: &mut KbEditor, p: (f32, f32)) {
    frame(ed, 0, 0, Some((p.0, p.1 + 30.0)));
    frame(ed, 0, 0, Some(p));
}
fn press(ed: &mut KbEditor, b: u32, p: Option<(f32, f32)>) -> MapAction {
    let a = frame(ed, b, b, p);
    frame(ed, 0, 0, p);
    a
}
fn click(ed: &mut KbEditor, p: (f32, f32)) -> MapAction {
    point(ed, p);
    press(ed, bit::A, Some(p))
}
fn key_center(ed: &KbEditor, code: u8) -> (f32, f32) {
    center(ed.geom.key_rect(code).unwrap().1)
}

// ------------------------------------------------------------------ assets and layout
#[test]
fn m85_layouts_parse_with_the_six_regions_and_both_artwork_names() {
    for wide in [false, true] {
        let a = assets(wide);
        let l = layout(wide);
        assert_eq!(l.canvas, a.canvas);
        assert!(kb_background_matches(&l.background_file, &a), "{wide}: {}", l.background_file);
        let dx = if wide { 107.0 } else { 0.0 };
        assert_eq!((l.tabs.x, l.tabs.y, l.tabs.w, l.tabs.h), (30.0 + dx, 100.0, 580.0, 32.0));
        assert_eq!((l.keys.x, l.keys.y, l.keys.w, l.keys.h), (30.0 + dx, 140.0, 580.0, 180.0));
        assert_eq!((l.assign.x, l.assign.y, l.assign.w, l.assign.h), (30.0 + dx, 328.0, 580.0, 45.0));
        assert_eq!((l.back.x, l.reset.x, l.save.x), (63.0 + dx, 241.0 + dx, 413.0 + dx));
    }
    // the 4:3 JSON still names the artwork "example 5.png" (accepted only for 4:3); the 16:9 one the new file
    assert_eq!(layout(false).background_file, KB_BACKGROUND_4X3_ALIAS);
    assert_eq!(layout(true).background_file, KB_BACKGROUND_16X9);
    assert!(!kb_background_matches(KB_BACKGROUND_4X3_ALIAS, &assets(true)));
    assert!(kb_background_matches(KB_BACKGROUND_4X3, &assets(false)));
    // the built-in copies are byte-identical to the Coordinate Editor exports
    for (name, text) in [(KB_LAYOUT_4X3, kb_embedded_layout(&assets(false))), (KB_LAYOUT_16X9, kb_embedded_layout(&assets(true)))] {
        let disk = std::fs::read_to_string(format!(r"E:\SWFii_Coordinate_Editor\projects\{name}")).unwrap();
        assert_eq!(disk, text, "{name}");
    }
}

#[test]
fn m85_malformed_layouts_are_rejected() {
    let good = kb_embedded_layout(&assets(false)).to_string();
    let bad = [
        good.replace("\"keyboard_keys_region\"", "\"keyboard_keys\""),
        good.replace("\"swfii-layout\"", "\"other\""),
        good.replace("\"width\": 640", "\"width\": 800"),
        good.replace("\"rectangle\"", "\"point\""),
        good.replace("\"y\": 328", "\"y\": 300"), // assignment overlaps the keys
        "{".to_string(),
    ];
    for (i, b) in bad.iter().enumerate() {
        assert!(parse_kb_layout(b).is_err(), "case {i} accepted");
    }
}

#[test]
fn m85_the_layout_is_generated_from_the_json_regions() {
    // moving the keys region moves every key with it (nothing is hard-coded to the artwork)
    let mut l = layout(false);
    let g0 = kb_geom(l.clone());
    l.keys.x += 10.0;
    l.keys.y += 4.0;
    let g1 = kb_geom(l);
    for s in [Section::Main, Section::Nav] {
        for (a, b) in g0.keys(s).iter().zip(g1.keys(s)) {
            assert_eq!((b.rect.x - a.rect.x, b.rect.y - a.rect.y), (10.0, 4.0));
        }
    }
}

#[test]
fn m85_every_key_is_inside_its_region_separate_and_proportional() {
    for wide in [false, true] {
        let g = kb_geom(layout(wide));
        let region = g.layout.keys;
        let mut count = 0;
        for s in SECTIONS {
            let keys = g.keys(s);
            let (ux, uy) = g.unit[s.index()];
            assert!(ux >= 34.0 && uy >= 30.0, "{s:?}: unit {ux} x {uy} too small to point at");
            for (i, a) in keys.iter().enumerate() {
                let d = uk::find(a.code).unwrap();
                assert!(a.rect.x >= region.x && a.rect.right() <= region.right() && a.rect.y >= region.y && a.rect.bottom() <= region.bottom(), "{} outside", d.name);
                assert!(a.rect.w >= 26.0 && a.rect.h >= 26.0, "{} is {}x{}", d.name, a.rect.w, a.rect.h);
                assert_eq!((a.rect.x.fract(), a.rect.y.fract(), a.rect.w.fract(), a.rect.h.fract()), (0.0, 0.0, 0.0, 0.0), "{}: whole pixels", d.name);
                // width follows the unit size (1u keys equal, 2u Backspace about double)
                let want = d.w * ux - KB_GAP;
                assert!((a.rect.w - want).abs() <= 1.0, "{}: {} vs {want}", d.name, a.rect.w);
                for b in &keys[i + 1..] {
                    assert!(!overlaps(a.rect.inset(-1.0, -1.0), b.rect), "{} and {} touch", d.name, uk::find(b.code).unwrap().name);
                }
                count += 1;
            }
        }
        assert_eq!(count, USB_KEYS.len());
        let r = |c| g.key_rect(c).unwrap().1;
        // Number Pad: tall + and Enter, double-width 0
        assert!(r(87).h > 1.8 * r(84).h && r(88).h > 1.8 * r(84).h && r(98).w > 1.8 * r(99).w);
        // inverted T: Up above Down, Left / Right beside Down, bigger than F-keys
        assert_eq!(center(r(82)).0, center(r(81)).0);
        assert!(r(82).bottom() < r(81).y && center(r(80)).1 == center(r(81)).1 && center(r(79)).1 == center(r(81)).1);
        assert!(r(82).w > r(58).w);
        // main keyboard: Space the widest, modifier row has all eight keys
        assert!(g.keys(Section::Main).iter().all(|k| k.code == 44 || k.rect.w < r(44).w));
        let bottom: Vec<u8> = { let mut v: Vec<_> = g.keys(Section::Main).iter().filter(|k| (k.rect.y - r(44).y).abs() < 1.0).collect(); v.sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x)); v.iter().map(|k| k.code).collect() };
        assert_eq!(bottom, vec![224, 227, 226, 44, 230, 231, 101, 228]);
    }
}

#[test]
fn m85_key_table_is_unique_and_complete() {
    let mut codes: Vec<u8> = USB_KEYS.iter().map(|k| k.code).collect();
    codes.sort();
    let n = codes.len();
    codes.dedup();
    assert_eq!(codes.len(), n, "duplicate key codes");
    let names: std::collections::HashSet<_> = USB_KEYS.iter().map(|k| k.name).collect();
    assert_eq!(names.len(), n, "duplicate key names");
    for c in (4..=29).chain(30..=39).chain(58..=69).chain(73..=82).chain(84..=99).chain(224..=231) {
        assert!(uk::find(c).is_some(), "key {c} missing");
    }
    // F-keys and Esc on the Navigation tab, letters on Main, Num Lock on the Number Pad
    assert_eq!(uk::find(58).unwrap().section, Section::Nav);
    assert_eq!(uk::find(4).unwrap().section, Section::Main);
    assert_eq!(uk::find(83).unwrap().section, Section::Numpad);
}

#[test]
fn m85_legends_fit_their_keys_and_tabs() {
    for wide in [false, true] {
        let g = kb_geom(layout(wide));
        for s in SECTIONS {
            for k in g.keys(s) {
                let d = uk::find(k.code).unwrap();
                for (text, font, x, y) in legend_parts(&g, s, d, k.rect) {
                    let (x0, y0, x1, y1) = ink_bounds(font_of(font), text).unwrap();
                    let (l, t, r, b) = (x + x0 as f32, y + y0 as f32, x + x1 as f32 + 1.0, y + y1 as f32 + 1.0);
                    assert!(l >= k.rect.x + 2.0 && r <= k.rect.right() - 2.0 && t >= k.rect.y + 2.0 && b <= k.rect.bottom() - 2.0, "{wide} {}: '{text}' font {font} ink {l},{t},{r},{b} key {:?}", d.name, k.rect);
                }
            }
            let (cf, wf, _, short) = g.fonts[s.index()];
            println!("{wide} {s:?}: unit {:?}, char font {cf}, word font {wf}, short legends {short}", g.unit[s.index()]);
        }
        for (i, t) in g.tabs.iter().enumerate() {
            let s = SECTIONS[i];
            let f = button_label_font(s.label(), *t);
            let w = ink_bounds(font_of(f), s.label()).map(|b| (b.2 - b.0 + 1) as f32).unwrap();
            assert!(w <= t.w - 0.6 * t.h || ink_bounds(font_of(f), s.short()).map(|b| (b.2 - b.0 + 1) as f32).unwrap() <= t.w - 0.6 * t.h, "tab {i}");
        }
    }
}

// ------------------------------------------------------------------ interaction
#[test]
fn m85_hit_test_matches_the_drawn_keys() {
    for wide in [false, true] {
        let mut ed = editor(wide);
        for s in SECTIONS {
            ed.switch_section(s);
            for k in ed.geom.keys(s).to_vec() {
                let r = k.rect;
                for q in [center(r), (r.x + 1.0, r.y + 1.0), (r.right() - 1.0, r.bottom() - 1.0)] {
                    assert_eq!(ed.hit(q.0, q.1), KbHit::Key(k.code), "{wide} {s:?} {}", k.code);
                }
                // the gap just beside a key is not that key
                assert_ne!(ed.hit(r.right() + 1.0, center(r).1), KbHit::Key(k.code));
            }
            // keys of the other sections are not hit
            for o in SECTIONS.iter().filter(|o| **o != s) {
                for k in ed.geom.keys(*o) {
                    let c = center(k.rect);
                    assert!(!matches!(ed.hit(c.0, c.1), KbHit::Key(x) if x == k.code && ed.geom.keys(s).iter().all(|m| m.code != x)));
                }
            }
        }
    }
}

#[test]
fn m85_tabs_switch_sections_and_keep_unsaved_edits() {
    let mut ed = editor(false);
    assert_eq!(ed.section, Section::Main);
    let q = key_center(&ed, 26);
    click(&mut ed, q);
    assert_eq!(ed.selected, Some(26));
    ed.cycle(1);
    let w = ed.value(26);
    assert_ne!(w, KbValue::Default);
    let t = center(ed.geom.tabs[2]);
    click(&mut ed, t);
    assert_eq!(ed.section, Section::Numpad);
    let q = key_center(&ed, 95);
    click(&mut ed, q);
    ed.set_value(95, KbValue::Bind(Binding::key(82)));
    let q = center(ed.geom.tabs[0]);
    click(&mut ed, q);
    assert_eq!((ed.section, ed.value(26), ed.value(95)), (Section::Main, w, KbValue::Bind(Binding::key(82))));
    assert!(ed.changed());
}

#[test]
fn m85_physical_key_selects_and_switches_tab_without_changing_anything() {
    let mut ed = editor(true);
    let before = ed.edit.clone();
    for code in [58u8, 26, 95, 83, 227, 82, 98] {
        ed.physical_key(code);
        assert_eq!(ed.selected, Some(code));
        assert_eq!(ed.section, uk::find(code).unwrap().section);
        assert_eq!(ed.edit, before, "a physical key never changes a mapping");
    }
    // Enter / Esc / Backspace only select (never Save / Back)
    for code in [40u8, 41, 42] {
        ed.physical_key(code);
        assert_eq!(ed.selected, Some(code));
        assert_eq!(ed.modal, KbModal::None);
    }
    // unknown key: a note, selection unchanged
    ed.physical_key(200);
    assert_eq!(ed.selected, Some(42));
    assert!(ed.note.is_some());
    // ignored while the list or the question is open
    ed.open_list();
    ed.physical_key(4);
    assert_eq!(ed.selected, Some(42));
    assert!(matches!(ed.modal, KbModal::List(_)));
}

#[test]
fn m85_arrows_and_list_change_only_the_selected_key() {
    let mut ed = editor(false);
    // no selection: the assignment controls do not exist
    let a = ed.geom.assign;
    assert_eq!(ed.hit(center(a.field).0, center(a.field).1), KbHit::None);
    let q = key_center(&ed, 26);
    click(&mut ed, q);
    click(&mut ed, center(a.right));
    assert_eq!(ed.value(26), KbValue::Bind(NONE));
    click(&mut ed, center(a.left));
    assert_eq!(ed.value(26), KbValue::Default);
    click(&mut ed, center(a.left));
    assert_eq!(ed.value(26), KbValue::Bind(MOUSE_RIGHT));
    // the key's own input is never a separate entry: cycling W never stores W -> W
    let mut seen = Vec::new();
    for _ in 0..kb_quick().len() + 2 {
        ed.cycle(1);
        seen.push(ed.value(26));
        assert_ne!(ed.edit.usb_override(26), Some(Binding::key(26)));
    }
    // the list: choose Up Arrow
    ed.set_value(26, KbValue::Default);
    click(&mut ed, center(a.field));
    let KbModal::List(m) = ed.modal.clone() else { panic!("list not open") };
    assert_eq!((m.cat, m.item), (0, 0), "opens on the current value (Default)");
    point(&mut ed, center(kb_category_rect(1)));
    press(&mut ed, bit::A, Some(center(kb_category_rect(1))));
    let items = kb_category_items(1);
    let k = items.iter().position(|v| *v == KbValue::Bind(Binding::key(82))).unwrap();
    let q = center(list_item_rect(k));
    point(&mut ed, q);
    press(&mut ed, bit::A, Some(q));
    assert_eq!(ed.modal, KbModal::None);
    assert_eq!(ed.value(26), KbValue::Bind(Binding::key(82)));
    assert_eq!(ed.edit.usb_map.len(), 1, "only the selected key changed");
}

#[test]
fn m85_every_list_value_is_sendable_and_named() {
    let mut all = Vec::new();
    for c in 0..KB_CATEGORIES.len() {
        let items = kb_category_items(c);
        assert!(!items.is_empty(), "{}", KB_CATEGORIES[c]);
        for v in items {
            if let KbValue::Bind(b) = v {
                for k in b.keys.iter().filter(|k| **k != 0) {
                    assert!(crate::keyboard::descriptor(*k, 0, 0).is_some());
                    assert!(![70u8, 101, 227, 231, 83, 71].contains(k), "no-Flash / lock key offered as a target");
                }
            }
            let (full, short) = kb_value_names(26, v);
            assert!(!full.is_empty() && !short.is_empty());
            all.push(v);
        }
    }
    let n = all.len();
    let mut d = all.clone();
    d.dedup();
    assert_eq!(d.len(), n);
    assert!(all.contains(&KbValue::Default) && all.contains(&KbValue::Bind(NONE)) && all.contains(&KbValue::Bind(MOUSE_LEFT)));
    assert_eq!(kb_value_names(26, KbValue::Default).0, "Default (W)");
    assert_eq!(kb_value_names(227, KbValue::Default).0, "Default (no game key)");
}

#[test]
fn m85_reset_back_and_save() {
    let mut ed = editor(false);
    ed.set_value(26, KbValue::Bind(Binding::key(82)));
    ed.set_value(95, KbValue::Bind(NONE));
    ed.set_value(58, KbValue::Bind(MOUSE_LEFT));
    let r = center(ed.geom.layout.reset);
    click(&mut ed, r);
    assert!(ed.edit.usb_map.is_empty(), "Reset restores all three sections");
    assert!(!ed.changed());
    // Back with changes asks; Continue Editing keeps them; Discard leaves without them
    ed.set_value(4, KbValue::Bind(NONE));
    let b = center(ed.geom.layout.back);
    assert_eq!(click(&mut ed, b), MapAction::Redraw);
    assert_eq!(ed.modal, KbModal::Unsaved(2));
    let dx = ed.geom.content_dx();
    let q = (center(unsaved_rect(2)).0 + dx, center(unsaved_rect(2)).1);
    point(&mut ed, q);
    press(&mut ed, bit::A, Some(q));
    assert_eq!(ed.modal, KbModal::None);
    assert_eq!(ed.value(4), KbValue::Bind(NONE));
    click(&mut ed, b);
    let q = (center(unsaved_rect(1)).0 + dx, center(unsaved_rect(1)).1);
    point(&mut ed, q);
    assert_eq!(press(&mut ed, bit::A, Some(q)), MapAction::Exit);
    // Save returns the profile with only the overrides
    let mut ed = editor(true);
    ed.set_value(26, KbValue::Bind(Binding::key(82)));
    let s = center(ed.geom.layout.save);
    let MapAction::Save(p) = click(&mut ed, s) else { panic!("no save") };
    assert_eq!(p.usb_map, vec![(26, Binding::key(82))]);
    assert_eq!(Profile::decode(&p.encode()), Some(p));
    // B without changes leaves at once
    let mut ed = editor(false);
    assert_eq!(press(&mut ed, bit::B, None), MapAction::Exit);
}

#[test]
fn m85_hover_focus_and_selection_are_separate() {
    let mut ed = editor(false);
    let w = key_center(&ed, 26);
    click(&mut ed, w);
    // move to another key: hover follows, selection stays
    let q = key_center(&ed, 4);
    point(&mut ed, q);
    assert_eq!((ed.hover, ed.selected), (KbHit::Key(4), Some(26)));
    // leave the keys: no hover; A over empty space does nothing
    let empty = (ed.geom.layout.keys.x + 2.0, ed.geom.layout.keys.y + 2.0);
    point(&mut ed, empty);
    assert_eq!(ed.hover, KbHit::None);
    let before = (ed.edit.clone(), ed.selected, ed.section, ed.modal.clone());
    press(&mut ed, bit::A, Some(empty));
    assert_eq!(before, (ed.edit.clone(), ed.selected, ed.section, ed.modal.clone()));
    // no pointer (IR lost): A does nothing in pointer mode
    frame(&mut ed, 0, 0, None);
    press(&mut ed, bit::A, None);
    assert_eq!(before, (ed.edit.clone(), ed.selected, ed.section, ed.modal.clone()));
    // the first D-pad press only switches to directional mode (focus from the last hover target), never moves
    let q = key_center(&ed, 7);
    point(&mut ed, q);
    let q = key_center(&ed, 7);
    assert_eq!(press(&mut ed, bit::RIGHT, Some(q)), MapAction::Redraw);
    assert_eq!((ed.nav, ed.focus), (Nav::Directional, KbFocus::Key(7)));
    let q = key_center(&ed, 7);
    press(&mut ed, bit::RIGHT, Some(q));
    assert_eq!(ed.focus, KbFocus::Key(9), "D moves right to F");
    // the selected key is still W; A selects the focused key
    assert_eq!(ed.selected, Some(26));
    let q = key_center(&ed, 7);
    press(&mut ed, bit::A, Some(q));
    assert_eq!(ed.selected, Some(9));
    // a small pointer jitter keeps directional mode; a real move returns to the pointer
    let c = key_center(&ed, 7);
    frame(&mut ed, 0, 0, Some((c.0 + 4.0, c.1)));
    assert_eq!(ed.nav, Nav::Directional);
    frame(&mut ed, 0, 0, Some((c.0 + 40.0, c.1)));
    assert_eq!(ed.nav, Nav::Pointer);
}

#[test]
fn m85_modal_transitions_never_let_one_press_act_twice() {
    let mut ed = editor(false);
    let q = key_center(&ed, 26);
    click(&mut ed, q);
    let f = center(ed.geom.assign.field);
    point(&mut ed, f);
    // A held across the list opening: the list never receives it
    frame(&mut ed, bit::A, bit::A, Some(f));
    assert!(matches!(ed.modal, KbModal::List(_)));
    for _ in 0..5 {
        frame(&mut ed, 0, bit::A, Some(f));
    }
    assert!(matches!(ed.modal, KbModal::List(_)));
    assert_eq!(ed.value(26), KbValue::Default);
    frame(&mut ed, 0, 0, Some(f));
    press(&mut ed, bit::B, Some(f));
    assert_eq!(ed.modal, KbModal::None);
    assert_eq!(ed.value(26), KbValue::Default, "B cancels without a change");
}

#[test]
fn m85_dpad_reaches_every_key_and_control_in_every_section() {
    for wide in [false, true] {
        let mut ed = editor(wide);
        ed.select(26);
        ed.nav = Nav::Directional;
        for s in SECTIONS {
            ed.switch_section(s);
            let start = KbFocus::Tab(s.index());
            let mut seen = vec![start];
            let mut todo = vec![start];
            while let Some(f) = todo.pop() {
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let n = ed.move_focus(f, dx, dy);
                    if !seen.contains(&n) {
                        seen.push(n);
                        todo.push(n);
                    }
                }
            }
            for k in ed.geom.keys(s) {
                assert!(seen.contains(&KbFocus::Key(k.code)), "{wide} {s:?}: key {} unreachable", uk::find(k.code).unwrap().name);
            }
            for f in [KbFocus::Field, KbFocus::Back, KbFocus::Reset, KbFocus::Save, KbFocus::Tab(0), KbFocus::Tab(1), KbFocus::Tab(2)] {
                assert!(seen.contains(&f), "{wide} {s:?}: {f:?} unreachable");
            }
            // moves are sensible: right of Q is W, below Q is A-row, left of Right Arrow is Down
            if s == Section::Main {
                assert_eq!(ed.key_neighbor(20, 1, 0), Some(26));
                assert_eq!(ed.key_neighbor(20, 0, 1), Some(4));
                assert_eq!(ed.key_neighbor(4, 0, -1), Some(20));
            }
            if s == Section::Nav {
                assert_eq!(ed.key_neighbor(79, -1, 0), Some(81));
                assert_eq!(ed.key_neighbor(81, 0, -1), Some(82));
            }
        }
    }
}

#[test]
fn m85_left_right_on_the_field_cycle_the_value() {
    let mut ed = editor(false);
    ed.select(26);
    ed.nav = Nav::Directional;
    ed.focus = KbFocus::Field;
    press(&mut ed, bit::RIGHT, None);
    assert_eq!(ed.value(26), KbValue::Bind(NONE));
    press(&mut ed, bit::LEFT, None);
    assert_eq!(ed.value(26), KbValue::Default);
    press(&mut ed, bit::A, None);
    assert!(matches!(ed.modal, KbModal::List(_)));
}

// ------------------------------------------------------------------ rendering
fn device(wide: bool) -> SoftDevice {
    let mut d = SoftDevice::new(640, 480);
    if wide {
        d.x_scale = WIDE_SCALE;
    }
    d
}
fn bg(wide: bool) -> TexImage {
    let a = assets(wide);
    background_for(&std::fs::read(format!(r"{ART_DIR}\{}", a.background)).unwrap(), a.canvas).unwrap()
}
fn render(ed: &KbEditor, wide: bool) -> Vec<u8> {
    let mut dev = device(wide);
    let mut r = MapRenderer::with_canvas(&mut dev, Some(bg(wide)), assets(wide).canvas);
    r.draw_kb(&mut dev, ed);
    dev.rgb_bytes()
}
fn px(img: &[u8], x: f32, y: f32, wide: bool) -> [u8; 3] {
    let x = if wide { (x * WIDE_SCALE) as u32 } else { x as u32 };
    let i = ((y as u32 * 640 + x) * 3) as usize;
    [img[i], img[i + 1], img[i + 2]]
}
fn luma(c: [u8; 3]) -> f32 {
    0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32
}

#[test]
fn m85_key_states_look_different() {
    for wide in [false, true] {
        let mut ed = editor(wide);
        let probe = |ed: &KbEditor, img: &[u8], code: u8| {
            let r = ed.geom.key_rect(code).unwrap().1;
            px(img, r.x + 4.0, r.y + r.h * 0.75, wide)
        };
        let normal = render(&ed, wide);
        let n = probe(&ed, &normal, 26);
        assert!(luma(n) > 190.0, "{wide}: silver face {n:?}");
        // selected: a dark key
        ed.select(26);
        let sel = render(&ed, wide);
        assert!(luma(probe(&ed, &sel, 26)) < 110.0, "{wide}: selected {:?}", probe(&ed, &sel, 26));
        // hover: an accent (red) tint, unlike both
        let mut ed2 = editor(wide);
        let q = key_center(&ed2, 26);
        point(&mut ed2, q);
        let hov = render(&ed2, wide);
        let h = probe(&ed2, &hov, 26);
        assert!(h[0] as i32 - h[2] as i32 > 25 && luma(h) > 110.0, "{wide}: hover {h:?}");
        // customised: a marker at the bottom centre that the plain key does not have
        let mut ed3 = editor(wide);
        ed3.set_value(4, KbValue::Bind(Binding::key(80)));
        let cus = render(&ed3, wide);
        let m = custom_mark_rect(ed3.geom.key_rect(4).unwrap().1);
        let (cx, cy) = (m.x + m.w / 2.0, m.y + 1.5);
        assert_ne!(px(&cus, cx, cy, wide), px(&normal, cx, cy, wide), "{wide}: marker");
        // no-Flash-key keys (Windows) have a greyer face than ordinary ones
        let win = probe(&ed, &normal, 227);
        assert!(luma(win) < luma(n) - 10.0, "{wide}: {win:?} vs {n:?}");
        // the active tab is dark, the others silver
        let t0 = center(ed.geom.tabs[0]);
        let t1 = ed.geom.tabs[1];
        assert!(luma(px(&normal, ed.geom.tabs[0].x + 14.0, t0.1 + 6.0, wide)) < 110.0);
        assert!(luma(px(&normal, t1.x + 14.0, t0.1 + 6.0, wide)) > 150.0);
    }
}

#[test]
fn m85_artwork_outside_the_generated_regions_is_unchanged() {
    for wide in [false, true] {
        let ed = editor(wide);
        let img = render(&ed, wide);
        let mut d = device(wide);
        let mut r = MapRenderer::with_canvas(&mut d, Some(bg(wide)), assets(wide).canvas);
        // the artwork alone: an editor whose regions are drawn nowhere is not possible, so compare against the
        // background texture drawn by the same path with nothing else (the heading and logo above y = 96)
        r.draw_kb(&mut d, &ed);
        let same = d.rgb_bytes();
        assert_eq!(img, same, "{wide}: rendering is deterministic");
        let a = assets(wide);
        let png = image_rgb(&std::fs::read(format!(r"{ART_DIR}\{}", a.background)).unwrap());
        let (cw, _) = a.canvas;
        for y in [20u32, 60, 90] {
            for x in (0..cw).step_by(37) {
                if wide {
                    continue; // EFB columns differ from source columns (resampled); 4:3 is checked pixel for pixel
                }
                let i = ((y * cw + x) * 3) as usize;
                assert_eq!(px(&img, x as f32, y as f32, false), [png[i], png[i + 1], png[i + 2]], "4:3 heading at {x},{y}");
            }
        }
    }
}
fn image_rgb(png: &[u8]) -> Vec<u8> {
    let d = png::Decoder::new(std::io::Cursor::new(png));
    let mut r = d.read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    match info.color_type {
        png::ColorType::Rgb => buf,
        png::ColorType::Rgba => buf.chunks(4).flat_map(|c| [c[0], c[1], c[2]]).collect(),
        t => panic!("{t:?}"),
    }
}

/// Counts draws and vertices, checks every draw with the Wii GX path's validator, and forwards to a SoftDevice.
struct Counting {
    inner: SoftDevice,
    draws: u32,
    verts: u32,
    textured: u32,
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
        self.textured += !p.tex.is_null() as u32;
        self.inner.draw(p, v)
    }
    fn end_frame(&mut self) {
        self.inner.end_frame()
    }
}

#[test]
fn m85_sheet_is_made_once_per_section_and_frames_upload_nothing() {
    for wide in [false, true] {
        let mut ed = editor(wide);
        let mut dev = Counting { inner: device(wide), draws: 0, verts: 0, textured: 0, flushes: 0 };
        let mut r = MapRenderer::with_canvas(&mut dev, Some(bg(wide)), assets(wide).canvas);
        let cost = |ed: &KbEditor, r: &mut MapRenderer, dev: &mut Counting| {
            r.draw_kb(dev, ed);
            r.draw_kb(dev, ed);
            let (d0, v0, t0, f0) = (dev.draws, dev.verts, dev.textured, dev.flushes);
            let t = std::time::Instant::now();
            r.draw_kb(dev, ed);
            let us = t.elapsed().as_secs_f64() * 1e6;
            (dev.draws - d0, dev.verts - v0, dev.textured - t0, dev.flushes - f0, us)
        };
        ed.select(26);
        let q = key_center(&ed, 4);
        point(&mut ed, q);
        ed.set_value(7, KbValue::Bind(NONE));
        for s in SECTIONS {
            ed.switch_section(s);
            let c = cost(&ed, &mut r, &mut dev);
            println!("{wide} {s:?}: per frame draws {}, vertices {}, textured {}, uploads {}, {:.0} us (PC SoftDevice incl. raster); sheet {} KiB, sheets made {}", c.0, c.1, c.2, c.3, c.4, r.kb_bytes() / 1024, r.kb_sheet_builds());
            assert_eq!(c.3, 0, "{wide} {s:?}: no texture made or uploaded per frame");
            assert!(c.0 <= 80, "{wide} {s:?}: {} draws", c.0);
            assert!(c.1 <= 9000, "{wide} {s:?}: {} vertices", c.1);
            assert!(r.kb_bytes() <= 512 * 1024, "{wide}: sheet {} bytes", r.kb_bytes());
        }
        assert_eq!(r.kb_sheet_builds(), 3, "one sheet per tab change");
        // returning to a tab rebuilds only that one sheet (one at a time: bounded memory)
        ed.switch_section(Section::Main);
        r.draw_kb(&mut dev, &ed);
        assert_eq!(r.kb_sheet_builds(), 4);
        // sheet build time (CPU raster), PC release build
        let g = &ed.geom;
        let efb = if wide { Some((WIDE_SCALE, 0.0)) } else { None };
        let t = std::time::Instant::now();
        for s in SECTIONS {
            build_sheet(g, s, efb);
        }
        println!("{wide}: three sheets built in {:.1} ms on this PC", t.elapsed().as_secs_f64() * 1e3);
    }
}

#[test]
fn m85_widescreen_sheet_sits_on_whole_efb_columns() {
    let ed = editor(true);
    let sh = build_sheet(&ed.geom, Section::Main, Some((WIDE_SCALE, 0.0)));
    let col = sh.x * WIDE_SCALE;
    assert!((col - col.round()).abs() < 1e-3, "sheet origin at EFB column {col}");
    assert_eq!(sh.w % 4, 0);
    assert!((sh.w as f32) < ed.geom.layout.keys.w * WIDE_SCALE + 8.0, "sheet made at EFB width");
}

// ------------------------------------------------------------------ previews (out/m85-shots)
fn save_png(name: &str, rgb: &[u8], w: u32, h: u32) {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m85-suite"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(dir.join(name)).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgb).unwrap();
}
/// 16:9 as the TV shows it: the 640-column EFB stretched back to 854 (linear).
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
fn shot(name: &str, ed: &KbEditor, wide: bool) {
    let img = render(ed, wide);
    if wide {
        save_png(&name.replace(".png", "_efb640.png"), &img, 640, 480);
        save_png(name, &tv(&img), 854, 480);
    } else {
        save_png(name, &img, 640, 480);
    }
}
fn customised(ed: &mut KbEditor) {
    for (code, v) in [(26u8, KbValue::Bind(Binding::key(82))), (4, KbValue::Bind(Binding::key(80))), (22, KbValue::Bind(Binding::key(81))), (7, KbValue::Bind(Binding::key(79))), (57, KbValue::Bind(NONE)), (44, KbValue::Bind(MOUSE_LEFT)), (58, KbValue::Bind(Binding::key(41))), (95, KbValue::Bind(Binding::key(29)))] {
        ed.set_value(code, v);
    }
}

#[test]
fn m85_runtime_previews() {
    for wide in [false, true] {
        let tag = if wide { "16x9" } else { "4x3" };
        for s in SECTIONS {
            let mut ed = editor(wide);
            ed.switch_section(s);
            let n = ["main", "nav", "numpad"][s.index()];
            shot(&format!("kb_{tag}_{n}_default.png"), &ed, wide);
            customised(&mut ed);
            let sel = [26u8, 82, 95][s.index()];
            ed.select(sel);
            shot(&format!("kb_{tag}_{n}_selected_customised.png"), &ed, wide);
        }
        let mut ed = editor(wide);
        let q = key_center(&ed, 26);
        point(&mut ed, q);
        shot(&format!("kb_{tag}_main_hover.png"), &ed, wide);
        let mut ed = editor(wide);
        customised(&mut ed);
        ed.select(26);
        let q = key_center(&ed, 4);
        point(&mut ed, q);
        shot(&format!("kb_{tag}_main_selected_and_hover.png"), &ed, wide);
        let mut ed = editor(wide);
        ed.select(26);
        ed.nav = Nav::Directional;
        ed.focus = KbFocus::Field;
        shot(&format!("kb_{tag}_dpad_focus_field.png"), &ed, wide);
        ed.focus = KbFocus::Key(7);
        shot(&format!("kb_{tag}_dpad_focus_key.png"), &ed, wide);
        let mut ed = editor(wide);
        let q = center(ed.geom.tabs[1]);
        point(&mut ed, q);
        shot(&format!("kb_{tag}_tab_hover.png"), &ed, wide);
        let mut ed = editor(wide);
        let q = center(ed.geom.layout.save);
        point(&mut ed, q);
        shot(&format!("kb_{tag}_save_hover.png"), &ed, wide);
        let mut ed = editor(wide);
        customised(&mut ed);
        ed.physical_key(95);
        shot(&format!("kb_{tag}_physical_key_numpad7.png"), &ed, wide);
        let mut ed = editor(wide);
        customised(&mut ed);
        ed.select(26);
        ed.open_list();
        shot(&format!("kb_{tag}_list.png"), &ed, wide);
        let mut ed = editor(wide);
        customised(&mut ed);
        ed.back();
        shot(&format!("kb_{tag}_unsaved.png"), &ed, wide);
        let mut ed = editor(wide);
        customised(&mut ed);
        ed.reset();
        shot(&format!("kb_{tag}_reset_note.png"), &ed, wide);
        let mut ed = editor(wide);
        ed.set_connected(true);
        shot(&format!("kb_{tag}_connected_no_selection.png"), &ed, wide);
        let mut ed = editor(wide);
        ed.select(227);
        shot(&format!("kb_{tag}_win_key_default.png"), &ed, wide);
    }
    // 16:9 sheet at design resolution (bilinear GPU scale) for the readability comparison
    let ed = editor(true);
    let mut dev = device(true);
    let mut r = MapRenderer::with_canvas(&mut dev, Some(bg(true)), assets(true).canvas);
    r.efb_text_enabled = false;
    r.draw_kb(&mut dev, &ed);
    save_png("kb_16x9_main_default_design_res_bilinear_efb640.png", &dev.rgb_bytes(), 640, 480);
    save_png("kb_16x9_main_default_design_res_bilinear.png", &tv(&dev.rgb_bytes()), 854, 480);
}
