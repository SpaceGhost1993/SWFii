//! Mission 77-79 browser tests (PC). Rendering tests use the GX software device and write screenshots to
//! out/m79-shots/ (PNG) for visual review. Mission 79: the artwork is the shipped Red theme (assets/themes/). Every behaviour test runs on BOTH designs (4:3 and 16:9).
use super::*;
use wiiflash_gx::soft::SoftDevice;

fn layout_of(a: Aspect) -> Layout {
    parse_layout(a.embedded_layout()).expect("shipped layout parses")
}
fn layout() -> Layout {
    layout_of(Aspect::Standard)
}
fn wide() -> Layout {
    layout_of(Aspect::Wide)
}
fn press(b: &mut Browser, down: u32, held: u32, p: Option<(f32, f32)>) -> Action {
    b.update(&Input { down, held, pointer: p })
}
fn center(r: Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}
/// Mission 111: move the pointer to `p` deliberately (from 40 px away, more than POINTER_SWITCH_PX), so the browser
/// is in pointer mode with `p` under the pointer.
fn point(b: &mut Browser, p: (f32, f32)) -> Action {
    press(b, 0, 0, Some((p.0 - 40.0, p.1 - 40.0)));
    press(b, 0, 0, Some(p))
}
/// A press-and-release of A at `p`.
fn click(b: &mut Browser, p: (f32, f32)) -> Action {
    point(b, p);
    let a = press(b, bit::A, bit::A, Some(p));
    if a != Action::None {
        return a;
    }
    press(b, 0, 0, Some(p))
}
fn asset(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/assets/browser/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}
/// Mission 79: the shipped Red theme image for this design (byte-identical to the M78 artwork).
fn bg_png(a: Aspect) -> Vec<u8> {
    std::fs::read(format!("{}/assets/themes/{}", env!("CARGO_MANIFEST_DIR"), theme_file_name("RED", a))).unwrap()
}
fn bg_tex(a: Aspect) -> TexImage {
    let (w, h) = a.canvas();
    background_texture(&bg_png(a), w, h).unwrap()
}

// 1-4. both JSON layouts, canvases, PNG sizes, all nine element IDs -------------------------------------------------
#[test]
fn shipped_4x3_layout_matches_the_coordinate_editor_export() {
    let l = layout();
    assert_eq!((l.cw, l.ch), (640.0, 480.0));
    assert_eq!(l.list, Rect::new(28.0, 119.0, 297.0, 240.0));
    assert_eq!(l.scrollbar, Rect::new(334.0, 146.0, 36.0, 176.0));
    assert_eq!(l.up, Rect::new(334.0, 110.0, 37.0, 36.0));
    assert_eq!(l.down, Rect::new(334.0, 322.0, 37.0, 36.0));
    assert_eq!(l.settings, Rect::new(99.0, 391.0, 212.0, 48.0));
    assert_eq!(l.exit, Rect::new(332.0, 392.0, 213.0, 49.0));
    assert_eq!(l.preview, Rect::new(386.0, 115.0, 227.0, 238.0));
    assert_eq!(l.list_border, Some(Rect::new(18.0, 105.0, 312.0, 257.0)));
    assert_eq!(l.preview_border, Some(Rect::new(375.0, 105.0, 247.0, 258.0)));
    assert_eq!((l.rows, l.min_handle), (9, 16.0));
    assert_eq!(l.background_file, "swfii_game_browser_4x3_BASE.png");
    assert!(l.warnings.is_empty(), "{:?}", l.warnings);
}

#[test]
fn shipped_16x9_layout_matches_the_coordinate_editor_export() {
    let l = wide();
    assert_eq!((l.cw, l.ch), (854.0, 480.0));
    assert_eq!(l.list, Rect::new(30.0, 94.0, 389.0, 246.0));
    assert_eq!(l.scrollbar, Rect::new(434.0, 125.0, 40.0, 182.0));
    assert_eq!(l.up, Rect::new(433.0, 86.0, 43.0, 40.0));
    assert_eq!(l.down, Rect::new(433.0, 307.0, 43.0, 39.0));
    assert_eq!(l.settings, Rect::new(157.0, 383.0, 257.0, 58.0));
    assert_eq!(l.exit, Rect::new(437.0, 383.0, 260.0, 58.0));
    assert_eq!(l.preview, Rect::new(489.0, 93.0, 336.0, 246.0));
    assert_eq!(l.list_border, Some(Rect::new(20.0, 85.0, 408.0, 265.0)));
    assert_eq!(l.preview_border, Some(Rect::new(480.0, 84.0, 354.0, 266.0)));
    assert_eq!((l.rows, l.min_handle), (9, 15.0));
    assert_eq!(l.background_file, "swfii_game_browser_16x9_BASE.png");
    assert!(l.warnings.is_empty(), "{:?}", l.warnings);
    // The 16:9 layout is its own design, not the 4:3 one scaled.
    let s = layout();
    assert!((l.list.x / s.list.x - l.list.w / s.list.w).abs() > 0.05);
}

#[test]
fn app_folder_copies_and_pngs_match_each_design() {
    for a in ASPECTS {
        let disk = String::from_utf8(asset(a.layout_file())).unwrap();
        assert_eq!(disk, a.embedded_layout(), "{a:?}: the app-folder JSON is the built-in copy");
        let png = bg_png(a);
        let (w, h) = ruffle_render::utils::decode_define_bits_jpeg_dimensions(&png).unwrap();
        assert_eq!((w as u32, h as u32), a.canvas(), "{a:?} PNG size");
        let l = layout_of(a);
        assert_eq!((l.cw as u32, l.ch as u32), a.canvas());
        assert_eq!(l.background_file, a.background_file());
        // All nine element regions are inside the canvas.
        let all = [l.list, l.scrollbar, l.up, l.down, l.settings, l.exit, l.preview, l.list_border.unwrap(), l.preview_border.unwrap()];
        for r in all {
            assert!(r.x >= 0.0 && r.y >= 0.0 && r.right() <= l.cw && r.bottom() <= l.ch, "{a:?} {r:?}");
        }
    }
    // A design never accepts the other design's artwork.
    let (w, h) = Aspect::Wide.canvas();
    let Err(e) = background_texture(&bg_png(Aspect::Standard), w, h) else { panic!("4:3 artwork accepted as 16:9") };
    assert!(e.contains("expected 854 x 480"), "{e}");
}

#[test]
fn invalid_layouts_are_refused_with_a_reason() {
    for a in ASPECTS {
        let ok = a.embedded_layout();
        let cw = a.canvas().0;
        let mut cases = vec![
            (ok.replace("\"GAME_PREVIEW\"", "\"PREVIEW\""), "GAME_PREVIEW missing".to_string()),
            (ok.replace("\"linked_to\": \"GAME_LIST\"", "\"linked_to\": null"), "not linked".to_string()),
            (ok.replace(&format!("\"width\": {cw},\n    \"height\": 480,\n    \"aspect_ratio\""), "\"width\": 800,\n    \"height\": 480,\n    \"aspect_ratio\""),
             "canvas must be 640 x 480 or 854 x 480".to_string()),
            (ok.replace("\"visible_rows\": 9", "\"visible_rows\": 0"), "visible_rows".to_string()),
            (ok.replace("swfii-layout", "other"), "not a swfii-layout".to_string()),
            (ok[..ok.len() / 2].to_string(), String::new()),
        ];
        // A region pushed past the right edge of this canvas.
        let px = format!("\"x\": {},", layout_of(a).preview.x as u32);
        cases.push((ok.replacen(&px, &format!("\"x\": {},", cw - 10), 1), format!("outside the {cw} x 480 canvas")));
        for (text, want) in cases {
            assert_ne!(text, ok, "{a:?} {want}: replacement anchor not found");
            let e = parse_layout(&text).expect_err(&want);
            assert!(e.contains(&want), "{a:?}: {e} / {want}");
        }
        // Without the two border elements (an M77 export) the layout still works, without dynamic borders.
        let m77 = ok.replace("\"GAME_LIST_BORDER\"", "\"X1\"").replace("\"GAME_PREVIEW_BORDER\"", "\"X2\"");
        let l = parse_layout(&m77).unwrap();
        assert_eq!((l.list_border, l.preview_border), (None, None));
        assert!(l.borders().is_empty());
        assert_eq!(l.warnings.len(), 2, "{:?}", l.warnings);
    }
}

#[test]
fn json_reader_handles_the_basics() {
    let j = parse_json("\u{feff}{\"a\": [1, -2.5e1, true, null, \"x\\u0041\\n\"], \"b\": {}}").unwrap();
    assert_eq!(j.get("a"), Some(&Json::Arr(vec![Json::Num(1.0), Json::Num(-25.0), Json::Bool(true), Json::Null, Json::Str("xA\n".into())])));
    assert_eq!(j.get("b"), Some(&Json::Obj(vec![])));
    assert!(parse_json("{\"a\":1} x").is_err());
    assert!(parse_json("[1,]").is_err());
    assert!(parse_json(&"[".repeat(100)).is_err());
}

// 5. automatic layout selection, 6. coordinate transformation, 26. PAL/NTSC -----------------------------------------
#[test]
fn the_design_follows_the_logical_screen() {
    // Wii 4:3 setting: 640 logical (NTSC / PAL60 / 480p 480 lines, PAL 576i 528 lines).
    assert_eq!(Aspect::for_screen(640, 480), Aspect::Standard);
    assert_eq!(Aspect::for_screen(640, 528), Aspect::Standard);
    // Wii 16:9 setting: wiiflash_player_run sets 854 logical pixels (any refresh / scan mode).
    assert_eq!(Aspect::for_screen(854, 480), Aspect::Wide);
    assert_eq!(Aspect::for_screen(854, 528), Aspect::Wide);
    // Safe fallback for anything unusual: 4:3.
    assert_eq!(Aspect::for_screen(0, 0), Aspect::Standard);
    assert_eq!(Aspect::for_screen(700, 480), Aspect::Standard);
}

#[test]
fn one_view_maps_each_canvas_without_distortion() {
    // Each design on its own screen: identity (fills the screen, no margins).
    assert_eq!(View::fit(640.0, 480.0, 640.0, 480.0), View { s: 1.0, ox: 0.0, oy: 0.0 });
    assert_eq!(View::fit(854.0, 480.0, 854.0, 480.0), View { s: 1.0, ox: 0.0, oy: 0.0 });
    // PAL 576i (528 lines): unscaled, 24-line bands, for both designs.
    assert_eq!(View::fit(640.0, 528.0, 640.0, 480.0), View { s: 1.0, ox: 0.0, oy: 24.0 });
    assert_eq!(View::fit(854.0, 528.0, 854.0, 480.0), View { s: 1.0, ox: 0.0, oy: 24.0 });
    // Fallback only (16:9 screen, 4:3 files): centred with margins, never stretched.
    assert_eq!(View::fit(854.0, 480.0, 640.0, 480.0), View { s: 1.0, ox: 107.0, oy: 0.0 });
    let big = View::fit(1708.0, 960.0, 854.0, 480.0);
    assert_eq!(big.s, 2.0);
    for v in [big, View::fit(700.0, 500.0, 640.0, 480.0), View::fit(854.0, 528.0, 854.0, 480.0)] {
        for (x, y) in [(0.0, 0.0), (854.0, 480.0), (334.5, 146.25)] {
            let (lx, ly) = v.to_logical(x, y);
            let (dx, dy) = v.to_design(lx, ly);
            assert!((dx - x).abs() < 1e-3 && (dy - y).abs() < 1e-3);
        }
        assert_eq!(v.matrix(), [v.s, 0.0, 0.0, v.s, v.ox, v.oy]);
    }
    assert_eq!(View::fit(0.0, 0.0, 640.0, 480.0).s, 1.0);
}

// 8. nine-row calculations, 9. selection-highlight alignment ---------------------------------------------------------
#[test]
fn nine_rows_fill_each_list_exactly() {
    for l in [layout(), wide()] {
        assert!((l.row_h - l.list.h / 9.0).abs() < 1e-5);
        assert_eq!(l.row_rect(0).y, l.list.y);
        assert!((l.row_rect(8).bottom() - l.list.bottom()).abs() < 1e-3, "{}", l.row_rect(8).bottom());
        let b = Browser::new(l.clone(), 100, 0, HighlightColor::Red);
        // Every list pixel row belongs to exactly one slot.
        for y in l.list.y as u32..l.list.bottom() as u32 {
            let t = b.hit(l.list.x + 50.0, y as f32 + 0.5);
            let Target::Row(s) = t else { panic!("{y} {t:?}") };
            assert_eq!(s, ((y as f32 + 0.5 - l.list.y) / l.row_h) as usize);
        }
    }
    assert!((wide().row_h - 246.0 / 9.0).abs() < 1e-4);
}

#[test]
fn row_boundaries_sit_on_the_artwork_divider_lines() {
    // Divider lines are the darker horizontal lines inside the white list panel (measured per PNG at run time here).
    for a in ASPECTS {
        let l = layout_of(a);
        let bmp = ruffle_render::utils::decode_define_bits_jpeg(&bg_png(a), None).unwrap();
        let (w, data) = (bmp.width() as usize, bmp.data());
        let x = (l.list.x + l.list.w / 2.0) as usize;
        let lum = |y: usize| data[(y * w + x) * 3..][..3].iter().map(|&c| c as u32).sum::<u32>();
        // Rows 1..8 start at a divider: a pixel within 1.5 px of the boundary is darker than mid-row pixels.
        for k in 1..9 {
            let yb = l.list.y + k as f32 * l.row_h;
            let line = ((yb - 1.5).floor() as usize..=(yb + 1.5).ceil() as usize).map(lum).min().unwrap();
            let mid = lum((yb - l.row_h / 2.0) as usize);
            assert!(line + 15 < mid, "{a:?} divider {k} at {yb}: {line} vs {mid}");
        }
    }
}

