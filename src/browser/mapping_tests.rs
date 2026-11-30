//! Mission 80 tests for the horizontal Wii Remote button-mapping screen (PC; SoftDevice screenshots in out/m80-shots).
use super::*;
use crate::gamepad::Profile;
use crate::menu::{apply_choice, Choice, Present};
use wiiflash_gx::soft::SoftDevice;

/// The artwork as the user keeps it (theme-independent, next to the themes, never modified by SWFii).
/// Mission 82: the user renamed the 4:3 Horizontal files (same bytes); the editor image is the PNG embedded in the project.
const ART: &str = concat!(env!("CARGO_MANIFEST_DIR"), r"\assets\mapping\art\SWFii 4x3 Button mapping Horizontal.png");  // SWFii repo path
const PROJECT: &str = r"E:\SWFii_Coordinate_Editor\projects\SWFii_4x3_Button_mapping_Horizontal.swfiiui";
/// The background PNG embedded (base64) in a Coordinate Editor project.
pub(super) fn project_png(path: &str) -> Vec<u8> {
    let proj = parse_json(&std::fs::read_to_string(path).unwrap()).unwrap();
    let s = proj.get("background").and_then(|b| b.get("data_base64")).and_then(Json::str).unwrap().to_string();
    let val = |c: u8| -> u32 {
        match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a') as u32 + 26,
            b'0'..=b'9' => (c - b'0') as u32 + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("bad base64 {c}"),
        }
    };
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for ch in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, c) in ch.iter().enumerate() {
            n |= val(*c) << (18 - 6 * i);
        }
        out.extend_from_slice(&n.to_be_bytes()[1..ch.len()]);
    }
    out
}

fn layout() -> MapLayout {
    parse_map_layout(embedded_map_layout()).unwrap()
}
fn horizontal() -> Profile {
    let mut p = Profile::default();
    apply_choice(&mut p, Choice::RemoteHorizontal, &Present { remote: true, ..Present::default() }, false, true);
    p
}
fn editor() -> MapEditor {
    let mut ed = MapEditor::new(layout(), horizontal(), horizontal(), HighlightColor::Red, "Alien Hominid");
    // Mission 83: as on the Wii, the callout boxes are measured on the artwork.
    ed.measure_callouts(&background(&std::fs::read(ART).unwrap()).unwrap());
    ed
}
fn press(ed: &mut MapEditor, b: u32) -> MapAction {
    let a = ed.update(&MapInput { down: b, held: b, pointer: None });
    ed.update(&MapInput::default());
    a
}
fn center(r: Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}
/// Mission 83: a real pointer click: the pointer moves onto the control (from 30 px below, so pointer navigation takes
/// over from the D-pad as on the Wii), A is pressed there and released.
fn click(ed: &mut MapEditor, p: (f32, f32)) -> MapAction {
    ed.update(&MapInput { down: 0, held: 0, pointer: Some((p.0, p.1 + 30.0)) });
    ed.update(&MapInput { down: 0, held: 0, pointer: Some(p) });
    let a = ed.update(&MapInput { down: bit::A, held: bit::A, pointer: Some(p) });
    ed.update(&MapInput { down: 0, held: 0, pointer: Some(p) });
    a
}
fn row(id: &str) -> usize {
    ROW_IDS.iter().position(|r| *r == id).unwrap()
}

#[test]
fn layout_has_the_57_expected_elements_by_kind() {
    let l = layout();
    assert_eq!(l.ids.len(), ELEMENT_COUNT);
    let count = |p: &str| l.ids.iter().filter(|i| i.starts_with(p)).count();
    assert_eq!(count("mapping_"), 11, "right-hand mapping fields");
    assert_eq!(count("callout_"), 10, "controller callouts (no HOME)");
    assert_eq!(count("arrow_"), 22, "left/right arrows");
    assert_eq!(count("select_"), 11, "centre selection hitboxes");
    assert_eq!(count("button_"), 3, "Back, Reset, Save");
    assert_eq!(l.rows.len(), 11);
    assert!(l.rows[HOME_ROW].callout.is_none());
    assert!(l.rows.iter().enumerate().all(|(i, r)| i == HOME_ROW || r.callout.is_some()));
    assert_eq!(l.background_file, BACKGROUND_FILE);
    // Geometry exactly as in the user's Coordinate Editor project (not guessed).
    let proj = parse_json(&std::fs::read_to_string(PROJECT).unwrap()).unwrap();
    let Some(Json::Arr(els)) = proj.get("elements") else { panic!("project elements") };
    assert_eq!(els.len(), ELEMENT_COUNT);
    let exp = parse_json(embedded_map_layout()).unwrap();
    let Some(Json::Arr(xs)) = exp.get("elements") else { panic!() };
    for e in els {
        let id = e.get("id").and_then(Json::str).unwrap();
        let x = xs.iter().find(|x| x.get("id").and_then(Json::str) == Some(id)).unwrap_or_else(|| panic!("{id} missing in export"));
        for k in ["x", "y", "width", "height"] {
            assert_eq!(e.get(k).and_then(Json::num), x.get(k).and_then(Json::num), "{id}.{k}");
        }
        assert_eq!(e.get("type").and_then(Json::str), x.get("type").and_then(Json::str), "{id}.type");
    }
    // Spot checks against the export.
    assert_eq!(l.rows[row("dpad_up")].field.rect, Rect::new(521.0, 97.0, 58.0, 15.0));
    assert_eq!(l.rows[row("2")].right, Rect::new(590.0, 348.4, 12.0, 12.0));
    assert_eq!(l.rows[row("b")].callout.unwrap().rect, Rect::new(36.0, 307.0, 12.0, 21.0));
    assert_eq!(l.save, Rect::new(413.0, 407.0, 163.0, 50.0));
    assert_eq!((l.rows[0].field.font_size, l.rows[0].callout.unwrap().font_size), (10.0, 7.0));
}

