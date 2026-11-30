//! Mission 85: the graphical USB keyboard mapping screen (child of mapping.rs; reuses its renderer, fonts, silver
//! buttons, list / question panels, highlight style, Nav policy and MapInput / MapAction).
//!
//! The owner's artwork gives only the frame, the logo, the heading, an empty white panel and Back / Reset / Save. The
//! Coordinate Editor layout gives six rectangles (tabs, keys, assignment, Back, Reset, Save). Every key, legend, tab,
//! field, arrow and hitbox is generated here from `crate::usb_keys::USB_KEYS` and those rectangles.
//!
//! Interaction (same policy as the M83 / M84 controller screens):
//! - pointer HOVER (recomputed every frame from the live pointer), D-pad FOCUS and the SELECTED physical key are three
//!   separate states. A acts on the live hover (pointer mode) or the focus (D-pad mode), never on a remembered target;
//! - selecting a key (A on a key, or pressing that key on a USB keyboard) only chooses which key the assignment region
//!   edits; values change only with the arrows, the list, Reset, or Save;
//! - physical keys are ignored while the list or the question is open (they never change the selected key there).
use super::*;
use super::super::overlaps;
use crate::usb_keys::{self as uk, Glyph, Section, Support, UsbKey, SECTIONS};

// ------------------------------------------------------------------ files
/// The design files in SD:/apps/<app>/mapping/ (the layouts are also built into boot.dol).
pub const KB_LAYOUT_4X3: &str = "SWFii_4x3_Button_mapping_USB_Keyboard_layout.json";
pub const KB_LAYOUT_16X9: &str = "SWFii_16x9_Button_mapping_USB_Keyboard_layout.json";
pub const KB_BACKGROUND_4X3: &str = "SWFii_4x3_Button_mapping_USB_Keyboard_layout.png";
pub const KB_BACKGROUND_16X9: &str = "SWFii_16x9_Button_mapping_USB_Keyboard_layout.png";
/// The 4:3 project's earlier name for the same artwork: its exported JSON (kept unchanged) still names it.
pub const KB_BACKGROUND_4X3_ALIAS: &str = "example 5.png";
pub const KB_IDS: [&str; 6] = ["keyboard_tabs_region", "keyboard_keys_region", "keyboard_assignment_region", "button_back", "button_reset", "button_save"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KbAssets {
    pub layout: &'static str,
    pub background: &'static str,
    pub canvas: (u32, u32),
}
/// Best first: on a 16:9 Wii the native 854 x 480 design, then the 4:3 design (pillarboxed); on 4:3 only the 4:3 one.
pub fn kb_asset_candidates(wide: bool) -> Vec<KbAssets> {
    let a43 = KbAssets { layout: KB_LAYOUT_4X3, background: KB_BACKGROUND_4X3, canvas: CANVAS };
    let a169 = KbAssets { layout: KB_LAYOUT_16X9, background: KB_BACKGROUND_16X9, canvas: WIDE };
    if wide { vec![a169, a43] } else { vec![a43] }
}
pub fn kb_embedded_layout(a: &KbAssets) -> &'static str {
    if a.canvas == WIDE {
        include_str!("../../assets/mapping/SWFii_16x9_Button_mapping_USB_Keyboard_layout.json")
    } else {
        include_str!("../../assets/mapping/SWFii_4x3_Button_mapping_USB_Keyboard_layout.json")
    }
}
/// The artwork a layout names is the expected one (the 4:3 JSON may still use the artwork's earlier name).
pub fn kb_background_matches(named: &str, a: &KbAssets) -> bool {
    named == a.background || (a.canvas == CANVAS && named == KB_BACKGROUND_4X3_ALIAS)
}

// ------------------------------------------------------------------ layout (the six Coordinate Editor rectangles)
#[derive(Clone, Debug, PartialEq)]
pub struct KbLayout {
    pub tabs: Rect,
    pub keys: Rect,
    pub assign: Rect,
    pub back: Rect,
    pub reset: Rect,
    pub save: Rect,
    pub canvas: (u32, u32),
    pub background_file: String,
}
/// Strict: format, schema 1, a 640 x 480 or 854 x 480 canvas filled by the artwork, exactly the six ids, rectangles
/// inside the canvas, the three keyboard regions separate from each other and from the buttons.
pub fn parse_kb_layout(text: &str) -> Result<KbLayout, String> {
    let j = parse_json(text)?;
    if j.get("format").and_then(Json::str) != Some("swfii-layout") {
        return Err("not a swfii-layout file".into());
    }
    if j.get("schema_version").and_then(Json::num) != Some(1.0) {
        return Err("unsupported schema_version (expected 1)".into());
    }
    let canvas = j.get("canvas").ok_or("canvas missing")?;
    let (cw, ch) = (canvas.get("width").and_then(Json::num), canvas.get("height").and_then(Json::num));
    let canvas = match (cw, ch) {
        (Some(w), Some(h)) if (w, h) == (CANVAS.0 as f64, CANVAS.1 as f64) => CANVAS,
        (Some(w), Some(h)) if (w, h) == (WIDE.0 as f64, WIDE.1 as f64) => WIDE,
        _ => return Err(format!("the keyboard mapping canvas must be 640 x 480 or 854 x 480, found {cw:?} x {ch:?}")),
    };
    let bg = j.get("background_image").ok_or("background_image missing")?;
    let background_file = bg.get("file_name").and_then(Json::str).ok_or("background_image.file_name missing")?.to_string();
    for (k, want) in [("x", 0.0), ("y", 0.0), ("width", canvas.0 as f64), ("height", canvas.1 as f64), ("scale", 1.0)] {
        if bg.get(k).and_then(Json::num) != Some(want) {
            return Err(format!("background_image.{k} must be {want} (the artwork fills the canvas unscaled)"));
        }
    }
    let Some(Json::Arr(elements)) = j.get("elements") else { return Err("elements missing".into()) };
    if elements.len() != KB_IDS.len() {
        return Err(format!("{} elements, expected {} (USB keyboard)", elements.len(), KB_IDS.len()));
    }
    let mut seen: Vec<&str> = Vec::new();
    for e in elements {
        let id = e.get("id").and_then(Json::str).ok_or("an element has no id")?;
        if seen.contains(&id) {
            return Err(format!("element {id} appears twice"));
        }
        if !KB_IDS.contains(&id) {
            return Err(format!("unexpected element {id}"));
        }
        seen.push(id);
    }
    let (cwf, chf) = (canvas.0 as f32, canvas.1 as f32);
    let rect = |id: &str| -> Result<Rect, String> { rect_of(super::super::element(elements, id)?, id, "rectangle", cwf, chf) };
    let l = KbLayout { tabs: rect(KB_IDS[0])?, keys: rect(KB_IDS[1])?, assign: rect(KB_IDS[2])?, back: rect(KB_IDS[3])?, reset: rect(KB_IDS[4])?, save: rect(KB_IDS[5])?, canvas, background_file };
    let all = [l.tabs, l.keys, l.assign, l.back, l.reset, l.save];
    for a in 0..all.len() {
        for b in a + 1..all.len() {
            if overlaps(all[a], all[b]) {
                return Err(format!("{} and {} overlap", KB_IDS[a], KB_IDS[b]));
            }
        }
    }
    if l.keys.w < 200.0 || l.keys.h < 80.0 || l.tabs.h < 16.0 || l.assign.h < 24.0 {
        return Err("the keyboard regions are too small for a keyboard".into());
    }
    Ok(l)
}