#[test]
fn highlight_never_leaves_the_list_panel() {
    for l in [layout(), wide()] {
        for slot in 0..9 {
            let mut v = Vec::new();
            selection_shape(&mut v, l.row_rect(slot).inset(5.0, 3.0), [255, 0, 0]);
            for p in &v {
                assert!(p.x >= l.list.x - 1e-3 && p.x <= l.list.right() + 1e-3 && p.y >= l.list.y - 1e-3 && p.y <= l.list.bottom() + 1e-3, "slot {slot}: {p:?}");
            }
        }
    }
}

// 10. list scrolling, selection movement ----------------------------------------------------------------------------
#[test]
fn selection_moves_wraps_and_pages() {
    let mut s = ListState::new(30, 0, 9);
    s.step(-1);
    assert_eq!((s.sel, s.top), (29, 21));
    s.step(1);
    assert_eq!((s.sel, s.top), (0, 0));
    for i in 1..=12 {
        s.step(1);
        assert_eq!(s.sel, i);
        assert!(s.sel >= s.top && s.sel < s.top + 9);
    }
    assert_eq!(s.top, 4);
    s.page(1);
    assert_eq!(s.sel, 21);
    s.page(5);
    assert_eq!((s.sel, s.top), (29, 21));
    s.page(-10);
    assert_eq!((s.sel, s.top), (0, 0));
}

#[test]
fn scrolling_keeps_selection_visible_and_inside_the_list() {
    let mut s = ListState::new(50, 3, 9);
    s.scroll_by(10);
    assert_eq!((s.top, s.sel), (10, 10));
    s.scroll_by(1000);
    assert_eq!(s.top, 41);
    s.scroll_by(-1000);
    assert_eq!((s.top, s.sel), (0, 8));
    s.set_scroll_pos(0.5);
    assert_eq!(s.top, 21); // round(0.5 * 41)
    s.set_scroll_pos(f32::NAN);
    assert_eq!(s.top, 0);
    let mut s = ListState::new(50, 49, 9);
    s.count = 5;
    s.clamp();
    assert_eq!((s.sel, s.top), (4, 0));
}

// 11. handle bounds, 12. dragging ------------------------------------------------------------------------------------
#[test]
fn track_matches_each_artwork_and_the_handle_stays_inside() {
    for a in ASPECTS {
        let l = layout_of(a);
        let t = l.track();
        let want = match a {
            // Mission 116.2 (B2): centred on GAME_SCROLLBAR (was 340..362 / 440..466)
            Aspect::Standard => (341.0, 363.0),
            Aspect::Wide => (441.0, 467.0),
        };
        assert_eq!((t.x, t.right()), want, "{a:?}");
        // Every column of the track is the artwork's grey track (not the dark frame), at three heights.
        let bmp = ruffle_render::utils::decode_define_bits_jpeg(&bg_png(a), None).unwrap();
        let w = bmp.width() as usize;
        // (The first two columns are the track's inner bevel shadow, covered by the handle's edge.)
        for y in [t.y + 1.0, t.y + t.h / 2.0, t.bottom() - 1.0] {
            for x in t.x as usize + 2..t.right() as usize {
                let p = &bmp.data()[(y as usize * w + x) * 3..][..3];
                assert!(p.iter().all(|&c| c > 90), "{a:?} track pixel {x},{y}: {p:?}");
            }
        }
        for count in [0usize, 1, 5, 9, 10, 11, 17, 50, 200, 1000, 100_000] {
            let mut s = ListState::new(count, 0, 9);
            for top in [0usize, 1, 7, count / 2, count] {
                s.top = top.min(s.max_top());
                let (off, len) = s.handle(t.h, l.min_handle);
                assert!(off >= 0.0 && off + len <= t.h + 1e-3, "{count} {top}: {off} {len}");
                assert!(len >= l.min_handle.min(t.h));
            }
            if count > 9 {
                s.top = s.max_top();
                let (off, len) = s.handle(t.h, l.min_handle);
                assert!((off + len - t.h).abs() < 1e-3, "end of list puts the handle at the bottom");
            }
            // Mission 78: no handle at all when nothing scrolls.
            let b = Browser::new(l.clone(), count, 0, HighlightColor::Red);
            assert_eq!(b.handle_visible(), count > 9);
        }
    }
    assert_eq!(ListState::new(200, 0, 9).handle(176.0, 16.0), (0.0, 16.0));
    assert_eq!(ListState::new(18, 0, 9).handle(176.0, 16.0).1, 88.0);
}

#[test]
fn dragging_the_handle_scrolls_and_never_leaves_the_track() {
    for l in [layout(), wide()] {
        let mut b = Browser::new(l, 100, 0, HighlightColor::Red);
        let h = b.handle_rect();
        let grab = (h.x + 4.0, h.y + 3.0);
        point(&mut b, grab);
        assert_eq!(b.hover, Target::Handle);
        press(&mut b, bit::A, bit::A, Some(grab));
        assert_eq!(b.pressed, Some(Target::Handle));
        let t = b.layout.track();
        press(&mut b, 0, bit::A, Some((grab.0, grab.1 + (t.h - h.h) / 2.0)));
        assert_eq!(b.list.top, 46); // round(0.5 * 91)
        press(&mut b, 0, bit::A, Some((grab.0, 900.0)));
        assert_eq!(b.list.top, 91);
        assert!((b.handle_rect().bottom() - t.bottom()).abs() < 1e-3);
        press(&mut b, 0, bit::A, Some((grab.0, -500.0)));
        assert_eq!(b.list.top, 0);
        press(&mut b, 0, 0, Some((grab.0, -500.0)));
        assert_eq!((b.pressed, b.drag), (None, None));
        let below = (t.x + 5.0, t.bottom() - 2.0);
        press(&mut b, 0, 0, Some(below));
        assert_eq!(b.hover, Target::TrackBelow);
        press(&mut b, bit::A, bit::A, Some(below));
        assert_eq!(b.list.top, 9);
    }
}

// 13. arrows ---------------------------------------------------------------------------------------------------------
#[test]
fn arrow_buttons_scroll_one_row_and_repeat_while_held() {
    for l in [layout(), wide()] {
        let mut b = Browser::new(l.clone(), 40, 0, HighlightColor::Red);
        let down = center(b.layout.down);
        let up = center(b.layout.up);
        assert_eq!(click(&mut b, down), Action::None);
        assert_eq!((b.list.top, b.list.sel), (1, 1));
        press(&mut b, bit::A, bit::A, Some(down));
        for _ in 0..(REPEAT_DELAY + 4 * 3) {
            press(&mut b, 0, bit::A, Some(down));
        }
        assert_eq!(b.list.top, 2 + 3);
        press(&mut b, 0, 0, Some(down));
        click(&mut b, up);
        assert_eq!(b.list.top, 4);
        for _ in 0..10 {
            click(&mut b, up);
        }
        assert_eq!(b.list.top, 0);
        let mut s = Browser::new(l, 3, 0, HighlightColor::Red);
        click(&mut s, down);
        assert_eq!((s.list.top, s.list.sel), (0, 0));
        // The empty track of a short list is inert: A there does not launch a game.
        let t = center(s.layout.track());
        assert_eq!(click(&mut s, t), Action::None);
    }
}

// 14. Settings / Exit hitboxes, 15. Wii Remote pointer mapping ------------------------------------------------------
#[test]
fn pointer_hits_match_the_json_regions_in_both_designs() {
    for l in [layout(), wide()] {
        let b = Browser::new(l.clone(), 20, 0, HighlightColor::Red);
        for (r, t) in [(l.up, Target::Up), (l.down, Target::Down), (l.settings, Target::Settings), (l.exit, Target::Exit), (l.preview, Target::Preview)] {
            assert_eq!(b.hit(center(r).0, center(r).1), t);
            // Inside corners hit; just outside the left/top edges does not reach the button.
            assert_eq!(b.hit(r.x, r.y + r.h / 2.0), t, "{t:?} left edge");
            assert_eq!(b.hit(r.right() - 0.01, r.y + r.h / 2.0), t, "{t:?} right edge");
        }
        assert_ne!(b.hit(l.settings.x - 0.5, center(l.settings).1), Target::Settings);
        assert_ne!(b.hit(l.exit.right(), center(l.exit).1), Target::Exit);
        assert_eq!(b.hit(l.list.x + 2.0, l.list.y + 1.0), Target::Row(0));
        assert_eq!(b.hit(l.list.right() - 0.1, l.list.bottom() - 0.1), Target::Row(8));
        assert_eq!(b.hit(5.0, 5.0), Target::None);
        // The Wii Remote pointer arrives in logical pixels; the same view maps it back to the canvas.
        let v = View::fit(l.cw, l.ch, l.cw, l.ch);
        let (lx, ly) = v.to_logical(center(l.up).0, center(l.up).1);
        let (dx, dy) = v.to_design(lx, ly);
        assert_eq!(b.hit(dx, dy), Target::Up);
        // PAL 576i: 24-line offset in, 24-line offset out.
        let pal = View::fit(l.cw, 528.0, l.cw, l.ch);
        let (dx, dy) = pal.to_design(center(l.exit).0, center(l.exit).1 + 24.0);
        assert_eq!(b.hit(dx, dy), Target::Exit);
        let few = Browser::new(l.clone(), 3, 0, HighlightColor::Red);
        assert_eq!(few.hit(l.list.x + 50.0, l.row_rect(3).y + 2.0), Target::None);
    }
}

#[test]
fn buttons_hover_press_and_act_on_release_over_the_button() {
    for l in [layout(), wide()] {
        let mut b = Browser::new(l, 20, 0, HighlightColor::Red);
        let ex = center(b.layout.exit);
        point(&mut b, ex);
        assert_eq!((b.hover, b.pressed), (Target::Exit, None));
        assert!(b.take_dirty());
        press(&mut b, bit::A, bit::A, Some(ex));
        assert_eq!(b.pressed, Some(Target::Exit));
        assert_eq!(press(&mut b, 0, bit::A, Some((5.0, 5.0))), Action::None);
        assert_eq!(press(&mut b, 0, 0, Some((5.0, 5.0))), Action::None);
        assert_eq!(b.pressed, None);
        assert_eq!(click(&mut b, ex), Action::Exit);
        let st = center(b.layout.settings);
        assert_eq!(click(&mut b, st), Action::None);
        assert_eq!(b.settings, Some(0));
        press(&mut b, bit::B, bit::B, Some(st));
        assert_eq!(b.settings, None);
        assert_eq!(press(&mut b, bit::HOME, bit::HOME, None), Action::Exit);
    }
}

// 27. game launch (selection, after scrolling) ------------------------------------------------------------------------
#[test]
fn rows_select_on_hover_and_launch_on_click_also_after_scrolling() {
    for l in [layout(), wide()] {
        let mut b = Browser::new(l, 20, 0, HighlightColor::Red);
        let r3 = center(b.layout.row_rect(3));
        point(&mut b, r3);
        assert_eq!(b.list.sel, 3);
        // Mission 111: the first D-pad press only switches to directional navigation (reveals the focus).
        assert_eq!(press(&mut b, bit::DOWN, bit::DOWN, Some(r3)), Action::None);
        assert_eq!((b.list.sel, b.nav), (3, mapping::Nav::Directional));
        press(&mut b, 0, 0, Some(r3));
        press(&mut b, bit::DOWN, bit::DOWN, Some(r3));
        assert_eq!(b.list.sel, 4);
        press(&mut b, 0, 0, Some(r3));
        assert_eq!(b.list.sel, 4, "a pointer that did not move does not take over");
        assert_eq!(click(&mut b, r3), Action::Launch(3, false));
        // Mission 111: pointer mode without IR (pointer off screen): A and + do nothing.
        assert_eq!(press(&mut b, bit::A, bit::A, None), Action::None);
        press(&mut b, 0, 0, None);
        assert_eq!(press(&mut b, bit::PLUS, bit::PLUS, None), Action::None);
        press(&mut b, 0, 0, None);
        // D-pad: switch (focus = game 3), then + plays it with options.
        press(&mut b, bit::DOWN, bit::DOWN, None);
        press(&mut b, 0, 0, None);
        assert_eq!(press(&mut b, bit::PLUS, bit::PLUS, None), Action::Launch(3, true));
        assert_eq!(press(&mut b, bit::TWO, bit::TWO, None), Action::Rescan);
        // Scroll two pages down with the arrow, then click the fifth visible row.
        let down = center(b.layout.down);
        for _ in 0..9 {
            click(&mut b, down);
        }
        assert_eq!(b.list.top, 9);
        let r4 = center(b.layout.row_rect(4));
        assert_eq!(click(&mut b, r4), Action::Launch(13, false));
    }
}

