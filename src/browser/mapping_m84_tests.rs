//! Mission 84 tests: canonical compact callout labels (Vertical / Nunchuk), the illustration magnifier (activation
//! region, exclusions, state rules, interaction safety, geometry, confinement, lens text, stencil reset), the 16:9
//! EFB-aligned callout text, and the runtime previews in out/m84-shots. PC only: SoftDevice renders of the real
//! MapRenderer path. 16:9 renders use the Wii's EFB model (640 EFB columns, x scale 640 / 854, as
//! wgx_set_logical_width(854) does) unless a test says otherwise; they are not photos of a Wii.
use super::*;
use crate::gamepad::Profile;
use crate::menu::{apply_choice, Choice, Present};
use wiiflash_gx::soft::SoftDevice;

const ART_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), r"\assets\mapping\art");  // SWFii repo: the owner artwork
const WIDE_SCALE: f32 = 640.0 / 854.0;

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
fn bg(kind: MapKind, wide: bool) -> TexImage {
    let a = map_assets(kind, wide);
    background_for(&art_of(&a), a.canvas).unwrap()
}
/// As on the Wii: callout boxes measured on the artwork.
fn editor(kind: MapKind, wide: bool) -> MapEditor {
    let c = if kind == MapKind::Vertical { Choice::RemoteNunchuk } else { Choice::RemoteHorizontal };
    let p = profile(c);
    let ed = MapEditor::new(parse_layout(embedded_layout(&map_assets(kind, wide)), kind).unwrap(), p.clone(), p, HighlightColor::Red, "g");
    let mut ed = if kind == MapKind::Vertical { ed.with_popup(popup()) } else { ed };
    ed.measure_callouts(&bg(kind, wide));
    ed
}
fn vert(wide: bool) -> MapEditor {
    editor(MapKind::Vertical, wide)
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
fn press_at(ed: &mut MapEditor, b: u32, p: Option<(f32, f32)>) -> MapAction {
    let a = frame(ed, b, b, p);
    frame(ed, 0, 0, p);
    a
}
type State = (Profile, Modal, Focus, Option<String>);
fn state(ed: &MapEditor) -> State {
    (ed.edit.clone(), ed.modal.clone(), ed.focus, ed.note.clone())
}
fn all_values() -> Vec<Value> {
    let mut v: Vec<Value> = (0..CATEGORIES.len()).flat_map(category_items).map(Value::Bind).collect();
    v.push(Value::Pointer);
    v
}
fn key(c: u8) -> Value {
    Value::Bind(Binding::key(c))
}
/// Every callout box: (index, name, box). Rows without a callout (HOME) are skipped.
fn boxes(ed: &MapEditor) -> Vec<(usize, String, Rect)> {
    let n = ed.layout.rows.len();
    (0..n + ed.layout.nunchuk_callouts.len())
        .filter(|&i| i >= n || ed.layout.rows[i].callout.is_some())
        .filter_map(|i| {
            let name = if i < n { ROW_IDS[i].to_string() } else { format!("nunchuk_{}", NUNCHUK_IDS[i - n]) };
            ed.callout_rect(i).map(|r| (i, name, r))
        })
        .collect()
}
fn row_of(id: &str) -> usize {
    ROW_IDS.iter().position(|r| *r == id).unwrap()
}
/// Illustration points (4:3 design; + content_dx on 16:9), all over no control.
fn spots(ed: &MapEditor) -> Vec<(&'static str, (f32, f32))> {
    let dx = content_dx(&ed.layout);
    vec![
        ("nunchuk", (64.0 + dx, 260.0)),
        ("wiimote front (D-pad)", (174.0 + dx, 178.0)),
        ("wiimote front (1 / 2)", (174.0 + dx, 274.0)),
        ("wiimote rear (B)", (282.0 + dx, 200.0)),
        ("panel, empty", (120.0 + dx, 330.0)),
    ]
}
fn tex_px(t: &TexImage, x: u32, y: u32) -> [u8; 4] {
    wiiflash_gx::texels::tiled_texel(t.data.as_slice(), t.w, x, y)
}

// ------------------------------------------------------------------ canonical labels
#[test]
fn m84_canonical_labels_cover_every_value_are_distinct_and_fit_every_vertical_box() {
    let values = all_values();
    assert_eq!(values.len(), 86, "85 keys / mouse buttons / None, and Pointer");
    let mut seen: Vec<(String, Value)> = Vec::new();
    for v in &values {
        let s = canonical_label(*v).unwrap();
        let (x0, y0, x1, y1) = ink_bounds(micro_font(), &s).unwrap_or_else(|| panic!("{v:?}: no ink"));
        assert!(x1 - x0 + 1 <= CANONICAL_MAX_W, "{v:?} '{s}' is {} px wide", x1 - x0 + 1);
        assert!(y1 - y0 + 1 <= 5, "{s}");
        assert_eq!(s, s.to_uppercase(), "capitals only: {s}");
        if let Some((_, o)) = seen.iter().find(|(t, _)| *t == s) {
            panic!("'{s}' shown for both {o:?} and {v:?}");
        }
        seen.push((s, *v));
    }
    // The owner's table.
    for (v, want) in [
        (key(82), "UP"), (key(81), "DN"), (key(80), "LT"), (key(79), "RT"), (key(41), "ESC"), (key(40), "ENT"), (key(44), "SPC"),
        (Value::Bind(MOUSE_LEFT), "LMB"), (Value::Bind(MOUSE_RIGHT), "RMB"), (Value::Pointer, "PTR"), (key(225), "SHF"), (key(224), "CTL"),
        (key(226), "ALT"), (key(42), "BSP"), (key(76), "DEL"), (key(73), "INS"), (key(75), "PGU"), (key(78), "PGD"), (key(43), "TAB"),
        (Value::Bind(NONE), "--"),
        // The rest of the table (Mission 84).
        (key(229), "RSHF"), (key(228), "RCTL"), (key(230), "RALT"), (key(57), "CAP"), (key(74), "HOM"), (key(77), "END"),
        (key(58), "F1"), (key(69), "F12"), (key(4), "A"), (key(29), "Z"), (key(39), "0"), (key(30), "1"), (key(54), ","),
    ] {
        assert_eq!(canonical_label(v).as_deref(), Some(want), "{v:?}");
    }
    assert_eq!(canonical_label(Value::Reserved), None, "HOME stays empty");
    // Every value fits every Vertical box (4:3 and 16:9, rows and Nunchuk) without clipping, in the pixel font.
    for wide in [false, true] {
        let ed = vert(wide);
        let bx = boxes(&ed);
        assert_eq!(bx.len(), 16, "10 Remote + 6 Nunchuk callouts");
        for (_, name, b) in &bx {
            assert!(b.w >= CANONICAL_MAX_W as f32, "{wide} {name}: {b:?} narrower than the canonical limit");
            for v in &values {
                let t = canonical_callout(*v, *b).unwrap();
                assert!(!t.clipped && t.font == 5, "{wide} {name} {v:?}");
                assert!(t.ink.x >= b.x && t.ink.right() <= b.right() && t.ink.y >= b.y && t.ink.bottom() <= b.bottom(), "{wide} {name} {v:?} {t:?} {b:?}");
            }
        }
    }
}

#[test]
fn m84_one_label_per_value_in_every_box_both_aspects_fields_and_values_unchanged() {
    let values = all_values();
    let mut per_value: Vec<(Value, String)> = Vec::new();
    for wide in [false, true] {
        let mut ed = vert(wide);
        let rows: Vec<usize> = (0..11).filter(|&r| ed.layout.rows[r].callout.is_some() && ed.slots[r] != Slot::Home).collect();
        for v in &values {
            let Value::Bind(b) = *v else { continue };
            for &r in &rows {
                ed.set_binding(r, b);
            }
            for i in 0..6 {
                ed.set_nunchuk_binding(i, b);
            }
            let mut shown: Vec<String> = rows.iter().map(|&r| callout_display(&ed, r).unwrap()).collect();
            shown.extend((0..6).map(|i| nunchuk_callout_display(&ed, i).unwrap()));
            assert!(shown.iter().all(|s| *s == shown[0]), "{wide} {v:?}: {shown:?}");
            match per_value.iter().find(|(x, _)| x == v) {
                Some((_, s)) => assert_eq!(*s, shown[0], "{v:?}: same on 4:3 and 16:9"),
                None => per_value.push((*v, shown[0].clone())),
            }
        }
        // Left is LT and Right is RT everywhere; the right-hand fields keep their full names; only codes are stored.
        ed.set_binding(row_of("dpad_left"), Binding::key(80));
        ed.set_binding(row_of("dpad_right"), Binding::key(79));
        ed.set_binding(row_of("a"), Binding::key(80));
        assert_eq!(callout_display(&ed, row_of("dpad_left")).unwrap(), "LT");
        assert_eq!(callout_display(&ed, row_of("a")).unwrap(), "LT");
        assert_eq!(callout_display(&ed, row_of("dpad_right")).unwrap(), "RT");
        assert_eq!(field_display(&ed, row_of("dpad_left")), "Left");
        assert_eq!(field_display(&ed, row_of("dpad_right")), "Right");
        let enc = ed.edit.encode();
        assert!(!enc.contains("LT") && !enc.contains("RT") && !enc.contains("Left"), "only codes are stored: {enc}");
        assert_eq!(callout_text(&ed, HOME_ROW), None, "HOME callout stays empty");
    }
    // Horizontal keeps the M83 fitting (unchanged).
    let h = editor(MapKind::Horizontal, false);
    for (i, _, b) in boxes(&h) {
        let want = fit_callout(&callout_names(h.value(h.slots[i])), b).map(|t| t.text);
        assert_eq!(callout_display(&h, i), want, "Horizontal row {i}");
    }
}

#[test]
fn m84_chords_from_older_profiles_have_one_canonical_label() {
    let ctl_a = Binding { keys: [224, 4, 0, 0], mouse: 0 };
    assert_eq!(canonical_binding_label(ctl_a), "CTL+");
    let a_b = Binding { keys: [4, 5, 0, 0], mouse: 0 };
    assert_eq!(canonical_binding_label(a_b), "A+B");
    let up_lmb = Binding { keys: [82, 0, 0, 0], mouse: 1 };
    assert_eq!(canonical_binding_label(up_lmb), "UP+");
    for b in [ctl_a, a_b, up_lmb] {
        let s = canonical_binding_label(b);
        let (x0, _, x1, _) = ink_bounds(micro_font(), &s).unwrap();
        assert!(x1 - x0 + 1 <= CANONICAL_MAX_W, "{s}");
    }
}

// ------------------------------------------------------------------ the panel
#[test]
fn m84_panel_geometry_matches_the_artwork_in_4x3_and_16x9() {
    for wide in [false, true] {
        let ed = vert(wide);
        let t = bg(MapKind::Vertical, wide);
        let p = illustration_panel(&ed.layout).unwrap();
        assert_eq!(p.x, VERTICAL_PANEL.x + if wide { 107.0 } else { 0.0 }, "+107 applied once");
        let lum = |x: f32, y: f32| {
            let c = tex_px(&t, x as u32, y as u32);
            (c[0] as u32 + c[1] as u32 + c[2] as u32) / 3
        };
        // The grey border runs just outside the panel on all four sides (straight parts), light inside.
        for y in [130.0, 200.0, 280.0, 340.0] {
            assert!(lum(p.x - 1.0, y) < 215 && lum(p.x + 1.0, y) > 230, "{wide} left edge y {y}: {} {}", lum(p.x - 1.0, y), lum(p.x + 1.0, y));
            assert!(lum(p.right(), y) < 215 && lum(p.right() - 2.0, y) > 230, "{wide} right edge y {y}");
        }
        for x in [60.0, 150.0, 250.0, 330.0] {
            let x = x + content_dx(&ed.layout);
            assert!(lum(x, p.y - 1.0) < 215 && lum(x, p.y + 1.0) > 230, "{wide} top edge x {x}: {} {}", lum(x, p.y - 1.0), lum(x, p.y + 1.0));
            assert!(lum(x, p.bottom()) < 215 && lum(x, p.bottom() - 2.0) > 230, "{wide} bottom edge x {x}");
        }
        // Every callout box and the Nunchuk Mapping button are inside the panel; the right-hand rows are not.
        for (_, name, b) in boxes(&ed) {
            assert!(b.x >= p.x && b.right() <= p.right() && b.y >= p.y && b.bottom() <= p.bottom(), "{wide} {name}");
        }
        let n = ed.layout.nunchuk_button.unwrap();
        assert!(n.x >= p.x && n.right() <= p.right() && n.bottom() <= p.bottom());
        for r in &ed.layout.rows {
            for c in [r.left, r.right, r.select, r.field.rect] {
                assert!(c.x >= p.right(), "{wide}: a mapping control inside the panel {c:?}");
            }
        }
    }
}

// ------------------------------------------------------------------ activation
#[test]
fn m84_magnifier_activates_only_over_the_illustration_panel() {
    for wide in [false, true] {
        let probe = vert(wide);
        let l = &probe.layout;
        let p = illustration_panel(l).unwrap();
        let b = l.nunchuk_button.unwrap();
        let on = |q: (f32, f32)| {
            let mut ed = vert(wide);
            point(&mut ed, q);
            ed.lens().is_some()
        };
        // Allowed: the panel's illustrations and callouts.
        for (name, q) in spots(&probe) {
            assert_eq!(probe.hit(q.0, q.1), Hit::None, "{name} is over no control");
            assert!(on(q), "{wide} {name}: magnifier");
        }
        for (_, name, bx) in boxes(&probe) {
            assert!(on(center(bx)), "{wide} callout {name}");
        }
        // Excluded: the Nunchuk Mapping button (whole rectangle, edges included), every right-hand control, the bottom
        // buttons, the heading, outside the interface.
        let mut off: Vec<(String, (f32, f32))> = vec![
            ("Nunchuk Mapping centre".into(), center(b)),
            ("Nunchuk Mapping top-left".into(), (b.x, b.y)),
            ("Nunchuk Mapping top-right".into(), (b.right() - 0.01, b.y)),
            ("Nunchuk Mapping bottom-left".into(), (b.x, b.bottom() - 0.01)),
            ("Nunchuk Mapping lettering".into(), (b.x + b.w * 0.3, b.y + b.h / 2.0)),
            ("Back".into(), center(l.back)),
            ("Reset".into(), center(l.reset)),
            ("Save".into(), center(l.save)),
            ("heading".into(), (120.0 + content_dx(l), 40.0)),
            ("logo".into(), (320.0 + content_dx(l), 40.0)),
            ("outside left".into(), (-5.0, 200.0)),
            ("outside bottom".into(), (200.0, 500.0)),
            ("frame left of panel".into(), (p.x - 3.0, 240.0)),
            ("frame below panel".into(), (150.0 + content_dx(l), p.bottom() + 3.0)),
        ];
        for (i, r) in l.rows.iter().enumerate() {
            off.push((format!("row {i} text"), center(r.field.rect)));
            off.push((format!("row {i} left arrow"), center(r.left)));
            off.push((format!("row {i} right arrow"), center(r.right)));
            off.push((format!("row {i} centre"), center(r.select)));
        }
        for (name, q) in off {
            assert!(!on(q), "{wide} {name} {q:?}: no magnifier");
        }
        // Exact boundaries (half-open, rounded corners).
        assert!(magnifier_region_contains(l, (p.x, 200.0)) && !magnifier_region_contains(l, (p.x - 0.01, 200.0)));
        assert!(magnifier_region_contains(l, (p.right() - 0.01, 200.0)) && !magnifier_region_contains(l, (p.right(), 200.0)));
        assert!(magnifier_region_contains(l, (150.0 + content_dx(l), p.y)) && !magnifier_region_contains(l, (150.0 + content_dx(l), p.y - 0.01)));
        assert!(magnifier_region_contains(l, (150.0 + content_dx(l), p.bottom() - 0.01)) && !magnifier_region_contains(l, (150.0 + content_dx(l), p.bottom())));
        assert!(!magnifier_region_contains(l, (p.x + 0.5, p.y + 0.5)), "rounded corner");
        assert!(magnifier_region_contains(l, (p.x + VERTICAL_PANEL_RADIUS, p.y + 0.5)));
        // The button exclusion always wins over the panel.
        assert!(!magnifier_region_contains(l, (b.x, b.y)) && magnifier_region_contains(l, (b.x - 0.01, b.y)) && magnifier_region_contains(l, (b.x, b.y - 0.01)));
        assert!(!magnifier_region_contains(l, (b.right() - 0.01, b.bottom() - 0.01)) && magnifier_region_contains(l, (b.right(), b.y + 1.0)));
    }
    // Never on the Horizontal screen.
    for wide in [false, true] {
        let mut h = editor(MapKind::Horizontal, wide);
        assert_eq!(illustration_panel(&h.layout), None);
        let dx = content_dx(&h.layout);
        for q in [(100.0 + dx, 200.0), (200.0 + dx, 160.0), (60.0 + dx, 300.0)] {
            point(&mut h, q);
            assert_eq!(h.lens(), None, "Horizontal {wide} {q:?}");
        }
    }
}

#[test]
fn m84_magnifier_follows_the_state_rules() {
    for wide in [false, true] {
        let dx = if wide { 107.0 } else { 0.0 };
        let q = (174.0 + dx, 178.0);
        // Pointer mode over the panel: on, centred on the pointer.
        let mut ed = vert(wide);
        point(&mut ed, q);
        let lens = ed.lens().unwrap();
        assert_eq!(lens.source, q);
        assert_eq!((lens.radius * 2.0, lens.zoom), (MAGNIFIER.diameter, MAGNIFIER.zoom));
        // Invalid IR: gone at once.
        frame(&mut ed, 0, 0, None);
        assert_eq!(ed.lens(), None, "{wide}: no IR");
        // Directional navigation: the pointer coming back (and jitter) never shows it.
        let mut ed = vert(wide);
        frame(&mut ed, 0, 0, Some(q));
        assert_eq!(ed.nav, Nav::Directional);
        for k in 0..20 {
            frame(&mut ed, 0, 0, Some((q.0 + (k % 3) as f32 * 3.0, q.1 + (k % 2) as f32 * 4.0)));
            assert_eq!(ed.lens(), None, "{wide}: jitter in directional mode");
        }
        // Back to the D-pad after the pointer: off.
        let mut ed = vert(wide);
        point(&mut ed, q);
        assert!(ed.lens().is_some());
        press_at(&mut ed, bit::DOWN, Some(q));
        assert_eq!(ed.nav, Nav::Directional);
        assert_eq!(ed.lens(), None, "{wide}: D-pad");
        // Modals: pop-up, list, question. Disabled by configuration.
        for m in 0..4 {
            let mut ed = vert(wide);
            point(&mut ed, q);
            match m {
                0 => ed.open_popup(),
                1 => ed.open_list(row_of("a")),
                2 => ed.modal = Modal::Unsaved(0),
                _ => ed.magnifier.enabled = false,
            }
            frame(&mut ed, 0, 0, Some(q));
            assert_eq!(ed.lens(), None, "{wide}: case {m}");
        }
    }
}

// ------------------------------------------------------------------ interaction safety
#[test]
fn m84_magnifier_never_activates_anything_and_controls_work_around_it() {
    for wide in [false, true] {
        let dx = if wide { 107.0 } else { 0.0 };
        let inside = (174.0 + dx, 178.0);
        let probe = vert(wide);
        let l = &probe.layout;
        let controls: Vec<(&str, (f32, f32))> = vec![
            ("mapping centre", center(l.rows[3].select)),
            ("mapping text", center(l.rows[5].field.rect)),
            ("left arrow", center(l.rows[2].left)),
            ("right arrow", center(l.rows[2].right)),
            ("Back", center(l.back)),
            ("Reset", center(l.reset)),
            ("Save", center(l.save)),
            ("Nunchuk Mapping", center(l.nunchuk_button.unwrap())),
        ];
        for (name, c) in &controls {
            let mut ed = vert(wide);
            ed.edit.map[6] = MOUSE_RIGHT; // a change, so Reset / Save / Back would visibly act
            point(&mut ed, *c);
            assert_ne!(ed.hover, Hit::None, "{name}: hovered");
            assert_eq!(ed.lens(), None, "{wide} {name}: no magnifier over a control");
            frame(&mut ed, 0, 0, Some(inside));
            assert_eq!(ed.hover, Hit::None, "{wide} {name}: hover cleared");
            assert_eq!(ed.main_highlight(), None, "{wide} {name}: highlight cleared");
            assert!(ed.lens().is_some(), "{wide} {name}: magnifier on");
            let before = state(&ed);
            for _ in 0..3 {
                assert_eq!(press_a_at(&mut ed, Some(inside)), MapAction::None, "{wide} {name}: A in the panel");
            }
            assert_eq!(state(&ed), before, "{wide} {name}: nothing activated");
            assert!(ed.lens().is_some());
            // Back onto the control: the magnifier goes at once, the control is live again.
            frame(&mut ed, 0, 0, Some(*c));
            assert_eq!(ed.lens(), None, "{wide} {name}: magnifier gone on the control");
            assert_ne!(ed.hover, Hit::None);
        }
        // From the panel onto the Nunchuk Mapping button: A opens the pop-up; no magnifier with it open; closing it does
        // not bring back an old lens (the pointer is still on the button); the next lens comes from the live pointer.
        let b = center(l.nunchuk_button.unwrap());
        let mut ed = vert(wide);
        point(&mut ed, inside);
        let first = ed.lens().unwrap();
        frame(&mut ed, 0, 0, Some(b));
        assert_eq!(ed.main_highlight(), Some(Focus::Nunchuk));
        press_a_at(&mut ed, Some(b));
        assert!(matches!(ed.modal, Modal::Nunchuk(_)), "{wide}: pop-up opened");
        frame(&mut ed, 0, 0, Some(inside));
        assert_eq!(ed.lens(), None, "{wide}: no magnifier with the pop-up open (pointer over the panel behind it)");
        press_at(&mut ed, bit::B, Some(b));
        assert_eq!(ed.modal, Modal::None, "{wide}: closed");
        assert_eq!(ed.lens(), None, "{wide}: no stale lens after closing");
        let other = (64.0 + dx, 260.0);
        point(&mut ed, other);
        let again = ed.lens().unwrap();
        assert_eq!(again.source, other);
        assert_ne!(again.center, first.center);
        // IR loss with the magnifier on: nothing activates, then normal pointer.
        frame(&mut ed, 0, 0, None);
        let before = state(&ed);
        press_a_at(&mut ed, None);
        assert_eq!(state(&ed), before);
        // The D-pad keeps working.
        let mut ed = vert(wide);
        point(&mut ed, inside);
        press_at(&mut ed, bit::DOWN, Some(inside));
        let f0 = ed.focus;
        press_at(&mut ed, bit::DOWN, Some(inside));
        assert_ne!(ed.focus, f0, "{wide}: D-pad moves the focus");
        // A on a magnified callout never changes a mapping.
        let mut ed = vert(wide);
        let cb = ed.callout_rect(row_of("dpad_up")).unwrap();
        point(&mut ed, center(cb));
        assert!(ed.lens().is_some());
        let before = state(&ed);
        press_a_at(&mut ed, Some(center(cb)));
        assert_eq!(state(&ed), before, "{wide}: callouts are not controls");
    }
}

// ------------------------------------------------------------------ geometry
#[test]
fn m84_lens_stays_in_the_panel_clear_of_the_button_and_moves_smoothly() {
    for wide in [false, true] {
        let probe = vert(wide);
        let l = &probe.layout;
        let p = illustration_panel(l).unwrap();
        let b = l.nunchuk_button.unwrap();
        let mut ed = vert(wide);
        let mut prev: Option<((f32, f32), (f32, f32))> = None;
        let mut n = 0;
        let mut y = p.y;
        while y < p.bottom() {
            let mut x = p.x;
            prev = None;
            while x < p.right() {
                if !magnifier_region_contains(l, (x, y)) {
                    x += 2.0;
                    prev = None;
                    continue;
                }
                ed.pointer = Some((x, y));
                ed.nav = Nav::Pointer;
                ed.hover = Hit::None;
                let lens = ed.lens().unwrap_or_else(|| panic!("{wide} ({x}, {y})"));
                n += 1;
                let (cx, cy) = lens.center;
                let r = lens.radius + LENS_SHADOW;
                // Whole lens inside the panel.
                assert!(cx - r >= p.x - 1e-3 && cx + r <= p.right() + 1e-3 && cy - r >= p.y - 1e-3 && cy + r <= p.bottom() + 1e-3, "{wide} ({x},{y}) {lens:?}");
                // Clear of the button (distance from the centre to the rectangle).
                let ddx = (b.x - cx).max(cx - b.right()).max(0.0);
                let ddy = (b.y - cy).max(cy - b.bottom()).max(0.0);
                assert!(ddx.hypot(ddy) >= r + LENS_BUTTON_GAP - 1e-3, "{wide} ({x},{y}) over the button: {lens:?}");
                // Never over a right-hand control or the bottom buttons (they are outside the panel; bounds check).
                let lb = lens.bounds();
                for row in &l.rows {
                    for c in [row.left, row.right, row.select, row.field.rect] {
                        assert!(lb.right() <= c.x, "{wide}: lens over a mapping control");
                    }
                }
                for c in [l.back, l.reset, l.save] {
                    assert!(lb.bottom() <= c.y, "{wide}: lens over a bottom button");
                }
                // The source circle stays in the panel and off the (unpictured) button; the pointed spot is in the glass.
                let (sx, sy) = lens.source;
                let sr = lens.source_radius();
                assert!(sx - sr >= p.x - 1e-3 && sx + sr <= p.right() + 1e-3 && sy - sr >= p.y - 1e-3 && sy + sr <= p.bottom() + 1e-3);
                // The pointed spot is in the glass, except within EDGE px of the panel's edge or right above the button,
                // where the source stops at the panel / button (the lens shows the nearest real artwork, never the frame
                // or the unpictured button area). Every callout stays fully inspectable (next test).
                const EDGE: f32 = 11.0;
                let near_edge = x < p.x + EDGE || x > p.right() - EDGE || y < p.y + EDGE || y > p.bottom() - EDGE;
                let near_button = x > b.x - 2.0 * sr && x < b.right() + 2.0 * sr && y > b.y - 2.0 * sr - LENS_BUTTON_GAP;
                let q = lens.to_lens((x, y));
                if !near_edge && !near_button {
                    assert!((q.0 - cx).hypot(q.1 - cy) <= lens.glass + 1e-3, "{wide} ({x},{y}): the pointed spot is not in the glass");
                }
                // No jumps: a 2 px pointer move moves the lens and the source by at most 2 px.
                if let Some((pc, ps)) = prev {
                    // per axis: neither the lens nor the source moves further than the pointer did (2 px)
                    let m = (pc.0 - cx).abs().max((pc.1 - cy).abs()).max((ps.0 - sx).abs()).max((ps.1 - sy).abs());
                    assert!(m <= 2.0 + 1e-3, "{wide} jump at ({x},{y}): {pc:?} {ps:?} -> {lens:?}");
                }
                prev = Some((lens.center, lens.source));
                x += 2.0;
            }
            y += 2.0;
        }
        assert!(n > 15000, "{n} positions");
        let _ = prev;
    }
}

#[test]
fn m84_every_callout_can_be_inspected_whole_in_the_lens() {
    for zoom in [1.5f32, 2.0, 2.5] {
        for wide in [false, true] {
            let mut ed = vert(wide);
            ed.magnifier.zoom = zoom;
            for (_, name, bx) in boxes(&ed) {
                point(&mut ed, center(bx));
                let lens = ed.lens().unwrap_or_else(|| panic!("{zoom} {wide} {name}"));
                let mb = lens.rect_to_lens(bx);
                for c in [(mb.x, mb.y), (mb.right(), mb.y), (mb.x, mb.bottom()), (mb.right(), mb.bottom())] {
                    let d = (c.0 - lens.center.0).hypot(c.1 - lens.center.1);
                    assert!(d <= lens.glass - 1.0, "{zoom} {wide} {name}: corner {c:?} {d} outside the glass {}", lens.glass);
                }
            }
        }
    }
}

#[test]
fn m84_lens_text_is_one_smooth_font_centred_in_the_magnified_boxes() {
    for zoom in [1.5f32, 2.0, 2.5] {
        for wide in [false, true] {
            let ed = vert(wide);
            let bx: Vec<Rect> = boxes(&ed).into_iter().map(|b| b.2).collect();
            let f = lens_font(&bx, zoom);
            // 2x and above: a smooth larger font; at a lower zoom the normal 5 px labels if nothing larger fits (never
            // the pixel font enlarged).
            assert!(LENS_FONTS.contains(&f) || (f == 5 && zoom < 2.0), "{zoom}: lens font {f}");
            for b in &bx {
                let mb = Rect::new(b.x * zoom, b.y * zoom, b.w * zoom, b.h * zoom);
                for s in all_canonical_labels() {
                    let (x, y) = lens_text_pos(&s, f, mb).unwrap();
                    let (x0, y0, x1, y1) = ink_bounds(font_of(f), &s).unwrap();
                    let ink = Rect::new(x + x0 as f32, y + y0 as f32, (x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
                    assert!(ink.x >= mb.x && ink.right() <= mb.right() && ink.y >= mb.y && ink.bottom() <= mb.bottom(), "{zoom} '{s}' {ink:?} {mb:?}");
                }
            }
            println!("zoom {zoom} wide {wide}: lens font {f}");
        }
    }
    // Diagnostics for the report: box sizes and every candidate's largest label ink.
    let ed = vert(false);
    let bx: Vec<Rect> = boxes(&ed).into_iter().map(|b| b.2).collect();
    let (mw, mh) = bx.iter().fold((f32::MAX, f32::MAX), |a, b| (a.0.min(b.w), a.1.min(b.h)));
    println!("smallest callout box {mw} x {mh}");
    for f in LENS_FONTS {
        let (mut w, mut h, mut hc) = (0, 0, 0);
        for s in all_canonical_labels() {
            let (x0, y0, x1, y1) = ink_bounds(font_of(f), &s).unwrap();
            w = w.max(x1 - x0 + 1);
            h = h.max(y1 - y0 + 1);
            if !s.contains('J') && !s.contains(',') && !s.contains(';') {
                hc = hc.max(y1 - y0 + 1);
            }
        }
        println!("font {f}: widest {w}, tallest {h}, tallest without J , ; {hc}");
    }
    // Larger zoom never picks a smaller font.
    let ed = vert(false);
    let bx: Vec<Rect> = boxes(&ed).into_iter().map(|b| b.2).collect();
    let size = |f: u8| font_of(f).height();
    assert!(size(lens_font(&bx, 1.5)) <= size(lens_font(&bx, 2.0)) && size(lens_font(&bx, 2.0)) <= size(lens_font(&bx, 2.5)));
}

#[test]
fn m84_squeeze_keeps_the_ink_and_makes_16x9_labels_sharper_than_bilinear() {
    // Every canonical label in the 5 px font, squeezed to EFB columns. Measures: ink kept, and "solid ink" = share of
    // the ink in pixels at least 200/255 dark (a sharp stroke is solid; a stroke split across two columns is grey).
    // Compared with the M83 path (GPU 2-tap bilinear minification), averaged over 8 sub-pixel positions.
    let (mut bil_solid, mut hint_solid, mut plain_solid, mut n) = (0f64, 0f64, 0f64, 0f64);
    let solid = |a: &[u8]| {
        let t: f64 = a.iter().map(|v| *v as f64).sum();
        let s: f64 = a.iter().filter(|v| **v >= 200).map(|v| *v as f64).sum();
        if t > 0.0 { s / t } else { 1.0 }
    };
    for s in all_canonical_labels() {
        let (img, w, h) = micro_font().rasterize(&s);
        let alpha_src: Vec<u8> = img.chunks(4).map(|p| p[3]).collect();
        let total: f64 = alpha_src.iter().map(|v| *v as f64).sum();
        let (plain, _) = squeeze_columns(&img, w, h, WIDE_SCALE);
        let (hinted, tw, phase) = squeeze_hinted(&img, w, h, WIDE_SCALE);
        assert!((0.0..1.0 / WIDE_SCALE).contains(&phase), "{s}: phase {phase}");
        let ha: Vec<u8> = hinted.chunks(4).map(|p| p[3]).collect();
        let pa: Vec<u8> = plain.chunks(4).map(|p| p[3]).collect();
        let kept: f64 = ha.iter().map(|v| *v as f64).sum();
        // At least the ink the TV needs (it stretches each EFB pixel back by 854 / 640); solid runs saturate.
        assert!(kept >= total * WIDE_SCALE as f64 - (tw * h) as f64 && kept <= total + (tw * h) as f64, "{s}: ink {kept} of {total}");
        let sq = |a: &[u8]| a.iter().map(|v| (*v as u64).pow(2)).sum::<u64>();
        assert!(sq(&ha) >= sq(&pa), "{s}: hinting never worse than phase 0");
        hint_solid += solid(&ha);
        plain_solid += solid(&pa);
        for k in 0..8 {
            // bilinear minification at EFB pixel centres, texture placed k/8 EFB px off the grid
            let off = k as f32 / 8.0;
            let ew = ((w as f32) * WIDE_SCALE).ceil() as u32 + 1;
            let mut out = Vec::new();
            for y in 0..h {
                for e in 0..ew {
                    let t = (e as f32 + 0.5 - off) / WIDE_SCALE - 0.5;
                    let (i0, a) = (t.floor() as i32, t - t.floor());
                    let g = |i: i32| if i >= 0 && (i as u32) < w { alpha_src[(y * w + i as u32) as usize] as f32 } else { 0.0 };
                    out.push((g(i0) * (1.0 - a) + g(i0 + 1) * a).round() as u8);
                }
            }
            bil_solid += solid(&out) / 8.0;
        }
        n += 1.0;
    }
    let (b, p, h) = (bil_solid / n, plain_solid / n, hint_solid / n);
    println!("solid ink share, 16:9 EFB, 5 px labels: M83 bilinear {:.0} %, squeeze {:.0} %, hinted squeeze {:.0} %", b * 100.0, p * 100.0, h * 100.0);
    assert!(h > b + 0.1 && h >= p, "hinted {h} vs bilinear {b}, plain {p}");
}

// ------------------------------------------------------------------ rendering
fn wide_dev() -> SoftDevice {
    let mut d = SoftDevice::new(640, 480);
    d.x_scale = WIDE_SCALE;
    d
}
/// The Wii's 16:9 output: 640 EFB columns for 854 logical ones (EFB model), or a plain 640 x 480 4:3 device.
fn device(wide: bool) -> SoftDevice {
    if wide { wide_dev() } else { SoftDevice::new(640, 480) }
}
fn renderer(dev: &mut SoftDevice, ed: &MapEditor, kind: MapKind, wide: bool) -> MapRenderer {
    let mut r = MapRenderer::with_canvas(dev, Some(bg(kind, wide)), map_assets(kind, wide).canvas);
    if let Some(v) = ed.popup_view {
        r.set_popup(dev, Some(popup_texture(&art(POPUP_FILE), (1024, 690), &v).unwrap()));
    }
    r
}
/// One frame: (EFB RGB, EFB width). The SoftDevice keeps its depth plane for the state check.
fn render_dev(ed: &MapEditor, kind: MapKind, wide: bool) -> (Vec<u8>, u32, SoftDevice) {
    let mut dev = device(wide);
    let mut r = renderer(&mut dev, ed, kind, wide);
    r.draw(&mut dev, ed);
    (dev.rgb_bytes(), 640, dev)
}
fn render(ed: &MapEditor, kind: MapKind, wide: bool) -> Vec<u8> {
    render_dev(ed, kind, wide).0
}
fn px(img: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * 640 + x) * 3) as usize;
    [img[i], img[i + 1], img[i + 2]]
}
/// EFB column of a design x.
fn efb_x(wide: bool, x: f32) -> f32 {
    if wide { x * WIDE_SCALE } else { x }
}

#[test]
fn m84_lens_draws_only_inside_its_circle_and_resets_the_stencil() {
    for wide in [false, true] {
        let dx = if wide { 107.0 } else { 0.0 };
        for (name, q) in [("D-pad", (174.0 + dx, 178.0)), ("Nunchuk C edge", (52.0 + dx, 145.0)), ("near the button", (250.0 + dx, 300.0))] {
            let mut ed = vert(wide);
            point(&mut ed, q);
            let lens = ed.lens().unwrap();
            let (with, _, dev) = render_dev(&ed, MapKind::Vertical, wide);
            assert!(dev.z.iter().all(|z| *z == 0), "{wide} {name}: stencil reset to level 0 after the lens");
            let mut off = vert(wide);
            point(&mut off, q);
            off.magnifier.enabled = false;
            off.pointer = None; // no pointer arrow in the reference either
            let mut plain_ed = off;
            plain_ed.nav = Nav::Pointer;
            let plain = render(&plain_ed, MapKind::Vertical, wide);
            let r = lens.radius + LENS_SHADOW + 1.0;
            let (mut inside_diff, mut outside_diff) = (0, 0);
            for y in 0..480u32 {
                for x in 0..640u32 {
                    let dxp = (x as f32 + 0.5) / if wide { WIDE_SCALE } else { 1.0 } - lens.center.0;
                    let dyp = y as f32 + 0.5 - lens.center.1;
                    let d = dxp.hypot(dyp);
                    let differ = px(&with, x, y) != px(&plain, x, y);
                    if d > r + 1.5 && differ {
                        outside_diff += 1;
                    }
                    if d < lens.glass * 0.9 && differ {
                        inside_diff += 1;
                    }
                }
            }
            assert_eq!(outside_diff, 0, "{wide} {name}: drawn outside the lens");
            assert!(inside_diff > 2000, "{wide} {name}: magnified content ({inside_diff})");
            // The Nunchuk Mapping button and the right-hand controls are untouched.
            let b = ed.layout.nunchuk_button.unwrap();
            for y in b.y as u32..b.bottom() as u32 {
                for x in efb_x(wide, b.x) as u32..efb_x(wide, b.right()) as u32 {
                    assert_eq!(px(&with, x, y), px(&plain, x, y), "{wide} {name}: button pixel {x},{y}");
                }
            }
            // Round on the TV: on the EFB the lens is narrower by the x scale (the TV stretches it back).
            let row = lens.center.1 as u32;
            let dark = |x: u32| px(&with, x, row).iter().map(|c| *c as u32).sum::<u32>() < 200;
            let xs: Vec<u32> = (0..640)
                .filter(|&x| dark(x))
                .filter(|&x| (((x as f32 + 0.5) / if wide { WIDE_SCALE } else { 1.0 } - lens.center.0).abs() - lens.radius).abs() <= 3.0)
                .collect();
            assert!(xs.len() >= 2, "{wide} {name}: outline found");
            if let (Some(a), Some(z)) = (xs.first(), xs.last()) {
                let w_design = (*z - *a + 1) as f32 / if wide { WIDE_SCALE } else { 1.0 };
                assert!((w_design - lens.radius * 2.0).abs() <= 3.0, "{wide} {name}: lens {w_design} wide in design pixels");
            }
        }
    }
}

#[test]
fn m84_lens_shows_live_values_and_no_double_text() {
    for wide in [false, true] {
        let mut ed = vert(wide);
        let row = row_of("dpad_down");
        let bx = ed.callout_rect(row).unwrap();
        point(&mut ed, center(bx));
        let lens = ed.lens().unwrap();
        let mb = lens.rect_to_lens(bx);
        let count = |img: &[u8]| {
            let mut n = 0;
            for y in mb.y as u32..mb.bottom() as u32 {
                for x in efb_x(wide, mb.x) as u32..efb_x(wide, mb.right()) as u32 {
                    if px(img, x, y).iter().all(|c| *c < 110) {
                        n += 1;
                    }
                }
            }
            n
        };
        ed.set_binding(row, Binding::key(80)); // LT
        let a = render(&ed, MapKind::Vertical, wide);
        ed.set_binding(row, Binding::key(229)); // RSHF
        let b = render(&ed, MapKind::Vertical, wide);
        let (na, nb) = (count(&a), count(&b));
        assert!(na > 8 && nb > na, "{wide}: live label in the lens ({na} -> {nb} dark pixels) lens {:?} {:?} mb {mb:?} font {}", ed.lens(), callout_text(&ed, row), font_of(lens_font(&boxes(&ed).into_iter().map(|b| b.2).collect::<Vec<_>>(), lens.zoom)).height());
        // The magnified white box holds only the redrawn label: its dark ink is the redrawn label's (no small text
        // under it): rendering the same label with no value in the normal callout leaves the box empty.
        ed.set_binding(row, NONE);
        let none = render(&ed, MapKind::Vertical, wide);
        assert!(count(&none) < na, "{wide}");
    }
}

#[test]
fn m84_widescreen_callouts_sit_on_efb_pixels_inside_their_boxes() {
    // The callout text alone: the frame minus the same frame with every callout removed.
    let ed = vert(true);
    let img = render(&ed, MapKind::Vertical, true);
    let mut bare = vert(true);
    for r in bare.layout.rows.iter_mut() {
        r.callout = None;
    }
    let boxes_all = boxes(&ed);
    bare.layout.nunchuk_callouts.clear();
    let base = render(&bare, MapKind::Vertical, true);
    let lum = |im: &[u8], x: u32, y: u32| px(im, x, y).iter().map(|c| *c as u32).sum::<u32>() / 3;
    let mut text_px = vec![false; 640 * 480];
    for y in 0..480u32 {
        for x in 0..640u32 {
            text_px[(y * 640 + x) as usize] = px(&img, x, y) != px(&base, x, y);
        }
    }
    let mut claimed = 0;
    for (_, name, b) in &boxes_all {
        let (ex0, ex1) = ((b.x * WIDE_SCALE).floor() as u32, (b.right() * WIDE_SCALE).ceil() as u32);
        let (mut darkest, mut cols) = (255u32, Vec::new());
        for y in b.y.floor() as u32..b.bottom().ceil() as u32 {
            for x in ex0.saturating_sub(3)..ex1 + 3 {
                if text_px[(y * 640 + x) as usize] {
                    cols.push(x);
                    darkest = darkest.min(lum(&img, x, y));
                    claimed += 1;
                }
            }
        }
        assert!(!cols.is_empty(), "{name}: no text");
        assert!(darkest < 90, "{name}: label contrast {darkest}");
        let (a, z) = (*cols.iter().min().unwrap(), *cols.iter().max().unwrap());
        assert!(a >= ex0 && z < ex1, "{name}: ink EFB {a}..{z} outside box {ex0}..{ex1}");
    }
    assert_eq!(claimed, text_px.iter().filter(|t| **t).count(), "all callout text lies in its box");
}

// ------------------------------------------------------------------ previews (out/m84-shots)
fn save_png(name: &str, rgb: &[u8], w: u32, h: u32) {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m84-suite"));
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
fn shot(name: &str, ed: &MapEditor, kind: MapKind, wide: bool) {
    let img = render(ed, kind, wide);
    if wide {
        save_png(&name.replace(".png", "_efb640.png"), &img, 640, 480);
        save_png(name, &tv(&img), 854, 480);
    } else {
        save_png(name, &img, 640, 480);
    }
}
fn varied(ed: &mut MapEditor) {
    // A mix of long and short values so the callouts show the canonical forms.
    for (row, k) in [("dpad_up", 82u8), ("dpad_down", 81), ("dpad_left", 80), ("dpad_right", 79), ("plus", 40), ("minus", 41), ("1", 229), ("2", 44)] {
        ed.set_binding(row_of(row), Binding::key(k));
    }
    ed.set_binding(row_of("a"), MOUSE_LEFT);
    ed.set_binding(row_of("b"), MOUSE_RIGHT);
}

#[test]
fn m84_runtime_previews() {
    for wide in [false, true] {
        let tag = if wide { "16x9" } else { "4x3" };
        let dx = if wide { 107.0 } else { 0.0 };
        // Default profile (as M83's runtime_v_*_main previews), for the M83 / M84 label comparison.
        shot(&format!("runtime_v_{tag}_default_profile.png"), &vert(wide), MapKind::Vertical, wide);
        let mut ed = vert(wide);
        varied(&mut ed);
        shot(&format!("runtime_v_{tag}_normal.png"), &ed, MapKind::Vertical, wide);
        for (z, zt) in [(1.5f32, "1_5x"), (2.0, "2x"), (2.5, "2_5x")] {
            let mut e = vert(wide);
            varied(&mut e);
            e.magnifier.zoom = z;
            point(&mut e, (174.0 + dx, 188.0));
            shot(&format!("runtime_v_{tag}_magnifier_{zt}.png"), &e, MapKind::Vertical, wide);
        }
    }
    let at = |q: (f32, f32), name: &str| {
        let mut e = vert(false);
        varied(&mut e);
        point(&mut e, q);
        assert!(e.lens().is_some(), "{name}");
        shot(name, &e, MapKind::Vertical, false);
    };
    at((70.0, 180.0), "runtime_v_magnifier_nunchuk.png");
    at((202.0, 250.0), "runtime_v_magnifier_wiimote_front.png");
    at((281.0, 150.0), "runtime_v_magnifier_wiimote_rear.png");
    at((48.0, 150.0), "runtime_v_magnifier_panel_edge.png");
    let mut e = vert(false);
    varied(&mut e);
    let q = center(e.layout.nunchuk_button.unwrap());
    point(&mut e, q);
    assert!(e.lens().is_none());
    shot("runtime_v_hover_nunchuk_button_no_magnifier.png", &e, MapKind::Vertical, false);
    let mut e = vert(false);
    varied(&mut e);
    let q = center(e.layout.rows[2].select);
    point(&mut e, q);
    assert!(e.lens().is_none());
    shot("runtime_v_hover_mapping_selection_no_magnifier.png", &e, MapKind::Vertical, false);
    let mut e = vert(false);
    varied(&mut e);
    point(&mut e, (174.0, 178.0));
    e.open_popup();
    frame(&mut e, 0, 0, Some((174.0, 178.0)));
    assert!(e.lens().is_none());
    shot("runtime_v_popup_no_magnifier.png", &e, MapKind::Vertical, false);
    let mut h = editor(MapKind::Horizontal, false);
    point(&mut h, (100.0, 200.0));
    assert!(h.lens().is_none());
    shot("runtime_h_no_magnifier.png", &h, MapKind::Horizontal, false);
    // Inputs for the comparison images (tools/compare_shots_m84.py): the same frame without the M84 16:9 text path, and
    // a 2x magnified callout area made by enlarging the normal frame (what the magnifier deliberately does NOT do).
    let mut e = vert(true);
    varied(&mut e);
    let mut dev = wide_dev();
    let mut r = renderer(&mut dev, &e, MapKind::Vertical, true);
    r.efb_text_enabled = false;
    r.draw(&mut dev, &e);
    save_png("runtime_v_16x9_normal_m83_text_path_efb640.png", &dev.rgb_bytes(), 640, 480);
    save_png("runtime_v_16x9_normal_m83_text_path.png", &tv(&dev.rgb_bytes()), 854, 480);
}

// ------------------------------------------------------------------ cost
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
fn m84_lens_cost_per_frame() {
    for wide in [false, true] {
        let dx = if wide { 107.0 } else { 0.0 };
        let mut ed = vert(wide);
        varied(&mut ed);
        point(&mut ed, (174.0 + dx, 188.0));
        let mut dev = Counting { inner: device(wide), draws: 0, verts: 0, textured: 0, flushes: 0 };
        let mut r = MapRenderer::with_canvas(&mut dev, Some(bg(MapKind::Vertical, wide)), map_assets(MapKind::Vertical, wide).canvas);
        if let Some(v) = ed.popup_view {
            r.set_popup(&mut dev, Some(popup_texture(&art(POPUP_FILE), (1024, 690), &v).unwrap()));
        }
        // warm-up frames (label textures made once), then the steady state with and without the lens
        let mut frame_cost = |ed: &MapEditor, r: &mut MapRenderer, dev: &mut Counting| {
            r.draw(dev, ed);
            r.draw(dev, ed);
            let (d0, v0, t0, f0) = (dev.draws, dev.verts, dev.textured, dev.flushes);
            r.draw(dev, ed);
            (dev.draws - d0, dev.verts - v0, dev.textured - t0, dev.flushes - f0)
        };
        let with = frame_cost(&ed, &mut r, &mut dev);
        ed.magnifier.enabled = false;
        let without = frame_cost(&ed, &mut r, &mut dev);
        ed.magnifier.enabled = true;
        println!("{wide}: per frame with lens {with:?}, without {without:?} (draws, vertices, textured draws, texture uploads)");
        assert_eq!(with.3, 0, "{wide}: no texture made or uploaded per frame with the lens");
        assert!(with.0 - without.0 <= 16, "{wide}: lens adds {} draws", with.0 - without.0);
        assert!(with.1 - without.1 <= 4000, "{wide}: lens adds {} vertices", with.1 - without.1);
        // CPU time of the lens geometry alone (state rules + placement + mask + rim), PC release build
        let unit = unit_circle();
        let mut v = Vec::with_capacity(4096);
        let t = std::time::Instant::now();
        for _ in 0..2000 {
            v.clear();
            let lens = ed.lens().unwrap();
            circle_fan(&mut v, &unit, lens.center, lens.glass + 0.5);
            lens_rim(&mut v, &unit, lens.center, lens.radius);
        }
        println!("{wide}: lens geometry {} vertices, {:.1} us per frame on this PC", v.len(), t.elapsed().as_secs_f64() * 1e6 / 2000.0);
    }
}