// ------------------------------------------------------------------ generated geometry
/// Padding inside the keys region and the gap between keys (design pixels).
pub const KB_PAD: f32 = 6.0;
pub const KB_GAP: f32 = 4.0;
/// Gap between the three tabs.
pub const KB_TAB_GAP: f32 = 8.0;
/// A key at most this many times as wide per unit as it is tall (Main / Navigation), and the Number Pad's limit.
const UNIT_ASPECT_MAX: f32 = 1.25;
const UNIT_ASPECT_PAD: f32 = 2.0;
/// The largest unit (design pixels): keys never grow beyond a comfortable size.
const UNIT_MAX: f32 = 56.0;
/// The Number Pad (half the region, four columns) may use wider keys, so the second legends fit beside the digits.
const UNIT_MAX_PAD: f32 = 72.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KbKey {
    pub code: u8,
    pub rect: Rect,
}
/// The assignment region's parts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AssignGeom {
    pub region: Rect,
    /// "Selected:" caption and the key name after it.
    pub selected: Rect,
    /// "Mapped to:" caption (right-aligned before the left arrow).
    pub mapped: Rect,
    pub left: Rect,
    pub field: Rect,
    pub right: Rect,
}
/// Everything drawn and hit-tested, made once per layout.
#[derive(Clone, Debug, PartialEq)]
pub struct KbGeom {
    pub layout: KbLayout,
    pub tabs: [Rect; 3],
    pub sections: [Vec<KbKey>; 3],
    /// (unit width, unit height) per section.
    pub unit: [(f32, f32); 3],
    /// Legend fonts per section: (single-character legends, word legends, small second legends).
    /// (single-character font, word font, small second-legend font, words use the short legends).
    pub fonts: [(u8, u8, u8, bool); 3],
    pub assign: AssignGeom,
    /// The Number Pad's explanation text area (beside the pad).
    pub pad_info: Rect,
    pub toast: Rect,
}
/// One section's keys scaled into `region`: the largest unit that fits (padding and gaps included) with a capped key
/// aspect, the block centred, every edge on a whole design pixel, `KB_GAP` between neighbours.
pub fn layout_section(region: Rect, s: Section) -> (Vec<KbKey>, (f32, f32)) {
    let (uw, uh) = uk::section_units(s);
    let mut ux = (region.w - 2.0 * KB_PAD + KB_GAP) / uw;
    let mut uy = (region.h - 2.0 * KB_PAD + KB_GAP) / uh;
    let aspect = if s == Section::Numpad { UNIT_ASPECT_PAD } else { UNIT_ASPECT_MAX };
    let cap = if s == Section::Numpad { UNIT_MAX_PAD } else { UNIT_MAX };
    ux = ux.min(uy * aspect).min(cap);
    uy = uy.min(ux * 1.1).min(UNIT_MAX);
    let ox = (region.x + (region.w - (uw * ux - KB_GAP)) / 2.0).round();
    let oy = (region.y + (region.h - (uh * uy - KB_GAP)) / 2.0).round();
    let keys = uk::section_keys(s)
        .map(|k| {
            let x0 = (ox + k.x * ux).round();
            let y0 = (oy + k.y * uy).round();
            let x1 = (ox + (k.x + k.w) * ux).round() - KB_GAP;
            let y1 = (oy + (k.y + k.h) * uy).round() - KB_GAP;
            KbKey { code: k.code, rect: Rect::new(x0, y0, x1 - x0, y1 - y0) }
        })
        .collect();
    (keys, (ux, uy))
}
/// The three tabs, side by side, filling the tabs region.
pub fn tab_rects(r: Rect) -> [Rect; 3] {
    let w = ((r.w - 2.0 * KB_TAB_GAP) / 3.0).floor();
    let x0 = (r.x + (r.w - (3.0 * w + 2.0 * KB_TAB_GAP)) / 2.0).round();
    std::array::from_fn(|i| Rect::new(x0 + i as f32 * (w + KB_TAB_GAP), r.y.round(), w, r.h.round()))
}
/// The assignment region: "Selected: <key>" on the left, "Mapped to: < value >" on the right.
pub fn assign_geom(r: Rect) -> AssignGeom {
    let side = (r.h - 14.0).clamp(20.0, 30.0).round();
    let cy = r.y + r.h / 2.0;
    let fh = (r.h - 10.0).clamp(22.0, 34.0).round();
    let fw = (r.w * 0.36).round().clamp(150.0, 230.0);
    let right = Rect::new((r.right() - 8.0 - side).round(), (cy - side / 2.0).round(), side, side);
    let field = Rect::new(right.x - 6.0 - fw, (cy - fh / 2.0).round(), fw, fh);
    let left = Rect::new(field.x - 6.0 - side, right.y, side, side);
    let mapped = Rect::new(left.x - 92.0, r.y, 84.0, r.h);
    let selected = Rect::new(r.x + 10.0, r.y, (mapped.x - 10.0 - (r.x + 10.0)).max(40.0), r.h);
    AssignGeom { region: r, selected, mapped, left, field, right }
}
/// Ink width / height of a string in a font (0 for blank).
fn ink(font: u8, s: &str) -> (f32, f32) {
    ink_bounds(font_of(font), s).map_or((0.0, 0.0), |(x0, y0, x1, y1)| ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32))
}
/// Candidates for single characters (bold 16 / 14 / 12, then the 11 px font) and for words (bold 12, 11 px, 7 px).
const CHAR_FONTS: [u8; 4] = [8, 7, 6, 0];
/// Room a legend needs inside its key (each side), in design pixels.
const LEGEND_PAD_X: f32 = 4.0;
/// The legend of a key: the full one, or (when the section uses short legends) the short one. One choice per section,
/// so neighbouring keys never mix "Page Up" with "PgDn".
pub fn key_legend(k: &UsbKey, short: bool) -> &'static str {
    if short { k.short } else { k.legend }
}
/// Word legends: bold with full names, bold with short names, then the 11 px font, then the 7 px font.
const WORD_CHOICES: [(u8, bool); 5] = [(6, false), (6, true), (0, false), (0, true), (4, true)];
fn legend_fonts(keys: &[KbKey]) -> (u8, u8, u8, bool) {
    let defs: Vec<(&UsbKey, Rect)> = keys.iter().filter_map(|k| uk::find(k.code).map(|d| (d, k.rect))).collect();
    // Number Pad keys with a second legend: the digit in the left part, the second legend beside it
    let main_w = |d: &UsbKey, r: Rect| if d.sub.is_empty() { r.w } else { (r.w * SUB_SPLIT).round() };
    let main_h = |_d: &UsbKey, r: Rect| r.h - 8.0;
    let char_font = CHAR_FONTS
        .into_iter()
        .find(|&f| defs.iter().filter(|(d, _)| d.legend.len() == 1).all(|(d, r)| {
            let (w, _) = ink(f, d.legend);
            let (_, cap) = ink(f, "H8");
            w <= main_w(d, *r) - 2.0 * LEGEND_PAD_X && cap <= main_h(d, *r) && cap <= r.h * 0.6
        }))
        .unwrap_or(0);
    let (word_font, short) = WORD_CHOICES
        .into_iter()
        .find(|&(f, short)| defs.iter().filter(|(d, _)| d.legend.len() > 1).all(|(d, r)| {
            let (w, h) = ink(f, key_legend(d, short));
            w <= r.w - 2.0 * LEGEND_PAD_X && h <= main_h(d, *r)
        }))
        .unwrap_or((4, true));
    let sub_font = [0u8, 4]
        .into_iter()
        .find(|&f| defs.iter().filter(|(d, _)| !d.sub.is_empty()).all(|(d, r)| {
            let (w, h) = ink(f, d.sub);
            w <= r.w - main_w(d, *r) - LEGEND_PAD_X && h <= r.h - 8.0
        }))
        .unwrap_or(4);
    (char_font, word_font, sub_font, short)
}
pub fn kb_geom(layout: KbLayout) -> KbGeom {
    let mut unit = [(0.0, 0.0); 3];
    let sections: [Vec<KbKey>; 3] = std::array::from_fn(|i| {
        // the Number Pad sits in the left half (its note beside it); Main and Navigation use the whole region
        let region = if SECTIONS[i] == Section::Numpad { Rect::new(layout.keys.x, layout.keys.y, (layout.keys.w * 0.5).round(), layout.keys.h) } else { layout.keys };
        let (k, u) = layout_section(region, SECTIONS[i]);
        unit[i] = u;
        k
    });
    let fonts = std::array::from_fn(|i| legend_fonts(&sections[i]));
    let pad_right = sections[2].iter().map(|k| k.rect.right()).fold(layout.keys.x, f32::max);
    let pad_info = Rect::new(pad_right + 24.0, layout.keys.y + 14.0, (layout.keys.right() - 12.0 - (pad_right + 24.0)).max(0.0), layout.keys.h - 28.0);
    let toast = Rect::new((layout.keys.x + layout.keys.w / 2.0 - 170.0).round(), (layout.keys.bottom() - 62.0).round(), 340.0, 56.0);
    KbGeom { tabs: tab_rects(layout.tabs), assign: assign_geom(layout.assign), sections, unit, fonts, pad_info, toast, layout }
}
impl KbGeom {
    pub fn keys(&self, s: Section) -> &[KbKey] {
        &self.sections[s.index()]
    }
    pub fn key_rect(&self, code: u8) -> Option<(Section, Rect)> {
        SECTIONS.iter().find_map(|s| self.keys(*s).iter().find(|k| k.code == code).map(|k| (*s, k.rect)))
    }
    /// The 640-wide list / question panels are centred on an 854 canvas.
    pub fn content_dx(&self) -> f32 {
        (self.layout.canvas.0 as f32 - CANVAS.0 as f32) / 2.0
    }
}

/// Where a legend goes: (text, font, design x, design y) for the texture's top-left, ink centred; a key with a second
/// legend (Number Pad) has its main legend in the upper part and the second one at the bottom.
pub fn legend_parts(g: &KbGeom, s: Section, k: &UsbKey, r: Rect) -> Vec<(&'static str, u8, f32, f32)> {
    let (cf, wf, sf, short) = g.fonts[s.index()];
    let mut v = Vec::new();
    if k.glyph != Glyph::None {
        return v;
    }
    let (text, font) = if k.legend.len() == 1 { (k.legend, cf) } else { (key_legend(k, short), wf) };
    let split = (r.w * SUB_SPLIT).round();
    let main = if k.sub.is_empty() { r } else { Rect::new(r.x + 2.0, r.y, split - 2.0, r.h) };
    if let Some((x0, y0, x1, y1)) = ink_bounds(font_of(font), text) {
        let (iw, ih) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
        // single characters: centre the capital height (so "a", "," and "'" sit like on a key cap); words: their ink
        let (cy0, ch) = if text.len() == 1 {
            ink_bounds(font_of(font), "H").map_or((y0 as f32, ih), |(_, a, _, b)| (a as f32, (b - a + 1) as f32))
        } else {
            (y0 as f32, ih)
        };
        v.push((text, font, (main.x + (main.w - iw) / 2.0).round() - x0 as f32, (main.y + (main.h - ch) / 2.0).round() - cy0));
    }
    if !k.sub.is_empty() {
        if let Some((x0, y0, x1, y1)) = ink_bounds(font_of(sf), k.sub) {
            let (iw, ih) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
            // left-aligned beside the digit, its capital height centred like the digit's
            let (c0, ch) = ink_bounds(font_of(sf), "H").map_or((y0 as f32, ih), |(_, a, _, b)| (a as f32, (b - a + 1) as f32));
            let _ = iw;
            v.push((k.sub, sf, (r.x + split).round() - x0 as f32, (r.y + (r.h - ch) / 2.0).round() - c0));
        }
    }
    v
}
/// Share of a Number Pad key's width for its digit (the second legend uses the rest).
const SUB_SPLIT: f32 = 0.4;
/// The arrow of an arrow key (triangle points, design pixels).
pub fn glyph_triangle(g: Glyph, r: Rect) -> Option<[(f32, f32); 3]> {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let a = (r.w.min(r.h) * 0.22).round().max(5.0);
    let b = (a * 0.9).round();
    Some(match g {
        Glyph::None => return None,
        Glyph::Up => [(cx, cy - b), (cx + a, cy + b * 0.75), (cx - a, cy + b * 0.75)],
        Glyph::Down => [(cx, cy + b), (cx - a, cy - b * 0.75), (cx + a, cy - b * 0.75)],
        Glyph::Left => [(cx - b, cy), (cx + b * 0.75, cy - a), (cx + b * 0.75, cy + a)],
        Glyph::Right => [(cx + b, cy), (cx - b * 0.75, cy + a), (cx - b * 0.75, cy - a)],
    })
}
/// The Number Pad explanation (drawn beside the pad).
pub const PAD_INFO: [&str; 3] = ["Num Lock on: the digit keys send Numpad 0-9 and the decimal point.", "Num Lock off: they send their small labels (Home, End, arrows, Page Up...).", "Number pad keys are separate from the main keyboard's number row."];