// 16. accent colour, 17. persistence, 18. propagation ------------------------------------------------------------------
#[test]
fn highlight_colour_changes_immediately_from_the_settings_panel() {
    for l in [layout(), wide()] {
        let panel = l.panel();
        assert!(panel.x >= 0.0 && panel.right() <= l.cw && ((panel.x + panel.w / 2.0) - l.cw / 2.0).abs() <= 0.5);
        let mut b = Browser::new(l, 20, 0, HighlightColor::Red);
        press(&mut b, bit::ONE, bit::ONE, None);
        assert_eq!(b.settings, Some(0));
        assert_eq!(press(&mut b, bit::RIGHT, bit::RIGHT, None), Action::ColorChanged(HighlightColor::Blue));
        press(&mut b, 0, 0, None);
        assert_eq!(press(&mut b, bit::LEFT, bit::LEFT, None), Action::ColorChanged(HighlightColor::Red));
        press(&mut b, 0, 0, None);
        assert_eq!(press(&mut b, bit::A, bit::A, None), Action::ColorChanged(HighlightColor::Blue));
        press(&mut b, 0, 0, None);
        let g = center(swatch_rect(panel, 4));
        point(&mut b, g);
        assert_eq!(b.hover, Target::Swatch(4));
        assert_eq!(press(&mut b, bit::A, bit::A, Some(g)), Action::ColorChanged(HighlightColor::Gold));
        assert_eq!(b.color, HighlightColor::Gold);
        press(&mut b, 0, 0, Some(g));
        let r2 = center(settings_row_rect(panel, 2));
        press(&mut b, 0, 0, Some(r2));
        assert_eq!(press(&mut b, bit::A, bit::A, Some(r2)), Action::Classic);
        press(&mut b, bit::ONE, bit::ONE, None);
        // Mission 88: Back moved from row 3 to row 5 (Music and Music Volume were added before it).
        // Mission 89: and to row 6 (Music Player added before it).
        // Mission 111: the first DOWN after pointer use only switches to directional navigation.
        press(&mut b, bit::DOWN, bit::DOWN, None);
        press(&mut b, 0, 0, None);
        for _ in 0..6 {
            press(&mut b, bit::DOWN, bit::DOWN, None);
            press(&mut b, 0, 0, None);
        }
        assert_eq!(b.settings, Some(6));
        press(&mut b, bit::A, bit::A, None);
        assert_eq!(b.settings, None, "Back closes");
    }
    for c in COLORS {
        assert_eq!(HighlightColor::from_key(c.key()), Some(c));
        assert_eq!(c.cycled(5), c);
    }
}

#[test]
fn colour_persists_and_bad_values_fall_back_to_red() {
    assert_eq!(parse_prefs(""), HighlightColor::Red);
    assert_eq!(parse_prefs("highlight_color = Purple\n"), HighlightColor::Purple);
    assert_eq!(parse_prefs("# x\r\n  HIGHLIGHT_COLOR=gold  \r\n"), HighlightColor::Gold);
    assert_eq!(parse_prefs("highlight_color = pink"), HighlightColor::Red);
    assert_eq!(parse_prefs("\u{0}\u{1}garbage"), HighlightColor::Red);
    // An M77 file is read unchanged by M78.
    assert_eq!(parse_prefs("# SWFii game browser settings (written by SWFii; Mission 77)\n# highlight_color: red, blue, green, purple or gold\nhighlight_color = green\n"), HighlightColor::Green);
    for c in COLORS {
        assert_eq!(parse_prefs(&format_prefs(c, None, None)), c);
        assert_eq!(parse_prefs(&format_prefs(c, Some("BLUE"), None)), c);
    }
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-test-prefs"));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("browser-{}.txt", std::process::id()));
    assert_eq!(load_prefs(&path), HighlightColor::Red, "missing file");
    save_prefs(&path, HighlightColor::Green, Some("RED"), None).unwrap();
    assert_eq!(load_prefs(&path), HighlightColor::Green);
    save_prefs(&path, HighlightColor::Gold, Some("RED"), None).unwrap();
    assert_eq!(load_prefs(&path), HighlightColor::Gold, "restart restores the last choice");
    assert!(path.with_extension("bak").exists());
    std::fs::write(&path, b"highlight_color = ???").unwrap();
    assert_eq!(load_prefs(&path), HighlightColor::Red);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("bak"));
}

// 19. rounded border geometry -----------------------------------------------------------------------------------------
#[test]
fn panel_borders_are_rounded_and_stay_clear_of_neighbouring_controls() {
    for l in [layout(), wide()] {
        let borders = l.borders();
        assert_eq!(borders.len(), 2);
        for (i, &(r, glow)) in borders.iter().enumerate() {
            assert!(glow >= 2.0 && glow <= MAX_BORDER_GLOW, "{glow}");
            let mut v = Vec::new();
            panel_border(&mut v, r, [0, 0, 255], glow);
            assert!(!v.is_empty() && v.len() % 3 == 0);
            let others = l.neighbours(i == 0);
            for p in &v {
                // Inside the border region expanded by the glow ...
                assert!(p.x >= r.x - glow - 1e-3 && p.x <= r.right() + glow + 1e-3 && p.y >= r.y - glow - 1e-3 && p.y <= r.bottom() + glow + 1e-3, "{p:?}");
                // ... never on the scrollbar, arrows, buttons or the other panel ...
                for o in &others {
                    assert!(!(p.x > o.x + 1e-3 && p.x < o.right() - 1e-3 && p.y > o.y + 1e-3 && p.y < o.bottom() - 1e-3), "{p:?} in {o:?}");
                }
                // ... and never inside the area of the list rows / preview content (no fill over the white panel).
                // (List: the selection-highlight / text area, list inset 5 x 3.)
                // Fully transparent edge vertices (alpha 0) of the soft glows are not coverage.
                let content = if i == 0 { l.list.inset(5.0, 3.0) } else { l.preview_inner() };
                assert!(p.rgba[3] == 0 || !(p.x > content.x && p.x < content.right() && p.y > content.y && p.y < content.bottom()), "{p:?} covers content");
            }
            // Rounded, not square: no vertex near the exact rectangle corner.
            let corner = (r.x - glow, r.y - glow);
            assert!(v.iter().all(|p| (p.x - corner.0).abs() + (p.y - corner.1).abs() > 3.0), "square corner");
            // Opaque outline colour = the accent; glow vertices fade to 0.
            assert!(v.iter().any(|p| p.rgba == [0, 0, 255, 240]));
            assert!(v.iter().any(|p| p.rgba == [0, 0, 255, 0]));
        }
    }
}

// 20. rounded button hover effects -------------------------------------------------------------------------------------
#[test]
fn button_glows_are_pills_and_rounded_squares() {
    for l in [layout(), wide()] {
        for (r, pill) in [(l.settings, true), (l.exit, true), (l.up, false), (l.down, false)] {
            let rad = if pill { r.h / 2.0 } else { 7.0 };
            for pressed in [false, true] {
                let mut v = Vec::new();
                button_glow(&mut v, r, rad, [10, 200, 10], pressed);
                let g = if pressed { 7.0 } else { 6.0 };
                for p in &v {
                    assert!(p.x >= r.x - g && p.x <= r.right() + g && p.y >= r.y - g && p.y <= r.bottom() + g);
                }
                // Rounded: nothing at the bounding box corners.
                assert!(v.iter().all(|p| (p.x - (r.x - g)).abs() + (p.y - (r.y - g)).abs() > 2.0));
                // Every colour is the accent or on the black -> accent gradient of the pressed face (green dominant).
                assert!(v.iter().all(|p| p.rgba[0] <= p.rgba[1] && p.rgba[2] <= p.rgba[1]));
                assert!(v.iter().any(|p| p.rgba[..3] == [10, 200, 10]));
            }
        }
    }
}

// 22-24. library sizes, 25. long names ----------------------------------------------------------------------------------
#[test]
fn empty_small_exact_and_large_libraries() {
    for l in [layout(), wide()] {
        let mut e = Browser::new(l.clone(), 0, 5, HighlightColor::Red);
        assert_eq!((e.list.sel, e.list.top), (0, 0));
        assert_eq!(press(&mut e, bit::A, bit::A, None), Action::None, "nothing to launch");
        press(&mut e, 0, 0, None);
        assert_eq!(press(&mut e, bit::PLUS, bit::PLUS, None), Action::None);
        press(&mut e, bit::DOWN, bit::DOWN, None);
        assert_eq!(e.list.sel, 0);
        assert!(!e.handle_visible());
        let mut f = Browser::new(l.clone(), 4, 0, HighlightColor::Red);
        press(&mut f, bit::UP, bit::UP, None);
        assert_eq!((f.list.sel, f.list.top), (3, 0));
        press(&mut f, 0, 0, None);
        press(&mut f, bit::RIGHT, bit::RIGHT, None);
        assert_eq!(f.list.sel, 3);
        let mut n = Browser::new(l.clone(), 9, 0, HighlightColor::Red);
        assert!(!n.handle_visible());
        for k in 1..=8 {
            press(&mut n, bit::DOWN, bit::DOWN, None);
            press(&mut n, 0, 0, None);
            assert_eq!((n.list.sel, n.list.top), (k, 0), "exactly nine never scrolls");
        }
        let mut g = Browser::new(l, 1000, 990, HighlightColor::Red);
        assert!(g.list.sel >= g.list.top && g.list.sel < g.list.top + 9);
        g.set_count(12);
        assert_eq!((g.list.sel, g.list.top), (11, 3));
    }
}

#[test]
fn long_and_unusual_names_fit_their_space() {
    let f = small_font();
    let long = "A Really Extremely Long Flash Game File Name That Goes On And On Forever v1.2 FINAL";
    assert_eq!(f.fit("Line Rider", 277), "Line Rider");
    assert_eq!(display_name("Line Rider.SWF", "SD"), "Line Rider");
    assert_eq!(display_name("caf\u{e9}.swf", "USB"), "caf? (USB)");
    assert_eq!(display_name(".swf", "SD"), ".swf");
    for l in [layout(), wide()] {
        let max = (l.list.w - 20.0) as u32;
        let e = Entry::new(long.into(), "1 KiB".into(), &l);
        assert!(f.width(&e.row) <= max && e.row.ends_with("..."), "{}", e.row);
        let pw = l.preview_inner().w as u32 - 8;
        let lines = large_font().wrap(long, pw, 4);
        assert!(lines.len() <= 4 && lines.iter().all(|s| large_font().width(s) <= pw), "{lines:?}");
    }
    let one = large_font().wrap("Supercalifragilisticexpialidocious_and_more_and_more", 100, 2);
    assert!(one.iter().all(|l| large_font().width(l) <= 100), "{one:?}");
}

// rendering (GX software device) ------------------------------------------------------------------------------------
fn entries(n: usize, l: &Layout) -> Vec<Entry> {
    let names = ["Line Rider", "Interactive Buddy", "Stick RPG Complete", "Canabalt", "Bloons Tower Defense 5", "Chronotron",
        "A Really Extremely Long Flash Game File Name That Goes On And On", "Raze", "Stick Madness 2", "Fancy Pants Adventure", "Portal Flash"];
    (0..n).map(|i| Entry::new(format!("{}{}", names[i % names.len()], if i >= names.len() { format!(" {}", i) } else { String::new() }), format!("{} KiB - SD card", 100 + i * 37), l)).collect()
}
fn save_png(name: &str, rgb: &[u8], w: u32, h: u32) {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m84-suite"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(dir.join(name)).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgb).unwrap();
}
fn source_rgb(a: Aspect) -> Vec<u8> {
    let bmp = ruffle_render::utils::decode_define_bits_jpeg(&bg_png(a), None).unwrap();
    assert_eq!(bmp.format(), ruffle_render::bitmap::BitmapFormat::Rgb);
    bmp.data().to_vec()
}
fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * w + x) * 3) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

#[test]
fn backgrounds_decode_to_one_texture_each() {
    for a in ASPECTS {
        let t = bg_tex(a);
        let (w, h) = a.canvas();
        assert_eq!((t.w, t.h), (w, h));
        assert_eq!(t.data.len(), (w.next_multiple_of(4) * h * 4) as usize);
        assert!(background_texture(b"not an image", w, h).is_err());
    }
}

