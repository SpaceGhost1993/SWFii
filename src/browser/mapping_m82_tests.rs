//! Mission 82 tests: Vertical Wii Remote + Nunchuk screen, native 16:9 designs, the Nunchuk pop-up, stick mode 4
//! (Custom keys) persistence and gameplay input. PC only; SoftDevice screenshots in out/m82-shots (runtime renders).
use super::*;
use crate::gamepad::{Mapper, Profile, Snapshot, STICK_CUSTOM};
use crate::menu::{apply_choice, Choice, Present};
use ruffle_core::events::{PhysicalKey, PlayerEvent};
use wiiflash_gx::soft::SoftDevice;

const ART_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), r"\assets\mapping\art");  // SWFii repo: the owner artwork
const EDITOR: &str = r"E:\SWFii_Coordinate_Editor\projects";
const H43_PROJECT: &str = r"E:\SWFii_Coordinate_Editor\projects\SWFii_4x3_Button_mapping_Horizontal.swfiiui";

fn art(name: &str) -> Vec<u8> {
    std::fs::read(format!(r"{ART_DIR}\{name}")).unwrap()
}
/// The source artwork file for a design (the 4:3 Horizontal is packaged under its M80 name; same bytes).
fn art_of(a: &MapAssets) -> Vec<u8> {
    if a.background == BACKGROUND_FILE { art("SWFii 4x3 Button mapping Horizontal.png") } else { art(a.background) }
}
fn layout_of(a: &MapAssets) -> MapLayout {
    parse_layout(embedded_layout(a), a.kind).unwrap()
}
fn popup() -> PopupLayout {
    parse_popup_layout(embedded_popup_layout()).unwrap()
}
fn profile(c: Choice, nunchuk: bool) -> Profile {
    let mut p = Profile::default();
    apply_choice(&mut p, c, &Present { remote: true, nunchuk, ..Present::default() }, false, true);
    p
}
fn vertical_editor(wide: bool, c: Choice) -> MapEditor {
    let p = profile(c, c == Choice::RemoteNunchuk);
    MapEditor::new(layout_of(&map_assets(MapKind::Vertical, wide)), p.clone(), p, HighlightColor::Blue, "Alien Hominid").with_popup(popup())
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
fn decode_rgba(png: &[u8]) -> (Vec<u8>, u32, u32, bool) {
    let bmp = ruffle_render::utils::decode_define_bits_jpeg(png, None).unwrap();
    let alpha = bmp.format() == ruffle_render::bitmap::BitmapFormat::Rgba;
    (bmp.data().to_vec(), bmp.width(), bmp.height(), alpha)
}
fn save_png(name: &str, rgb: &[u8], w: u32, h: u32) {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m82-suite"));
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
fn changed_in(a: &[u8], b: &[u8], w: u32, r: Rect) -> usize {
    (r.y.max(0.0) as u32..r.bottom() as u32).flat_map(|y| (r.x.max(0.0) as u32..r.right() as u32).map(move |x| (x, y))).filter(|&(x, y)| px(a, w, x, y) != px(b, w, x, y)).count()
}
fn keys_down(v: &[PlayerEvent]) -> Vec<PhysicalKey> {
    v.iter().filter_map(|e| if let PlayerEvent::KeyDown { key } = e { Some(key.physical_key) } else { None }).collect()
}
fn keys_up(v: &[PlayerEvent]) -> Vec<PhysicalKey> {
    v.iter().filter_map(|e| if let PlayerEvent::KeyUp { key } = e { Some(key.physical_key) } else { None }).collect()
}
fn feed(m: &mut Mapper, p: &Profile, s: Snapshot) -> Vec<PlayerEvent> {
    let mut v = vec![];
    m.update(p, s, None, 1.0 / 60.0, 1.0, (640.0, 480.0), |e| v.push(e));
    v
}
fn stick(x: f32, y: f32) -> Snapshot {
    Snapshot { connected: true, held: 0, axes: [x, y, 0.0, 0.0] }
}
const ALL: [(MapKind, bool); 4] = [(MapKind::Horizontal, false), (MapKind::Horizontal, true), (MapKind::Vertical, false), (MapKind::Vertical, true)];

// ------------------------------------------------------------------ assets
#[test]
fn m82_all_four_designs_and_the_popup_are_the_users_files() {
    for (kind, wide) in ALL {
        let a = map_assets(kind, wide);
        let l = layout_of(&a);
        assert_eq!((l.kind, l.canvas), (kind, if wide { WIDE } else { CANVAS }), "{a:?}");
        assert_eq!(l.background_file, a.background, "{a:?}: JSON names the packaged artwork");
        assert_eq!(l.ids.len(), kind.element_count());
        // The built-in copy is the file shipped in mapping/ and (except the M80 Horizontal 4:3, which lives in the
        // experiment) byte-identical to the Coordinate Editor's export.
        let shipped = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/mapping/").to_string() + a.layout).unwrap();
        assert_eq!(shipped, embedded_layout(&a));
        if a.layout != LAYOUT_FILE {
            assert_eq!(shipped.as_bytes(), std::fs::read(format!(r"{EDITOR}\{}", a.layout)).unwrap(), "{} = editor export", a.layout);
        }
        let (_, w, h, _) = decode_rgba(&art_of(&a));
        assert_eq!((w, h), a.canvas, "{} size", a.background);
        assert_eq!((background_for(&art_of(&a), a.canvas).unwrap().w, background_for(&art_of(&a), a.canvas).unwrap().h), a.canvas);
        assert_eq!(kind == MapKind::Vertical, l.nunchuk_button.is_some());
        assert_eq!(l.nunchuk_callouts.len(), if kind == MapKind::Vertical { 6 } else { 0 });
    }
    // The 4:3 Horizontal (packaged as "...BASE.png") is the renamed artwork = the editor project's image.
    // Mission 88: apart from the Reset icon the owner redrew after M87 (and RGBA instead of RGB).
    let (now, w, _) = super::tests::rgb_of(&art("SWFii 4x3 Button mapping Horizontal.png"));
    assert!(super::tests::same_except_reset_icon(&now, &super::tests::rgb_of(&super::tests::project_png(H43_PROJECT)).0, w, 0));
    // The 16:9 Vertical picture: black 854 x 480 with the 4:3 picture at x 107, pixel for pixel.
    let (v43, _, _, _) = decode_rgba(&art("SWFii 4x3 Button mapping Vertical+Nun_Chuck.png"));
    let (v169, _, _, _) = decode_rgba(&art("SWFii 16x9 Button mapping Vertical+Nun_Chuck.png"));
    // Mission 88: the owner redrew the Reset icon in each design separately after M87: compared outside the icon box.
    for y in 0..480usize {
        if (420..450).contains(&y) {
            assert_eq!(&v169[(y * 854 + 107) * 3..(y * 854 + 107 + 255) * 3], &v43[y * 640 * 3..(y * 640 + 255) * 3], "row {y}");
            assert_eq!(&v169[(y * 854 + 107 + 300) * 3..(y * 854 + 747) * 3], &v43[(y * 640 + 300) * 3..(y + 1) * 640 * 3], "row {y}");
            continue;
        }
        assert_eq!(&v169[(y * 854 + 107) * 3..(y * 854 + 747) * 3], &v43[y * 640 * 3..(y + 1) * 640 * 3], "row {y}");
        assert!(v169[y * 854 * 3..(y * 854 + 107) * 3].iter().all(|c| *c == 0) && v169[(y * 854 + 747) * 3..(y + 1) * 854 * 3].iter().all(|c| *c == 0));
    }
    // The pop-up: 1024 x 690 with real transparency (kept, not flattened).
    let p = popup();
    assert_eq!((p.size, p.background_file.as_str(), p.ids.len(), p.rows.len()), ((1024, 690), POPUP_FILE, POPUP_ELEMENT_COUNT, 6));
    let (rgba, w, h, alpha) = decode_rgba(&art(POPUP_FILE));
    assert!(alpha && (w, h) == (1024, 690));
    assert_eq!(rgba[3], 0, "transparent corner");
    assert_eq!(rgba[((680 * 1024 + 512) * 4) + 3], 0, "the bottom margin (where Done goes) is transparent");
    assert!(rgba[((300 * 1024 + 512) * 4) + 3] == 255, "opaque panel");
    assert_eq!(std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/mapping/SWFii_Nunchuk_Mapping_Popup_layout.json")).unwrap().as_bytes(), std::fs::read(format!(r"{EDITOR}\{POPUP_LAYOUT_FILE}")).unwrap());
    assert_eq!(p.done, Rect::new(363.0, 623.0, 380.0, 62.0));
    assert!(p.done.y > 615.0, "Done sits below the artwork's opaque part, inside the canvas");
}

#[test]
fn m82_widescreen_layouts_are_the_4x3_layouts_moved_107_px_once() {
    for kind in [MapKind::Horizontal, MapKind::Vertical] {
        let (n, w) = (layout_of(&map_assets(kind, false)), layout_of(&map_assets(kind, true)));
        let sh = |r: Rect| Rect::new(r.x + 107.0, r.y, r.w, r.h);
        for (a, b) in n.rows.iter().zip(&w.rows) {
            assert_eq!((sh(a.field.rect), sh(a.select), sh(a.left), sh(a.right)), (b.field.rect, b.select, b.left, b.right));
            assert_eq!(a.callout.map(|c| sh(c.rect)), b.callout.map(|c| c.rect));
            assert_eq!((a.field.font_size, a.field.align), (b.field.font_size, b.field.align));
        }
        assert_eq!((sh(n.back), sh(n.reset), sh(n.save)), (w.back, w.reset, w.save));
        assert_eq!(n.nunchuk_button.map(sh), w.nunchuk_button);
        for (a, b) in n.nunchuk_callouts.iter().zip(&w.nunchuk_callouts) {
            assert_eq!(sh(a.rect), b.rect);
        }
        // Everything stays over the central artwork in 16:9.
        for r in w.rows.iter().flat_map(|r| [r.field.rect, r.select, r.left, r.right]) {
            assert!(r.x >= 107.0 && r.right() <= 747.0, "{r:?}");
        }
    }
}

#[test]
fn m82_vertical_layout_keeps_the_users_own_geometry() {
    let l = layout_of(&map_assets(MapKind::Vertical, false));
    // Values from the user's Vertical project (not the Horizontal layout's).
    assert_eq!(l.rows[row("dpad_up")].callout.unwrap().rect, Rect::new(163.0, 132.0, 24.0, 10.0));
    assert_eq!(l.rows[row("plus")].callout.unwrap().rect, Rect::new(185.0, 236.0, 31.0, 10.0));
    assert_eq!(l.nunchuk_callouts[0].rect, Rect::new(82.0, 156.0, 18.0, 6.0));
    assert_eq!((l.nunchuk_callouts[5].rect.x, l.nunchuk_callouts[5].rect.y), (36.0, 159.0));
    assert_eq!(l.nunchuk_button, Some(Rect::new(196.0, 323.0, 142.0, 43.0)));
    let h = layout_of(&map_assets(MapKind::Horizontal, false));
    assert_ne!(l.rows[row("dpad_up")].callout, h.rows[row("dpad_up")].callout, "Vertical callouts are its own");
    // Tiny boxes use the 7 px font (fits inside); Horizontal keeps the M81 callout font.
    assert_eq!(callout_font_index(MapKind::Vertical, &l.nunchuk_callouts[0]), 4);
    assert_eq!(callout_font_index(MapKind::Horizontal, &h.rows[0].callout.unwrap()), 1);
}

#[test]
fn m82_damaged_or_mismatched_layouts_are_refused() {
    let v = embedded_layout(&map_assets(MapKind::Vertical, false));
    let h = embedded_layout(&map_assets(MapKind::Horizontal, true));
    assert!(parse_layout(v, MapKind::Horizontal).is_err(), "64 elements are not the Horizontal screen");
    assert!(parse_layout(h, MapKind::Vertical).is_err(), "the Horizontal layout lacks the Nunchuk elements");
    assert!(parse_layout(&v.replacen("\"button_nunchuk_mapping\"", "\"button_nunchuk_mappingx\"", 1), MapKind::Vertical).is_err());
    assert!(parse_layout(&v.replacen("\"callout_nunchuk_z\"", "\"callout_nunchuk_c\"", 1), MapKind::Vertical).is_err());
    assert!(parse_layout(&v.replacen("\"width\": 640", "\"width\": 800", 1), MapKind::Vertical).is_err(), "only 640 or 854 canvases");
    assert!(parse_map_layout(h).is_err(), "the M80 entry point stays 640 x 480 only");
    let p = embedded_popup_layout();
    assert!(parse_popup_layout(&p.replacen("\"button_nunchuk_done\"", "\"button_done\"", 1)).is_err());
    assert!(parse_popup_layout(&p.replacen("\"select_nunchuk_up\"", "\"select_nunchuk_c\"", 1)).is_err());
    assert!(parse_popup_layout(&p.replacen("\"width\": 1024", "\"width\": 2048", 1)).is_err());
    assert!(parse_popup_layout(v).is_err());
}

#[test]
fn m82_asset_selection_prefers_the_native_design_and_falls_back_to_4x3() {
    for kind in [MapKind::Horizontal, MapKind::Vertical] {
        let w = asset_candidates(kind, true);
        assert_eq!((w[0].canvas, w[1].canvas), (WIDE, CANVAS));
        assert_eq!(asset_candidates(kind, false), vec![map_assets(kind, false)], "4:3 never uses the 16:9 picture");
    }
    assert_eq!(map_assets(MapKind::Horizontal, false), MapAssets { kind: MapKind::Horizontal, layout: LAYOUT_FILE, background: BACKGROUND_FILE, canvas: CANVAS });
    // A 16:9 picture is refused for a 4:3 design and vice versa (never stretched).
    assert!(background_for(&art("SWFii 16x9 Button mapping Vertical+Nun_Chuck.png"), CANVAS).is_err());
    assert!(background_for(&art("SWFii 4x3 Button mapping Vertical+Nun_Chuck.png"), WIDE).is_err());
}

// ------------------------------------------------------------------ vertical screen
#[test]
fn m82_vertical_rows_are_upright_without_the_sideways_permutation() {
    assert_eq!(MapKind::Vertical.row_buttons(), [Some(10), Some(11), Some(12), Some(13), Some(4), Some(5), Some(0), Some(1), None, Some(14), Some(15)]);
    assert_ne!(MapKind::Vertical.row_buttons(), ROW_BUTTON);
    let ed = vertical_editor(false, Choice::RemoteVertical);
    let want = [("dpad_up", "Up"), ("dpad_down", "Down"), ("dpad_left", "Left"), ("dpad_right", "Right"), ("plus", "Enter"), ("minus", "Escape"), ("a", "Mouse Left Click"), ("b", "Mouse Right Click"), ("home", "Reserved"), ("2", "Space")];
    for (id, t) in want {
        assert_eq!(ed.field_text(row(id)), t, "{id}");
    }
    // Editing "D-pad Up" on the Vertical screen changes the physical Up button (10), nothing else.
    let mut ed = ed;
    ed.set_binding(row("dpad_up"), Binding::key(26));
    assert_eq!(ed.edit.map[10], Binding::key(26));
    assert_eq!(ed.edit.map[13], ed.baseline.map[13]);
    assert!(!ed.cycle(HOME_ROW, 1), "HOME stays reserved");
    assert_eq!(ed.field_text(HOME_ROW), "Reserved");
}

#[test]
fn m82_nunchuk_values_follow_the_profile_on_popup_and_callouts() {
    // Wiimote & Nunchuck defaults: stick = arrow keys, C = Shift, Z = Space.
    let ed = vertical_editor(false, Choice::RemoteNunchuk);
    let texts: Vec<String> = (0..6).map(|i| ed.nunchuk_text(i)).collect();
    assert_eq!(texts, ["Up", "Down", "Left", "Right", "Left Shift", "Space"]);
    for i in 0..6 {
        assert!(nunchuk_callout_display(&ed, i).is_some_and(|t| !t.is_empty()));
        assert!(popup_field_display(&ed, i).is_some());
    }
    // Mission 88: Wiimote (Vertical) now includes the optional Nunchuk and starts from the Wiimote & Nunchuck defaults
    // (M82-M87: the stick moved the pointer by default on Wiimote (Vertical)).
    let ev = vertical_editor(false, Choice::RemoteVertical);
    assert_eq!(ev.nunchuk_text(0), "Up");
    // Live sync: a pop-up edit is what the callout shows at once.
    let mut ed = ed;
    ed.set_nunchuk_binding(4, Binding::key(29));
    assert_eq!(ed.nunchuk_text(4), "Z");
    assert_eq!(nunchuk_callout_display(&ed, 4).as_deref(), Some("Z"));
    assert_eq!(ed.edit.map[16], Binding::key(29));
}

// ------------------------------------------------------------------ pop-up behaviour
#[test]
fn m82_popup_opens_from_the_button_is_modal_and_done_returns_focus() {
    let mut ed = vertical_editor(false, Choice::RemoteNunchuk);
    // Keyboard: from the last row DOWN reaches the Nunchuk Mapping button, then Save; UP goes back.
    ed.focus = Focus::Field(10);
    press(&mut ed, bit::DOWN);
    assert_eq!(ed.focus, Focus::Nunchuk);
    press(&mut ed, bit::LEFT);
    assert_eq!(ed.focus, Focus::Nunchuk, "LEFT/RIGHT do nothing on the button");
    press(&mut ed, bit::DOWN);
    assert_eq!(ed.focus, Focus::Save);
    press(&mut ed, bit::UP);
    assert_eq!(ed.focus, Focus::Nunchuk);
    press(&mut ed, bit::A);
    assert_eq!(ed.modal, Modal::Nunchuk(PopFocus::Field(0)));
    // Inside: UP/DOWN over the six rows and Done (wrapping), RIGHT changes the value.
    for _ in 0..6 {
        press(&mut ed, bit::DOWN);
    }
    assert_eq!(ed.modal, Modal::Nunchuk(PopFocus::Done));
    press(&mut ed, bit::DOWN);
    assert_eq!(ed.modal, Modal::Nunchuk(PopFocus::Field(0)));
    press(&mut ed, bit::UP);
    press(&mut ed, bit::UP);
    assert_eq!(ed.modal, Modal::Nunchuk(PopFocus::Field(5)));
    let before = ed.edit.map[17];
    press(&mut ed, bit::RIGHT);
    assert_ne!(ed.edit.map[17], before, "Z changed");
    assert!(ed.changed(), "pop-up edits are unsaved changes");
    // The main screen underneath is blocked: its Save cannot be clicked, and no main control is hit.
    let save = ed.layout.save;
    assert_eq!(ed.hit(center(save).0, center(save).1), Hit::None);
    let a = click(&mut ed, center(save));
    assert!(!matches!(a, MapAction::Save(_) | MapAction::Exit), "{a:?}");
    // (A over no control acts on the pop-up's focused row, as on the main screen: its full list, still modal.)
    assert!(matches!(ed.modal, Modal::Nunchuk(_)) || matches!(&ed.modal, Modal::List(m) if m.popup), "{:?}", ed.modal);
    if let Modal::List(_) = ed.modal {
        press(&mut ed, bit::B);
    }
    assert!(matches!(ed.modal, Modal::Nunchuk(_)), "{:?}", ed.modal);
    // Done: closes, keeps the edit (not saved, not discarded), focus back on the button.
    ed.modal = Modal::Nunchuk(PopFocus::Done);
    press(&mut ed, bit::DOWN); // Mission 83: back to the D-pad after the pointer click (reveal only, stays on Done)
    press(&mut ed, bit::A);
    assert_eq!((ed.modal.clone(), ed.focus), (Modal::None, Focus::Nunchuk));
    assert_ne!(ed.edit.map[17], before);
    // B and HOME close it the same way.
    for b in [bit::B, bit::HOME] {
        press(&mut ed, bit::A);
        assert!(matches!(ed.modal, Modal::Nunchuk(_)));
        press(&mut ed, b);
        assert_eq!((ed.modal.clone(), ed.focus), (Modal::None, Focus::Nunchuk));
    }
    assert_ne!(ed.edit.map[17], before, "closing never discards");
    // Back on the main screen now asks about the unsaved Nunchuk change.
    press(&mut ed, bit::B);
    assert!(matches!(ed.modal, Modal::Unsaved(_)));
}

#[test]
fn m82_popup_full_list_returns_to_the_popup_and_sets_the_direction() {
    let mut ed = vertical_editor(false, Choice::RemoteNunchuk);
    ed.open_popup();
    ed.modal = Modal::Nunchuk(PopFocus::Field(2));
    press(&mut ed, bit::A);
    let Modal::List(m) = ed.modal.clone() else { panic!("list expected: {:?}", ed.modal) };
    assert!(m.popup && m.row == 2);
    // Pick "A" key from the letters category through the list API.
    let items = category_items(m.cat);
    let mut m2 = m.clone();
    m2.in_items = true;
    m2.item = items.iter().position(|b| *b == Binding::key(80)).unwrap_or(0);
    ed.modal = Modal::List(m2);
    press(&mut ed, bit::A);
    assert_eq!(ed.modal, Modal::Nunchuk(PopFocus::Field(2)), "back in the pop-up on the same row");
    // B in the list goes back to the pop-up too.
    press(&mut ed, bit::A);
    press(&mut ed, bit::B);
    assert!(matches!(ed.modal, Modal::Nunchuk(_) | Modal::List(_)));
}

#[test]
fn m82_popup_pointer_hits_use_the_same_transform_as_drawing() {
    for wide in [false, true] {
        let mut ed = vertical_editor(wide, Choice::RemoteNunchuk);
        let v = ed.popup_view.unwrap();
        let canvas = ed.layout.canvas;
        assert_eq!(v, PopupView::new(canvas, (1024, 690)));
        assert!((v.s - POPUP_WIDTH / 1024.0).abs() < 1e-6, "uniform scale (Mission 83: 440 / 1024)");
        // Mission 83: 440 x 296.5 centred (M82: 600 x 404 at 20 / 127, 38).
        assert_eq!((v.ox, v.oy), (if wide { 207.0 } else { 100.0 }, 92.0));
        let b = v.bounds((1024, 690));
        assert!(b.x >= 0.0 && b.y >= 0.0 && b.right() <= canvas.0 as f32 && b.bottom() <= canvas.1 as f32, "whole pop-up incl. Done on screen: {b:?}");
        // Same physical size in 4:3 and 16:9 (square design pixels in both).
        assert!((b.w - POPUP_WIDTH).abs() < 0.01);
        let p = ed.popup.clone().unwrap();
        ed.open_popup();
        for (i, r) in p.rows.iter().enumerate() {
            assert_eq!(ed.hit(center(v.rect(r.left)).0, center(v.rect(r.left)).1), Hit::PopArrow(i, false));
            assert_eq!(ed.hit(center(v.rect(r.right)).0, center(v.rect(r.right)).1), Hit::PopArrow(i, true));
            assert_eq!(ed.hit(center(v.rect(r.select)).0, center(v.rect(r.select)).1), Hit::PopSelect(i));
            let (lx, ly) = v.to_local(center(v.rect(r.select)).0, center(v.rect(r.select)).1);
            assert!((lx - center(r.select).0).abs() < 0.01 && (ly - center(r.select).1).abs() < 0.01);
        }
        let d = v.rect(p.done);
        assert_eq!(ed.hit(center(d).0, center(d).1), Hit::PopDone);
        assert_eq!(ed.hit(2.0, 2.0), Hit::None);
        // Clicking an arrow changes the value; clicking Done closes.
        let before = ed.nunchuk_value(0);
        click(&mut ed, center(v.rect(p.rows[0].right)));
        assert_ne!(ed.nunchuk_value(0), before);
        click(&mut ed, center(d));
        assert_eq!((ed.modal.clone(), ed.focus), (Modal::None, Focus::Nunchuk));
        // The main screen's Nunchuk Mapping button is clickable (also with no Nunchuk connected: Vertical choice).
        let mut ev = vertical_editor(wide, Choice::RemoteVertical);
        let nb = ev.layout.nunchuk_button.unwrap();
        assert_eq!(ev.hit(center(nb).0, center(nb).1), Hit::NunchukButton);
        click(&mut ev, center(nb));
        assert!(matches!(ev.modal, Modal::Nunchuk(_)));
    }
}

#[test]
fn m82_popup_missing_layout_is_reported_not_crashing() {
    let p = profile(Choice::RemoteNunchuk, true);
    let mut ed = MapEditor::new(layout_of(&map_assets(MapKind::Vertical, false)), p.clone(), p, HighlightColor::Red, "g");
    ed.focus = Focus::Nunchuk;
    press(&mut ed, bit::A);
    assert_eq!(ed.modal, Modal::None);
    assert!(ed.note.as_deref().is_some_and(|n| n.contains("not available")));
}

// ------------------------------------------------------------------ save / reset / persistence
#[test]
fn m82_save_commits_wiimote_and_nunchuk_and_reset_restores_both() {
    let mut ed = vertical_editor(false, Choice::RemoteNunchuk);
    ed.set_binding(row("a"), Binding::key(4));
    ed.set_nunchuk_binding(0, Binding::key(26)); // Analog Up = W
    ed.set_nunchuk_binding(5, Binding::key(44));
    assert_eq!(ed.edit.sticks[0], STICK_CUSTOM);
    ed.focus = Focus::Save;
    let MapAction::Save(saved) = press(&mut ed, bit::A) else { panic!("save expected") };
    assert_eq!(saved.map[0], Binding::key(4));
    assert_eq!(saved.stick_bindings().unwrap()[0], Binding::key(26));
    assert_eq!(saved.stick_bindings().unwrap()[1], Binding::key(81), "untouched directions keep their keys");
    let text = saved.encode();
    assert!(text.contains("sticks=4,0\n") && text.contains("a0=26,0,0,0,0\n") && text.contains("a3=79,0,0,0,0\n"));
    assert_eq!(Profile::decode(&text), Some(saved.clone()));
    // Reset puts the defaults back for the buttons AND the Nunchuk (working copy; Save stores it).
    let mut ed = MapEditor::new(layout_of(&map_assets(MapKind::Vertical, true)), saved.clone(), profile(Choice::RemoteNunchuk, true), HighlightColor::Red, "g").with_popup(popup());
    ed.focus = Focus::Reset;
    press(&mut ed, bit::A);
    assert_eq!(ed.edit.sticks[0], 1);
    assert_eq!(ed.edit.map, profile(Choice::RemoteNunchuk, true).map);
    assert_eq!(ed.nunchuk_text(0), "Up");
    assert!(ed.changed());
}

#[test]
fn m82_profiles_stay_backward_compatible() {
    // Every M81-era profile (no stick mode 4) encodes exactly as before: no new lines.
    for c in [Choice::RemoteHorizontal, Choice::RemoteVertical, Choice::RemoteNunchuk, Choice::UsbKeyboard, Choice::ProController, Choice::GameCube] {
        let p = profile(c, true);
        let t = p.encode();
        assert!(!t.lines().any(|l| l.starts_with('a')), "{c:?}: {t}");
        assert_eq!(Profile::decode(&t), Some(p));
    }
    // A classic mode chosen through the pop-up is stored as that mode (no custom lines).
    let mut p = profile(Choice::RemoteNunchuk, true);
    let arrows = p.stick_bindings().unwrap();
    p.set_stick_bindings([Binding::key(26), Binding::key(22), Binding::key(4), Binding::key(7)]);
    assert_eq!((p.sticks[0], p.stick_map), (2, [Binding::default(); 4]));
    p.set_stick_bindings(arrows);
    assert_eq!(p.encode(), profile(Choice::RemoteNunchuk, true).encode());
    p.set_stick_bindings([Binding::default(); 4]);
    assert_eq!(p.sticks[0], 0);
    // Strict: mode 4 needs its four lines, and the lines are refused without mode 4 or twice.
    let mut c = profile(Choice::RemoteNunchuk, true);
    c.set_stick_bindings([Binding::key(26), Binding::key(81), Binding::key(80), Binding { keys: [79, 225, 0, 0], mouse: 1 }]);
    let t = c.encode();
    assert_eq!(Profile::decode(&t), Some(c));
    assert!(Profile::decode(&t.replace("a2=80,0,0,0,0\n", "")).is_none());
    assert!(Profile::decode(&t.replace("sticks=4,0", "sticks=1,0")).is_none());
    assert!(Profile::decode(&t.replace("a2=80,0,0,0,0\n", "a1=80,0,0,0,0\n")).is_none());
    assert!(Profile::decode(&t.replace("a0=26,0,0,0,0", "a0=26,0,0,0,9")).is_none());
    assert!(Profile::decode(&t.replace("sticks=4,0", "sticks=0,4")).is_none(), "stick 1 never uses mode 4");
    // The pointer stick (mode 3) is shown as Pointer; editing one direction makes it custom keys.
    let mut ed = vertical_editor(false, Choice::RemoteVertical);
    // Mission 88: the unified Wiimote (Vertical) defaults use arrow keys; the Pointer mode (3) is still selectable.
    assert_eq!(ed.edit.sticks[0], 1);
    ed.edit.sticks[0] = 3;
    assert_eq!(ed.nunchuk_text(0), "Pointer");
    ed.set_nunchuk_binding(0, Binding::key(82));
    assert_eq!(ed.edit.sticks[0], STICK_CUSTOM);
    assert_eq!(ed.nunchuk_text(1), "None");
    // The Horizontal screen's profile never gains stick lines (it has no pop-up and its Reset is as in M81).
    let h = profile(Choice::RemoteHorizontal, false);
    let mut eh = MapEditor::new(layout_of(&map_assets(MapKind::Horizontal, true)), h.clone(), h.clone(), HighlightColor::Red, "g");
    eh.set_binding(row("2"), Binding::key(29));
    eh.reset();
    assert_eq!((eh.edit.sticks, eh.edit.stick_map), (h.sticks, h.stick_map));
}

// ------------------------------------------------------------------ gameplay input
#[test]
fn m82_custom_nunchuk_stick_drives_real_keys_with_deadzone_hysteresis_and_release() {
    let mut p = profile(Choice::RemoteNunchuk, true);
    // Up = W, Down = S, Left = Q, Right = E (not a classic mode).
    p.set_stick_bindings([Binding::key(26), Binding::key(22), Binding::key(20), Binding::key(8)]);
    assert_eq!(p.sticks[0], STICK_CUSTOM);
    let mut m = Mapper::default();
    assert!(keys_down(&feed(&mut m, &p, stick(0.0, 0.2))).is_empty(), "inside the 25% dead zone");
    assert_eq!(keys_down(&feed(&mut m, &p, stick(0.0, 0.6))), [PhysicalKey::KeyW], "stick up");
    assert!(keys_up(&feed(&mut m, &p, stick(0.0, 0.2))).is_empty(), "hysteresis: still held at 20% (release below 18.75%)");
    assert_eq!(keys_up(&feed(&mut m, &p, stick(0.0, 0.1))), [PhysicalKey::KeyW]);
    assert_eq!(keys_down(&feed(&mut m, &p, stick(0.0, -0.9))), [PhysicalKey::KeyS], "down");
    feed(&mut m, &p, stick(0.0, 0.0));
    let mut d = keys_down(&feed(&mut m, &p, stick(-0.7, 0.7)));
    d.sort_by_key(|k| format!("{k:?}"));
    assert_eq!(d, [PhysicalKey::KeyQ, PhysicalKey::KeyW], "diagonal = two directions");
    assert_eq!(keys_down(&feed(&mut m, &p, stick(0.7, 0.7))), [PhysicalKey::KeyE]);
    // Disconnect releases every held key.
    let mut u = keys_up(&feed(&mut m, &p, Snapshot::default()));
    u.sort_by_key(|k| format!("{k:?}"));
    assert_eq!(u, [PhysicalKey::KeyE, PhysicalKey::KeyW]);
    // C and Z are ordinary button bindings (BUTTONS 16, 17).
    p.map[16] = Binding::key(29);
    p.map[17] = Binding::key(44);
    let v = feed(&mut m, &p, Snapshot { connected: true, held: 1 << 16 | 1 << 17, axes: [0.0; 4] });
    let mut d = keys_down(&v);
    d.sort_by_key(|k| format!("{k:?}"));
    assert_eq!(d, [PhysicalKey::KeyZ, PhysicalKey::Space]);
    // A stick direction sharing a key with a held button does not release it early.
    p.set_stick_bindings([Binding::key(44), Binding::default(), Binding::default(), Binding::default()]);
    feed(&mut m, &p, Snapshot { connected: true, held: 1 << 17, axes: [0.0, 0.8, 0.0, 0.0] });
    assert!(!keys_up(&feed(&mut m, &p, Snapshot { connected: true, held: 1 << 17, axes: [0.0; 4] })).contains(&PhysicalKey::Space));
    // Classic modes are unchanged (arrow keys from the default Nunchuk profile).
    let q = profile(Choice::RemoteNunchuk, true);
    let mut m = Mapper::default();
    assert_eq!(keys_down(&feed(&mut m, &q, stick(0.9, 0.0))), [PhysicalKey::ArrowRight]);
}

// ------------------------------------------------------------------ runtime renders (SoftDevice)
fn render(dev: &mut SoftDevice, kind: MapKind, wide_design: bool, ed: &MapEditor, popup_art: bool) -> Vec<u8> {
    let a = map_assets(kind, wide_design);
    let mut r = MapRenderer::with_canvas(dev, Some(background_for(&art_of(&a), a.canvas).unwrap()), a.canvas);
    if popup_art {
        let v = ed.popup_view.unwrap();
        r.set_popup(dev, Some(popup_texture(&art(POPUP_FILE), (1024, 690), &v).unwrap()));
    }
    r.draw(dev, ed);
    dev.rgb_bytes()
}

#[test]
fn m82_native_16x9_horizontal_matches_the_pillarboxed_4x3_screen() {
    let h = profile(Choice::RemoteHorizontal, false);
    let a43 = map_assets(MapKind::Horizontal, false);
    let a169 = map_assets(MapKind::Horizontal, true);
    let e43 = MapEditor::new(layout_of(&a43), h.clone(), h.clone(), HighlightColor::Red, "g");
    let e169 = MapEditor::new(layout_of(&a169), h.clone(), h.clone(), HighlightColor::Red, "g");
    let mut d1 = SoftDevice::new(854, 480);
    let mut r1 = MapRenderer::with_canvas(&mut d1, Some(background_for(&art_of(&a169), WIDE).unwrap()), WIDE);
    assert_eq!(r1.view(), View { s: 1.0, ox: 0.0, oy: 0.0 }, "854 design on an 854 screen: no offset added again");
    r1.draw(&mut d1, &e169);
    let native = d1.rgb_bytes();
    let mut d2 = SoftDevice::new(854, 480);
    let mut r2 = MapRenderer::with_canvas(&mut d2, Some(background_for(&art_of(&a43), CANVAS).unwrap()), CANVAS);
    assert_eq!(r2.view(), View { s: 1.0, ox: 107.0, oy: 0.0 }, "fallback: M81 pillarbox");
    r2.draw(&mut d2, &e43);
    let pillar = d2.rgb_bytes();
    save_png("runtime_h_16x9_native.png", &native, 854, 480);
    save_png("runtime_h_16x9_fallback_pillarbox.png", &pillar, 854, 480);
    // Same picture: identical except the artwork's outermost columns (see the conversion report: <= 2 levels).
    let mut diff = 0;
    for y in 0..480 {
        for x in 108..746 {
            // Mission 88: the owner redrew the Reset icon in each design separately after M87.
            if (107 + 255..107 + 300).contains(&x) && (420..450).contains(&y) {
                continue;
            }
            diff += (px(&native, 854, x, y) != px(&pillar, 854, x, y)) as usize;
        }
    }
    assert_eq!(diff, 0, "inner area identical");
    for (x, y) in [(5u32, 240u32), (848, 240)] {
        assert_eq!(px(&native, 854, x, y), [0, 0, 0]);
    }
    // 4:3 screen, 4:3 design: as in M81.
    let mut d3 = SoftDevice::new(640, 480);
    let mut r3 = MapRenderer::with_canvas(&mut d3, Some(background_for(&art_of(&a43), CANVAS).unwrap()), CANVAS);
    assert_eq!(r3.view(), View { s: 1.0, ox: 0.0, oy: 0.0 });
    r3.draw(&mut d3, &e43);
    save_png("runtime_h_4x3.png", &d3.rgb_bytes(), 640, 480);
}

#[test]
fn m82_vertical_screens_and_popup_render_in_4x3_and_16x9() {
    for wide in [false, true] {
        let (w, tag) = if wide { (854u32, "16x9") } else { (640, "4x3") };
        let dx = if wide { 107.0 } else { 0.0 };
        let mut dev = SoftDevice::new(w, 480);
        let mut ed = vertical_editor(wide, Choice::RemoteNunchuk);
        let a = map_assets(MapKind::Vertical, wide);
        let (src, _, _, _) = decode_rgba(&art_of(&a));
        let main = render(&mut dev, MapKind::Vertical, wide, &ed, true);
        save_png(&format!("runtime_v_{tag}_main.png"), &main, w, 480);
        // Artwork unchanged away from the controls (title strip, controller drawing).
        for (x, y) in [(60.0f32, 30.0f32), (330.0, 30.0), (300.0, 200.0)] {
            let (xi, yi) = ((x + dx) as u32, y as u32);
            let i = ((yi * w + xi) * 3) as usize;
            assert_eq!(px(&main, w, xi, yi), [src[i], src[i + 1], src[i + 2]], "artwork pixel {x},{y}");
        }
        // The SWFii-drawn silver Nunchuk Mapping button: light pixels with dark lettering inside its rectangle.
        let nb = ed.layout.nunchuk_button.unwrap();
        let (cx, cy) = (nb.x as u32 + 8, (nb.y + nb.h * 0.7) as u32);
        let c = px(&main, w, cx, cy);
        assert!(c.iter().all(|v| *v > 150) && (c[0] as i32 - c[2] as i32).abs() < 30, "silver at {cx},{cy}: {c:?}");
        let dark = (nb.y as u32..nb.bottom() as u32).flat_map(|y| (nb.x as u32..nb.right() as u32).map(move |x| (x, y))).filter(|&(x, y)| px(&main, w, x, y).iter().all(|v| *v < 90)).count();
        assert!(dark > 40, "button label: {dark}");
        // Every Nunchuk callout has text drawn.
        let bare = {
            let mut d = SoftDevice::new(w, 480);
            let mut r = MapRenderer::with_canvas(&mut d, Some(background_for(&art_of(&a), a.canvas).unwrap()), a.canvas);
            let mut e2 = vertical_editor(wide, Choice::RemoteNunchuk);
            e2.edit.set_stick_bindings([Binding::default(); 4]);
            e2.edit.map[16] = Binding::default();
            e2.edit.map[17] = Binding::default();
            r.draw(&mut d, &e2);
            d.rgb_bytes()
        };
        for (i, cf) in ed.layout.nunchuk_callouts.iter().enumerate() {
            assert!(changed_in(&main, &bare, w, cf.rect) > 0, "Nunchuk callout {i} shows the value");
        }
        // Focus on the button (accent outline).
        ed.focus = Focus::Nunchuk;
        let f = render(&mut dev, MapKind::Vertical, wide, &ed, true);
        save_png(&format!("runtime_v_{tag}_focus_nunchuk_button.png"), &f, w, 480);
        assert!(changed_in(&main, &f, w, nb.inset(-6.0, -6.0)) > 50);
        // The pop-up: dimmed backdrop, artwork, values, Done; focus on row 0.
        ed.open_popup();
        let p = render(&mut dev, MapKind::Vertical, wide, &ed, true);
        save_png(&format!("runtime_v_{tag}_popup.png"), &p, w, 480);
        let v = ed.popup_view.unwrap();
        let b = v.bounds((1024, 690));
        // Outside the pop-up the main screen is darker (dimmed), not replaced.
        let (ox, oy) = ((b.x as u32).saturating_sub(10).max(2), 20u32);
        let (m0, p0) = (px(&main, w, ox, oy), px(&p, w, ox, oy));
        let lum = |c: [u8; 3]| c.iter().map(|v| *v as u32).sum::<u32>();
        assert!(lum(p0) < lum(m0) || lum(m0) < 30, "dimmed: {m0:?} -> {p0:?}");
        // Done in the bottom margin: silver, inside the screen.
        let d = v.rect(ed.popup.as_ref().unwrap().done);
        assert!(d.bottom() <= 480.0);
        let dc = px(&p, w, (d.x + 10.0) as u32, (d.y + d.h * 0.7) as u32);
        assert!(dc.iter().all(|v| *v > 140), "Done button silver: {dc:?}");
        // Each value field has text.
        let pl = ed.popup.clone().unwrap();
        for (i, r) in pl.rows.iter().enumerate() {
            let fr = v.rect(r.field.rect);
            let darkish = (fr.y as u32..fr.bottom() as u32).flat_map(|y| (fr.x as u32..fr.right() as u32).map(move |x| (x, y))).filter(|&(x, y)| px(&p, w, x, y).iter().all(|c| *c < 100)).count();
            assert!(darkish > 15, "pop-up value {i}: {darkish}");
        }
        ed.modal = Modal::Nunchuk(PopFocus::Done);
        save_png(&format!("runtime_v_{tag}_popup_focus_done.png"), &render(&mut dev, MapKind::Vertical, wide, &ed, true), w, 480);
        ed.modal = Modal::Nunchuk(PopFocus::Arrow(4, true));
        save_png(&format!("runtime_v_{tag}_popup_focus_arrow.png"), &render(&mut dev, MapKind::Vertical, wide, &ed, true), w, 480);
        // Without the pop-up picture (missing or low memory): a plain panel, still usable.
        ed.modal = Modal::Nunchuk(PopFocus::Field(0));
        let np = render(&mut dev, MapKind::Vertical, wide, &ed, false);
        save_png(&format!("runtime_v_{tag}_popup_no_artwork.png"), &np, w, 480);
        let mid = px(&np, w, (b.x + 30.0) as u32, (b.y + b.h / 2.0) as u32);
        assert!(mid.iter().all(|c| *c > 180), "plain light panel: {mid:?}");
        // A full list opened from the pop-up is drawn over it, centred.
        ed.open_list_in(1, true);
        save_png(&format!("runtime_v_{tag}_popup_list.png"), &render(&mut dev, MapKind::Vertical, wide, &ed, true), w, 480);
    }
}

#[test]
fn m82_popup_texture_is_downscaled_once_with_alpha() {
    let v = PopupView::new(CANVAS, (1024, 690));
    // Mission 83: the pop-up is 440 wide (was 600 x 404 in M82).
    assert_eq!(v.texture_size((1024, 690)), (440, 296));
    let t = popup_texture(&art(POPUP_FILE), (1024, 690), &v).unwrap();
    assert_eq!((t.w, t.h), (440, 296));
    assert!(t.data.len() < 1_100_000, "{}", t.data.len());
    assert!(popup_texture(&art("SWFii 4x3 Button mapping Vertical+Nun_Chuck.png"), (1024, 690), &v).is_err(), "wrong size refused");
    // Area scaling keeps flat colours and full transparency exact.
    let flat: Vec<u8> = (0..16 * 8).flat_map(|_| [100u8, 150, 200, 255]).collect();
    assert!(area_scale(&flat, 16, 8, 7, 3).chunks(4).all(|p| p == [100, 150, 200, 255]));
    let clear = vec![0u8; 16 * 8 * 4];
    assert!(area_scale(&clear, 16, 8, 5, 5).iter().all(|c| *c == 0));
}

#[test]
fn m82_list_and_question_panels_hit_where_they_are_drawn_on_the_16x9_canvas() {
    for wide in [false, true] {
        let dx = if wide { 107.0 } else { 0.0 };
        let mut ed = vertical_editor(wide, Choice::RemoteNunchuk);
        ed.open_list(row("a"));
        let it = list_item_rect(0);
        assert!(matches!(ed.hit(center(it).0 + dx, center(it).1), Hit::ModalItem(_)), "wide {wide}");
        let cat = list_category_rect(1);
        assert_eq!(ed.hit(center(cat).0 + dx, center(cat).1), Hit::ModalCategory(1));
        ed.modal = Modal::Unsaved(0);
        let q = unsaved_rect(2);
        assert_eq!(ed.hit(center(q).0 + dx, center(q).1), Hit::ModalChoice(2));
        // The drawn panel really is there: render and compare a pixel inside the shifted list panel.
        let mut dev = SoftDevice::new(if wide { 854 } else { 640 }, 480);
        ed.open_list(row("a"));
        let img = render(&mut dev, MapKind::Vertical, wide, &ed, false);
        let w = if wide { 854 } else { 640 };
        let inside = px(&img, w, (LIST_PANEL.x + 120.0 + dx) as u32, (LIST_PANEL.bottom() - 40.0) as u32);
        assert!(inside.iter().all(|c| *c < 60), "dark list panel at the hit-tested place: {inside:?}");
    }
}