// ------------------------------------------------------------------ values
/// What a physical key sends: its normal key (Default), or a chosen input (a binding with nothing = None, disabled).
#[cfg(test)]
#[path = "mapping_m85_tests.rs"]
mod m85_tests;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KbValue {
    Default,
    Bind(Binding),
}
pub const KB_CATEGORIES: [&str; 9] = ["Default / None", "Arrows & Navigation", "Letters", "Numbers", "Number Pad", "Function Keys", "Action Keys & Punctuation", "Modifiers", "Mouse"];
/// Every input a USB key can be mapped to, by category: only keys keyboard::descriptor can send and Flash has a key
/// code for (no Windows / Menu / Print Screen / lock keys as targets), and the two mouse buttons.
pub fn kb_category_items(cat: usize) -> Vec<KbValue> {
    let keys = |codes: &[u8]| codes.iter().copied().filter(|c| crate::keyboard::descriptor(*c, 0, 0).is_some()).map(|c| KbValue::Bind(Binding::key(c))).collect::<Vec<_>>();
    match cat {
        0 => vec![KbValue::Default, KbValue::Bind(NONE)],
        1 => keys(&[82, 81, 80, 79, 75, 78, 74, 77, 73, 76]),
        2 => keys(&(4..=29).collect::<Vec<u8>>()),
        3 => keys(&[39, 30, 31, 32, 33, 34, 35, 36, 37, 38]),
        4 => keys(&[98, 89, 90, 91, 92, 93, 94, 95, 96, 97, 99, 84, 85, 86, 87, 88]),
        5 => keys(&(58..=69).collect::<Vec<u8>>()),
        6 => keys(&[44, 40, 43, 41, 42, 57, 45, 46, 47, 48, 49, 51, 52, 53, 54, 55, 56]),
        7 => keys(&[225, 229, 224, 228, 226, 230]),
        8 => vec![KbValue::Bind(MOUSE_LEFT), KbValue::Bind(MOUSE_RIGHT)],
        _ => Vec::new(),
    }
}
pub fn kb_category_of(v: KbValue) -> Option<usize> {
    (0..KB_CATEGORIES.len()).find(|c| kb_category_items(*c).contains(&v))
}
/// The assignment arrows' short cycle: the most common Flash game inputs.
pub fn kb_quick() -> Vec<KbValue> {
    let mut v = vec![KbValue::Default, KbValue::Bind(NONE)];
    v.extend([82u8, 81, 80, 79, 26, 4, 22, 7, 44, 40, 29, 27, 6, 225, 224].into_iter().map(|c| KbValue::Bind(Binding::key(c))));
    v.extend([KbValue::Bind(MOUSE_LEFT), KbValue::Bind(MOUSE_RIGHT)]);
    v
}
/// Display name of a value for a key (full, short). Default names what the key does by itself.
pub fn kb_value_names(code: u8, v: KbValue) -> (String, String) {
    match v {
        KbValue::Default => match uk::find(code) {
            Some(k) if k.support == Support::NoFlashKey => ("Default (no game key)".into(), "Default".into()),
            Some(k) => (format!("Default ({})", default_short(k)), "Default".into()),
            None => ("Default".into(), "Default".into()),
        },
        KbValue::Bind(b) if b == NONE => ("None (disabled)".into(), "None".into()),
        KbValue::Bind(b) => {
            let mut parts: Vec<(String, String)> = b.keys.iter().filter(|k| **k != 0).map(|k| kb_target_names(*k)).collect();
            if b.mouse & 1 != 0 {
                parts.push(("Left Mouse Button".into(), "Left Click".into()));
            }
            if b.mouse & 2 != 0 {
                parts.push(("Right Mouse Button".into(), "Right Click".into()));
            }
            match parts.len() {
                0 => ("None (disabled)".into(), "None".into()),
                1 => parts.pop().unwrap(),
                // a chord (only from an edited profile file): "Shift+Z"
                _ => {
                    let s = parts.iter().map(|p| p.1.clone()).collect::<Vec<_>>().join("+");
                    (s.clone(), s)
                }
            }
        }
    }
}
/// Mission 85: names of a key sent by a USB key (full, short). The keyboard screen says "Up Arrow" (the Wii Remote
/// screens keep their M81 "Up") and names the number pad keys; everything else as on the other screens.
pub fn kb_target_names(code: u8) -> (String, String) {
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    match code {
        79 => s("Right Arrow", "Right"),
        80 => s("Left Arrow", "Left"),
        81 => s("Down Arrow", "Down"),
        82 => s("Up Arrow", "Up"),
        74 => s("Home", "Home"),
        84..=99 => {
            let n = uk::find(code).map_or("Numpad", |k| k.name);
            (n.to_string(), n.replace("Numpad ", "Num "))
        }
        _ => {
            let n = key_names(code);
            (n.0, n.1)
        }
    }
}
fn default_short(k: &UsbKey) -> String {
    // what the key sends by itself: its own name (lock and modifier keys by their full name)
    match k.code {
        57 | 71 | 72 | 83 | 224..=231 => k.name.to_string(),
        _ => kb_target_names(k.code).0,
    }
}