/// Renders a design at its own logical size on an unsquashed device and checks: artwork pixels unchanged where nothing
/// dynamic is drawn, both panel borders and the selection in the accent colour, colour changes everywhere at once.
fn render_design(a: Aspect) {
    let (w, h) = a.canvas();
    let l = layout_of(a);
    let mut dev = SoftDevice::new(w, h);
    let src = source_rgb(a);
    let mut r = Renderer::new(&mut dev, bg_tex(a));
    assert!(r.exact);
    assert_eq!(r.view(), View { s: 1.0, ox: 0.0, oy: 0.0 }, "{a:?} fills the screen");
    let es = entries(30, &l);
    let mut b = Browser::new(l.clone(), es.len(), 2, HighlightColor::Red);
    let tag = if a == Aspect::Wide { "16x9" } else { "4x3" };
    let lb = l.list_border.unwrap();
    let pb = l.preview_border.unwrap();
    // A point on each border's band (left edge, mid height) and the selected row's outline.
    let probes = |l: &Layout| {
        let row = l.row_rect(2).inset(5.0, 3.0);
        [(lb.x as u32 + 3, (lb.y + lb.h / 2.0) as u32), (pb.x as u32 + 3, (pb.y + pb.h / 2.0) as u32),
         ((pb.right() - 3.0) as u32, (pb.y + pb.h / 2.0) as u32), (row.x as u32 + 1, (row.y + row.h / 2.0) as u32)]
    };
    let mut seen = Vec::new();
    for c in COLORS {
        b.color = c;
        r.draw(&mut dev, &b, &es);
        let out = dev.rgb_bytes();
        save_png(&format!("browser_{tag}_{}.png", c.key()), &out, w, h);
        let rgb = c.rgb();
        for (x, y) in probes(&l) {
            let p = px(&out, w, x, y);
            let d = (0..3).map(|k| (p[k] as i32 - rgb[k] as i32).abs()).max().unwrap();
            assert!(d <= 48, "{a:?} {c:?} accent at {x},{y}: {p:?} vs {rgb:?}");
        }
        seen.push(px(&out, w, lb.x as u32 + 3, (lb.y + lb.h / 2.0) as u32));
        // Logo, title, swooshes and button faces are the artwork, unchanged.
        let fixed = match a {
            Aspect::Standard => [(5u32, 5u32), (320, 60), (110, 60), (600, 450), (205, 415), (438, 416), (500, 30)],
            Aspect::Wide => [(5, 5), (420, 40), (120, 40), (840, 470), (285, 412), (567, 412), (700, 25)],
        };
        for (x, y) in fixed {
            assert_eq!(px(&out, w, x, y), px(&src, w, x, y), "{a:?} artwork pixel {x},{y}");
        }
        // The white list panel away from the border and the selection keeps its artwork colour.
        let (x, y) = ((l.list.x + l.list.w / 2.0) as u32, (l.row_rect(6).y + 2.0) as u32);
        assert_eq!(px(&out, w, x, y), px(&src, w, x, y), "{a:?} panel interior");
    }
    for i in 0..seen.len() {
        for j in i + 1..seen.len() {
            assert_ne!(seen[i], seen[j], "{a:?}: each colour changes the border");
        }
    }
    b.color = HighlightColor::Red;
    let (st, ex) = (center(l.settings), center(l.exit));
    point(&mut b, st);
    r.draw(&mut dev, &b, &es);
    let hov = dev.rgb_bytes();
    save_png(&format!("browser_{tag}_hover_settings.png"), &hov, w, h);
    let (gx, gy) = ((l.settings.x - 2.0) as u32, (l.settings.y + l.settings.h / 2.0) as u32);
    assert!(px(&hov, w, gx, gy)[0] > px(&src, w, gx, gy)[0] + 30, "{a:?} glow at the pill edge");
    press(&mut b, bit::A, bit::A, Some(ex));
    press(&mut b, 0, 0, Some(ex));
    press(&mut b, bit::A, bit::A, Some(ex));
    r.draw(&mut dev, &b, &es);
    save_png(&format!("browser_{tag}_pressed_exit.png"), &dev.rgb_bytes(), w, h);
    let mut b2 = Browser::new(l.clone(), es.len(), 20, HighlightColor::Blue);
    let hc = center(b2.handle_rect());
    point(&mut b2, hc); // Mission 111: a deliberate move (pointer mode)
    r.draw(&mut dev, &b2, &es);
    save_png(&format!("browser_{tag}_scrolled_handle_hover_blue.png"), &dev.rgb_bytes(), w, h);
    let ub = center(l.up);
    press(&mut b2, 0, 0, Some(ub));
    r.draw(&mut dev, &b2, &es);
    save_png(&format!("browser_{tag}_hover_up_blue.png"), &dev.rgb_bytes(), w, h);
    press(&mut b2, bit::ONE, bit::ONE, None);
    r.draw(&mut dev, &b2, &es);
    save_png(&format!("browser_{tag}_settings.png"), &dev.rgb_bytes(), w, h);
    let empty: Vec<Entry> = Vec::new();
    let b3 = Browser::new(l.clone(), 0, 0, HighlightColor::Purple);
    r.draw(&mut dev, &b3, &empty);
    let out = dev.rgb_bytes();
    save_png(&format!("browser_{tag}_empty.png"), &out, w, h);
    // No handle on an empty list: the track is the artwork's.
    let t = l.track();
    let (x, y) = ((t.x + t.w / 2.0) as u32, (t.y + t.h / 2.0) as u32);
    assert_eq!(px(&out, w, x, y), px(&src, w, x, y), "{a:?} no permanent handle");
    let few = entries(4, &l);
    let b4 = Browser::new(l.clone(), 4, 3, HighlightColor::Green);
    r.draw(&mut dev, &b4, &few);
    save_png(&format!("browser_{tag}_four_games.png"), &dev.rgb_bytes(), w, h);
    let nine = entries(9, &l);
    let b5 = Browser::new(l.clone(), 9, 8, HighlightColor::Gold);
    r.draw(&mut dev, &b5, &nine);
    save_png(&format!("browser_{tag}_nine_games.png"), &dev.rgb_bytes(), w, h);
    // Bounded memory: background + a few labels.
    assert!(r.bytes() < (w.next_multiple_of(4) * h * 4) as usize + 640 * 1024, "{}", r.bytes());
}

#[test]
fn render_4x3_design() {
    render_design(Aspect::Standard);
}

#[test]
fn render_16x9_design() {
    render_design(Aspect::Wide);
}

#[test]
fn render_16x9_on_the_wii_path_fills_the_widescreen() {
    // The Wii's 16:9 path: 854 logical pixels squeezed into the 640-pixel EFB (the TV stretches them back).
    let mut dev = SoftDevice::new(640, 480);
    dev.x_scale = 640.0 / 854.0;
    assert_eq!(dev.dims(), (854, 480));
    assert_eq!(Aspect::for_screen(854, 480), Aspect::Wide);
    let l = wide();
    let mut r = Renderer::new(&mut dev, bg_tex(Aspect::Wide));
    assert_eq!(r.view(), View { s: 1.0, ox: 0.0, oy: 0.0 }, "no side margins");
    assert!(!r.exact);
    let es = entries(30, &l);
    let b = Browser::new(l.clone(), es.len(), 0, HighlightColor::Blue);
    r.draw(&mut dev, &b, &es);
    let efb = dev.rgb_bytes();
    save_png("browser_16x9_efb.png", &efb, 640, 480);
    let mut tv = vec![0u8; 854 * 480 * 3];
    for y in 0..480 {
        for x in 0..854 {
            let sx = (x * 640 / 854).min(639);
            tv[(y * 854 + x) * 3..][..3].copy_from_slice(&efb[(y * 640 + sx) * 3..][..3]);
        }
    }
    save_png("browser_16x9_as_tv.png", &tv, 854, 480);
    // The artwork reaches both edges: compare EFB columns near the edges with the squeezed source.
    let src = source_rgb(Aspect::Wide);
    for (ex, sx) in [(2u32, 3u32), (637, 851)] {
        for y in [60u32, 240, 420] {
            let a = px(&efb, 640, ex, y);
            let s = px(&src, 854, sx, y);
            let d = (0..3).map(|k| (a[k] as i32 - s[k] as i32).abs()).max().unwrap();
            assert!(d <= 60, "edge column {ex},{y}: {a:?} vs {s:?}");
        }
    }
    // The old 107 px pillarbox is gone: the M77 margin columns now show artwork, not black.
    let lit = (0..480).filter(|&y| px(&efb, 640, 30, y) != [0, 0, 0]).count();
    assert!(lit > 400, "{lit}");
}

#[test]
fn render_pal_bands_and_fallback_pillarbox() {
    // PAL 576i with 16:9: 854 x 528 logical, the 16:9 design unscaled with 24-line bands.
    let mut dev = SoftDevice::new(854, 528);
    let mut r = Renderer::new(&mut dev, bg_tex(Aspect::Wide));
    assert_eq!(r.view(), View { s: 1.0, ox: 0.0, oy: 24.0 });
    let l = wide();
    let es = entries(12, &l);
    r.draw(&mut dev, &Browser::new(l, 12, 0, HighlightColor::Red), &es);
    let out = dev.rgb_bytes();
    save_png("browser_16x9_pal528.png", &out, 854, 528);
    assert_eq!(px(&out, 854, 400, 10), [0, 0, 0]);
    assert_eq!(px(&out, 854, 400, 520), [0, 0, 0]);
    // 16:9 screen but only the 4:3 files: centred 4:3, side margins (M77 behaviour), nothing stretched.
    let mut dev = SoftDevice::new(854, 480);
    let mut r = Renderer::new(&mut dev, bg_tex(Aspect::Standard));
    assert_eq!(r.view(), View { s: 1.0, ox: 107.0, oy: 0.0 });
    let l = layout();
    let es = entries(12, &l);
    r.draw(&mut dev, &Browser::new(l, 12, 0, HighlightColor::Red), &es);
    let out = dev.rgb_bytes();
    save_png("browser_4x3_on_16x9_fallback.png", &out, 854, 480);
    assert_eq!(px(&out, 854, 50, 240), [0, 0, 0]);
    assert_ne!(px(&out, 854, 427, 60), [0, 0, 0]);
}

// 21. preview placement ---------------------------------------------------------------------------------------------
#[test]
fn preview_images_are_fitted_without_stretching_or_covering_the_border() {
    let (w, h) = (400u32, 100u32);
    let mut raw = Vec::new();
    {
        let mut e = png::Encoder::new(&mut raw, w, h);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % w) as u8, 80, 200]).collect();
        e.write_header().unwrap().write_image_data(&px).unwrap();
    }
    assert!(prepare_preview(b"\x89PNG\r\n\x1a\nbroken", 100, 100).is_err());
    assert!(prepare_preview(b"hello", 100, 100).is_err());
    let (small, sw, sh) = fit_box(&[1, 2, 3, 255], 1, 1, 100, 100);
    assert_eq!((small, sw, sh), (vec![1, 2, 3, 255], 1, 1));
    for a in ASPECTS {
        let l = layout_of(a);
        let inner = l.preview_inner();
        let (rgba, pw, ph) = prepare_preview(&raw, inner.w as u32, inner.h as u32).unwrap();
        assert_eq!(pw, inner.w as u32);
        assert!((ph as f32 - inner.w / 4.0).abs() <= 1.0, "aspect kept: {pw} x {ph}");
        let (cw, ch) = a.canvas();
        let mut dev = SoftDevice::new(cw, ch);
        let mut r = Renderer::new(&mut dev, bg_tex(a));
        r.set_preview(&mut dev, Some((&rgba, pw, ph)));
        assert!(r.has_preview());
        let es = entries(5, &l);
        let b = Browser::new(l.clone(), 5, 0, HighlightColor::Green);
        r.draw(&mut dev, &b, &es);
        let out = dev.rgb_bytes();
        save_png(&format!("browser_{}_preview.png", if a == Aspect::Wide { "16x9" } else { "4x3" }), &out, cw, ch);
        // Centred: the image's middle row is the image colour, the panel above and below it is not.
        let (cx, cy) = ((inner.x + inner.w / 2.0) as u32, (inner.y + inner.h / 2.0) as u32);
        assert!(px(&out, cw, cx, cy)[2] > 150 && px(&out, cw, cx, cy)[1] < 120);
        let above = px(&out, cw, cx, (inner.y + 4.0) as u32);
        assert!(above[1] > 200, "panel above the image: {above:?}");
        // The green border band is not covered by the image.
        let pb = l.preview_border.unwrap();
        let band = px(&out, cw, pb.x as u32 + 3, cy);
        assert!(band[1] > band[0] && band[1] > band[2], "border stays accent: {band:?}");
        r.set_preview(&mut dev, None);
        assert!(!r.has_preview());
    }
}

#[test]
fn hardware_aa_draws_both_passes() {
    for a in ASPECTS {
        let (w, h) = a.canvas();
        let mut dev = SoftDevice::new(w, h);
        if !dev.set_hardware_aa(true) {
            return;
        }
        let l = layout_of(a);
        let mut r = Renderer::new(&mut dev, bg_tex(a));
        let es = entries(12, &l);
        r.draw(&mut dev, &Browser::new(l, es.len(), 0, HighlightColor::Red), &es);
        let out = dev.rgb_bytes();
        let src = source_rgb(a);
        for (x, y) in [(5u32, 5u32), (w - 140, 60), (150, 410), (w - 40, 450)] {
            let o = px(&out, w, x, y);
            let s = px(&src, w, x, y);
            let d = (0..3).map(|c| (o[c] as i32 - s[c] as i32).abs()).max().unwrap();
            assert!(d <= 16, "{a:?} {x},{y}: {o:?} vs {s:?}");
        }
    }
}

// Mission 79: themes ---------------------------------------------------------------------------------------------------
#[test]
fn theme_files_are_found_named_and_grouped() {
    // The real shipped folder: the Red theme with both designs.
    let dir = format!("{}/assets/themes", env!("CARGO_MANIFEST_DIR"));
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let themes = discover_themes(names);
    assert_eq!(themes.len(), 1, "{themes:?}");
    assert_eq!((themes[0].key.as_str(), themes[0].name()), ("RED", "Red".to_string()));
    for a in ASPECTS {
        assert_eq!(themes[0].file(a), Some(theme_file_name("RED", a).as_str()));
        assert_eq!(themes[0].label(a), "Red");
    }
    // Naming rules: case-insensitive, both designs grouped by NAME, anything else ignored.
    let t = discover_themes([
        "swfii_game_browser_4x3_BASE_BLUE.png", "SWFII_GAME_BROWSER_16X9_base_blue.PNG", "swfii_game_browser_4x3_BASE_GREEN.png",
        "swfii_game_browser_16x9_BASE_DARK_RED.png", "swfii_game_browser_4x3_BASE.png", "swfii_game_browser_4x3_layout.json",
        "swfii_game_browser_4x3_BASE_.png", "swfii_game_browser_4x3_BASE_bad name.png", "swfii_game_browser_21x9_BASE_X.png",
        "THEMES_README.txt", "swfii_game_browser_4x3_BASE_RED.png.bak", "swfii_game_browser_4x3_BASE_blue.png",
    ].map(String::from));
    let keys: Vec<&str> = t.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(keys, ["BLUE", "DARK_RED", "GREEN"]);
    assert_eq!(t[0].file(Aspect::Standard), Some("swfii_game_browser_4x3_BASE_BLUE.png"), "first spelling kept");
    assert_eq!(t[0].file(Aspect::Wide), Some("SWFII_GAME_BROWSER_16X9_base_blue.PNG"));
    assert_eq!(t[1].name(), "Dark Red");
    assert_eq!((t[1].file(Aspect::Standard), t[1].label(Aspect::Standard)), (None, "Dark Red (no 4:3 image)".to_string()));
    assert_eq!(t[2].label(Aspect::Wide), "Green (no 16:9 image)");
    assert_eq!(theme_file_name("purple", Aspect::Wide), "swfii_game_browser_16x9_BASE_PURPLE.png");
    assert_eq!(parse_theme_file(&theme_file_name("PURPLE", Aspect::Standard)), Some((Aspect::Standard, "PURPLE".into())));
    // Bounded: at most MAX_THEMES are listed.
    let many = discover_themes((0..100).map(|i| format!("swfii_game_browser_4x3_BASE_T{i:03}.png")));
    assert_eq!(many.len(), MAX_THEMES);
}