#[test]
fn damaged_layouts_are_refused() {
    let good = embedded_map_layout();
    let cases = [
        good.replacen("\"mapping_dpad_up\"", "\"mapping_dpad_upx\"", 1),
        good.replacen("\"select_home\"", "\"select_2\"", 1),
        good.replacen("\"width\": 640", "\"width\": 854", 1),
        good.replacen("\"type\": \"text\"", "\"type\": \"rectangle\"", 1),
        good.replacen("swfii-layout", "something-else", 1),
    ];
    for (i, c) in cases.iter().enumerate() {
        assert!(parse_map_layout(c).is_err(), "case {i} accepted");
    }
}

#[test]
fn artwork_loads_as_one_640x480_texture_and_is_the_users_file() {
    let png = std::fs::read(ART).unwrap();
    // Mission 88: the owner re-saved the Themes copy after M87 (new Reset icon, RGBA); otherwise the editor's image.
    let (now, w, _) = rgb_of(&png);
    assert!(same_except_reset_icon(&now, &rgb_of(&project_png(PROJECT)).0, w, 0), "the Themes copy is the editor's image");
    let t = background(&png).unwrap();
    assert_eq!((t.w, t.h), CANVAS);
    assert_eq!(t.data.len(), 640 * 480 * 4);
    assert!(background(b"nope").is_err());
    // The browser themes are a different size and are refused here (never stretched).
    let theme = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), r"\assets\themes\swfii_game_browser_16x9_BASE_RED.png")).unwrap();
    assert!(background(&theme).is_err());
}

#[test]
fn fields_show_the_real_assignments_not_the_json_placeholders() {
    let ed = editor();
    let want = [
        // Mission 81: the D-pad as the player sees it holding the Remote sideways.
        ("dpad_up", "Up"), ("dpad_down", "Down"), ("dpad_left", "Left"), ("dpad_right", "Right"),
        ("plus", "Enter"), ("minus", "Escape"), ("a", "Mouse Left Click"), ("b", "Mouse Right Click"), ("home", "Reserved"),
        ("1", "Z"), ("2", "Space"),
    ];
    for (id, t) in want {
        assert_eq!(ed.field_text(row(id)), t, "{id}");
    }
    // The export's placeholders (e.g. mapping_a "None", mapping_minus "None") are not used.
    let ex = parse_json(embedded_map_layout()).unwrap();
    let Some(Json::Arr(xs)) = ex.get("elements") else { panic!() };
    let ph = |id: &str| xs.iter().find(|x| x.get("id").and_then(Json::str) == Some(id)).and_then(|x| x.get("placeholder")).and_then(Json::str).unwrap().to_string();
    assert_eq!(ph("mapping_a"), "None");
    assert_ne!(ed.field_text(row("a")), ph("mapping_a"));
    // Unassigned shows None; HOME has no callout.
    let mut p = horizontal();
    p.map[5] = Binding::default();
    let ed2 = MapEditor::new(layout(), p, horizontal(), HighlightColor::Red, "g");
    assert_eq!(ed2.field_text(row("minus")), "None");
    assert_eq!(ed2.callout_text(row("minus")).as_deref(), Some("None"));
    assert_eq!(ed2.callout_text(HOME_ROW), None);
    // What is drawn fits each box (shortened names, never "..." in the callouts).
    for i in 0..11 {
        let f = field_display(&ed, i);
        assert!(map_font().width(&f) <= ed.layout.rows[i].field.rect.w as u32, "{f}");
        // Mission 83: measured by the real ink, inside the artwork's white box (see the M83 tests).
        if let Some(t) = callout_text(&ed, i) {
            let b = ed.callout_rect(i).unwrap();
            assert!(t.ink.x >= b.x && t.ink.right() <= b.right() && t.ink.y >= b.y && t.ink.bottom() <= b.bottom(), "{t:?} {b:?}");
            assert!(!t.text.contains("...") && !t.clipped);
        }
    }
}

#[test]
fn callouts_follow_their_fields_and_abbreviations_are_display_only() {
    let mut ed = editor();
    let two = row("2");
    assert_eq!((ed.field_text(two), ed.callout_text(two).unwrap()), ("Space".to_string(), "Space".to_string()));
    // 2 Button: Space -> Z through the full list (Letters > Z).
    ed.open_list(two);
    let Modal::List(m) = ed.modal.clone() else { panic!() };
    assert_eq!(CATEGORIES[m.cat], "Action Keys & Punctuation");
    press(&mut ed, bit::LEFT);
    for _ in 0..2 {
        press(&mut ed, bit::UP);
    }
    let Modal::List(m) = ed.modal.clone() else { panic!() };
    assert_eq!(CATEGORIES[m.cat], "Letters");
    press(&mut ed, bit::RIGHT);
    press(&mut ed, bit::UP); // wraps to the last letter: Z
    assert_eq!(press(&mut ed, bit::A), MapAction::Redraw);
    assert_eq!(ed.modal, Modal::None);
    assert_eq!(ed.binding(two), Some(Binding::key(29)));
    assert_eq!((ed.field_text(two), ed.callout_text(two).unwrap()), ("Z".to_string(), "Z".to_string()));
    // Long names: full in the field when it fits, shorter in the small callouts; stored value stays the key code.
    let up = row("dpad_up");
    assert_eq!(field_display(&ed, up), "Up");
    assert_eq!(callout_display(&ed, up).unwrap(), "Up");
    let a = row("a");
    assert_eq!(ed.field_text(a), "Mouse Left Click");
    assert_eq!(callout_display(&ed, a).unwrap(), "L-Click");
    assert_eq!(ed.edit.map[0], MOUSE_LEFT);
    let b = row("b");
    let t = callout_text(&ed, b).unwrap();
    assert!(t.ink.w <= ed.callout_rect(b).unwrap().w, "{t:?}");
    ed.set_binding(b, NONE);
    assert_eq!(callout_display(&ed, b).unwrap(), "--", "None -> -- in the narrow B callout (M83: N would read as the key N)");
    assert_eq!(ed.edit.map[1], Binding::default());
    let enc = ed.edit.encode();
    assert!(!enc.contains("Left") && !enc.contains("Click"), "only codes are stored");
}