// ------------------------------------------------------------------ editor
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KbFocus {
    Tab(usize),
    Key(u8),
    Field,
    Back,
    Reset,
    Save,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KbHit {
    None,
    Tab(usize),
    Key(u8),
    ArrowLeft,
    ArrowRight,
    Field,
    Back,
    Reset,
    Save,
    Category(usize),
    Item(usize),
    ListUp,
    ListDown,
    Choice(usize),
}
#[derive(Clone, Debug, PartialEq)]
pub struct KbList {
    pub cat: usize,
    pub item: usize,
    pub top: usize,
    pub in_items: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub enum KbModal {
    None,
    List(KbList),
    /// Back with unsaved changes: 0 Save, 1 Discard, 2 Continue Editing.
    Unsaved(usize),
}
pub fn kb_category_rect(i: usize) -> Rect {
    Rect::new(LIST_PANEL.x + 14.0, LIST_PANEL.y + 74.0 + i as f32 * 34.0, 200.0, 30.0)
}

pub struct KbEditor {
    pub geom: KbGeom,
    /// The working copy (only `usb_map` is edited), what was in effect when the screen opened, and the defaults.
    pub edit: Profile,
    pub baseline: Profile,
    pub defaults: Profile,
    pub section: Section,
    /// The physical key the assignment region edits (None: nothing chosen yet).
    pub selected: Option<u8>,
    /// D-pad focus (shown only in directional mode) and the pointer's live hover target.
    pub focus: KbFocus,
    pub hover: KbHit,
    pub modal: KbModal,
    pub note: Option<String>,
    pub note_ttl: u32,
    pub color: HighlightColor,
    pub title: String,
    pub pointer: Option<(f32, f32)>,
    pub nav: Nav,
    anchor: Option<(f32, f32)>,
    a_latch: bool,
    /// A USB keyboard is connected now (shown in the instruction; nothing requires it).
    pub connected: bool,
    quick: Vec<KbValue>,
    repeat: u32,
    dirty: bool,
}

impl KbEditor {
    pub fn new(layout: KbLayout, current: Profile, defaults: Profile, color: HighlightColor, title: &str) -> Self {
        Self { geom: kb_geom(layout), baseline: current.clone(), edit: current, defaults, section: Section::Main, selected: None, focus: KbFocus::Tab(0), hover: KbHit::None, modal: KbModal::None, note: None, note_ttl: 0, color, title: title.to_string(), pointer: None, nav: Nav::Directional, anchor: None, a_latch: false, connected: false, quick: kb_quick(), repeat: 0, dirty: true }
    }
    pub fn changed(&self) -> bool {
        self.edit != self.baseline
    }
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
    pub fn set_note(&mut self, n: impl Into<String>) {
        self.note = Some(n.into());
        self.note_ttl = NOTE_FRAMES;
        self.dirty = true;
    }
    pub fn set_error(&mut self, n: impl Into<String>) {
        self.set_note(n);
        self.note_ttl = ERROR_FRAMES;
    }
    pub fn set_connected(&mut self, c: bool) {
        if c != self.connected {
            self.connected = c;
            self.dirty = true;
        }
    }
    /// What a physical key sends in the working copy.
    pub fn value(&self, code: u8) -> KbValue {
        self.edit.usb_override(code).map_or(KbValue::Default, KbValue::Bind)
    }
    pub fn set_value(&mut self, code: u8, v: KbValue) {
        self.edit.set_usb_override(code, match v {
            KbValue::Default => None,
            KbValue::Bind(b) => Some(b),
        });
        self.note = None;
        self.dirty = true;
    }
    /// Customised in the working copy (shown with a marker on the key).
    pub fn customized(&self, code: u8) -> Option<KbValue> {
        self.edit.usb_override(code).map(KbValue::Bind)
    }
    pub fn switch_section(&mut self, s: Section) {
        if self.section != s {
            self.section = s;
            self.note = None;
            self.dirty = true;
        }
    }
    /// Choose the key the assignment region edits (pointer / D-pad A, or the physical key). Never changes a value.
    pub fn select(&mut self, code: u8) {
        let Some(k) = uk::find(code) else { return };
        self.switch_section(k.section);
        self.selected = Some(code);
        if self.nav == Nav::Directional {
            self.focus = KbFocus::Key(code);
        }
        self.note = None;
        self.dirty = true;
    }
    /// Mission 85: a key went down on the USB keyboard (one call per press transition; the caller filters repeats).
    /// Selects it (switching to its tab) unless a list or question is open (then it is ignored). Keys not on this
    /// keyboard only show a note.
    pub fn physical_key(&mut self, code: u8) {
        if self.modal != KbModal::None {
            return;
        }
        if uk::find(code).is_some() {
            self.select(code);
        } else {
            self.set_note(format!("That key (USB code {code}) is not on this screen. It keeps its normal behavior."));
        }
    }
    pub fn cycle(&mut self, step: i32) {
        let Some(code) = self.selected else { return };
        let cur = self.value(code);
        let n = self.quick.len() as i32;
        let next = match self.quick.iter().position(|q| *q == cur) {
            Some(i) => (i as i32 + step).rem_euclid(n),
            None if step > 0 => 0,
            None => n - 1,
        };
        let v = self.quick[next as usize];
        // the key's own input is its default (one entry, never two)
        let v = if v == KbValue::Bind(Binding::key(code)) { KbValue::Default } else { v };
        self.set_value(code, v);
    }
    /// Reset: every key of all three sections back to its normal behaviour (the defaults' overrides, normally none),
    /// in the working copy only.
    pub fn reset(&mut self) {
        self.edit.usb_map = self.defaults.usb_map.clone();
        self.set_note("Default keyboard behavior restored for every key. Choose Save to keep it.");
    }
    pub fn open_list(&mut self) {
        let Some(code) = self.selected else { return };
        let cur = self.value(code);
        let (cat, item) = match kb_category_of(cur) {
            Some(c) => (c, kb_category_items(c).iter().position(|v| *v == cur).unwrap_or(0)),
            None => (0, 0),
        };
        let mut m = KbList { cat, item, top: 0, in_items: true };
        kb_keep_visible(&mut m);
        self.modal = KbModal::List(m);
        self.note = None;
        self.dirty = true;
    }
    pub fn back(&mut self) -> MapAction {
        if self.changed() {
            self.modal = KbModal::Unsaved(2);
            self.dirty = true;
            MapAction::Redraw
        } else {
            MapAction::Exit
        }
    }
    fn activate(&mut self, f: KbHit) -> MapAction {
        match f {
            KbHit::Tab(i) => self.switch_section(SECTIONS[i]),
            KbHit::Key(c) => self.select(c),
            KbHit::Field => self.open_list(),
            KbHit::ArrowLeft => self.cycle(-1),
            KbHit::ArrowRight => self.cycle(1),
            KbHit::Back => return self.back(),
            KbHit::Reset => self.reset(),
            KbHit::Save => return MapAction::Save(self.edit.clone()),
            _ => return MapAction::None,
        }
        self.dirty = true;
        MapAction::Redraw
    }

    // -------------------------------------------------------------- hit test
    pub fn hit_at(&self, p: Option<(f32, f32)>) -> KbHit {
        p.map_or(KbHit::None, |(x, y)| self.hit(x, y))
    }
    pub fn hit(&self, x: f32, y: f32) -> KbHit {
        match &self.modal {
            KbModal::List(m) => {
                let (x, y) = (x - self.geom.content_dx(), y);
                for c in 0..KB_CATEGORIES.len() {
                    if kb_category_rect(c).contains(x, y) {
                        return KbHit::Category(c);
                    }
                }
                let n = kb_category_items(m.cat).len();
                for k in 0..LIST_ROWS.min(n.saturating_sub(m.top)) {
                    if list_item_rect(k).contains(x, y) {
                        return KbHit::Item(m.top + k);
                    }
                }
                if list_up_rect().contains(x, y) {
                    return KbHit::ListUp;
                }
                if list_down_rect().contains(x, y) {
                    return KbHit::ListDown;
                }
                KbHit::None
            }
            KbModal::Unsaved(_) => {
                let x = x - self.geom.content_dx();
                (0..3).find(|i| unsaved_rect(*i).contains(x, y)).map_or(KbHit::None, KbHit::Choice)
            }
            KbModal::None => {
                let g = &self.geom;
                if let Some(i) = g.tabs.iter().position(|t| t.contains(x, y)) {
                    return KbHit::Tab(i);
                }
                if let Some(k) = g.keys(self.section).iter().find(|k| k.rect.contains(x, y)) {
                    return KbHit::Key(k.code);
                }
                if self.selected.is_some() {
                    let a = &g.assign;
                    if a.left.inset(-3.0, -3.0).contains(x, y) {
                        return KbHit::ArrowLeft;
                    }
                    if a.right.inset(-3.0, -3.0).contains(x, y) {
                        return KbHit::ArrowRight;
                    }
                    if a.field.contains(x, y) {
                        return KbHit::Field;
                    }
                }
                let l = &g.layout;
                if l.back.contains(x, y) {
                    KbHit::Back
                } else if l.reset.contains(x, y) {
                    KbHit::Reset
                } else if l.save.contains(x, y) {
                    KbHit::Save
                } else {
                    KbHit::None
                }
            }
        }
    }
    /// The main-screen highlight: the live hover (pointer mode) or the D-pad focus (directional mode).
    pub fn highlight(&self) -> KbHit {
        if self.modal != KbModal::None {
            return KbHit::None;
        }
        match self.nav {
            Nav::Pointer => self.hover,
            Nav::Directional => match self.focus {
                KbFocus::Tab(i) => KbHit::Tab(i),
                KbFocus::Key(c) => KbHit::Key(c),
                KbFocus::Field => KbHit::Field,
                KbFocus::Back => KbHit::Back,
                KbFocus::Reset => KbHit::Reset,
                KbFocus::Save => KbHit::Save,
            },
        }
    }

    // -------------------------------------------------------------- one frame
    pub fn update(&mut self, inp: &MapInput) -> MapAction {
        if self.note.is_some() {
            self.note_ttl = self.note_ttl.saturating_sub(1);
            if self.note_ttl == 0 {
                self.note = None;
                self.dirty = true;
            }
        }
        if inp.pointer != self.pointer {
            self.pointer = inp.pointer;
            self.dirty = true;
        }
        let dirs = bit::UP | bit::DOWN | bit::LEFT | bit::RIGHT;
        if self.nav == Nav::Directional {
            match (inp.pointer, self.anchor) {
                (None, _) => self.anchor = None,
                (Some(p), None) => self.anchor = Some(p),
                (Some(p), Some(a)) => {
                    if (p.0 - a.0).hypot(p.1 - a.1) > POINTER_SWITCH_PX {
                        self.nav = Nav::Pointer;
                        self.anchor = None;
                        self.dirty = true;
                    }
                }
            }
        }
        let hit = if self.nav == Nav::Pointer { self.hit_at(inp.pointer) } else { KbHit::None };
        if hit != self.hover {
            self.hover = hit;
            self.dirty = true;
        }
        let mut inp = *inp;
        if self.a_latch {
            if (inp.down | inp.held) & bit::A == 0 {
                self.a_latch = false;
            } else {
                inp.down &= !bit::A;
            }
        }
        if inp.down & dirs != 0 {
            self.anchor = inp.pointer;
            if self.nav == Nav::Pointer {
                // the first D-pad press only switches and reveals the focus (from the control under the pointer)
                self.nav = Nav::Directional;
                if let Some(f) = self.focus_of(self.hover) {
                    self.focus = f;
                } else if let KbFocus::Key(c) = self.focus {
                    if !self.geom.keys(self.section).iter().any(|k| k.code == c) {
                        self.focus = KbFocus::Tab(self.section.index());
                    }
                }
                if let (KbModal::List(mut m), KbHit::Item(k)) = (self.modal.clone(), self.hover) {
                    m.in_items = true;
                    m.item = k;
                    kb_keep_visible(&mut m);
                    self.modal = KbModal::List(m);
                }
                if let (KbModal::Unsaved(_), KbHit::Choice(i)) = (self.modal.clone(), self.hover) {
                    self.modal = KbModal::Unsaved(i);
                }
                self.hover = KbHit::None;
                self.repeat = 0;
                self.dirty = true;
                return MapAction::Redraw;
            }
        }
        let before = std::mem::discriminant(&self.modal);
        let act = match self.modal.clone() {
            KbModal::List(m) => self.update_list(m, &inp, hit),
            KbModal::Unsaved(sel) => self.update_unsaved(sel, &inp, hit),
            KbModal::None => self.update_main(&inp, hit),
        };
        if std::mem::discriminant(&self.modal) != before {
            self.a_latch = true;
            self.hover = KbHit::None;
            self.dirty = true;
        }
        act
    }
    fn focus_of(&self, h: KbHit) -> Option<KbFocus> {
        Some(match h {
            KbHit::Tab(i) => KbFocus::Tab(i),
            KbHit::Key(c) => KbFocus::Key(c),
            KbHit::Field | KbHit::ArrowLeft | KbHit::ArrowRight => KbFocus::Field,
            KbHit::Back => KbFocus::Back,
            KbHit::Reset => KbFocus::Reset,
            KbHit::Save => KbFocus::Save,
            _ => return None,
        })
    }
    fn step_repeat(&mut self, down: u32, held: u32, mask: u32) -> u32 {
        if down & mask != 0 {
            self.repeat = 0;
            down & mask
        } else if held & mask != 0 {
            self.repeat += 1;
            if self.repeat > 18 && self.repeat % 4 == 0 { held & mask } else { 0 }
        } else {
            self.repeat = 0;
            0
        }
    }
    fn update_main(&mut self, inp: &MapInput, hit: KbHit) -> MapAction {
        if inp.down & (bit::B | bit::HOME) != 0 {
            return self.back();
        }
        if inp.down & bit::A != 0 {
            let target = match self.nav {
                Nav::Pointer => hit,
                Nav::Directional => match self.focus {
                    KbFocus::Tab(i) => KbHit::Tab(i),
                    KbFocus::Key(c) => KbHit::Key(c),
                    KbFocus::Field => KbHit::Field,
                    KbFocus::Back => KbHit::Back,
                    KbFocus::Reset => KbHit::Reset,
                    KbFocus::Save => KbHit::Save,
                },
            };
            return self.activate(target);
        }
        let mv = self.step_repeat(inp.down, inp.held, bit::UP | bit::DOWN | bit::LEFT | bit::RIGHT);
        if mv == 0 {
            return MapAction::None;
        }
        let dy = if mv & bit::UP != 0 { -1 } else if mv & bit::DOWN != 0 { 1 } else { 0 };
        let dx = if mv & bit::LEFT != 0 { -1 } else if mv & bit::RIGHT != 0 { 1 } else { 0 };
        if self.focus == KbFocus::Field && dy == 0 {
            if self.selected.is_some() {
                self.cycle(dx);
                return MapAction::Redraw;
            }
            return MapAction::None;
        }
        let next = self.move_focus(self.focus, dx, dy);
        if next != self.focus {
            self.focus = next;
            self.note = None;
            self.dirty = true;
            return MapAction::Redraw;
        }
        MapAction::None
    }
    fn center(r: Rect) -> (f32, f32) {
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }
    /// The key nearest to a point among the section's top or bottom row.
    fn nearest_in_row(&self, x: f32, top: bool) -> Option<u8> {
        let keys = self.geom.keys(self.section);
        let edge = if top { keys.iter().map(|k| k.rect.y).fold(f32::MAX, f32::min) } else { keys.iter().map(|k| k.rect.bottom()).fold(f32::MIN, f32::max) };
        keys.iter()
            .filter(|k| if top { k.rect.y <= edge + 1.0 } else { k.rect.bottom() >= edge - 1.0 })
            .min_by(|a, b| (Self::center(a.rect).0 - x).abs().total_cmp(&(Self::center(b.rect).0 - x).abs()))
            .map(|k| k.code)
    }
    fn nearest_bottom(&self, x: f32) -> KbFocus {
        let l = &self.geom.layout;
        [(KbFocus::Back, l.back), (KbFocus::Reset, l.reset), (KbFocus::Save, l.save)]
            .into_iter()
            .min_by(|a, b| (Self::center(a.1).0 - x).abs().total_cmp(&(Self::center(b.1).0 - x).abs()))
            .unwrap()
            .0
    }
    /// Spatial D-pad navigation between keys of any shape: the nearest key whose centre lies beyond this key's edge
    /// in that direction (horizontal moves stay in the rows the key spans; vertical moves prefer the nearer row).
    pub fn key_neighbor(&self, from: u8, dx: i32, dy: i32) -> Option<u8> {
        let keys = self.geom.keys(self.section);
        let a = keys.iter().find(|k| k.code == from)?.rect;
        let (ax, ay) = Self::center(a);
        keys.iter()
            .filter(|k| k.code != from)
            .filter_map(|k| {
                let b = k.rect;
                let (bx, by) = Self::center(b);
                let score = if dx != 0 {
                    let beyond = if dx > 0 { bx > a.right() } else { bx < a.x };
                    if !beyond || !(b.y < a.bottom() && a.y < b.bottom()) {
                        return None;
                    }
                    (bx - ax).abs() + 3.0 * (by - ay).abs()
                } else {
                    let beyond = if dy > 0 { by > a.bottom() } else { by < a.y };
                    if !beyond {
                        return None;
                    }
                    2.0 * (by - ay).abs() + 1.5 * (bx - ax).abs()
                };
                Some((score, k.code))
            })
            .min_by(|p, q| p.0.total_cmp(&q.0))
            .map(|p| p.1)
    }
    pub fn move_focus(&self, f: KbFocus, dx: i32, dy: i32) -> KbFocus {
        let g = &self.geom;
        let cur_tab = self.section.index();
        match f {
            KbFocus::Tab(i) => {
                if dx != 0 {
                    return KbFocus::Tab((i as i32 + dx).clamp(0, 2) as usize);
                }
                if dy > 0 {
                    // the tab row belongs to the shown section: go down into its keys
                    return self.nearest_in_row(Self::center(g.tabs[cur_tab]).0, true).map_or(f, KbFocus::Key);
                }
                f
            }
            KbFocus::Key(c) => {
                if !g.keys(self.section).iter().any(|k| k.code == c) {
                    return KbFocus::Tab(cur_tab);
                }
                if let Some(n) = self.key_neighbor(c, dx, dy) {
                    return KbFocus::Key(n);
                }
                let x = g.keys(self.section).iter().find(|k| k.code == c).map_or(0.0, |k| Self::center(k.rect).0);
                match dy {
                    -1 => KbFocus::Tab(cur_tab),
                    1 if self.selected.is_some() => KbFocus::Field,
                    1 => self.nearest_bottom(x),
                    _ => f,
                }
            }
            KbFocus::Field => match dy {
                -1 => match self.selected.filter(|c| g.keys(self.section).iter().any(|k| k.code == *c)) {
                    Some(c) => KbFocus::Key(c),
                    None => self.nearest_in_row(Self::center(g.assign.field).0, false).map_or(KbFocus::Tab(cur_tab), KbFocus::Key),
                },
                1 => self.nearest_bottom(Self::center(g.assign.field).0),
                _ => f,
            },
            KbFocus::Back | KbFocus::Reset | KbFocus::Save => {
                let order = [KbFocus::Back, KbFocus::Reset, KbFocus::Save];
                let i = order.iter().position(|o| *o == f).unwrap_or(2) as i32;
                if dx != 0 {
                    return order[(i + dx).clamp(0, 2) as usize];
                }
                if dy < 0 {
                    if self.selected.is_some() {
                        return KbFocus::Field;
                    }
                    let l = &g.layout;
                    let x = Self::center([l.back, l.reset, l.save][i as usize]).0;
                    return self.nearest_in_row(x, false).map_or(KbFocus::Tab(cur_tab), KbFocus::Key);
                }
                f
            }
        }
    }
    fn update_list(&mut self, mut m: KbList, inp: &MapInput, hit: KbHit) -> MapAction {
        if inp.down & (bit::B | bit::HOME) != 0 {
            self.modal = KbModal::None;
            self.dirty = true;
            return MapAction::Redraw;
        }
        let items = kb_category_items(m.cat);
        let choose = |s: &mut Self, v: KbValue| {
            s.modal = KbModal::None;
            if let Some(code) = s.selected {
                let v = if v == KbValue::Bind(Binding::key(code)) { KbValue::Default } else { v };
                s.set_value(code, v);
            }
            s.focus = KbFocus::Field;
            MapAction::Redraw
        };
        if inp.down & bit::A != 0 {
            match (self.nav, hit) {
                (Nav::Pointer, KbHit::Category(c)) => {
                    m.cat = c;
                    m.item = 0;
                    m.top = 0;
                    m.in_items = true;
                }
                (Nav::Pointer, KbHit::Item(k)) => return choose(self, items[k.min(items.len() - 1)]),
                (Nav::Pointer, KbHit::ListUp) => m.top = m.top.saturating_sub(LIST_ROWS),
                (Nav::Pointer, KbHit::ListDown) => m.top = (m.top + LIST_ROWS).min(items.len().saturating_sub(LIST_ROWS)),
                (Nav::Pointer, _) => return MapAction::None,
                (Nav::Directional, _) if m.in_items => return choose(self, items[m.item.min(items.len() - 1)]),
                (Nav::Directional, _) => {
                    m.in_items = true;
                    m.item = 0;
                    m.top = 0;
                }
            }
            if !matches!(hit, KbHit::ListUp | KbHit::ListDown) || self.nav == Nav::Directional {
                kb_keep_visible(&mut m);
            }
            self.modal = KbModal::List(m);
            self.dirty = true;
            return MapAction::Redraw;
        }
        let mv = self.step_repeat(inp.down, inp.held, bit::UP | bit::DOWN | bit::LEFT | bit::RIGHT);
        if mv == 0 {
            return MapAction::None;
        }
        if mv & bit::RIGHT != 0 && !m.in_items {
            m.in_items = true;
        } else if mv & bit::LEFT != 0 && m.in_items {
            m.in_items = false;
        } else if mv & (bit::UP | bit::DOWN) != 0 {
            let d = if mv & bit::UP != 0 { -1 } else { 1 };
            if m.in_items {
                m.item = (m.item as i32 + d).rem_euclid(items.len().max(1) as i32) as usize;
            } else {
                m.cat = (m.cat as i32 + d).rem_euclid(KB_CATEGORIES.len() as i32) as usize;
                m.item = 0;
                m.top = 0;
            }
        }
        kb_keep_visible(&mut m);
        self.modal = KbModal::List(m);
        self.dirty = true;
        MapAction::Redraw
    }
    fn update_unsaved(&mut self, mut sel: usize, inp: &MapInput, hit: KbHit) -> MapAction {
        if inp.down & (bit::B | bit::HOME) != 0 {
            self.modal = KbModal::None;
            self.dirty = true;
            return MapAction::Redraw;
        }
        if inp.down & bit::A != 0 {
            let choice = match (self.nav, hit) {
                (Nav::Pointer, KbHit::Choice(i)) => i,
                (Nav::Pointer, _) => return MapAction::None,
                (Nav::Directional, _) => sel,
            };
            self.modal = KbModal::None;
            self.dirty = true;
            return match choice {
                0 => MapAction::Save(self.edit.clone()),
                1 => {
                    self.edit = self.baseline.clone();
                    MapAction::Exit
                }
                _ => MapAction::Redraw,
            };
        }
        let mv = self.step_repeat(inp.down, inp.held, bit::LEFT | bit::RIGHT | bit::UP | bit::DOWN);
        if mv == 0 {
            return MapAction::None;
        }
        let d = if mv & (bit::LEFT | bit::UP) != 0 { -1 } else { 1 };
        sel = (sel as i32 + d).rem_euclid(3) as usize;
        self.modal = KbModal::Unsaved(sel);
        self.dirty = true;
        MapAction::Redraw
    }
}
fn kb_keep_visible(m: &mut KbList) {
    let n = kb_category_items(m.cat).len();
    m.item = m.item.min(n.saturating_sub(1));
    if m.item < m.top {
        m.top = m.item;
    }
    if m.item >= m.top + LIST_ROWS {
        m.top = m.item + 1 - LIST_ROWS;
    }
    m.top = m.top.min(n.saturating_sub(LIST_ROWS));
}

// ------------------------------------------------------------------ the key sheet (CPU raster, once per section)
/// One section's keys (caps, legends, arrows, the Number Pad note) rasterised ONCE into one texture. On a 16:9 Wii it
/// is made at EFB resolution (x scale 640 / 854) and drawn 1:1 on whole EFB pixels, so key edges and legends are
/// never resampled by the GPU; otherwise at design resolution (1:1 on 4:3).
pub struct Sheet {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
    /// Design position of the sheet's top-left pixel, and sheet pixels per design pixel horizontally.
    pub x: f32,
    pub y: f32,
    pub sx: f32,
}
/// Key-cap colours (straight RGBA): drop shadow, outline, face gradient, top highlight, legend; the "no game key"
/// face and legend are greyer.
pub const CAP_SHADOW: [u8; 4] = [0, 0, 0, 70];
pub const CAP_OUTLINE: [u8; 4] = [98, 103, 116, 255];
pub const CAP_TOP: [u8; 4] = [253, 253, 254, 255];
pub const CAP_BOTTOM: [u8; 4] = [204, 208, 216, 255];
pub const CAP_NOKEY_TOP: [u8; 4] = [226, 228, 232, 255];
pub const CAP_NOKEY_BOTTOM: [u8; 4] = [188, 191, 199, 255];
pub const CAP_LEGEND: [u8; 3] = [26, 27, 32];
pub const CAP_NOKEY_LEGEND: [u8; 3] = [104, 108, 120];
pub const CAP_RADIUS: f32 = 4.5;

/// Signed distance from a rounded rectangle (design units; < 0 inside).
fn rrect_sd(x: f32, y: f32, r: Rect, rad: f32) -> f32 {
    let rad = rad.min(r.w / 2.0).min(r.h / 2.0);
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let qx = (x - cx).abs() - (r.w / 2.0 - rad);
    let qy = (y - cy).abs() - (r.h / 2.0 - rad);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - rad
}
fn tri_inside(x: f32, y: f32, t: &[(f32, f32); 3]) -> bool {
    let s = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
    let (d1, d2, d3) = (s(t[0], t[1]), s(t[1], t[2]), s(t[2], t[0]));
    !((d1 < 0.0 || d2 < 0.0 || d3 < 0.0) && (d1 > 0.0 || d2 > 0.0 || d3 > 0.0))
}
impl Sheet {
    /// A transparent sheet covering `r`; `efb` = (EFB x scale, view x offset) for the 16:9 Wii path.
    pub fn new(r: Rect, efb: Option<(f32, f32)>) -> Self {
        let (sx, x) = match efb {
            Some((psx, ox)) => (psx, ((ox + r.x) * psx).floor() / psx - ox),
            None => (1.0, r.x.floor()),
        };
        let y = r.y.floor();
        let w = (((r.right() - x) * sx).ceil() as u32 + 2).next_multiple_of(4);
        let h = ((r.bottom() - y).ceil() as u32 + 2).next_multiple_of(4);
        Self { w, h, px: vec![0; (w * h * 4) as usize], x, y, sx }
    }
    /// Design coordinates of a sub-sample of sheet pixel (j, i).
    fn at(&self, j: u32, i: u32, sj: f32, si: f32) -> (f32, f32) {
        (self.x + (j as f32 + sj) / self.sx, self.y + i as f32 + si)
    }
    /// Sheet pixel range covering a design rectangle (grown by one pixel).
    fn span(&self, r: Rect) -> (u32, u32, u32, u32) {
        let j0 = (((r.x - self.x) * self.sx).floor() - 1.0).max(0.0) as u32;
        let j1 = ((((r.right() - self.x) * self.sx).ceil() + 1.0).max(0.0) as u32).min(self.w);
        let i0 = ((r.y - self.y).floor() - 1.0).max(0.0) as u32;
        let i1 = (((r.bottom() - self.y).ceil() + 1.0).max(0.0) as u32).min(self.h);
        (j0, j1, i0, i1)
    }
    fn over(&mut self, j: u32, i: u32, c: [f32; 4]) {
        let o = ((i * self.w + j) * 4) as usize;
        let a = c[3];
        for k in 0..4 {
            let d = self.px[o + k] as f32;
            self.px[o + k] = (c[k] * 255.0 + d * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
        }
    }
    /// A filled rounded rectangle with a vertical gradient (straight colours), anti-aliased (4 x 4 samples on edges).
    pub fn rrect(&mut self, r: Rect, rad: f32, top: [u8; 4], bottom: [u8; 4]) {
        let (j0, j1, i0, i1) = self.span(r);
        for i in i0..i1 {
            for j in j0..j1 {
                let (cx, cy) = self.at(j, i, 0.5, 0.5);
                let d = rrect_sd(cx, cy, r, rad);
                let cov = if d >= 1.0 {
                    continue;
                } else if d <= -1.0 {
                    1.0
                } else {
                    let mut n = 0;
                    for a in 0..4 {
                        for b in 0..4 {
                            let (x, y) = self.at(j, i, (a as f32 + 0.5) / 4.0, (b as f32 + 0.5) / 4.0);
                            if rrect_sd(x, y, r, rad) < 0.0 {
                                n += 1;
                            }
                        }
                    }
                    n as f32 / 16.0
                };
                if cov <= 0.0 {
                    continue;
                }
                let t = ((cy - r.y) / r.h.max(1.0)).clamp(0.0, 1.0);
                let col: [f32; 4] = std::array::from_fn(|k| (top[k] as f32 + (bottom[k] as f32 - top[k] as f32) * t) / 255.0);
                let a = col[3] * cov;
                self.over(j, i, [col[0] * a, col[1] * a, col[2] * a, a]);
            }
        }
    }
    pub fn triangle(&mut self, t: [(f32, f32); 3], col: [u8; 3]) {
        let bx = t.iter().map(|p| p.0).fold(f32::MAX, f32::min);
        let by = t.iter().map(|p| p.1).fold(f32::MAX, f32::min);
        let ex = t.iter().map(|p| p.0).fold(f32::MIN, f32::max);
        let ey = t.iter().map(|p| p.1).fold(f32::MIN, f32::max);
        let (j0, j1, i0, i1) = self.span(Rect::new(bx, by, ex - bx, ey - by));
        for i in i0..i1 {
            for j in j0..j1 {
                let mut n = 0;
                for a in 0..4 {
                    for b in 0..4 {
                        let (x, y) = self.at(j, i, (a as f32 + 0.5) / 4.0, (b as f32 + 0.5) / 4.0);
                        n += tri_inside(x, y, &t) as u32;
                    }
                }
                if n > 0 {
                    let a = n as f32 / 16.0;
                    self.over(j, i, [col[0] as f32 / 255.0 * a, col[1] as f32 / 255.0 * a, col[2] as f32 / 255.0 * a, a]);
                }
            }
        }
    }
    /// A text label (font raster) with its top-left at design (x, y). 16:9 Wii: resampled to EFB columns with the
    /// M84 hinted coverage-sum squeeze and placed on whole sheet columns.
    pub fn text(&mut self, s: &str, font: u8, x: f32, y: f32, col: [u8; 3]) {
        if s.is_empty() {
            return;
        }
        let (img, w, h) = font_of(font).rasterize(s);
        let (img, w, j0) = if (self.sx - 1.0).abs() > 1e-4 {
            let (sq, sw, phase) = squeeze_hinted(&img, w, h, self.sx);
            (sq, sw, ((x - phase - self.x) * self.sx).round() as i32)
        } else {
            (img, w, (x - self.x).round() as i32)
        };
        let i0 = (y - self.y).round() as i32;
        for yy in 0..h as i32 {
            for xx in 0..w as i32 {
                let a = img[((yy as u32 * w + xx as u32) * 4 + 3) as usize] as f32 / 255.0;
                let (j, i) = (j0 + xx, i0 + yy);
                if a <= 0.0 || j < 0 || i < 0 || j >= self.w as i32 || i >= self.h as i32 {
                    continue;
                }
                self.over(j as u32, i as u32, [col[0] as f32 / 255.0 * a, col[1] as f32 / 255.0 * a, col[2] as f32 / 255.0 * a, a]);
            }
        }
    }
}
/// One key cap (shadow, outline, silver face, top highlight). Shared by the sheet and the tests.
pub fn draw_cap(sh: &mut Sheet, r: Rect, nokey: bool) {
    sh.rrect(Rect::new(r.x, r.y + 1.5, r.w, r.h), CAP_RADIUS + 0.5, CAP_SHADOW, CAP_SHADOW);
    sh.rrect(r, CAP_RADIUS, CAP_OUTLINE, CAP_OUTLINE);
    let (t, b) = if nokey { (CAP_NOKEY_TOP, CAP_NOKEY_BOTTOM) } else { (CAP_TOP, CAP_BOTTOM) };
    sh.rrect(r.inset(1.25, 1.25), CAP_RADIUS - 1.0, t, b);
    let hl = Rect::new(r.x + 2.5, r.y + 2.0, r.w - 5.0, (r.h * 0.42).round());
    sh.rrect(hl, (CAP_RADIUS - 2.0).max(1.5), [255, 255, 255, 150], [255, 255, 255, 25]);
}
/// The whole section, once: every key cap with its legend or arrow, plus the Number Pad's note.
pub fn build_sheet(g: &KbGeom, s: Section, efb: Option<(f32, f32)>) -> Sheet {
    let mut sh = Sheet::new(g.layout.keys, efb);
    for k in g.keys(s) {
        let Some(d) = uk::find(k.code) else { continue };
        let nokey = d.support == Support::NoFlashKey;
        draw_cap(&mut sh, k.rect, nokey);
        let col = if nokey { CAP_NOKEY_LEGEND } else { CAP_LEGEND };
        if let Some(t) = glyph_triangle(d.glyph, k.rect) {
            sh.triangle(t, col);
        }
        for (text, font, x, y) in legend_parts(g, s, d, k.rect) {
            let c = if font == g.fonts[s.index()].2 && text == d.sub { [92, 96, 108] } else { col };
            sh.text(text, font, x, y, c);
        }
    }
    if s == Section::Numpad && g.pad_info.w > 120.0 {
        // three short paragraphs, word-wrapped to the room beside the pad, centred vertically
        let f = font_of(0);
        let (lh, gap) = (15.0, 9.0);
        let paras: Vec<Vec<String>> = PAD_INFO.iter().map(|p| f.wrap(p, g.pad_info.w as u32, 3)).collect();
        let lines: usize = paras.iter().map(Vec::len).sum();
        let total = lh * lines as f32 + gap * (paras.len() - 1) as f32;
        let mut y = (g.pad_info.y + (g.pad_info.h - total) / 2.0).round() - 4.0;
        for (i, para) in paras.iter().enumerate() {
            for line in para {
                sh.text(line, 0, g.pad_info.x, y, if i == 2 { [86, 90, 100] } else { [40, 42, 50] });
                y += lh;
            }
            y += gap;
        }
    }
    sh
}

// ------------------------------------------------------------------ renderer
/// The renderer's keyboard state: the current section's sheet texture (one at a time: rebuilt when the tab changes).
pub struct KbCache {
    pub section: Section,
    pub tex: TexImage,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub nearest: bool,
    pub builds: u32,
}
/// Selected key: a dark pressed key cap with a white legend (clearly unlike the accent hover glow).
pub const SELECTED_TOP: [u8; 4] = [70, 76, 92, 255];
pub const SELECTED_BOTTOM: [u8; 4] = [38, 41, 52, 255];
/// Customised keys: a restrained blue-grey bar at the bottom of the key; a disabled (None) key: an amber bar.
pub const CUSTOM_MARK: [u8; 4] = [64, 112, 176, 255];
pub const DISABLED_MARK: [u8; 4] = [214, 130, 40, 255];
const CAPTION: [u8; 3] = [84, 88, 100];
const DARK: [u8; 3] = [20, 21, 26];

/// The customised-key marker of a key rectangle.
pub fn custom_mark_rect(r: Rect) -> Rect {
    let w = (r.w * 0.5).round().clamp(8.0, 40.0);
    Rect::new((r.x + (r.w - w) / 2.0).round(), r.bottom() - 6.0, w, 3.0)
}

impl MapRenderer {
    /// EFB parameters of the 16:9 Wii path (None: design resolution).
    fn kb_efb(&self) -> Option<(f32, f32)> {
        self.efb_text().then_some((self.psx, self.view.ox))
    }
    /// Text with its top-left at design (x, y): on whole EFB pixels on a 16:9 Wii, else as before.
    fn kb_text<D: GxDevice>(&mut self, dev: &mut D, s: &str, font: u8, x: f32, y: f32, color: [u8; 3]) {
        if self.efb_text() { self.text_efb(dev, s, font, x, y, color) } else { self.text_at(dev, s, font, x, y, color) }
    }
    /// Text with its ink centred in `r` (align 0 left / 1 centre / 2 right; vertically the capital height).
    fn kb_text_in<D: GxDevice>(&mut self, dev: &mut D, s: &str, font: u8, r: Rect, align: u8, color: [u8; 3]) {
        let f = font_of(font);
        let Some((x0, _, x1, _)) = ink_bounds(f, s) else { return };
        let (_, c0, _, c1) = ink_bounds(f, "H").unwrap_or((0, 0, 0, 0));
        let iw = (x1 - x0 + 1) as f32;
        let x = match align {
            0 => r.x,
            2 => r.right() - iw,
            _ => r.x + (r.w - iw) / 2.0,
        }
        .round()
            - x0 as f32;
        let y = (r.y + (r.h - (c1 - c0 + 1) as f32) / 2.0).round() - c0 as f32;
        self.kb_text(dev, s, font, x, y, color);
    }
    pub fn kb_sheet_builds(&self) -> u32 {
        self.kb.as_ref().map_or(0, |c| c.builds)
    }
    pub fn kb_bytes(&self) -> usize {
        self.kb.as_ref().map_or(0, |c| c.tex.data.len())
    }
    fn kb_sheet<D: GxDevice>(&mut self, dev: &mut D, g: &KbGeom, s: Section) {
        if self.kb.as_ref().is_some_and(|c| c.section == s) {
            return;
        }
        let builds = self.kb_sheet_builds() + 1;
        let efb = self.kb_efb();
        // the old sheet is dropped first (one sheet at a time; GX finished with it at the last end_frame)
        self.kb = None;
        let sh = build_sheet(g, s, efb);
        if let Some(tex) = TexImage::from_rgba(&sh.px, sh.w, sh.h) {
            dev.flush(&tex.data);
            self.kb = Some(Box::new(KbCache { section: s, x: sh.x, y: sh.y, w: sh.w as f32 / sh.sx, nearest: efb.is_some() || self.exact, tex, builds }));
        }
    }
    pub fn draw_kb<D: GxDevice>(&mut self, dev: &mut D, ed: &KbEditor) {
        self.frame += 1;
        // the section's sheet is made before the frame starts (only when the tab changed)
        self.kb_sheet(dev, &ed.geom, ed.section);
        let clear = [0, 0, 0, 255];
        let passes = dev.frame_passes().max(1);
        dev.begin_frame(clear);
        for pass in 0..passes {
            if pass > 0 {
                dev.next_pass(clear);
            }
            self.draw_kb_all(dev, ed);
        }
        dev.end_frame();
        self.frames_drawn += 1;
        if self.labels.len() > 64 {
            let f = self.frame;
            self.labels.retain(|l| l.last_used == f);
        }
    }
    fn draw_kb_all<D: GxDevice>(&mut self, dev: &mut D, ed: &KbEditor) {
        let col = ed.color.rgb();
        let g = &ed.geom;
        let accent = |a: u8| [col[0], col[1], col[2], a];
        let hl = ed.highlight();
        // 1. the artwork, unchanged
        match &self.bg {
            Some(bg) => self.textured(dev, bg, 0.0, 0.0, [255; 3]),
            None => push_rect(&mut self.verts, Rect::new(0.0, 0.0, self.canvas.0 as f32, self.canvas.1 as f32), [40, 40, 44, 255]),
        }
        self.flush_verts(dev);
        // 2. tabs: silver capsules; the shown section is a dark "pressed" capsule with white lettering
        for (i, t) in g.tabs.iter().enumerate() {
            self.draw_button(dev, *t);
            if i == ed.section.index() {
                let r = t.inset(2.0, 2.0);
                round_fill(&mut self.verts, r, r.h / 2.0, SELECTED_TOP, SELECTED_BOTTOM);
                round_ring(&mut self.verts, r, r.h / 2.0, 1.0, 0.0, [20, 22, 28, 255], [20, 22, 28, 255]);
            }
        }
        if let KbHit::Tab(i) = hl {
            button_focus(&mut self.verts, g.tabs[i], col);
        }
        self.flush_verts(dev);
        for (i, t) in g.tabs.iter().enumerate() {
            let s = SECTIONS[i];
            let font = button_label_font(s.label(), *t);
            let text = if ink(font, s.label()).0 <= t.w - 0.6 * t.h { s.label() } else { s.short() };
            let c = if i == ed.section.index() { [250, 250, 252] } else { BUTTON_TEXT };
            self.kb_text_in(dev, text, font, *t, 1, c);
        }
        // 3. the keys: one textured quad (the cached sheet)
        if let Some(c) = self.kb.take() {
            let mut p = self.params();
            p.blend = blend::PREMULTIPLIED;
            p.tex = c.tex.data.as_ptr();
            p.tex_w = c.tex.w as u16;
            p.tex_h = c.tex.h as u16;
            p.linear = (!c.nearest) as u8;
            p.mul = [255; 4];
            let h = c.tex.h as f32;
            p.tm = [1.0 / c.w, 0.0, -c.x / c.w, 0.0, 1.0 / h, -c.y / h];
            let v = |x, y| GxVertex { x, y, rgba: [255; 4] };
            let (x0, y0, x1, y1) = (c.x, c.y, c.x + c.w, c.y + h);
            dev.draw(&p, Verts::Direct(&[v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y0), v(x1, y1), v(x0, y1)]));
            self.kb = Some(c);
        }
        // 4. per-key state over the sheet: customised markers, the selected key, the hover / focus glow
        for k in g.keys(ed.section) {
            if let Some(KbValue::Bind(b)) = ed.customized(k.code) {
                round_fill(&mut self.verts, custom_mark_rect(k.rect), 1.5, if b == NONE { DISABLED_MARK } else { CUSTOM_MARK }, if b == NONE { DISABLED_MARK } else { CUSTOM_MARK });
            }
        }
        let selected = ed.selected.and_then(|c| g.keys(ed.section).iter().find(|k| k.code == c).copied());
        if let Some(k) = selected {
            let r = k.rect;
            round_fill(&mut self.verts, r, CAP_RADIUS, [16, 18, 24, 255], [16, 18, 24, 255]);
            round_fill(&mut self.verts, r.inset(1.25, 1.25), CAP_RADIUS - 1.0, SELECTED_TOP, SELECTED_BOTTOM);
            if let Some(KbValue::Bind(b)) = ed.customized(k.code) {
                round_fill(&mut self.verts, custom_mark_rect(r), 1.5, if b == NONE { DISABLED_MARK } else { CUSTOM_MARK }, if b == NONE { DISABLED_MARK } else { CUSTOM_MARK });
            }
            if let Some(t) = uk::find(k.code).and_then(|d| glyph_triangle(d.glyph, r)) {
                let w = [250, 250, 252, 255];
                self.verts.extend(t.iter().map(|p| GxVertex { x: p.0, y: p.1, rgba: w }));
            }
        }
        if let KbHit::Key(c) = hl {
            if let Some(k) = g.keys(ed.section).iter().find(|k| k.code == c) {
                let r = k.rect.inset(-2.0, -2.0);
                round_fill(&mut self.verts, k.rect, CAP_RADIUS, accent(36), accent(56));
                round_ring(&mut self.verts, r, CAP_RADIUS + 2.0, 0.0, 4.0, accent(170), accent(0));
                round_ring(&mut self.verts, r, CAP_RADIUS + 2.0, 2.0, 0.0, accent(255), accent(255));
            }
        }
        self.flush_verts(dev);
        if let Some(k) = selected {
            if let Some(d) = uk::find(k.code) {
                for (text, font, x, y) in legend_parts(g, ed.section, d, k.rect) {
                    self.kb_text(dev, text, font, x, y, [250, 250, 252]);
                }
            }
        }
        // 5. the assignment region
        self.draw_assignment(dev, ed, hl, col);
        // 6. a short note
        if let (Some(n), KbModal::None) = (&ed.note, &ed.modal) {
            let n = n.clone();
            self.draw_toast(dev, &n, g.toast, col);
        }
        // 7. Back / Reset / Save highlight (the buttons are in the artwork)
        let bottom = match hl {
            KbHit::Back => Some(g.layout.back),
            KbHit::Reset => Some(g.layout.reset),
            KbHit::Save => Some(g.layout.save),
            _ => None,
        };
        if let Some(r) = bottom {
            let rad = r.h / 2.0 - 2.0;
            round_ring(&mut self.verts, r.inset(2.0, 2.0), rad, 0.0, 7.0, accent(190), accent(0));
            round_ring(&mut self.verts, r.inset(2.0, 2.0), rad, 3.0, 0.0, accent(255), accent(255));
            self.flush_verts(dev);
        }
        // 8. modal panels (640 wide, centred on an 854 canvas)
        self.shift = g.content_dx();
        match &ed.modal {
            KbModal::List(m) => self.draw_kb_list(dev, ed, m, col),
            KbModal::Unsaved(sel) => self.draw_kb_unsaved(dev, ed, *sel, col),
            KbModal::None => {}
        }
        self.shift = 0.0;
        // 9. pointer
        if let Some((x, y)) = ed.pointer {
            let (lx, ly) = self.view.to_logical(x, y);
            let v = |dx: f32, dy: f32, c: [u8; 4]| GxVertex { x: dx, y: dy, rgba: c };
            let (k, w) = ([0, 0, 0, 255], [255, 255, 255, 255]);
            let verts = [v(-1., -2., k), v(15., 13., k), v(-1., 20., k), v(1., 2., w), v(11., 12., w), v(1., 16., w)];
            let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, lx, ly]);
            p.blend = blend::NORMAL;
            dev.draw(&p, Verts::Direct(&verts));
        }
    }
    fn draw_assignment<D: GxDevice>(&mut self, dev: &mut D, ed: &KbEditor, hl: KbHit, col: [u8; 3]) {
        let a = ed.geom.assign;
        let accent = |al: u8| [col[0], col[1], col[2], al];
        let Some(code) = ed.selected else {
            // nothing selected: an instruction instead of controls (no hitboxes either)
            let r = a.region;
            let l1 = "Point at a key and press A, or press the key on your USB keyboard.";
            let l2 = if ed.connected { "USB keyboard connected. Keys you do not change keep their normal behavior." } else { "No USB keyboard connected: choose keys with the Wii Remote. Unchanged keys work normally." };
            let f1 = if ink(6, l1).0 <= r.w - 20.0 { 6 } else { 0 };
            let f2 = if ink(0, l2).0 <= r.w - 20.0 { 0 } else { 4 };
            self.kb_text_in(dev, l1, f1, Rect::new(r.x, r.y + 3.0, r.w, r.h / 2.0 - 2.0), 1, DARK);
            self.kb_text_in(dev, l2, f2, Rect::new(r.x, r.y + r.h / 2.0, r.w, r.h / 2.0 - 3.0), 1, CAPTION);
            return;
        };
        let name = uk::find(code).map_or("?", |k| k.name);
        // "Selected:" + name
        let cap_w = ink(6, "Selected:").0;
        self.kb_text_in(dev, "Selected:", 6, Rect::new(a.selected.x, a.selected.y, cap_w + 2.0, a.selected.h), 0, CAPTION);
        let nr = Rect::new(a.selected.x + cap_w + 8.0, a.selected.y, (a.selected.w - cap_w - 8.0).max(10.0), a.selected.h);
        let nf = [8u8, 7, 6, 0].into_iter().find(|f| ink(*f, name).0 <= nr.w).unwrap_or(0);
        let shown = font_of(nf).fit(name, nr.w as u32);
        self.kb_text_in(dev, &shown, nf, nr, 0, DARK);
        self.kb_text_in(dev, "Mapped to:", 6, a.mapped, 2, CAPTION);
        // arrows (silver round buttons with a dark triangle) and the field
        for (r, left) in [(a.left, true), (a.right, false)] {
            self.draw_button(dev, r);
            let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            let s = (r.h * 0.22).round();
            let t = if left { [(cx - s, cy), (cx + s * 0.8, cy - s), (cx + s * 0.8, cy + s)] } else { [(cx + s, cy), (cx - s * 0.8, cy + s), (cx - s * 0.8, cy - s)] };
            let c = [36, 38, 46, 255];
            self.verts.extend(t.iter().map(|p| GxVertex { x: p.0, y: p.1, rgba: c }));
        }
        let fr = a.field;
        round_ring(&mut self.verts, fr, 7.0, 0.0, 1.5, [0, 0, 0, 40], [0, 0, 0, 0]);
        round_fill(&mut self.verts, fr, 7.0, [255, 255, 255, 255], [238, 240, 245, 255]);
        round_ring(&mut self.verts, fr, 7.0, 1.5, 0.0, [112, 118, 132, 255], [112, 118, 132, 255]);
        let v = ed.value(code);
        if v != KbValue::Default {
            let m = Rect::new(fr.x + 6.0, fr.bottom() - 5.0, 18.0, 3.0);
            let c = if v == KbValue::Bind(NONE) { DISABLED_MARK } else { CUSTOM_MARK };
            round_fill(&mut self.verts, m, 1.5, c, c);
        }
        match hl {
            KbHit::Field => {
                let r = fr.inset(-2.0, -2.0);
                round_fill(&mut self.verts, fr, 7.0, accent(30), accent(50));
                round_ring(&mut self.verts, r, 9.0, 0.0, 4.0, accent(170), accent(0));
                round_ring(&mut self.verts, r, 9.0, 2.0, 0.0, accent(255), accent(255));
            }
            KbHit::ArrowLeft | KbHit::ArrowRight => {
                let r = if hl == KbHit::ArrowLeft { a.left } else { a.right };
                button_focus(&mut self.verts, r, col);
            }
            _ => {}
        }
        self.flush_verts(dev);
        let names = kb_value_names(code, v);
        let room = fr.w - 16.0;
        let (text, font) = [(names.0.as_str(), 6u8), (names.0.as_str(), 0), (names.1.as_str(), 6), (names.1.as_str(), 0)]
            .into_iter()
            .find(|(t, f)| ink(*f, t).0 <= room)
            .unwrap_or((names.1.as_str(), 4));
        let text = text.to_string();
        let c = if v == KbValue::Default { [70, 74, 86] } else { DARK };
        self.kb_text_in(dev, &text, font, fr, 1, c);
    }
    fn draw_kb_list<D: GxDevice>(&mut self, dev: &mut D, ed: &KbEditor, m: &KbList, col: [u8; 3]) {
        let sel_fill = |v: &mut Vec<GxVertex>, r: Rect, strong: bool| {
            let a = if strong { 255 } else { 120 };
            round_fill(v, r, 6.0, [col[0], col[1], col[2], if strong { 70 } else { 30 }], [col[0], col[1], col[2], if strong { 90 } else { 40 }]);
            round_ring(v, r, 6.0, 2.0, 0.0, [col[0], col[1], col[2], a], [col[0], col[1], col[2], a]);
        };
        self.panel(LIST_PANEL, col);
        let pointer = ed.nav == Nav::Pointer;
        for c in 0..KB_CATEGORIES.len() {
            let r = kb_category_rect(c);
            if pointer && ed.hover == KbHit::Category(c) {
                sel_fill(&mut self.verts, r, true);
            } else if c == m.cat {
                sel_fill(&mut self.verts, r, !pointer && !m.in_items);
            }
        }
        let items = kb_category_items(m.cat);
        let code = ed.selected.unwrap_or(0);
        let cur = ed.value(code);
        for k in 0..LIST_ROWS.min(items.len().saturating_sub(m.top)) {
            let r = list_item_rect(k);
            if pointer {
                if ed.hover == KbHit::Item(m.top + k) {
                    sel_fill(&mut self.verts, r, true);
                }
            } else if m.top + k == m.item {
                sel_fill(&mut self.verts, r, m.in_items);
            }
            if items[m.top + k] == cur {
                // the value in effect now: a small marker on the left of its entry
                round_fill(&mut self.verts, Rect::new(r.x + 2.0, r.y + 7.0, 4.0, 8.0), 1.5, [250, 250, 252, 230], [250, 250, 252, 230]);
            }
        }
        self.flush_verts(dev);
        let name = uk::find(code).map_or("this key", |k| k.name);
        self.text_in(dev, &format!("Choose what {name} sends"), 3, Rect::new(LIST_PANEL.x, LIST_PANEL.y + 8.0, LIST_PANEL.w, 24.0), 1, LIGHT);
        self.text_in(dev, &super::super::ascii(&format!("Now: {}", kb_value_names(code, cur).0)), 2, Rect::new(LIST_PANEL.x, LIST_PANEL.y + 30.0, LIST_PANEL.w, 20.0), 1, GREY);
        for (c, n) in KB_CATEGORIES.iter().enumerate() {
            let r = kb_category_rect(c);
            self.text_in(dev, n, 2, Rect::new(r.x + 10.0, r.y, r.w - 14.0, r.h), 0, LIGHT);
        }
        for k in 0..LIST_ROWS.min(items.len().saturating_sub(m.top)) {
            let r = list_item_rect(k);
            let n = super::super::ascii(&kb_value_names(code, items[m.top + k]).0);
            self.text_in(dev, &n, 2, Rect::new(r.x + 10.0, r.y, r.w - 14.0, r.h), 0, LIGHT);
        }
        if m.top > 0 {
            self.text_in(dev, "^ more ^", 2, list_up_rect(), 1, GREY);
        }
        if m.top + LIST_ROWS < items.len() {
            self.text_in(dev, "v more v", 2, list_down_rect(), 1, GREY);
        }
        let help = "UP/DOWN: Move   LEFT/RIGHT: Column   A: Choose   B: Cancel";
        self.text_in(dev, help, 2, Rect::new(LIST_PANEL.x, LIST_PANEL.bottom() - 26.0, LIST_PANEL.w, 20.0), 1, GREY);
    }
    fn draw_kb_unsaved<D: GxDevice>(&mut self, dev: &mut D, ed: &KbEditor, sel: usize, col: [u8; 3]) {
        self.panel(UNSAVED_PANEL, col);
        for i in 0..3 {
            let r = unsaved_rect(i);
            let lit = match ed.nav {
                Nav::Pointer => ed.hover == KbHit::Choice(i),
                Nav::Directional => i == sel,
            };
            round_fill(&mut self.verts, r, 10.0, [60, 60, 66, 255], [30, 30, 34, 255]);
            if lit {
                round_ring(&mut self.verts, r, 10.0, 0.0, 5.0, [col[0], col[1], col[2], 180], [col[0], col[1], col[2], 0]);
                round_ring(&mut self.verts, r, 10.0, 3.0, 0.0, [col[0], col[1], col[2], 255], [col[0], col[1], col[2], 255]);
            }
        }
        self.flush_verts(dev);
        let p = UNSAVED_PANEL;
        self.text_in(dev, "Unsaved changes", 3, Rect::new(p.x, p.y + 16.0, p.w, 26.0), 1, LIGHT);
        self.text_in(dev, "Save your new keyboard mappings for this game?", 2, Rect::new(p.x, p.y + 52.0, p.w, 20.0), 1, GREY);
        for (i, s) in UNSAVED_CHOICES.iter().enumerate() {
            self.text_in(dev, s, 2, unsaved_rect(i), 1, LIGHT);
        }
    }
}