#[test]
fn initial_theme_defaults_to_red_and_respects_the_saved_choice() {
    let t = discover_themes(["BLUE", "RED", "GREEN"].iter().flat_map(|k| ASPECTS.map(|a| theme_file_name(k, a))));
    let idx = |k: &str| t.iter().position(|x| x.key == k).unwrap();
    assert_eq!(initial_theme(&t, None), (idx("RED"), None), "no saved choice: Red");
    assert_eq!(initial_theme(&t, Some("GREEN")), (idx("GREEN"), None));
    assert_eq!(initial_theme(&t, Some("green")).0, idx("GREEN"));
    assert_eq!(initial_theme(&t, Some("none")), (t.len(), None), "plain black chosen");
    let (i, note) = initial_theme(&t, Some("PINK"));
    assert_eq!(i, t.len(), "saved theme missing: black, never another theme silently");
    assert!(note.unwrap().contains("PINK not found"));
    let no_red = discover_themes(ASPECTS.map(|a| theme_file_name("BLUE", a)));
    assert_eq!(initial_theme(&no_red, None), (0, None), "no Red: the first theme");
    assert_eq!(initial_theme(&[], None), (0, None), "no themes at all: index 0 = black");
}

#[test]
fn theme_preference_persists_beside_an_independent_accent_colour() {
    assert_eq!(parse_theme_pref(""), None);
    assert_eq!(parse_theme_pref("highlight_color = blue\n"), None, "an M77/M78 file has no theme: default");
    assert_eq!(parse_theme_pref("theme = blue\n"), Some("BLUE".into()));
    assert_eq!(parse_theme_pref("# theme = x\n THEME=None \n"), Some("none".into()));
    assert_eq!(parse_theme_pref("theme = ../../evil\n"), None, "invalid names are ignored");
    let text = format_prefs(HighlightColor::Purple, Some("GREEN"), None);
    assert_eq!((parse_prefs(&text), parse_theme_pref(&text)), (HighlightColor::Purple, Some("GREEN".into())));
    assert_eq!(parse_theme_pref(&format_prefs(HighlightColor::Red, None, None)), None);
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-test-prefs"));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("browser-theme-{}.txt", std::process::id()));
    assert_eq!(load_theme_pref(&path), None, "missing file");
    // Every accent colour with every theme: changing one never changes the other.
    for theme in ["RED", "BLUE", "GREEN", "none"] {
        for c in COLORS {
            save_prefs(&path, c, Some(theme), None).unwrap();
            assert_eq!((load_prefs(&path), load_theme_pref(&path)), (c, Some(theme.to_string())), "{theme} {c:?}");
        }
    }
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("bak"));
}

#[test]
fn settings_theme_row_cycles_themes_and_black() {
    for l in [layout(), wide()] {
        let panel = l.panel();
        let mut b = Browser::new(l, 20, 0, HighlightColor::Blue);
        // No themes found: the row explains it and changes nothing.
        press(&mut b, bit::ONE, bit::ONE, None);
        press(&mut b, bit::DOWN, bit::DOWN, None);
        press(&mut b, 0, 0, None);
        assert_eq!(b.settings, Some(1));
        assert_eq!(press(&mut b, bit::A, bit::A, None), Action::None);
        assert!(b.message.as_deref().unwrap().contains("No themes found"));
        press(&mut b, 0, 0, None);
        b.set_themes(vec!["Blue".into(), "Red".into()], 1);
        assert_eq!(b.themes, ["Blue", "Red", THEME_BLACK_LABEL]);
        assert_eq!(press(&mut b, bit::RIGHT, bit::RIGHT, None), Action::ThemeChanged(2), "Red -> None (black)");
        press(&mut b, 0, 0, None);
        assert_eq!(press(&mut b, bit::RIGHT, bit::RIGHT, None), Action::ThemeChanged(0), "wraps");
        press(&mut b, 0, 0, None);
        assert_eq!(press(&mut b, bit::LEFT, bit::LEFT, None), Action::ThemeChanged(2));
        press(&mut b, 0, 0, None);
        assert_eq!(press(&mut b, bit::A, bit::A, None), Action::ThemeChanged(0));
        assert_eq!(b.color, HighlightColor::Blue, "the theme never changes the accent colour");
        press(&mut b, 0, 0, None);
        // The pointer works on the row too.
        let r1 = center(settings_row_rect(panel, 1));
        press(&mut b, 0, 0, Some(r1));
        assert_eq!(press(&mut b, bit::A, bit::A, Some(r1)), Action::ThemeChanged(1));
    }
}

/// The black fallback keeps every control usable: dark background, light panels for the dark text, the accent
/// borders and selection, the track, arrows and labelled pills, all at the layout's coordinates.
#[test]
fn black_fallback_keeps_the_browser_usable_in_both_designs() {
    for a in ASPECTS {
        let (w, h) = a.canvas();
        let l = layout_of(a);
        let mut dev = SoftDevice::new(w, h);
        let mut r = Renderer::with_canvas(&mut dev, (w, h), None);
        assert!(!r.has_background());
        assert_eq!(r.view(), View { s: 1.0, ox: 0.0, oy: 0.0 }, "{a:?}: same coordinates as with a theme");
        let es = entries(30, &l);
        let tag = if a == Aspect::Wide { "16x9" } else { "4x3" };
        for c in [HighlightColor::Red, HighlightColor::Blue] {
            let b = Browser::new(l.clone(), es.len(), 2, c);
            r.draw(&mut dev, &b, &es);
            let out = dev.rgb_bytes();
            save_png(&format!("browser_{tag}_black_{}.png", c.key()), &out, w, h);
            assert_eq!(px(&out, w, 2, 2), [0, 0, 0], "{a:?} black background");
            assert_eq!(px(&out, w, w - 3, h - 3), [0, 0, 0]);
            // Light list and preview panels (text is dark).
            let (x, y) = ((l.list.x + l.list.w * 0.8) as u32, (l.row_rect(6).y + 5.0) as u32);
            assert!(px(&out, w, x, y).iter().all(|v| *v >= 225), "{a:?} list panel {:?}", px(&out, w, x, y));
            let pv = l.preview_inner();
            assert!(px(&out, w, (pv.x + 4.0) as u32, (pv.y + 4.0) as u32).iter().all(|v| *v >= 225), "{a:?} preview panel");
            // Game names are drawn (dark text pixels in the first row).
            let row0 = l.row_rect(0);
            let dark = (row0.x as u32 + 8..(row0.x + row0.w * 0.6) as u32)
                .flat_map(|x| (row0.y as u32 + 2..row0.bottom() as u32 - 2).map(move |y| (x, y)))
                .filter(|&(x, y)| px(&out, w, x, y).iter().all(|v| *v < 110))
                .count();
            assert!(dark > 40, "{a:?} list text visible ({dark} dark pixels)");
            // Accent: both borders and the selection, as with a theme.
            let rgb = c.rgb();
            let lb = l.list_border.unwrap();
            let pb = l.preview_border.unwrap();
            let sel = l.row_rect(2).inset(5.0, 3.0);
            for (x, y) in [(lb.x as u32 + 3, (lb.y + lb.h / 2.0) as u32), (pb.x as u32 + 3, (pb.y + pb.h / 2.0) as u32), (sel.x as u32 + 1, (sel.y + sel.h / 2.0) as u32)] {
                let p = px(&out, w, x, y);
                let d = (0..3).map(|k| (p[k] as i32 - rgb[k] as i32).abs()).max().unwrap();
                assert!(d <= 48, "{a:?} {c:?} accent at {x},{y}: {p:?}");
            }
            // Track, arrows and pills are visible (not black) and the pills carry their labels.
            let t = l.track();
            // Below the handle (the list is at its top, so the handle is at the top of the track).
            let tp = px(&out, w, (t.x + t.w / 2.0) as u32, (t.bottom() - 4.0) as u32);
            assert!(tp[0] > 80 && tp[0] < 150, "{a:?} track {tp:?}");
            for btn in [l.up, l.down] {
                let p = px(&out, w, (btn.x + 4.0) as u32, (btn.y + btn.h / 2.0) as u32);
                assert!(p != [0, 0, 0], "{a:?} arrow button");
                let tip = px(&out, w, (btn.x + btn.w / 2.0) as u32, (btn.y + btn.h / 2.0) as u32);
                assert!(tip.iter().all(|v| *v > 200), "{a:?} arrow triangle {tip:?}");
            }
            for btn in [l.settings, l.exit] {
                let face = px(&out, w, (btn.x + btn.w * 0.1) as u32, (btn.y + btn.h / 2.0) as u32);
                assert!(face != [0, 0, 0] && face[0] < 120, "{a:?} pill face {face:?}");
                let light = (btn.x as u32..btn.right() as u32)
                    .flat_map(|x| (btn.y as u32..btn.bottom() as u32).map(move |y| (x, y)))
                    .filter(|&(x, y)| px(&out, w, x, y).iter().all(|v| *v > 200))
                    .count();
                assert!(light > 30, "{a:?} pill label ({light} light pixels)");
            }
        }
        // Settings panel and the empty-library message also work on black.
        let mut b = Browser::new(l.clone(), 0, 0, HighlightColor::Gold);
        b.set_themes(vec!["Red".into()], 1);
        press(&mut b, bit::ONE, bit::ONE, None);
        r.draw(&mut dev, &b, &[]);
        save_png(&format!("browser_{tag}_black_settings_empty.png"), &dev.rgb_bytes(), w, h);
        assert!(r.bytes() < 640 * 1024, "no background texture: {}", r.bytes());
    }
}

/// Live switching: the old image is freed before the new one is set; the other design's image is refused (never
/// stretched) and shows black; switching back restores the artwork pixel for pixel.
#[test]
fn theme_switching_replaces_one_texture_and_never_stretches() {
    for a in ASPECTS {
        let (w, h) = a.canvas();
        let l = layout_of(a);
        let src = source_rgb(a);
        let mut dev = SoftDevice::new(w, h);
        let mut r = Renderer::with_canvas(&mut dev, (w, h), Some(bg_tex(a)));
        let es = entries(5, &l);
        let b = Browser::new(l.clone(), es.len(), 0, HighlightColor::Green);
        r.draw(&mut dev, &b, &es);
        assert_eq!(px(&dev.rgb_bytes(), w, 5, 5), px(&src, w, 5, 5));
        let with_bg = r.bytes();
        r.drop_background();
        let tex_bytes = (w.next_multiple_of(4) * h * 4) as usize;
        assert_eq!(with_bg - r.bytes(), tex_bytes, "{a:?}: exactly one background texture was freed");
        r.set_background(&mut dev, None);
        r.draw(&mut dev, &b, &es);
        assert_eq!(px(&dev.rgb_bytes(), w, 5, 5), [0, 0, 0]);
        let other = if a == Aspect::Wide { Aspect::Standard } else { Aspect::Wide };
        r.set_background(&mut dev, Some(bg_tex(other)));
        assert!(!r.has_background(), "{a:?}: the other design's image is refused");
        r.set_background(&mut dev, Some(bg_tex(a)));
        r.draw(&mut dev, &b, &es);
        let out = dev.rgb_bytes();
        let fixed = match a {
            Aspect::Standard => [(5u32, 5u32), (320, 60), (110, 60), (600, 450)],
            Aspect::Wide => [(5, 5), (420, 40), (120, 40), (840, 470)],
        };
        for (x, y) in fixed {
            assert_eq!(px(&out, w, x, y), px(&src, w, x, y), "{a:?} artwork restored at {x},{y}");
        }
        assert!(r.bytes() >= with_bg && r.bytes() < with_bg + 64 * 1024, "{a:?}: one texture again (plus the fallback's few labels)");
    }
    // Damaged and wrong files are refused before anything is kept: black fallback in the caller.
    let (w, h) = Aspect::Standard.canvas();
    let png = bg_png(Aspect::Standard);
    assert!(background_texture(&png[..png.len() / 3], w, h).is_err(), "truncated PNG");
    let mut bad_header = png.clone();
    bad_header[16..24].copy_from_slice(&[0xff; 8]); // IHDR width/height destroyed
    assert!(background_texture(&bad_header, w, h).is_err(), "corrupt PNG header");
    assert!(background_texture(&[], w, h).is_err(), "empty file");
    assert!(background_texture(&png[..8], w, h).is_err(), "signature only");
    // Scrambled image data: the decoder may refuse it or (it does not check every CRC) return garbled pixels; either
    // way nothing panics and a texture, if any, is exactly the canvas size (never another size, never stretched).
    let mut bad = png.clone();
    for byte in bad.iter_mut().skip(200).take(4000) {
        *byte ^= 0x5a;
    }
    match background_texture(&bad, w, h) {
        Ok(t) => assert_eq!((t.w, t.h), (w, h)),
        Err(e) => assert!(!e.is_empty()),
    }
}