#[test]
fn arrows_cycle_both_ways_and_wrap() {
    let mut ed = editor();
    let m = row("minus");
    let q = quick_inputs();
    ed.set_binding(m, NONE);
    let l = ed.layout.rows[m];
    click(&mut ed, center(l.left));
    assert_eq!(ed.binding(m), Some(*q.last().unwrap()), "left of the first wraps to the last");
    click(&mut ed, center(l.right));
    assert_eq!(ed.binding(m), Some(NONE));
    click(&mut ed, center(l.right));
    assert_eq!(ed.binding(m), Some(q[1]));
    // Keyboard: LEFT/RIGHT on the focused row, full loop returns to the start.
    ed.focus = Focus::Field(m);
    press(&mut ed, bit::RIGHT); // Mission 83: after the pointer clicks, this first press only switches to the D-pad
    let start = ed.binding(m);
    for _ in 0..q.len() {
        press(&mut ed, bit::RIGHT);
    }
    assert_eq!(ed.binding(m), start);
    press(&mut ed, bit::LEFT);
    assert_eq!(ed.binding(m), Some(q[0]));
    // A value outside the short list (from the full list) still steps into it.
    ed.set_binding(m, Binding::key(20));
    press(&mut ed, bit::RIGHT);
    assert_eq!(ed.binding(m), Some(q[0]));
    // Every arrow input can really be sent by SWFii.
    for b in &q {
        assert!(b.mouse != 0 || *b == NONE || crate::keyboard::descriptor(b.keys[0], 0, 0).is_some());
    }
    assert!(q.contains(&Binding::key(26)) && q.contains(&Binding::key(44)) && q.contains(&MOUSE_RIGHT));
}

#[test]
fn full_list_has_every_supported_input_and_cancel_keeps_edits() {
    let mut total = 0;
    for c in 0..CATEGORIES.len() {
        let items = category_items(c);
        assert!(!items.is_empty(), "{}", CATEGORIES[c]);
        for b in &items {
            assert!(*b == NONE || b.mouse != 0 || crate::keyboard::descriptor(b.keys[0], 0, 0).is_some());
            assert_eq!(category_of(*b), Some(c));
        }
        total += items.len();
    }
    // None + 10 navigation + 26 letters + 10 digits + 24 action/punctuation + 12 function + 2 mouse
    assert_eq!(total, 85);
    assert_eq!(category_items(2).len(), 26);
    assert_eq!(category_items(5).len(), 12);
    let mut ed = editor();
    let one = row("1");
    ed.set_binding(row("plus"), Binding::key(27)); // an earlier edit
    { let at = center(ed.layout.rows[one].select); click(&mut ed, at) };
    assert!(matches!(ed.modal, Modal::List(_)));
    press(&mut ed, bit::DOWN);
    assert_eq!(press(&mut ed, bit::B), MapAction::Redraw, "cancel");
    assert_eq!(ed.modal, Modal::None);
    assert_eq!(ed.binding(one), Some(Binding::key(29)), "unchanged by cancel");
    assert_eq!(ed.binding(row("plus")), Some(Binding::key(27)), "earlier edit kept");
    // Pointer: choose Mouse > Mouse Right Click.
    { let at = center(ed.layout.rows[one].select); click(&mut ed, at) };
    click(&mut ed, center(list_category_rect(6)));
    click(&mut ed, center(list_item_rect(1)));
    assert_eq!(ed.binding(one), Some(MOUSE_RIGHT));
    // Scrolling: Letters, the 20th entry is reachable and becomes visible.
    ed.open_list(one);
    click(&mut ed, center(list_category_rect(2)));
    press(&mut ed, bit::RIGHT); // Mission 83: switch from the pointer to the D-pad (reveal only; already in the entries)
    for _ in 0..19 {
        press(&mut ed, bit::DOWN);
    }
    let Modal::List(m) = ed.modal.clone() else { panic!() };
    assert_eq!(m.item, 19);
    assert!(m.top <= 19 && 19 < m.top + LIST_ROWS);
    press(&mut ed, bit::A);
    assert_eq!(ed.binding(one), Some(Binding::key(4 + 19)));
}

#[test]
fn home_is_reserved_everywhere() {
    let mut ed = editor();
    let before = ed.edit.clone();
    let h = ed.layout.rows[HOME_ROW];
    assert_eq!(ed.field_text(HOME_ROW), RESERVED);
    click(&mut ed, center(h.left));
    click(&mut ed, center(h.right));
    click(&mut ed, center(h.select));
    assert_eq!(ed.modal, Modal::None, "no list for HOME");
    assert!(ed.note.as_deref().unwrap().contains("reserved"));
    ed.focus = Focus::Field(HOME_ROW);
    press(&mut ed, bit::RIGHT);
    press(&mut ed, bit::A);
    assert_eq!(ed.edit, before);
    assert!(!ed.cycle(HOME_ROW, 1));
    // HOME on the screen goes back (it never reaches the game).
    assert_eq!(press(&mut ed, bit::HOME), MapAction::Exit);
}

#[test]
fn back_asks_about_unsaved_changes_and_never_drops_them_silently() {
    let mut ed = editor();
    assert_eq!(press(&mut ed, bit::B), MapAction::Exit, "nothing changed: plain back");
    let mut ed = editor();
    ed.set_binding(row("2"), Binding::key(27));
    assert!(ed.changed());
    assert_eq!(press(&mut ed, bit::B), MapAction::Redraw);
    assert_eq!(ed.modal, Modal::Unsaved(2), "Continue Editing preselected");
    // Continue editing: modal closed, edit kept.
    assert_eq!(press(&mut ed, bit::A), MapAction::Redraw);
    assert_eq!((ed.modal.clone(), ed.binding(row("2"))), (Modal::None, Some(Binding::key(27))));
    // Save from the question.
    press(&mut ed, bit::B);
    press(&mut ed, bit::LEFT);
    press(&mut ed, bit::LEFT);
    assert_eq!(ed.modal, Modal::Unsaved(0));
    let MapAction::Save(p) = press(&mut ed, bit::A) else { panic!() };
    assert_eq!(p.map[15], Binding::key(27));
    // Discard (pointer): leaves, edits dropped.
    ed.update(&MapInput { down: bit::B, held: bit::B, pointer: None });
    ed.update(&MapInput::default());
    assert_eq!(click(&mut ed, center(unsaved_rect(1))), MapAction::Exit);
    assert_eq!(ed.edit, ed.baseline);
}