// Mission 88: Settings > Music / Music Volume ---------------------------------------------------------------------------
#[test]
fn m88_music_rows_toggle_and_step_with_the_dpad_and_pointer() {
    use crate::music::MusicPrefs;
    for l in [layout(), wide()] {
        let panel = l.panel();
        // Every row and both volume buttons sit inside the panel, without overlapping.
        let rows: Vec<Rect> = (0..SETTINGS_ROWS.len()).map(|i| settings_row_rect(panel, i)).collect();
        for (i, r) in rows.iter().enumerate() {
            assert!(r.x >= panel.x && r.right() <= panel.right() && r.y >= panel.y && r.bottom() <= panel.bottom(), "row {i} {r:?} in {panel:?}");
            if i > 0 {
                assert!(r.y >= rows[i - 1].bottom() - 1e-3, "rows {i} overlap");
            }
        }
        assert!(panel.y >= 0.0 && panel.bottom() <= l.ch, "{panel:?}");
        let (minus, plus) = volume_rects(panel);
        let vr = settings_row_rect(panel, ROW_VOLUME);
        for s in [minus, plus] {
            assert!(s.x >= vr.x && s.right() <= vr.right() && s.y >= vr.y && s.bottom() <= vr.bottom(), "{s:?} in {vr:?}");
        }
        assert!(minus.right() + 40.0 <= plus.x, "room for the value between - and +");

        let mut b = Browser::new(l.clone(), 20, 0, HighlightColor::Red);
        assert_eq!(b.music, MusicPrefs { enabled: true, volume: 50 }, "defaults On / 50 %");
        press(&mut b, bit::ONE, bit::ONE, None);
        press(&mut b, 0, 0, None);
        // D-pad: DOWN to Music (row 3), LEFT/RIGHT and A toggle.
        for _ in 0..ROW_MUSIC {
            press(&mut b, bit::DOWN, bit::DOWN, None);
            press(&mut b, 0, 0, None);
        }
        assert_eq!(b.settings, Some(ROW_MUSIC));
        assert_eq!(press(&mut b, bit::RIGHT, bit::RIGHT, None), Action::MusicChanged(MusicPrefs { enabled: false, volume: 50 }));
        press(&mut b, 0, 0, None);
        assert_eq!(press(&mut b, bit::A, bit::A, None), Action::MusicChanged(MusicPrefs { enabled: true, volume: 50 }));
        press(&mut b, 0, 0, None);
        assert_eq!(b.settings, Some(ROW_MUSIC), "A on Music keeps the panel open");
        // Volume row: RIGHT +5, LEFT -5, clamped at 0 and 100 (no action at the ends).
        press(&mut b, bit::DOWN, bit::DOWN, None);
        press(&mut b, 0, 0, None);
        assert_eq!(b.settings, Some(ROW_VOLUME));
        assert_eq!(press(&mut b, bit::RIGHT, bit::RIGHT, None), Action::MusicChanged(MusicPrefs { enabled: true, volume: 55 }));
        press(&mut b, 0, 0, None);
        assert_eq!(press(&mut b, bit::LEFT, bit::LEFT, None), Action::MusicChanged(MusicPrefs { enabled: true, volume: 50 }));
        press(&mut b, 0, 0, None);
        let mut last = Action::None;
        for _ in 0..30 {
            let a = press(&mut b, bit::RIGHT, bit::RIGHT, None);
            press(&mut b, 0, 0, None);
            if a != Action::None {
                last = a;
            }
        }
        assert_eq!((b.music.volume, last), (100, Action::MusicChanged(MusicPrefs { enabled: true, volume: 100 })));
        assert_eq!(press(&mut b, bit::RIGHT, bit::RIGHT, None), Action::None, "100 is the maximum");
        press(&mut b, 0, 0, None);
        for _ in 0..30 {
            press(&mut b, bit::LEFT, bit::LEFT, None);
            press(&mut b, 0, 0, None);
        }
        assert_eq!(b.music.volume, 0);
        assert_eq!(press(&mut b, bit::LEFT, bit::LEFT, None), Action::None, "0 is the minimum");
        press(&mut b, 0, 0, None);
        // Pointer: + and - buttons (hover highlights them; click steps), the Music row toggles.
        let pp = center(plus);
        point(&mut b, pp);
        assert_eq!(b.hover, Target::VolUp);
        assert_eq!(press(&mut b, bit::A, bit::A, Some(pp)), Action::MusicChanged(MusicPrefs { enabled: true, volume: 5 }));
        press(&mut b, 0, 0, Some(pp));
        assert_eq!(b.settings, Some(ROW_VOLUME));
        let mp = center(minus);
        press(&mut b, 0, 0, Some(mp));
        assert_eq!(b.hover, Target::VolDown);
        assert_eq!(press(&mut b, bit::A, bit::A, Some(mp)), Action::MusicChanged(MusicPrefs { enabled: true, volume: 0 }));
        press(&mut b, 0, 0, Some(mp));
        let mr = center(settings_row_rect(panel, ROW_MUSIC));
        assert_eq!(click(&mut b, mr), Action::MusicChanged(MusicPrefs { enabled: false, volume: 0 }));
        // Back (pointer) closes.
        let back = center(settings_row_rect(panel, SETTINGS_ROWS.len() - 1));
        click(&mut b, back);
        assert_eq!(b.settings, None);
        // Every row is reachable with the D-pad (UP wraps).
        press(&mut b, bit::ONE, bit::ONE, None);
        press(&mut b, 0, 0, None);
        // Mission 111: the first UP after pointer use only switches to directional navigation.
        press(&mut b, bit::UP, bit::UP, None);
        press(&mut b, 0, 0, None);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..SETTINGS_ROWS.len() {
            seen.insert(b.settings.unwrap());
            press(&mut b, bit::UP, bit::UP, None);
            press(&mut b, 0, 0, None);
        }
        assert_eq!(seen.len(), SETTINGS_ROWS.len(), "all six rows reachable");
    }
}

#[test]
fn m88_music_settings_are_saved_beside_colour_and_theme_and_old_files_get_defaults() {
    use crate::music::MusicPrefs;
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-test-prefs"));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("browser-music-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&path);
    assert_eq!(load_music_prefs(&path), MusicPrefs::default(), "missing file: On, 50 %");
    // An M87 file (colour and theme only): music defaults.
    std::fs::write(&path, format_prefs(HighlightColor::Gold, Some("BLUE"), None)).unwrap();
    assert_eq!(load_music_prefs(&path), MusicPrefs::default());
    // Off / 35 % saved, read back after a "restart", colour and theme kept.
    let m = MusicPrefs { enabled: false, volume: 35 };
    save_prefs(&path, HighlightColor::Gold, Some("BLUE"), Some(m)).unwrap();
    assert_eq!(load_music_prefs(&path), m);
    assert_eq!(load_prefs(&path), HighlightColor::Gold);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("theme = BLUE") && text.contains("music = off") && text.contains("music_volume = 35"), "{text}");
    // A colour / theme save that passes the current music settings keeps them.
    save_prefs(&path, HighlightColor::Red, Some("RED"), Some(m)).unwrap();
    assert_eq!((load_music_prefs(&path), load_prefs(&path)), (m, HighlightColor::Red));
    // Invalid values are ignored, out-of-range values clamped.
    std::fs::write(&path, "music = maybe\nmusic_volume = 250\n").unwrap();
    assert_eq!(load_music_prefs(&path), MusicPrefs { enabled: true, volume: 100 });
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("bak"));
}

#[test]
fn m88_render_settings_panel_with_music_rows() {
    for a in [Aspect::Standard, Aspect::Wide] {
        let (w, h) = a.canvas();
        let l = layout_of(a);
        let mut dev = SoftDevice::new(w, h);
        let mut r = Renderer::new(&mut dev, bg_tex(a));
        let es = entries(30, &l);
        let tag = if a == Aspect::Wide { "16x9" } else { "4x3" };
        let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m88-suite"));
        std::fs::create_dir_all(&dir).unwrap();
        let save = |name: &str, rgb: &[u8]| {
            let f = std::fs::File::create(dir.join(name)).unwrap();
            let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(rgb).unwrap();
        };
        let cases: [(&str, bool, u8, usize, usize, bool); 4] = [
            ("on_50_12_tracks", true, 50, 12, ROW_MUSIC, false),
            ("on_no_files", true, 50, 0, ROW_VOLUME, false),
            ("off_0_hover_plus", false, 0, 3, ROW_VOLUME, true),
            ("on_100_one_track", true, 100, 1, 0, false),
        ];
        let mut imgs = Vec::new();
        for (name, en, vol, n, row, hover_plus) in cases {
            let mut b = Browser::new(l.clone(), es.len(), 2, HighlightColor::Red);
            b.music = crate::music::MusicPrefs { enabled: en, volume: vol };
            b.music_tracks = n;
            press(&mut b, bit::ONE, bit::ONE, None);
            press(&mut b, 0, 0, None);
            for _ in 0..row {
                press(&mut b, bit::DOWN, bit::DOWN, None);
                press(&mut b, 0, 0, None);
            }
            if hover_plus {
                point(&mut b, center(volume_rects(l.panel()).1)); // Mission 111: pointer mode
            }
            r.draw(&mut dev, &b, &es);
            let out = dev.rgb_bytes();
            save(&format!("browser_{tag}_settings_music_{name}.png"), &out);
            imgs.push(out);
        }
        for i in 0..imgs.len() {
            for j in i + 1..imgs.len() {
                assert_ne!(imgs[i], imgs[j], "{a:?}: each state draws differently");
            }
        }
    }
}

// Mission 89: Settings > Music Player ---------------------------------------------------------------------------------
fn m89_open_player(b: &mut Browser) {
    press(b, bit::ONE, bit::ONE, None);
    press(b, 0, 0, None);
    for _ in 0..ROW_PLAYER {
        press(b, bit::DOWN, bit::DOWN, None);
        press(b, 0, 0, None);
    }
    assert_eq!(b.settings, Some(ROW_PLAYER));
    assert_eq!(press(b, bit::A, bit::A, None), Action::None);
    press(b, 0, 0, None);
    assert_eq!(b.music_panel, Some(MusicPanel::Main(0)));
}
fn m89_tap(b: &mut Browser, k: u32) -> Action {
    let a = press(b, k, k, None);
    press(b, 0, 0, None);
    a
}
fn m89_names(n: usize) -> Vec<String> {
    (0..n).map(|i| if i == 3 { "An Extremely Long Track Name That Would Never Fit Inside The Music Player Panel Row".to_string() } else { format!("Menu Song {:02}", i + 1) }).collect()
}

#[test]
fn m89_settings_has_music_player_before_back_and_everything_fits() {
    assert_eq!(SETTINGS_ROWS, ["Selection Highlight Color", "Theme", "Classic Text Game List", "Music", "Music Volume", "Music Player", "Back"]);
    assert_eq!(MUSIC_ROWS, ["Shuffle", "Play / Pause", "Previous Track", "Next Track", "Choose Track", "Back"]);
    let fh = small_font().height() as f32;
    for l in [layout(), wide()] {
        let panel = l.panel();
        assert!(panel.y >= 0.0 && panel.bottom() <= l.ch, "{panel:?}");
        let help_top = panel.bottom() - 3.0 * fh - 6.0;
        let last = settings_row_rect(panel, SETTINGS_ROWS.len() - 1);
        assert!(last.bottom() <= help_top + 1e-3, "rows stay above the help text: {last:?} vs {help_top}");
        for i in 0..MUSIC_ROWS.len() {
            let r = music_row_rect(panel, i);
            assert!(r.x >= panel.x && r.right() <= panel.right() && r.y >= panel.y + 40.0 && r.bottom() <= help_top + 1e-3, "music row {i} {r:?}");
        }
        for s in 0..TRACK_ROWS {
            assert!(track_row_rect(panel, s).bottom() <= track_back_rect(panel).y + 1e-3);
        }
        assert!(track_back_rect(panel).bottom() <= help_top + 1e-3);
        let (up, down) = track_page_rects(panel);
        assert!(up.right() < down.x && down.right() <= panel.right() && up.bottom() <= settings_row_rect(panel, 0).y, "{up:?} {down:?}");
    }
    // Long names are clipped to the row (with "...").
    let long = m89_names(4)[3].clone();
    let fitted = small_font().fit(&long, 300);
    assert!(small_font().width(&fitted) <= 300 && fitted.ends_with("...") && fitted.len() < long.len(), "{fitted}");
}

#[test]
fn m89_music_player_rows_send_commands_with_the_dpad() {
    let l = layout();
    let mut b = Browser::new(l, 10, 2, HighlightColor::Red);
    b.set_music_tracks(m89_names(5));
    b.set_music_status(Some(2), false, true);
    m89_open_player(&mut b);
    // Shuffle: A or LEFT/RIGHT toggles (the Browser shows it at once; the Wii saves it).
    assert_eq!(m89_tap(&mut b, bit::A), Action::Music(MusicCmd::Shuffle(false)));
    assert!(!b.music_shuffle);
    assert_eq!(m89_tap(&mut b, bit::RIGHT), Action::Music(MusicCmd::Shuffle(true)));
    // Play / Pause.
    m89_tap(&mut b, bit::DOWN);
    assert_eq!(m89_tap(&mut b, bit::A), Action::Music(MusicCmd::Pause(true)));
    assert!(b.music_paused);
    assert_eq!(m89_tap(&mut b, bit::A), Action::Music(MusicCmd::Pause(false)));
    // Previous / Next (A on the row; LEFT/RIGHT on either row).
    m89_tap(&mut b, bit::DOWN);
    assert_eq!(m89_tap(&mut b, bit::A), Action::Music(MusicCmd::Previous));
    assert_eq!(m89_tap(&mut b, bit::RIGHT), Action::Music(MusicCmd::Next));
    m89_tap(&mut b, bit::DOWN);
    assert_eq!(m89_tap(&mut b, bit::A), Action::Music(MusicCmd::Next));
    assert_eq!(m89_tap(&mut b, bit::LEFT), Action::Music(MusicCmd::Previous));
    // Choose Track opens the list on the track playing.
    m89_tap(&mut b, bit::DOWN);
    assert_eq!(m89_tap(&mut b, bit::A), Action::None);
    match b.music_panel {
        Some(MusicPanel::Tracks(ls, false)) => assert_eq!(ls.sel, 2),
        other => panic!("{other:?}"),
    }
    m89_tap(&mut b, bit::DOWN);
    assert_eq!(m89_tap(&mut b, bit::A), Action::Music(MusicCmd::Select(3)));
    assert_eq!((b.music_now, b.music_paused), (Some(3), false));
    // Walk past the last track to Back; A on Back returns to the player page.
    m89_tap(&mut b, bit::DOWN);
    assert!(matches!(b.music_panel, Some(MusicPanel::Tracks(_, false))));
    m89_tap(&mut b, bit::DOWN);
    assert!(matches!(b.music_panel, Some(MusicPanel::Tracks(_, true))));
    assert_eq!(m89_tap(&mut b, bit::A), Action::None);
    assert_eq!(b.music_panel, Some(MusicPanel::Main(MROW_TRACKS)));
    // B: player page -> Settings (on Music Player) -> closed. The Back row does the same.
    m89_tap(&mut b, bit::B);
    assert_eq!((b.music_panel, b.settings), (None, Some(ROW_PLAYER)));
    assert_eq!(m89_tap(&mut b, bit::A), Action::None);
    m89_tap(&mut b, bit::UP);
    assert_eq!(b.music_panel, Some(MusicPanel::Main(MROW_BACK)));
    m89_tap(&mut b, bit::A);
    assert_eq!((b.music_panel, b.settings), (None, Some(ROW_PLAYER)));
    m89_tap(&mut b, bit::B);
    assert_eq!(b.settings, None);
}

#[test]
fn m89_track_list_pages_pointer_and_empty_folder() {
    let l = layout();
    let panel = l.panel();
    let mut b = Browser::new(l.clone(), 10, 2, HighlightColor::Blue);
    b.set_music_tracks(m89_names(20));
    m89_open_player(&mut b);
    for _ in 0..MROW_TRACKS {
        m89_tap(&mut b, bit::DOWN);
    }
    m89_tap(&mut b, bit::A);
    // RIGHT: one page down.
    m89_tap(&mut b, bit::RIGHT);
    let Some(MusicPanel::Tracks(ls, false)) = b.music_panel else { panic!() };
    assert_eq!(ls.sel, TRACK_ROWS);
    // UP from the first track wraps to Back, then to the last track.
    let mut b2 = Browser::new(l.clone(), 10, 2, HighlightColor::Blue);
    b2.set_music_tracks(m89_names(20));
    m89_open_player(&mut b2);
    b2.music_panel = Some(MusicPanel::Tracks(ListState::new(20, 0, TRACK_ROWS), false));
    m89_tap(&mut b2, bit::UP);
    assert!(matches!(b2.music_panel, Some(MusicPanel::Tracks(_, true))));
    m89_tap(&mut b2, bit::UP);
    assert!(matches!(b2.music_panel, Some(MusicPanel::Tracks(s, false)) if s.sel == 19));
    // Pointer: page-down button, then a click on a visible row plays that track.
    assert_eq!(click(&mut b, center(track_page_rects(panel).1)), Action::None);
    let Some(MusicPanel::Tracks(ls, _)) = b.music_panel else { panic!() };
    assert!(ls.top > 0);
    let want = ls.top + 1;
    assert_eq!(click(&mut b, center(track_row_rect(panel, 1))), Action::Music(MusicCmd::Select(want)));
    // A pointer click outside the panel goes back one page.
    click(&mut b, (2.0, 2.0));
    assert_eq!(b.music_panel, Some(MusicPanel::Main(MROW_TRACKS)));
    // Empty folder: Play / Pause says so, the list shows only Back (A returns); nothing is sent.
    let mut e = Browser::new(l, 10, 2, HighlightColor::Red);
    e.set_music_tracks(Vec::new());
    m89_open_player(&mut e);
    m89_tap(&mut e, bit::DOWN);
    assert_eq!(m89_tap(&mut e, bit::A), Action::None);
    assert!(e.message.as_deref().unwrap_or("").contains("No MP3 files found"));
    for _ in 0..3 {
        m89_tap(&mut e, bit::DOWN);
    }
    m89_tap(&mut e, bit::A);
    assert!(matches!(e.music_panel, Some(MusicPanel::Tracks(_, true))));
    for k in [bit::DOWN, bit::UP, bit::RIGHT] {
        assert_eq!(m89_tap(&mut e, k), Action::None);
    }
    assert_eq!(m89_tap(&mut e, bit::A), Action::None);
    assert_eq!(e.music_panel, Some(MusicPanel::Main(MROW_TRACKS)));
    // Rescan while the list is open: the list follows the new count.
    e.music_panel = Some(MusicPanel::Tracks(ListState::new(0, 0, TRACK_ROWS), true));
    e.set_music_tracks(m89_names(3));
    assert!(matches!(e.music_panel, Some(MusicPanel::Tracks(s, _)) if s.count == 3));
}

#[test]
fn m89_render_music_player_pages() {
    for a in [Aspect::Standard, Aspect::Wide] {
        let (w, h) = a.canvas();
        let l = layout_of(a);
        let mut dev = SoftDevice::new(w, h);
        let mut r = Renderer::new(&mut dev, bg_tex(a));
        let es = entries(30, &l);
        let tag = if a == Aspect::Wide { "16x9" } else { "4x3" };
        let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m89-suite"));
        std::fs::create_dir_all(&dir).unwrap();
        let save = |name: &str, rgb: &[u8]| {
            let f = std::fs::File::create(dir.join(name)).unwrap();
            let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(rgb).unwrap();
        };
        // (name, tracks, now, paused, shuffle, music on, panel)
        let cases: Vec<(&str, usize, Option<usize>, bool, bool, bool, Option<MusicPanel>)> = vec![
            ("settings_rows", 12, Some(0), false, true, true, None),
            ("player_playing_shuffle_on", 12, Some(3), false, true, true, Some(MusicPanel::Main(0))),
            ("player_paused_shuffle_off", 12, Some(1), true, false, true, Some(MusicPanel::Main(MROW_PAUSE))),
            ("player_no_files", 0, None, false, true, true, Some(MusicPanel::Main(MROW_TRACKS))),
            ("player_music_off", 4, Some(0), false, true, false, Some(MusicPanel::Main(MROW_NEXT))),
            ("tracks_page1", 20, Some(3), false, true, true, Some(MusicPanel::Tracks(ListState::new(20, 3, TRACK_ROWS), false))),
            ("tracks_scrolled_back", 20, Some(15), true, true, true, Some(MusicPanel::Tracks(ListState::new(20, 17, TRACK_ROWS), true))),
            ("tracks_empty", 0, None, false, true, true, Some(MusicPanel::Tracks(ListState::new(0, 0, TRACK_ROWS), true))),
        ];
        let mut imgs = Vec::new();
        for (name, n, now, paused, shuffle, on, mp) in cases {
            let mut b = Browser::new(l.clone(), es.len(), 2, HighlightColor::Red);
            b.music = crate::music::MusicPrefs { enabled: on, volume: 50 };
            b.set_music_tracks(m89_names(n));
            b.set_music_status(now, paused, shuffle);
            press(&mut b, bit::ONE, bit::ONE, None);
            press(&mut b, 0, 0, None);
            if mp.is_none() {
                for _ in 0..ROW_PLAYER {
                    press(&mut b, bit::DOWN, bit::DOWN, None);
                    press(&mut b, 0, 0, None);
                }
            }
            b.music_panel = mp;
            b.dirty = true;
            r.draw(&mut dev, &b, &es);
            let out = dev.rgb_bytes();
            save(&format!("browser_{tag}_music_{name}.png"), &out);
            imgs.push(out);
        }
        for i in 0..imgs.len() {
            for j in i + 1..imgs.len() {
                assert_ne!(imgs[i], imgs[j], "{a:?}: cases {i} and {j} draw the same");
            }
        }
    }
}

// Mission 111 (O2): pointer highlight rules in every browser menu (game list, Settings, Music Player, track list).
// Pointer mode: the highlight is exactly the item under the pointer; empty space / no IR = no highlight and A does
// nothing (except the panels' documented default: A outside a panel closes it). Directional: the focus is shown and A
// acts on it; the first D-pad press after pointer use only switches; the pointer takes over again after a deliberate
// move (> POINTER_SWITCH_PX).
fn empty_spot(l: &Layout) -> (f32, f32) {
    // A point in the list panel's column below the visible rows' area is not guaranteed; use the far canvas corner
    // instead, which no target covers in either design.
    let p = (l.cw - 3.0, 3.0);
    p
}

#[test]
fn m111_game_list_highlight_follows_the_pointer_and_a_never_acts_on_a_stale_row() {
    for l in [layout(), wide()] {
        let mut b = Browser::new(l.clone(), 20, 0, HighlightColor::Red);
        let empty = empty_spot(&l);
        assert_eq!(b.hit(empty.0, empty.1), Target::None, "test point must be empty");
        // initial: directional focus on the remembered game is shown (D-pad / GameCube users)
        assert!(b.row_highlight());
        let r5 = center(l.row_rect(5));
        point(&mut b, r5);
        assert_eq!((b.nav, b.list.sel, b.row_highlight()), (mapping::Nav::Pointer, 5, true));
        // pointer to empty space: no highlight, A does nothing (M110 launched game 5 here)
        press(&mut b, 0, 0, Some(empty));
        assert!(!b.row_highlight(), "no highlight over empty space");
        assert_eq!(press(&mut b, bit::A, bit::A, Some(empty)), Action::None);
        assert_eq!(press(&mut b, 0, 0, Some(empty)), Action::None);
        // IR lost: no highlight, A does nothing
        press(&mut b, 0, 0, None);
        assert!(!b.row_highlight());
        assert_eq!(press(&mut b, bit::A, bit::A, None), Action::None);
        press(&mut b, 0, 0, None);
        // back onto a row: highlighted, click launches it
        let r2 = center(l.row_rect(2));
        assert_eq!(click(&mut b, r2), Action::Launch(2, false));
        assert!(b.row_highlight());
        // pressing A on a row and releasing over empty space does nothing
        press(&mut b, bit::A, bit::A, Some(r2));
        assert_eq!(press(&mut b, 0, 0, Some(empty)), Action::None);
        // D-pad takes over (first press only switches and reveals the focus = game 2), A plays the focus even while
        // the (still) pointer is over empty space
        press(&mut b, 0, 0, Some(empty));
        assert_eq!(press(&mut b, bit::DOWN, bit::DOWN, Some(empty)), Action::None);
        assert_eq!((b.nav, b.list.sel, b.row_highlight()), (mapping::Nav::Directional, 2, true));
        press(&mut b, 0, 0, Some(empty));
        press(&mut b, bit::DOWN, bit::DOWN, Some(empty));
        press(&mut b, 0, 0, Some(empty));
        assert_eq!(b.list.sel, 3);
        assert_eq!(press(&mut b, bit::A, bit::A, Some(empty)), Action::Launch(3, false));
        press(&mut b, 0, 0, Some(empty));
        // small jitter (< POINTER_SWITCH_PX) does not steal the focus
        press(&mut b, 0, 0, Some((empty.0 - 5.0, empty.1 + 5.0)));
        assert_eq!(b.nav, mapping::Nav::Directional);
        // a deliberate pointer move over a row hands control back to the pointer
        point(&mut b, center(l.row_rect(7)));
        assert_eq!((b.nav, b.list.sel), (mapping::Nav::Pointer, 7));
    }
}

#[test]
fn m111_scrolling_under_a_still_pointer_moves_the_highlight_with_the_pointer() {
    for l in [layout(), wide()] {
        let mut b = Browser::new(l.clone(), 40, 0, HighlightColor::Red);
        let r4 = center(l.row_rect(4));
        point(&mut b, r4);
        assert_eq!(b.list.sel, 4);
        // scroll with the - / + buttons on the remote? No: use the down arrow by pointer is a move; scroll directly
        b.list.scroll_by(3);
        press(&mut b, 0, 0, Some(r4));
        assert_eq!(b.list.sel, b.list.top + 4, "the item now under the pointer is the highlighted one");
        assert!(b.row_highlight());
    }
}