#[test]
fn reset_and_save() {
    let mut mine = horizontal();
    mine.map[15] = Binding::key(29);
    let mut ed = MapEditor::new(layout(), mine.clone(), horizontal(), HighlightColor::Blue, "g");
    let a = { let at = center(ed.layout.reset); click(&mut ed, at) };
    assert_eq!(a, MapAction::Redraw, "Reset never saves");
    assert_eq!(ed.edit.map, horizontal().map);
    assert_eq!(ed.baseline, mine, "the saved mappings are untouched until Save");
    assert!(ed.changed());
    let at = center(ed.layout.save);
    let MapAction::Save(p) = click(&mut ed, at) else { panic!() };
    assert_eq!(p.map, horizontal().map);
    assert_eq!((p.device, p.layout), (0, Choice::RemoteHorizontal.layout()), "still the horizontal profile");
    assert_eq!({ let at = center(ed.layout.back); click(&mut ed, at) }, MapAction::Redraw, "unsaved question");
}

#[test]
fn keyboard_navigation_reaches_every_control() {
    let mut ed = editor();
    assert_eq!(ed.focus, Focus::Field(0));
    for i in 1..11 {
        press(&mut ed, bit::DOWN);
        assert_eq!(ed.focus, Focus::Field(i));
    }
    press(&mut ed, bit::DOWN);
    assert_eq!(ed.focus, Focus::Save);
    press(&mut ed, bit::LEFT);
    assert_eq!(ed.focus, Focus::Reset);
    press(&mut ed, bit::LEFT);
    assert_eq!(ed.focus, Focus::Back);
    press(&mut ed, bit::LEFT);
    assert_eq!(ed.focus, Focus::Save, "wraps");
    press(&mut ed, bit::DOWN);
    assert_eq!(ed.focus, Focus::Field(0), "wraps to the top");
    press(&mut ed, bit::UP);
    assert_eq!(ed.focus, Focus::Save);
    press(&mut ed, bit::UP);
    assert_eq!(ed.focus, Focus::Field(10));
    // Held DOWN repeats after the usual delay.
    let mut ed = editor();
    ed.update(&MapInput { down: bit::DOWN, held: bit::DOWN, pointer: None });
    for _ in 0..18 {
        ed.update(&MapInput { down: 0, held: bit::DOWN, pointer: None });
    }
    assert_eq!(ed.focus, Focus::Field(1));
    for _ in 0..4 {
        ed.update(&MapInput { down: 0, held: bit::DOWN, pointer: None });
    }
    assert_eq!(ed.focus, Focus::Field(2));
    // Pointer hits follow the JSON regions.
    let l = layout();
    for (i, r) in l.rows.iter().enumerate() {
        assert_eq!(ed.hit(center(r.left).0, center(r.left).1), Hit::Arrow(i, false));
        assert_eq!(ed.hit(center(r.right).0, center(r.right).1), Hit::Arrow(i, true));
        assert_eq!(ed.hit(center(r.select).0, center(r.select).1), Hit::Select(i));
    }
    assert_eq!(ed.hit(center(l.back).0, center(l.back).1), Hit::Back);
    assert_eq!(ed.hit(center(l.reset).0, center(l.reset).1), Hit::Reset);
    assert_eq!(ed.hit(center(l.save).0, center(l.save).1), Hit::Save);
    assert_eq!(ed.hit(150.0, 150.0), Hit::None);
}