#[test]
fn m111_settings_and_music_panels_follow_the_same_rules() {
    for l in [layout(), wide()] {
        let panel = l.panel();
        let mut b = Browser::new(l.clone(), 20, 0, HighlightColor::Red);
        press(&mut b, bit::ONE, bit::ONE, None);
        press(&mut b, 0, 0, None);
        assert_eq!(b.settings, Some(0));
        assert!(b.panel_highlight(), "directional: the focused row is shown");
        // pointer onto row 2 (Classic list) -> highlighted; to the panel's empty title area -> no highlight, A nothing
        let r2 = center(settings_row_rect(panel, 2));
        point(&mut b, r2);
        assert_eq!((b.settings, b.panel_highlight()), (Some(2), true));
        let title = (panel.x + panel.w / 2.0, panel.y + 4.0);
        press(&mut b, 0, 0, Some(title));
        assert_eq!(b.hover, Target::Panel);
        assert!(!b.panel_highlight());
        assert_eq!(press(&mut b, bit::A, bit::A, Some(title)), Action::None, "A on no row inside the panel does nothing");
        press(&mut b, 0, 0, Some(title));
        assert_eq!(b.settings, Some(2), "panel stays open");
        // directional: A acts on the focused row even with the pointer outside the panel
        press(&mut b, bit::DOWN, bit::DOWN, Some(title)); // switch only
        press(&mut b, 0, 0, Some(title));
        assert_eq!((b.nav, b.settings), (mapping::Nav::Directional, Some(2)));
        assert_eq!(press(&mut b, bit::A, bit::A, Some(title)), Action::Classic);
        press(&mut b, 0, 0, Some(title));
        // Music Player panel: open via the D-pad, then pointer rules
        press(&mut b, bit::ONE, bit::ONE, None);
        press(&mut b, 0, 0, None);
        for _ in 0..ROW_PLAYER {
            press(&mut b, bit::DOWN, bit::DOWN, None);
            press(&mut b, 0, 0, None);
        }
        assert_eq!(b.settings, Some(ROW_PLAYER));
        press(&mut b, bit::A, bit::A, None);
        press(&mut b, 0, 0, None);
        assert!(matches!(b.music_panel, Some(MusicPanel::Main(_))));
        let m1 = center(music_row_rect(panel, MROW_PAUSE));
        point(&mut b, m1);
        assert_eq!((b.music_panel, b.panel_highlight()), (Some(MusicPanel::Main(MROW_PAUSE)), true));
        press(&mut b, 0, 0, Some(title));
        assert!(!b.panel_highlight(), "no music row highlight over the panel title");
        assert_eq!(press(&mut b, bit::A, bit::A, Some(title)), Action::None);
        press(&mut b, 0, 0, Some(title));
        assert!(matches!(b.music_panel, Some(MusicPanel::Main(_))));
    }
}

// Mission 111 (O1 test gap): the menus' artwork as the Wii finds it. HBC starts boot.dol with argv[0] =
// "sd:/apps/<app folder>/boot.dol"; crate::appdir turns that into the folders the Wii code reads (themes/, mapping/,
// browser/). These tests map "sd:" onto the PACKAGED SD tree (out/sd, written by package.py; override with
// WIIFLASH_M111_SD) and load every theme, mapping design, pop-up, button skin, USB keyboard design and browser layout
// through the same lib parse/decode functions the Wii code calls. Until M110 the previews read assets/ by absolute
// path, so a wrong app folder name in boot.dol (M106-M110: ".../SWFii-avm1-m105/...") could not be seen on PC.
// Without a packaged tree the test reports SKIP, unless WIIFLASH_M111_UI_STRICT=1 (the final M111 run sets it).
fn m111_sd_root() -> Option<std::path::PathBuf> {
    let root = std::env::var("WIIFLASH_M111_SD").map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/sd")));
    if root.join("apps").join(crate::appdir::APP_FOLDER).is_dir() {
        return Some(root);
    }
    assert!(std::env::var("WIIFLASH_M111_UI_STRICT").is_err(), "packaged app missing under {}", root.display());
    eprintln!("M111 UI: SKIP (no packaged app under {})", root.display());
    None
}
/// The folders the Wii code tries for `sub`, mapped from "sd:/..." onto the packaged tree (usb:/ entries dropped).
fn m111_wii_dirs(root: &std::path::Path, sub: &str) -> Vec<std::path::PathBuf> {
    let argv0 = format!("sd:/apps/{}/boot.dol", crate::appdir::APP_FOLDER);
    crate::appdir::app_dirs_for(Some(&argv0)).into_iter()
        .filter_map(|d| d.strip_prefix("sd:/").map(|rest| root.join(rest).join(sub)))
        .collect()
}
fn m111_first_file(dirs: &[std::path::PathBuf], name: &str) -> Option<Vec<u8>> {
    dirs.iter().find_map(|d| std::fs::read(d.join(name)).ok())
}
fn m111_shot(name: &str, rgb: &[u8], w: u32, h: u32) {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-shots/m111-ui"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(dir.join(name)).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgb).unwrap();
}

#[test]
fn m111_packaged_themes_load_and_render_with_the_hover_rules() {
    let Some(root) = m111_sd_root() else { return };
    let dirs = m111_wii_dirs(&root, "themes");
    // as wii.rs theme_scan: the first folder with themes
    let (dir, themes) = dirs.iter().find_map(|d| {
        let names = std::fs::read_dir(d).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let t = discover_themes(names);
        (!t.is_empty()).then(|| (d.clone(), t))
    }).expect("no themes in the packaged app folder (the M106-M110 failure)");
    assert!(themes.len() >= 5, "{} themes in {}", themes.len(), dir.display());
    let mut shots = 0;
    for t in &themes {
        for a in ASPECTS {
            let file = t.file(a).unwrap_or_else(|| panic!("theme {} has no {a:?} image", t.name()));
            let png = std::fs::read(dir.join(file)).unwrap();
            let (w, h) = a.canvas();
            let tex = background_texture(&png, w, h).unwrap_or_else(|e| panic!("{file}: {e}"));
            // Render: directional focus, then a pointer on row 3, then the pointer over empty space (no highlight).
            let l = layout_of(a);
            let mut dev = SoftDevice::new(w, h);
            let mut r = Renderer::new(&mut dev, tex);
            let es = entries(30, &l);
            let mut b = Browser::new(l.clone(), es.len(), 0, HighlightColor::Red);
            let key = t.key.to_lowercase();
            let tag = if a == Aspect::Wide { "16x9" } else { "4x3" };
            r.draw(&mut dev, &b, &es);
            m111_shot(&format!("theme_{key}_{tag}_dpad.png"), &dev.rgb_bytes(), w, h);
            point(&mut b, center(l.row_rect(3)));
            r.draw(&mut dev, &b, &es);
            let on_row = dev.rgb_bytes();
            m111_shot(&format!("theme_{key}_{tag}_pointer_row3.png"), &on_row, w, h);
            let empty = (l.cw - 3.0, 3.0);
            press(&mut b, 0, 0, Some(empty));
            r.draw(&mut dev, &b, &es);
            let off = dev.rgb_bytes();
            m111_shot(&format!("theme_{key}_{tag}_pointer_empty.png"), &off, w, h);
            // the row-3 highlight is drawn while the pointer is on it and gone once it leaves
            let row = l.row_rect(3).inset(5.0, 3.0);
            let (x, y) = (row.x as u32 + 1, (row.y + row.h / 2.0) as u32);
            assert_ne!(px(&on_row, w, x, y), px(&off, w, x, y), "{} {a:?}: highlight shown on the row, removed off it", t.name());
            shots += 3;
        }
    }
    eprintln!("M111 UI: {} themes from {} ({shots} screenshots)", themes.len(), dir.display());
}

#[test]
fn m111_packaged_mapping_screens_popups_buttons_and_keyboard_load() {
    use mapping as m;
    let Some(root) = m111_sd_root() else { return };
    let dirs = m111_wii_dirs(&root, "mapping");
    let mut n = 0;
    for kind in [m::MapKind::Horizontal, m::MapKind::Vertical, m::MapKind::Classic, m::MapKind::GameCube] {
        for wide in [false, true] {
            // as controls_menu.rs mapping_assets_for: the best design must load from the app folder (no fallback)
            let a = m::asset_candidates(kind, wide)[0];
            let text = m111_first_file(&dirs, a.layout).unwrap_or_else(|| panic!("{:?}: {} missing", kind, a.layout));
            let l = m::parse_layout(&String::from_utf8_lossy(&text), a.kind).unwrap_or_else(|e| panic!("{}: {e}", a.layout));
            assert_eq!((l.canvas, l.background_file.as_str()), (a.canvas, a.background), "{}", a.layout);
            let png = m111_first_file(&dirs, a.background).unwrap_or_else(|| panic!("{} missing", a.background));
            let tex = m::background_for(&png, a.canvas).unwrap_or_else(|e| panic!("{}: {e}", a.background));
            assert_eq!((tex.w, tex.h), a.canvas);
            n += 1;
            for &pk in kind.popups() {
                let text = m111_first_file(&dirs, pk.layout_file()).unwrap_or_else(|| panic!("{} missing", pk.layout_file()));
                let pl = m::parse_popup_layout_for(&String::from_utf8_lossy(&text), pk).unwrap_or_else(|e| panic!("{}: {e}", pk.layout_file()));
                assert_eq!(pl.background_file, pk.art_file());
                let art = m111_first_file(&dirs, pk.art_file()).unwrap_or_else(|| panic!("{} missing", pk.art_file()));
                assert!(art.len() > 8 && &art[1..4] == b"PNG", "{} is a PNG", pk.art_file());
                n += 1;
            }
        }
    }
    for name in m::BUTTON_FILES {
        let png = m111_first_file(&dirs, name).unwrap_or_else(|| panic!("{name} missing"));
        m::ButtonSkin::decode(&png).unwrap_or_else(|e| panic!("{name}: {e}"));
        n += 1;
    }
    for wide in [false, true] {
        let a = m::usbkbd::kb_asset_candidates(wide)[0];
        let text = m111_first_file(&dirs, a.layout).unwrap_or_else(|| panic!("{} missing", a.layout));
        let l = m::usbkbd::parse_kb_layout(&String::from_utf8_lossy(&text)).unwrap_or_else(|e| panic!("{}: {e}", a.layout));
        assert!(l.canvas == a.canvas && m::usbkbd::kb_background_matches(&l.background_file, &a), "{}", a.layout);
        let png = m111_first_file(&dirs, a.background).unwrap_or_else(|| panic!("{} missing", a.background));
        m::background_for(&png, a.canvas).unwrap_or_else(|e| panic!("{}: {e}", a.background));
        n += 1;
    }
    // browser layouts (wii.rs browser_layout reads them before the built-in copy)
    let bdirs = m111_wii_dirs(&root, "browser");
    for a in ASPECTS {
        let name = a.layout_file();
        let text = m111_first_file(&bdirs, name).unwrap_or_else(|| panic!("browser/{name} missing"));
        parse_layout(&String::from_utf8_lossy(&text)).unwrap_or_else(|e| panic!("{name}: {e}"));
        n += 1;
    }
    eprintln!("M111 UI: {n} mapping/keyboard/browser assets loaded from the packaged app");
}

// Mission 116.2 (B1/B3/B4): the handle's centre against the artwork's groove (the channel between the black frame
// bars, bevels included) and the arrow buttons (centroid of the arrow's coloured pixels), at the top, middle and
// bottom handle positions; and the handle's vertical travel stays inside the grey track.
#[test]
fn m1162_handle_is_centred_on_groove_and_arrows() {
    for a in ASPECTS {
        let l = layout_of(a);
        let bmp = ruffle_render::utils::decode_define_bits_jpeg(&bg_png(a), None).unwrap();
        let w = bmp.width() as usize;
        let px = |x: usize, y: usize| -> [u8; 3] { let p = &bmp.data()[(y * w + x) * 3..][..3]; [p[0], p[1], p[2]] };
        let lum = |p: [u8; 3]| (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000;
        let sb = l.scrollbar;
        let mut grooves = Vec::new();
        for y in [sb.y + 20.0, sb.y + sb.h / 2.0, sb.bottom() - 20.0] {
            let y = y as usize;
            let c = (sb.x + sb.w / 2.0) as usize;
            let (mut a0, mut b0) = (c, c);
            while lum(px(a0 - 1, y)) >= 25 { a0 -= 1; }
            while lum(px(b0, y)) >= 25 { b0 += 1; }
            grooves.push((a0 + b0) as f32 / 2.0);
        }
        let groove = grooves.iter().sum::<f32>() / grooves.len() as f32;
        let mut arrows = Vec::new();
        for btn in [l.up, l.down] {
            let (mut n, mut sx) = (0f32, 0f32);
            for y in btn.y as usize..btn.bottom() as usize {
                for x in btn.x as usize..btn.right() as usize {
                    let p = px(x, y);
                    if p.iter().max().unwrap() - p.iter().min().unwrap() > 80 { n += 1.0; sx += x as f32 + 0.5; }
                }
            }
            arrows.push(sx / n);
        }
        let mut b = Browser::new(l.clone(), 40, 0, HighlightColor::Red);
        for (name, sel) in [("top", 0usize), ("middle", 20), ("bottom", 39)] {
            b.list.sel = sel;
            b.list.clamp();
            let h = b.handle_rect();
            let hc = h.x + h.w / 2.0;
            assert!((hc - groove).abs() <= 0.5, "{a:?} {name}: handle centre {hc} groove {groove} ({grooves:?})");
            for (k, ac) in arrows.iter().enumerate() {
                assert!((hc - ac).abs() <= 0.5, "{a:?} {name}: handle centre {hc} arrow {k} {ac}");
            }
            // B4: vertical travel inside the grey track (lum 60..230 one pixel inside the handle's top and bottom)
            let t = l.track();
            assert!(h.y >= t.y && h.bottom() <= t.bottom(), "{a:?} {name}: {h:?} outside {t:?}");
            for y in [h.y as usize, h.bottom() as usize - 1] {
                let v = lum(px(hc as usize, y));
                assert!((60..230).contains(&v), "{a:?} {name}: handle row {y} over non-track art ({v})");
            }
            eprintln!("M116.2 {a:?} {name}: handle x {}..{} centre {hc}, groove {groove} {grooves:?}, arrows {arrows:?}, y {}..{}", h.x, h.right(), h.y, h.bottom());
        }
    }
}