// ------------------------------------------------------------------ rendering
fn save_png(name: &str, rgb: &[u8], w: u32, h: u32) {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m84-suite"));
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
fn source() -> Vec<u8> {
    rgb_of(&std::fs::read(ART).unwrap()).0
}
/// Mission 88: any PNG as RGB bytes + size (the owner re-saved the Horizontal artwork as opaque RGBA after M87).
pub(super) fn rgb_of(png: &[u8]) -> (Vec<u8>, u32, u32) {
    let bmp = ruffle_render::utils::decode_define_bits_jpeg(png, None).unwrap();
    let (w, h) = (bmp.width(), bmp.height());
    let d = bmp.data();
    let rgb = if d.len() == (w * h * 4) as usize { d.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect() } else { d.to_vec() };
    (rgb, w, h)
}
/// Mission 88: the owner redrew the Reset button's icon in every mapping design after M87 (each design separately). Two
/// pictures of the same design are "the same artwork" when equal outside that icon's box (x 255..300, y 420..450 of the
/// 640 design; `ox` = where the 640 design starts, 107 in a pillarboxed 854 picture).
pub(super) fn same_except_reset_icon(a: &[u8], b: &[u8], w: u32, ox: u32) -> bool {
    a.len() == b.len() && (0..a.len() / 3).all(|i| {
        let (x, y) = ((i as u32) % w, (i as u32) / w);
        let icon = x >= ox + 255 && x < ox + 300 && (420..450).contains(&y);
        icon || a[i * 3..i * 3 + 3] == b[i * 3..i * 3 + 3]
    })
}
fn dark_pixels(img: &[u8], w: u32, r: Rect) -> usize {
    let mut n = 0;
    for y in r.y as u32..r.bottom() as u32 {
        for x in r.x as u32..r.right() as u32 {
            let p = px(img, w, x, y);
            if p.iter().all(|c| *c < 110) {
                n += 1;
            }
        }
    }
    n
}

#[test]
fn renders_values_over_the_unchanged_artwork_in_4x3_and_pillarboxed_16x9() {
    let src = source();
    assert_eq!(src.len(), 640 * 480 * 3);
    let mut dev = SoftDevice::new(640, 480);
    let mut r = MapRenderer::new(&mut dev, Some(background(&std::fs::read(ART).unwrap()).unwrap()));
    assert_eq!(r.view(), View { s: 1.0, ox: 0.0, oy: 0.0 });
    assert!(r.has_background());
    let mut ed = editor();
    r.draw(&mut dev, &ed);
    let out = dev.rgb_bytes();
    save_png("mapping_4x3_horizontal_defaults.png", &out, 640, 480);
    // Permanent artwork untouched (title, logo, controller illustration, button faces, row labels).
    for (x, y) in [(60u32, 40u32), (330, 40), (150, 170), (120, 420), (330, 432), (500, 432), (420, 103), (420, 353), (200, 330)] {
        assert_eq!(px(&out, 640, x, y), px(&src, 640, x, y), "artwork pixel {x},{y}");
    }
    // Text drawn into every field (the artwork's fields are blank there) and every callout.
    for (i, row) in ed.layout.rows.iter().enumerate() {
        let f = row.field.rect;
        if i == HOME_ROW {
            // "Reserved" in the disabled grey: not dark, but clearly drawn.
            let changed = (f.y as u32..f.bottom() as u32).flat_map(|y| (f.x as u32..f.right() as u32).map(move |x| (x, y))).filter(|&(x, y)| px(&out, 640, x, y) != px(&src, 640, x, y)).count();
            assert!(changed > 20, "HOME field text: {changed}");
            assert_eq!(dark_pixels(&out, 640, f), dark_pixels(&src, 640, f), "HOME is grey, not normal text");
        } else {
            assert!(dark_pixels(&out, 640, f) > dark_pixels(&src, 640, f) + 8, "field {i} text");
        }
        if let Some(c) = row.callout {
            assert!(dark_pixels(&out, 640, c.rect) > dark_pixels(&src, 640, c.rect), "callout {i} text");
        }
    }
    // Focus in the accent colour around the first field; a colour change shows at once.
    let s = ed.layout.rows[0].select;
    let probe = ((s.x - 3.0) as u32, (s.y + s.h / 2.0) as u32);
    let red = px(&out, 640, probe.0, probe.1);
    ed.color = HighlightColor::Blue;
    r.draw(&mut dev, &ed);
    let blue = px(&dev.rgb_bytes(), 640, probe.0, probe.1);
    assert!(red[0] > red[2] + 60 && blue[2] > blue[0] + 60, "{red:?} {blue:?}");
    // Changing 2 -> Z changes both the field and the callout pixels.
    let (f2, c2) = (ed.layout.rows[10].field.rect, ed.layout.rows[10].callout.unwrap().rect);
    let before = dev.rgb_bytes();
    ed.set_binding(10, Binding::key(29));
    r.draw(&mut dev, &ed);
    let after = dev.rgb_bytes();
    save_png("mapping_4x3_two_is_z_blue.png", &after, 640, 480);
    let differs = |r: Rect| (r.y as u32..r.bottom() as u32).any(|y| (r.x as u32..r.right() as u32).any(|x| px(&before, 640, x, y) != px(&after, 640, x, y)));
    assert!(differs(f2) && differs(c2));
    // Full list and the unsaved question are opaque panels over the artwork (readable).
    ed.open_list(9);
    ed.pointer = Some(center(list_item_rect(3)));
    r.draw(&mut dev, &ed);
    let list = dev.rgb_bytes();
    save_png("mapping_4x3_full_list.png", &list, 640, 480);
    let inside = px(&list, 640, (LIST_PANEL.x + 120.0) as u32, (LIST_PANEL.bottom() - 40.0) as u32);
    assert!(inside.iter().all(|c| *c < 60), "dark panel: {inside:?}");
    ed.modal = Modal::Unsaved(2);
    r.draw(&mut dev, &ed);
    save_png("mapping_4x3_unsaved_question.png", &dev.rgb_bytes(), 640, 480);
    ed.modal = Modal::None;
    ed.focus = Focus::Save;
    r.draw(&mut dev, &ed);
    save_png("mapping_4x3_focus_save.png", &dev.rgb_bytes(), 640, 480);
    assert!(r.bytes() < 1_228_800 + 400_000, "one 640x480 texture plus labels: {}", r.bytes());
    // Mission 81: no title over the logo and no help/status line along the bottom, also with a long game name,
    // unsaved changes and a note: the top strip and everything below the buttons is the untouched artwork.
    let mut busy = editor();
    busy.title = "The Very Long Name Of Some Flash Game Collection Volume Two".into();
    busy.set_binding(10, Binding::key(29));
    busy.set_note("Default mappings restored. Choose Save to keep them.");
    busy.focus = Focus::Field(0);
    r.draw(&mut dev, &busy);
    let lt = dev.rgb_bytes();
    save_png("mapping_4x3_note_toast.png", &lt, 640, 480);
    for y in 0..60 {
        for x in 0..640 {
            assert_eq!(px(&lt, 640, x, y), px(&src, 640, x, y), "something drawn over the title/logo strip at {x},{y}");
        }
    }
    for y in 460..480 {
        for x in 0..640 {
            assert_eq!(px(&lt, 640, x, y), px(&src, 640, x, y), "something drawn below the buttons at {x},{y}");
        }
    }

    // 16:9: the same canvas centred at its own size between black bars, never stretched.
    let mut wide = SoftDevice::new(854, 480);
    let mut r = MapRenderer::new(&mut wide, Some(background(&std::fs::read(ART).unwrap()).unwrap()));
    assert_eq!(r.view(), View { s: 1.0, ox: 107.0, oy: 0.0 });
    let ed = editor();
    r.draw(&mut wide, &ed);
    let w = wide.rgb_bytes();
    save_png("mapping_16x9_pillarboxed.png", &w, 854, 480);
    for (x, y) in [(10u32, 240u32), (100, 10), (845, 470)] {
        assert_eq!(px(&w, 854, x, y), [0, 0, 0], "black bar at {x},{y}");
    }
    for (x, y) in [(60u32, 40u32), (330, 40), (150, 170), (120, 420)] {
        assert_eq!(px(&w, 854, x + 107, y), px(&src, 640, x, y), "unscaled artwork at {x},{y}");
    }
    // Pointer coordinates map back into the canvas.
    assert_eq!(r.view().to_design(107.0 + 521.0, 97.0), (521.0, 97.0));
}


// ------------------------------------------------------------------ Mission 81
use crate::gamepad::{Mapper, Snapshot};
use ruffle_core::events::PlayerEvent;

/// What Flash receives while one physical button is held (keys and mouse buttons, in order).
fn gameplay_output(p: &Profile, button: usize) -> Vec<String> {
    let mut m = Mapper::default();
    let mut out = Vec::new();
    // The Remote points at the screen (the Mapper sends mouse buttons only once the IR pointer was seen).
    m.update(p, Snapshot { connected: true, held: 1 << button, axes: [0.0; 4] }, Some((320.0, 240.0)), 0.016, 0.0, (640.0, 480.0), |e| match e {
        PlayerEvent::KeyDown { key } => out.push(format!("{:?}", key.physical_key)),
        PlayerEvent::MouseDown { button: b, .. } => out.push(format!("Mouse{:?}", b)),
        _ => {}
    });
    out
}

#[test]
fn m81_dpad_rows_are_the_sideways_directions_and_show_what_the_game_receives() {
    assert_eq!(&ROW_BUTTON[..4], &[Some(13), Some(12), Some(10), Some(11)], "Up=upright Right, Down=Left, Left=Up, Right=Down");
    assert_eq!(SIDEWAYS_DPAD, [UPRIGHT_RIGHT, UPRIGHT_LEFT, UPRIGHT_UP, UPRIGHT_DOWN]);
    // Every other row is the same physical button as in M80.
    assert_eq!(&ROW_BUTTON[4..], &[Some(4), Some(5), Some(0), Some(1), None, Some(14), Some(15)]);
    // Each D-pad row's field, callout, arrows and centre area refer to the same physical button: the displayed
    // direction is exactly the arrow key the game receives when that button is pressed.
    let ed = editor();
    for (row, flash) in [(0usize, "ArrowUp"), (1, "ArrowDown"), (2, "ArrowLeft"), (3, "ArrowRight")] {
        let shown = ed.field_text(row);
        assert_eq!(ed.callout_text(row).unwrap(), shown, "callout = field");
        assert_eq!(gameplay_output(&ed.edit, ROW_BUTTON[row].unwrap()), vec![flash.to_string()], "row {}", ROW_LABELS[row]);
        assert_eq!(format!("Arrow{shown}"), flash, "row {} shows {shown}", ROW_LABELS[row]);
    }
    // The four rows' pointer hitboxes (arrows and centre) change exactly that row's physical button.
    let mut ed = editor();
    for row in 0..4 {
        let b = ROW_BUTTON[row].unwrap();
        let before = ed.edit.map;
        let at = center(ed.layout.rows[row].right);
        click(&mut ed, at);
        let changed: Vec<usize> = (0..before.len()).filter(|i| before[*i] != ed.edit.map[*i]).collect();
        assert_eq!(changed, vec![b], "row {}", ROW_LABELS[row]);
    }
}

#[test]
fn m81_default_horizontal_gameplay_is_exactly_m80() {
    // Captured from M80 (its tests asserted map[10..13] = HID 80, 79, 81, 82; 1 = Z, 2 = Space; A/B = mouse) and
    // M80's Mapper (gamepad.rs is byte-identical in M81). Physical button -> what Flash receives.
    let m80: [(usize, &[&str]); 10] = [
        (10, &["ArrowLeft"]), (11, &["ArrowRight"]), (12, &["ArrowDown"]), (13, &["ArrowUp"]),
        (14, &["KeyZ"]), (15, &["Space"]), (4, &["Enter"]), (5, &["Escape"]),
        (0, &["MouseLeft"]), (1, &["MouseRight"]),
    ];
    let p = horizontal();
    assert_eq!([p.map[10], p.map[11], p.map[12], p.map[13]], [Binding::key(80), Binding::key(79), Binding::key(81), Binding::key(82)], "profile unchanged");
    let mut table = String::new();
    for (b, want) in m80 {
        let got = gameplay_output(&p, b);
        table += &format!("{:>9} -> {}\n", crate::gamepad::BUTTONS[b], got.join("+"));
        assert_eq!(got, want.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "physical {}", crate::gamepad::BUTTONS[b]);
    }
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m84-suite"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("default_horizontal_gameplay.txt"), table).unwrap();
    // The editor and its Reset use that same profile; nothing is converted on open or save.
    let mut ed = editor();
    ed.reset();
    assert_eq!(ed.edit, p);
    let MapAction::Save(saved) = ({ let at = center(ed.layout.save); click(&mut ed, at) }) else { panic!() };
    assert_eq!(saved, p);
}

#[test]
fn m81_custom_directional_mapping_is_shown_played_saved_and_reloaded_exactly() {
    let mut ed = editor();
    let up = row("dpad_up");
    // Sideways D-Pad Up -> Flash Down Arrow through the full list (Movement & Navigation).
    ed.open_list(up);
    let Modal::List(m) = ed.modal.clone() else { panic!() };
    assert_eq!(CATEGORIES[m.cat], "Movement & Navigation");
    let items = category_items(m.cat);
    let down = items.iter().position(|b| *b == Binding::key(81)).unwrap();
    { let at = center(list_item_rect(down - m.top)); click(&mut ed, at) };
    assert_eq!(ed.binding(up), Some(Binding::key(81)));
    assert_eq!((ed.field_text(up), ed.callout_text(up).unwrap()), ("Down".to_string(), "Down".to_string()));
    assert_eq!(ed.edit.map[UPRIGHT_RIGHT], Binding::key(81), "stored on the physical button that points up");
    assert_eq!(gameplay_output(&ed.edit, UPRIGHT_RIGHT), vec!["ArrowDown".to_string()]);
    // Sideways Left -> Space with the arrows; the other directions are untouched.
    ed.set_binding(row("dpad_left"), Binding::key(44));
    assert_eq!(gameplay_output(&ed.edit, UPRIGHT_UP), vec!["Space".to_string()]);
    assert_eq!(gameplay_output(&ed.edit, UPRIGHT_LEFT), vec!["ArrowDown".to_string()], "sideways Down still Down");
    let MapAction::Save(p) = ({ let at = center(ed.layout.save); click(&mut ed, at) }) else { panic!() };
    // Save to a real file and reload (as the next launch does).
    let dir = std::env::temp_dir().join(format!("swfii-m81-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("game.wiimote_horizontal.txt");
    crate::gamepad::save_profile(&path, &p).unwrap();
    let back = crate::gamepad::load_profile(&path).unwrap();
    assert_eq!(back, p);
    let again = MapEditor::new(layout(), back.clone(), horizontal(), HighlightColor::Red, "g");
    assert_eq!(again.field_text(up), "Down");
    assert_eq!(again.field_text(row("dpad_left")), "Space");
    assert_eq!(again.field_text(row("dpad_down")), "Down");
    assert_eq!(gameplay_output(&back, UPRIGHT_RIGHT), vec!["ArrowDown".to_string()]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn m81_arrow_keys_are_named_up_down_left_right_everywhere() {
    let names = [(82u8, "Up"), (81, "Down"), (80, "Left"), (79, "Right")];
    for (code, n) in names {
        let (full, short, _) = key_names(code);
        assert_eq!((full.as_str(), short.as_str()), (n, n));
    }
    // Quick list (arrows) and the full list use the same names.
    let q: Vec<String> = quick_inputs().iter().map(|b| binding_names(*b).0).collect();
    for (_, n) in names {
        assert!(q.iter().any(|x| x == n), "{n} in {q:?}");
    }
    assert!(!q.iter().any(|x| x.contains("Arrow")));
    let nav: Vec<String> = category_items(1).iter().map(|b| binding_names(*b).0).collect();
    assert!(!nav.iter().any(|x| x.contains("Arrow")), "{nav:?}");
    // On screen: every field and callout that holds an arrow key shows the bare word (no shortening needed).
    let mut ed = editor();
    for (i, (code, n)) in names.iter().enumerate() {
        ed.set_binding([4, 5, 9, 10][i], Binding::key(*code));
    }
    for row in 0..11 {
        if let Some(b) = ed.binding(row) {
            if let Some((code, n)) = names.iter().find(|(c, _)| Binding::key(*c) == b) {
                assert_eq!(field_display(&ed, row), *n, "field {}", ROW_LABELS[row]);
                // Mission 83: a callout shows the word, or its compact form where the white box is too small.
                let c = callout_display(&ed, row).unwrap();
                let compact = key_callout_names(*code);
                assert!(compact.contains(&c), "callout {}: {c} not in {compact:?}", ROW_LABELS[row]);
            }
        }
    }
}

/// Pixels that differ between two renders inside `r`.
fn diff_in(a: &[u8], b: &[u8], r: Rect) -> usize {
    (r.y.max(0.0) as u32..r.bottom().min(480.0) as u32)
        .flat_map(|y| (r.x.max(0.0) as u32..r.right().min(640.0) as u32).map(move |x| (x, y)))
        .filter(|&(x, y)| px(a, 640, x, y) != px(b, 640, x, y))
        .count()
}

#[test]
fn m81_one_focus_indicator_only_on_the_focused_control() {
    let art = background(&std::fs::read(ART).unwrap()).unwrap();
    let mut dev = SoftDevice::new(640, 480);
    let mut r = MapRenderer::new(&mut dev, Some(art));
    let mut draw = |ed: &MapEditor| {
        r.draw(&mut dev, ed);
        dev.rgb_bytes()
    };
    let l = layout();
    // Reference: focus on a bottom button far away from row 4 (Plus).
    let mut ed = editor();
    ed.focus = Focus::Save;
    let none = draw(&ed);
    let row = 4;
    let (left, right, sel) = (l.rows[row].left, l.rows[row].right, l.rows[row].select);
    let callout = l.rows[row].callout.unwrap().rect;
    // Left arrow: only the left arrow lights up.
    ed.focus = Focus::Arrow(row, false);
    let a = draw(&ed);
    save_png("mapping_4x3_focus_left_arrow.png", &a, 640, 480);
    assert!(diff_in(&none, &a, left.inset(-2.0, -2.0)) > 20, "left arrow highlighted");
    assert_eq!(diff_in(&none, &a, sel.inset(2.0, 2.0)), 0, "centre field not highlighted");
    assert_eq!(diff_in(&none, &a, right.inset(-2.0, -2.0)), 0, "right arrow not highlighted");
    assert_eq!(diff_in(&none, &a, callout.inset(-3.0, -3.0)), 0);
    // Right arrow.
    ed.focus = Focus::Arrow(row, true);
    let b = draw(&ed);
    assert!(diff_in(&none, &b, right.inset(-2.0, -2.0)) > 20);
    assert_eq!(diff_in(&none, &b, sel.inset(2.0, 2.0)), 0);
    assert_eq!(diff_in(&none, &b, left.inset(-2.0, -2.0)), 0);
    // Centre field: the field only (no arrow glow, no callout ring).
    ed.focus = Focus::Field(row);
    let c = draw(&ed);
    save_png("mapping_4x3_focus_centre.png", &c, 640, 480);
    assert!(diff_in(&none, &c, sel) > 100);
    assert_eq!(diff_in(&none, &c, left), 0, "left arrow untouched");
    assert_eq!(diff_in(&none, &c, right), 0, "right arrow untouched");
    assert_eq!(diff_in(&none, &c, callout.inset(-3.0, -3.0)), 0, "callout untouched");
    // Bottom button: nothing on any row.
    let mut back = editor();
    back.focus = Focus::Back;
    let d = draw(&back);
    for rw in &l.rows {
        for rr in [rw.left, rw.right, rw.select] {
            assert_eq!(diff_in(&none, &d, rr), 0);
        }
    }
    assert!(diff_in(&none, &d, l.back) > 100 && diff_in(&none, &d, l.save) > 100, "Back lit, Save no longer lit");
    // The outlines stay inside their own hitbox gaps (never reaching the neighbour).
    for (i, rw) in l.rows.iter().enumerate() {
        let f = field_focus_rect(&l, i);
        assert!(f.x >= rw.left.right() && f.right() <= rw.right.x, "row {i}: {f:?}");
        for right in [false, true] {
            let a = arrow_focus_rect(&l, i, right);
            assert!(if right { a.x >= rw.select.right() } else { a.right() <= rw.select.x }, "row {i} arrow {right}");
        }
    }
    // Pointer: hovering an arrow highlights the arrow (not the field); hovering the centre highlights the field.
    // Mission 83: the highlight is the live hover target and never moves the D-pad focus (the M82 bug); the first
    // D-pad press switches to directional navigation on the hovered row without moving.
    let mut ed = editor();
    ed.update(&MapInput { down: 0, held: 0, pointer: Some((center(right).0, center(right).1 + 30.0)) });
    ed.update(&MapInput { down: 0, held: 0, pointer: Some(center(right)) });
    assert_eq!(ed.main_highlight(), Some(Focus::Arrow(row, true)));
    ed.update(&MapInput { down: 0, held: 0, pointer: Some(center(sel)) });
    assert_eq!(ed.main_highlight(), Some(Focus::Field(row)));
    ed.update(&MapInput { down: 0, held: 0, pointer: Some(center(left)) });
    assert_eq!(ed.main_highlight(), Some(Focus::Arrow(row, false)));
    assert_eq!(ed.focus, Focus::Field(0), "hovering never moves the D-pad focus");
    ed.update(&MapInput { down: bit::DOWN, held: bit::DOWN, pointer: Some(center(left)) });
    assert_eq!(ed.focus, Focus::Field(row), "D-pad starts from the hovered row");
    assert_eq!(ed.main_highlight(), Some(Focus::Field(row)));
}

#[test]
fn m81_notes_are_a_short_toast_inside_the_artwork() {
    // Placement: inside the lower-left panel's light area (y 258-392), above the buttons, inside the canvas.
    assert!(TOAST_RECT.y > 258.0 && TOAST_RECT.bottom() < 392.0 && TOAST_RECT.x > 10.0 && TOAST_RECT.right() < 350.0);
    let l = layout();
    for b in [l.back, l.reset, l.save] {
        assert!(TOAST_RECT.bottom() < b.y);
    }
    // Long notes wrap into at most two lines that fit.
    for n in ["The HOME button is reserved for the SWFii menu and cannot be changed.",
              "Could not save (SD card is write-protected). Try again, or B to leave.",
              "Default mappings restored. Choose Save to keep them."] {
        let lines = toast_lines(n);
        assert!(!lines.is_empty() && lines.len() <= 2, "{lines:?}");
        assert!(lines.iter().all(|s| super::super::small_font().width(s) <= TOAST_RECT.w as u32 - 20));
    }
    assert_eq!(toast_lines("The HOME button is reserved for the SWFii menu and cannot be changed.").join(" "),
               "The HOME button is reserved for the SWFii menu and cannot be changed.", "readable, not cut");
    // Drawn only inside the toast rectangle; disappears after NOTE_FRAMES; errors stay longer.
    let art = background(&std::fs::read(ART).unwrap()).unwrap();
    let mut dev = SoftDevice::new(640, 480);
    let mut r = MapRenderer::new(&mut dev, Some(art));
    let mut ed = editor();
    r.draw(&mut dev, &ed);
    let plain = dev.rgb_bytes();
    let at = center(ed.layout.rows[HOME_ROW].right);
    click(&mut ed, at);
    assert!(ed.note.as_deref().unwrap().contains("reserved"));
    ed.focus = Focus::Field(0);
    ed.pointer = None;
    ed.hover = Hit::None;
    ed.nav = Nav::Directional; // Mission 83: the reference render was in directional mode
    r.draw(&mut dev, &ed);
    let with = dev.rgb_bytes();
    save_png("mapping_4x3_home_reserved_toast.png", &with, 640, 480);
    assert!(diff_in(&plain, &with, TOAST_RECT) > 500, "toast visible");
    let mut outside = 0;
    for y in 0..480u32 {
        for x in 0..640u32 {
            let inside = (x as f32) >= TOAST_RECT.x - 1.0 && (x as f32) < TOAST_RECT.right() + 1.0 && (y as f32) >= TOAST_RECT.y - 1.0 && (y as f32) < TOAST_RECT.bottom() + 1.0;
            if !inside && px(&plain, 640, x, y) != px(&with, 640, x, y) {
                outside += 1;
            }
        }
    }
    assert_eq!(outside, 0, "the toast draws nothing outside its rectangle");
    for _ in 0..NOTE_FRAMES {
        ed.update(&MapInput::default());
    }
    assert_eq!(ed.note, None, "gone after about 3 s");
    assert!(ed.take_dirty(), "redrawn without it");
    ed.set_error("Could not save (SD card is full). Try again, or B to leave.");
    for _ in 0..NOTE_FRAMES {
        ed.update(&MapInput::default());
    }
    assert!(ed.note.is_some(), "errors stay longer");
    for _ in NOTE_FRAMES..ERROR_FRAMES {
        ed.update(&MapInput::default());
    }
    assert_eq!(ed.note, None);
}

#[test]
fn m81_widescreen_still_pillarboxed_with_no_text_outside_the_canvas() {
    let src = source();
    let mut wide = SoftDevice::new(854, 480);
    let mut r = MapRenderer::new(&mut wide, Some(background(&std::fs::read(ART).unwrap()).unwrap()));
    assert_eq!(r.view(), View { s: 1.0, ox: 107.0, oy: 0.0 });
    let mut ed = editor();
    ed.set_note("Default mappings restored. Choose Save to keep them.");
    r.draw(&mut wide, &ed);
    let w = wide.rgb_bytes();
    save_png("mapping_16x9_pillarboxed_m81.png", &w, 854, 480);
    for y in 0..480u32 {
        for x in (0..107u32).chain(747..854) {
            assert_eq!(px(&w, 854, x, y), [0, 0, 0], "bar at {x},{y}");
        }
    }
    for y in (0..60u32).chain(460..480) {
        for x in 0..640u32 {
            assert_eq!(px(&w, 854, x + 107, y), px(&src, 640, x, y), "artwork at {x},{y}");
        }
    }
}
