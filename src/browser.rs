//! Mission 77: the SWFii game browser, drawn with GX over the approved artwork.
//! Mission 78: two separate designs, chosen from the screen: 4:3 (640 x 480 canvas) and 16:9 (854 x 480 canvas),
//! each with its own Coordinate Editor export; dynamic rounded accent borders around both panels.
//!
//! - Positions come from the SWFii Coordinate Editor exports, parsed at run time by the small JSON reader below.
//!   One `View` (uniform scale + offset) maps the active layout's canvas to the logical screen for EVERYTHING:
//!   artwork, text, highlight, panel borders, glows, scrollbar handle and pointer hit testing.
//! - Platform independent: drawing goes through `wiiflash_gx::device::GxDevice`, so the PC `SoftDevice` renders the
//!   exact same draws for tests and screenshots. The Wii glue (files, input, launch) is in wii.rs.
//! - Browser only: every texture here is freed before a game starts (the renderer is dropped).
//! Mission 79: the background is a THEME: an external PNG pair in the app's themes/ folder
//! (swfii_game_browser_4x3_BASE_<NAME>.png / swfii_game_browser_16x9_BASE_<NAME>.png), chosen in Settings > Theme
//! and saved in browser.txt. Only the active design's image of the chosen theme is ever loaded. Without a usable
//! image (no folder, missing, incomplete, wrong size or undecodable PNG) the browser draws a plain black background
//! with simple neutral panels and buttons, so every list, control and text stays usable. The accent colour stays
//! separate from the theme.
use crate::controls::bit;
use wiiflash_gx::device::{blend, DrawParams, GxDevice, GxVertex, Verts};
use wiiflash_gx::texels::TexImage;

#[path = "browser_font.rs"]
mod font;
/// Mission 80: the graphical button-mapping screen for the horizontal Wii Remote (same JSON reader and GX helpers).
pub mod mapping;

/// The two approved designs. They are separate artwork and separate coordinate sets (never scaled into each other).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aspect {
    /// 4:3: 640 x 480 canvas.
    Standard,
    /// 16:9: 854 x 480 canvas.
    Wide,
}
pub const ASPECTS: [Aspect; 2] = [Aspect::Standard, Aspect::Wide];
impl Aspect {
    /// From the logical screen the GX device reports. On the Wii it is 854 wide exactly when the system setting is
    /// 16:9 (CONF_GetAspectRatio, applied by wiiflash_player_run before the browser opens); 640 otherwise. PAL 576i
    /// only changes the height (528), never the choice. Anything at least 1.5 times as wide as high uses 16:9.
    pub fn for_screen(lw: u32, lh: u32) -> Aspect {
        if lh > 0 && lw as u64 * 2 >= lh as u64 * 3 { Aspect::Wide } else { Aspect::Standard }
    }
    pub fn canvas(self) -> (u32, u32) {
        match self {
            Aspect::Standard => (640, 480),
            Aspect::Wide => (854, 480),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Aspect::Standard => "4:3",
            Aspect::Wide => "16:9",
        }
    }
    /// The Coordinate Editor export shipped in the app's browser/ folder.
    pub fn layout_file(self) -> &'static str {
        match self {
            Aspect::Standard => "swfii_game_browser_4x3_layout.json",
            Aspect::Wide => "swfii_game_browser_16x9_BASE_layout.json",
        }
    }
    pub fn background_file(self) -> &'static str {
        match self {
            Aspect::Standard => "swfii_game_browser_4x3_BASE.png",
            Aspect::Wide => "swfii_game_browser_16x9_BASE.png",
        }
    }
    /// The layout built into this boot.dol (same file as the app folder's copy); used if that copy is missing or invalid.
    pub fn embedded_layout(self) -> &'static str {
        match self {
            Aspect::Standard => include_str!("../assets/browser/swfii_game_browser_4x3_layout.json"),
            Aspect::Wide => include_str!("../assets/browser/swfii_game_browser_16x9_BASE_layout.json"),
        }
    }
}

// ------------------------------------------------------------------ geometry
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    /// Half-open: the right and bottom edges belong to the next region.
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
}

/// Canvas (design space of the active layout) -> logical screen. Uniform scale, centred: never stretched.
/// 4:3 canvas on 640 x 480: identity. 16:9 canvas on the 16:9 logical screen (854 x 480): identity, full width.
/// PAL 576i (528 lines): scale 1, 24-line bands. A canvas on the other aspect (fallback only): centred, margins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub s: f32,
    pub ox: f32,
    pub oy: f32,
}
impl View {
    pub fn fit(lw: f32, lh: f32, cw: f32, ch: f32) -> View {
        let s = (lw / cw).min(lh / ch);
        let s = if s.is_finite() && s > 0.0 { s } else { 1.0 };
        View { s, ox: ((lw - cw * s) / 2.0).floor(), oy: ((lh - ch * s) / 2.0).floor() }
    }
    pub fn to_logical(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.s, self.oy + y * self.s)
    }
    pub fn to_design(&self, lx: f32, ly: f32) -> (f32, f32) {
        ((lx - self.ox) / self.s, (ly - self.oy) / self.s)
    }
    /// Position matrix for draws given in design coordinates.
    pub fn matrix(&self) -> [f32; 6] {
        [self.s, 0.0, 0.0, self.s, self.ox, self.oy]
    }
}

// ------------------------------------------------------------------ minimal JSON reader
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}
impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(v) => v.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn num(&self) -> Option<f64> {
        if let Json::Num(n) = self { Some(*n) } else { None }
    }
    pub fn str(&self) -> Option<&str> {
        if let Json::Str(s) = self { Some(s) } else { None }
    }
}
pub fn parse_json(text: &str) -> Result<Json, String> {
    let b = text.as_bytes();
    let mut i = 0;
    let v = json_value(b, &mut i, 0)?;
    skip_ws(b, &mut i);
    if i != b.len() {
        return Err(format!("unexpected data at byte {i}"));
    }
    Ok(v)
}
fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\r' | b'\n') {
        *i += 1;
    }
    // A UTF-8 byte-order mark at the very start is tolerated.
    if *i == 0 && b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        *i = 3;
        skip_ws(b, i);
    }
}
fn json_value(b: &[u8], i: &mut usize, depth: u32) -> Result<Json, String> {
    if depth > 32 {
        return Err("nested too deeply".into());
    }
    skip_ws(b, i);
    let Some(&c) = b.get(*i) else { return Err("unexpected end".into()) };
    match c {
        b'{' => {
            *i += 1;
            let mut v = Vec::new();
            skip_ws(b, i);
            if b.get(*i) == Some(&b'}') {
                *i += 1;
                return Ok(Json::Obj(v));
            }
            loop {
                skip_ws(b, i);
                let Json::Str(k) = json_value(b, i, depth + 1)? else { return Err(format!("object key expected at {i}")) };
                skip_ws(b, i);
                if b.get(*i) != Some(&b':') {
                    return Err(format!("':' expected at byte {i}"));
                }
                *i += 1;
                let val = json_value(b, i, depth + 1)?;
                v.push((k, val));
                skip_ws(b, i);
                match b.get(*i) {
                    Some(b',') => *i += 1,
                    Some(b'}') => {
                        *i += 1;
                        return Ok(Json::Obj(v));
                    }
                    _ => return Err(format!("',' or '}}' expected at byte {i}")),
                }
            }
        }
        b'[' => {
            *i += 1;
            let mut v = Vec::new();
            skip_ws(b, i);
            if b.get(*i) == Some(&b']') {
                *i += 1;
                return Ok(Json::Arr(v));
            }
            loop {
                v.push(json_value(b, i, depth + 1)?);
                skip_ws(b, i);
                match b.get(*i) {
                    Some(b',') => *i += 1,
                    Some(b']') => {
                        *i += 1;
                        return Ok(Json::Arr(v));
                    }
                    _ => return Err(format!("',' or ']' expected at byte {i}")),
                }
            }
        }
        b'"' => {
            *i += 1;
            let mut s = Vec::new();
            loop {
                let Some(&c) = b.get(*i) else { return Err("unterminated string".into()) };
                *i += 1;
                match c {
                    b'"' => break,
                    b'\\' => {
                        let Some(&e) = b.get(*i) else { return Err("bad escape".into()) };
                        *i += 1;
                        match e {
                            b'"' | b'\\' | b'/' => s.push(e),
                            b'n' => s.push(b'\n'),
                            b't' => s.push(b'\t'),
                            b'r' => s.push(b'\r'),
                            b'b' => s.push(8),
                            b'f' => s.push(12),
                            b'u' => {
                                let h = b.get(*i..*i + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u32::from_str_radix(h, 16).ok());
                                let Some(cp) = h else { return Err("bad \\u escape".into()) };
                                *i += 4;
                                let ch = char::from_u32(cp).unwrap_or('?');
                                let mut tmp = [0u8; 4];
                                s.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
                            }
                            _ => return Err("bad escape".into()),
                        }
                    }
                    _ => s.push(c),
                }
            }
            String::from_utf8(s).map(Json::Str).map_err(|_| "string is not UTF-8".into())
        }
        b't' if b[*i..].starts_with(b"true") => {
            *i += 4;
            Ok(Json::Bool(true))
        }
        b'f' if b[*i..].starts_with(b"false") => {
            *i += 5;
            Ok(Json::Bool(false))
        }
        b'n' if b[*i..].starts_with(b"null") => {
            *i += 4;
            Ok(Json::Null)
        }
        b'-' | b'0'..=b'9' => {
            let start = *i;
            while *i < b.len() && matches!(b[*i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                *i += 1;
            }
            let t = std::str::from_utf8(&b[start..*i]).unwrap_or("");
            t.parse::<f64>().ok().filter(|n| n.is_finite()).map(Json::Num).ok_or_else(|| format!("bad number '{t}'"))
        }
        _ => Err(format!("unexpected character at byte {i}")),
    }
}

// ------------------------------------------------------------------ layout
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub list: Rect,
    pub rows: usize,
    /// list.h / rows, from the full list height (the JSON's rounded row_height is only cross-checked).
    pub row_h: f32,
    pub scrollbar: Rect,
    pub min_handle: f32,
    pub up: Rect,
    pub down: Rect,
    pub settings: Rect,
    pub exit: Rect,
    pub preview: Rect,
    /// Mission 78: dynamic accent borders (GAME_LIST_BORDER / GAME_PREVIEW_BORDER). None = not in the export: no
    /// dynamic border is drawn (a warning is recorded).
    pub list_border: Option<Rect>,
    pub preview_border: Option<Rect>,
    /// Canvas (design space): 640 x 480 (4:3) or 854 x 480 (16:9).
    pub cw: f32,
    pub ch: f32,
    pub background_file: String,
    /// Non-fatal findings (shown in the report / diagnostics, never block the browser).
    pub warnings: Vec<String>,
}

fn element<'a>(elements: &'a [Json], id: &str) -> Result<&'a Json, String> {
    elements.iter().find(|e| e.get("id").and_then(Json::str) == Some(id)).ok_or_else(|| format!("element {id} missing"))
}
fn rect_of(e: &Json, id: &str, ty: &str, cw: f32, ch: f32) -> Result<Rect, String> {
    let t = e.get("type").and_then(Json::str).unwrap_or("");
    if t != ty {
        return Err(format!("{id} is a {t}, expected {ty}"));
    }
    let n = |k: &str| e.get(k).and_then(Json::num).ok_or_else(|| format!("{id}.{k} missing or not a number"));
    let r = Rect::new(n("x")? as f32, n("y")? as f32, n("width")? as f32, n("height")? as f32);
    if r.w < 1.0 || r.h < 1.0 {
        return Err(format!("{id} is smaller than 1 x 1"));
    }
    if r.x < 0.0 || r.y < 0.0 || r.right() > cw || r.bottom() > ch {
        return Err(format!("{id} ({} {} {} {}) is outside the {cw} x {ch} canvas", r.x, r.y, r.w, r.h));
    }
    Ok(r)
}
fn encloses(outer: Rect, inner: Rect) -> bool {
    outer.x <= inner.x && outer.y <= inner.y && outer.right() >= inner.right() && outer.bottom() >= inner.bottom()
}
fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}
/// Free space (whole design pixels) around `r` before another control: the outward glow of a panel border never
/// reaches the scrollbar, the arrows, the buttons or the other panel. 0..=MAX_BORDER_GLOW.
fn glow_room(r: Rect, others: &[Rect]) -> f32 {
    let mut room = MAX_BORDER_GLOW;
    for o in others {
        // Distance between the rectangles (0 when they touch or overlap).
        let dx = (o.x - r.right()).max(r.x - o.right()).max(0.0);
        let dy = (o.y - r.bottom()).max(r.y - o.bottom()).max(0.0);
        let d = if dx > 0.0 && dy > 0.0 { (dx * dx + dy * dy).sqrt() } else { dx.max(dy) };
        room = room.min((d - 1.0).floor().max(0.0));
    }
    room
}
/// Outward glow of the panel borders, at most (design pixels).
pub const MAX_BORDER_GLOW: f32 = 4.0;

pub fn parse_layout(text: &str) -> Result<Layout, String> {
    let j = parse_json(text)?;
    if j.get("format").and_then(Json::str) != Some("swfii-layout") {
        return Err("not a swfii-layout file".into());
    }
    if j.get("schema_version").and_then(Json::num) != Some(1.0) {
        return Err("unsupported schema_version (expected 1)".into());
    }
    let canvas = j.get("canvas").ok_or("canvas missing")?;
    let (cw, ch) = (canvas.get("width").and_then(Json::num), canvas.get("height").and_then(Json::num));
    let (cw, ch) = match (cw, ch) {
        (Some(640.0), Some(480.0)) => (640.0f32, 480.0f32),
        (Some(854.0), Some(480.0)) => (854.0, 480.0),
        _ => return Err(format!("canvas must be 640 x 480 or 854 x 480, found {cw:?} x {ch:?}")),
    };
    let bg = j.get("background_image").ok_or("background_image missing")?;
    let background_file = bg.get("file_name").and_then(Json::str).ok_or("background_image.file_name missing")?.to_string();
    for (k, want) in [("x", 0.0), ("y", 0.0), ("width", cw as f64), ("height", ch as f64), ("scale", 1.0)] {
        if bg.get(k).and_then(Json::num) != Some(want) {
            return Err(format!("background_image.{k} must be {want} (the artwork fills the canvas unscaled)"));
        }
    }
    let Some(Json::Arr(elements)) = j.get("elements") else { return Err("elements missing".into()) };
    let mut warnings = Vec::new();
    let list_e = element(elements, "GAME_LIST")?;
    let list = rect_of(list_e, "GAME_LIST", "list", cw, ch)?;
    let rows = list_e.get("visible_rows").and_then(Json::num).ok_or("GAME_LIST.visible_rows missing")?;
    if rows.fract() != 0.0 || !(1.0..=40.0).contains(&rows) {
        return Err(format!("GAME_LIST.visible_rows {rows} is not a whole number from 1 to 40"));
    }
    let rows = rows as usize;
    let row_h = list.h / rows as f32;
    if list_e.get("row_height_mode").and_then(Json::str) != Some("auto") {
        warnings.push("GAME_LIST row_height_mode is not auto; the browser uses height / visible_rows".into());
    }
    if let Some(rh) = list_e.get("row_height").and_then(Json::num) {
        if (rh as f32 - row_h).abs() > 0.01 {
            warnings.push(format!("GAME_LIST.row_height {rh} differs from height/visible_rows {row_h:.4}"));
        }
    }
    let sb_e = element(elements, "GAME_SCROLLBAR")?;
    let scrollbar = rect_of(sb_e, "GAME_SCROLLBAR", "scrollbar", cw, ch)?;
    if sb_e.get("linked_to").and_then(Json::str) != Some("GAME_LIST") {
        return Err("GAME_SCROLLBAR is not linked to GAME_LIST".into());
    }
    if sb_e.get("orientation").and_then(Json::str) != Some("vertical") {
        return Err("GAME_SCROLLBAR must be vertical".into());
    }
    let min_handle = sb_e.get("min_handle_size").and_then(Json::num).unwrap_or(16.0) as f32;
    let linked = matches!(list_e.get("scrollbars"), Some(Json::Arr(a)) if a.iter().any(|s| s.str() == Some("GAME_SCROLLBAR")));
    if !linked {
        return Err("GAME_LIST does not list GAME_SCROLLBAR in its scrollbars".into());
    }
    let rel_ok = matches!(j.get("relationships"), Some(Json::Arr(a)) if a.iter().any(|r|
        r.get("type").and_then(Json::str) == Some("scrollbar_controls_list")
            && r.get("scrollbar").and_then(Json::str) == Some("GAME_SCROLLBAR")
            && r.get("list").and_then(Json::str) == Some("GAME_LIST")));
    if !rel_ok {
        warnings.push("relationships has no scrollbar_controls_list GAME_SCROLLBAR -> GAME_LIST entry".into());
    }
    if let Some(p) = sb_e.get("preview") {
        let vis = p.get("visible_items").and_then(Json::num);
        if vis != Some(rows as f64) {
            warnings.push(format!("GAME_SCROLLBAR.preview.visible_items {vis:?} differs from GAME_LIST.visible_rows {rows}"));
        }
    }
    let r = |id: &str| -> Result<Rect, String> { rect_of(element(elements, id)?, id, "rectangle", cw, ch) };
    let (up, down, settings, exit, preview) =
        (r("SCROLL_UP_BUTTON")?, r("SCROLL_DOWN_BUTTON")?, r("SETTINGS_BUTTON")?, r("EXIT_BUTTON")?, r("GAME_PREVIEW")?);
    // Mission 78 borders: optional (an older 7-element export still works, without dynamic borders).
    let mut border = |id: &str, panel: Rect| -> Result<Option<Rect>, String> {
        match element(elements, id) {
            Err(_) => {
                warnings.push(format!("{id} missing: no dynamic border around that panel"));
                Ok(None)
            }
            Ok(e) => {
                let b = rect_of(e, id, "rectangle", cw, ch)?;
                if !encloses(b, panel) {
                    warnings.push(format!("{id} does not enclose its panel"));
                }
                Ok(Some(b))
            }
        }
    };
    let list_border = border("GAME_LIST_BORDER", list)?;
    let preview_border = border("GAME_PREVIEW_BORDER", preview)?;
    for (a, an, b, bn) in [(list_border, "GAME_LIST_BORDER", preview_border, "GAME_PREVIEW_BORDER")] {
        if let (Some(a), Some(b)) = (a, b) {
            if overlaps(a, b) {
                warnings.push(format!("{an} and {bn} overlap"));
            }
        }
    }
    if let Some(v) = canvas.get("layout_variant").and_then(Json::str) {
        let want = if cw > 700.0 { "widescreen_16x9" } else { "standard_4x3" };
        if v != want {
            warnings.push(format!("canvas.layout_variant {v} (expected {want} for {cw} x {ch})"));
        }
    }
    Ok(Layout {
        list,
        rows,
        row_h,
        scrollbar,
        min_handle: min_handle.max(1.0),
        up,
        down,
        settings,
        exit,
        preview,
        list_border,
        preview_border,
        cw,
        ch,
        background_file,
        warnings,
    })
}

/// Corner radius of the two panels' outer edge in both approved artworks (measured from the PNGs: about 14-17 px
/// diagonal fit; 15 matches both visually).
pub const PANEL_RADIUS: f32 = 15.0;

/// Mission 116.2 (B2): scrollbar handle centred on GAME_SCROLLBAR (false = the Mission 78 6 px / 8 px inset).
pub static M1162_CENTRED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

impl Layout {
    pub fn row_rect(&self, slot: usize) -> Rect {
        Rect::new(self.list.x, self.list.y + slot as f32 * self.row_h, self.list.w, self.row_h)
    }
    /// The grey track painted in the artwork, inside the scrollbar region. Measured in both PNGs: the dark frame is
    /// 6 px (4:3, x 340..362 of 334..370) and 5 px (16:9, x 439..467 of 434..474) on the left and 8 px / 7 px on the
    /// right; a fixed 6 px / 8 px inset keeps the handle inside the track in both. Vertically the grey run is
    /// y 149..318 (4:3, region 146..321) and ..302 (16:9, region 125..306): 3 px top / 4 px bottom inset.
    ///
    /// Mission 116.2 (B2): the 6 px / 8 px inset measured only the flat grey and left out the groove's right bevel
    /// (dark line + highlight), so the handle sat 1 px left of the groove, of the arrow buttons and of the
    /// GAME_SCROLLBAR rectangle (all three share one centre in both artworks: 4:3 x 352.0, 16:9 x 454.0; groove
    /// between the black frame bars 340..364 / 439..470). The same 14 px total inset is now split evenly, so the
    /// handle is centred on the GAME_SCROLLBAR rectangle in every layout (m1162-scrollbar-off.txt = the 6/8 inset).
    pub fn track(&self) -> Rect {
        let sb = &self.scrollbar;
        let (l, r) = if sb.w < 24.0 {
            (1.0, 1.0)
        } else if M1162_CENTRED.load(std::sync::atomic::Ordering::Relaxed) {
            (7.0, 7.0)
        } else {
            (6.0, 8.0)
        };
        let (t, b) = if sb.h >= 40.0 { (3.0, 4.0) } else { (0.0, 0.0) };
        Rect::new(sb.x + l, sb.y + t, (sb.w - l - r).max(4.0), sb.h - t - b)
    }
    /// Preview image area inside the panel border.
    pub fn preview_inner(&self) -> Rect {
        self.preview.inset(8.0, 8.0)
    }
    /// Controls a panel border's glow must not reach.
    fn neighbours(&self, of_list: bool) -> Vec<Rect> {
        let mut v = vec![self.scrollbar, self.up, self.down, self.settings, self.exit];
        let other = if of_list { self.preview_border.unwrap_or(self.preview) } else { self.list_border.unwrap_or(self.list) };
        v.push(other);
        v
    }
    /// The panel borders to draw: (rect, outward glow in design pixels).
    pub fn borders(&self) -> Vec<(Rect, f32)> {
        let mut v = Vec::new();
        if let Some(b) = self.list_border {
            v.push((b, glow_room(b, &self.neighbours(true)).min(self.cw - b.right()).min(b.x)));
        }
        if let Some(b) = self.preview_border {
            v.push((b, glow_room(b, &self.neighbours(false)).min(self.cw - b.right()).min(b.x)));
        }
        v
    }
    /// Settings panel, centred horizontally on the canvas. Mission 88: 84 px taller (two more rows: Music, Music Volume),
    /// still centred vertically (54..426 of 480). Mission 89: one more row (Music Player): 414 px, 33..447.
    pub fn panel(&self) -> Rect {
        Rect::new(((self.cw - PANEL_W) / 2.0).round(), 33.0, PANEL_W, 414.0)
    }
}

// ------------------------------------------------------------------ list model
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListState {
    pub count: usize,
    pub sel: usize,
    pub top: usize,
    pub rows: usize,
}
impl ListState {
    pub fn new(count: usize, sel: usize, rows: usize) -> Self {
        let mut s = Self { count, sel, top: 0, rows: rows.max(1) };
        s.clamp();
        s.top = s.sel.saturating_sub(s.rows / 2).min(s.max_top());
        s
    }
    pub fn max_top(&self) -> usize {
        self.count.saturating_sub(self.rows)
    }
    pub fn clamp(&mut self) {
        self.sel = self.sel.min(self.count.saturating_sub(1));
        self.top = self.top.min(self.max_top());
        self.ensure_visible();
    }
    pub fn ensure_visible(&mut self) {
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + self.rows {
            self.top = self.sel + 1 - self.rows;
        }
        self.top = self.top.min(self.max_top());
    }
    /// One row up/down wraps around (as the M76 list did); pages stop at the ends.
    pub fn step(&mut self, delta: i32) {
        if self.count == 0 {
            return;
        }
        let n = self.count as i64;
        self.sel = (self.sel as i64 + delta as i64).rem_euclid(n) as usize;
        self.ensure_visible();
    }
    pub fn page(&mut self, pages: i32) {
        if self.count == 0 {
            return;
        }
        let t = self.sel as i64 + pages as i64 * self.rows as i64;
        self.sel = t.clamp(0, self.count as i64 - 1) as usize;
        self.ensure_visible();
    }
    /// Scroll the view; the selection is kept, or moved to the nearest visible row.
    pub fn scroll_by(&mut self, d: i32) {
        self.top = (self.top as i64 + d as i64).clamp(0, self.max_top() as i64) as usize;
        self.keep_sel_in_view();
    }
    fn keep_sel_in_view(&mut self) {
        if self.count > 0 {
            self.sel = self.sel.clamp(self.top, (self.top + self.rows - 1).min(self.count - 1));
        }
    }
    /// 0.0 (top) .. 1.0 (end); 0 when everything fits.
    pub fn scroll_pos(&self) -> f32 {
        let m = self.max_top();
        if m == 0 { 0.0 } else { self.top as f32 / m as f32 }
    }
    /// Coordinate Editor formula: first_visible_item = round(scroll_position * (total_items - visible)).
    pub fn set_scroll_pos(&mut self, p: f32) {
        let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
        self.top = (p * self.max_top() as f32).round() as usize;
        self.keep_sel_in_view();
    }
    /// Handle (offset from the track top, length): handle = max(track * visible / total, min), at most the track;
    /// offset = (track - handle) * scroll_position. With total <= visible the handle fills the track.
    pub fn handle(&self, track: f32, min_handle: f32) -> (f32, f32) {
        if self.count <= self.rows {
            return (0.0, track);
        }
        let len = (track * self.rows as f32 / self.count as f32).max(min_handle).min(track);
        ((track - len) * self.scroll_pos(), len)
    }
}

// ------------------------------------------------------------------ colours and preferences
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HighlightColor {
    Red,
    Blue,
    Green,
    Purple,
    Gold,
}
pub const COLORS: [HighlightColor; 5] = [HighlightColor::Red, HighlightColor::Blue, HighlightColor::Green, HighlightColor::Purple, HighlightColor::Gold];
impl HighlightColor {
    pub fn name(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Blue => "Blue",
            Self::Green => "Green",
            Self::Purple => "Purple",
            Self::Gold => "Gold",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Blue => "blue",
            Self::Green => "green",
            Self::Purple => "purple",
            Self::Gold => "gold",
        }
    }
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Red => [255, 36, 36],
            Self::Blue => [40, 140, 255],
            Self::Green => [40, 210, 90],
            Self::Purple => [175, 80, 255],
            Self::Gold => [255, 196, 30],
        }
    }
    pub fn from_key(s: &str) -> Option<Self> {
        COLORS.iter().copied().find(|c| c.key().eq_ignore_ascii_case(s.trim()))
    }
    pub fn index(self) -> usize {
        COLORS.iter().position(|&c| c == self).unwrap_or(0)
    }
    pub fn cycled(self, d: i32) -> Self {
        COLORS[(self.index() as i32 + d).rem_euclid(COLORS.len() as i32) as usize]
    }
}

/// Settings file (sd:/wiiflash/config/browser.txt): `highlight_color = red`. Missing, unreadable or invalid -> Red.
pub fn parse_prefs(text: &str) -> HighlightColor {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("highlight_color") {
                return HighlightColor::from_key(v).unwrap_or(HighlightColor::Red);
            }
        }
    }
    HighlightColor::Red
}
/// Mission 88: `music` adds the menu-music settings (music = on|off, music_volume = 0..100); None writes none.
pub fn format_prefs(c: HighlightColor, theme: Option<&str>, music: Option<crate::music::MusicPrefs>) -> String {
    let mut s = format!("# SWFii game browser settings (written by SWFii; Mission 77-79)\n# highlight_color: red, blue, green, purple or gold\n# (the accent colour of the selection, both panel borders, the button glows and the scrollbar handle)\nhighlight_color = {}\n", c.key());
    if let Some(t) = theme {
        s += &format!("# theme: the NAME of swfii_game_browser_4x3_BASE_<NAME>.png / _16x9_BASE_<NAME>.png in the app's themes folder, or none (plain black)\ntheme = {t}\n");
    }
    if let Some(m) = music {
        s += &crate::music::format_prefs(m);
    }
    s
}
/// Mission 88: the menu-music settings in browser.txt (missing or unreadable file: the defaults, on and 50 %).
pub fn load_music_prefs(path: &std::path::Path) -> crate::music::MusicPrefs {
    std::fs::read(path).map(|b| crate::music::parse_prefs(&String::from_utf8_lossy(&b))).unwrap_or_default()
}
/// Mission 89: Music Player > Shuffle in browser.txt (`music_shuffle`; missing file or key: on).
pub fn load_music_shuffle(path: &std::path::Path) -> bool {
    std::fs::read(path).map(|b| crate::music::parse_shuffle(&String::from_utf8_lossy(&b))).unwrap_or(true)
}
/// Mission 89: the shuffle line the file has now (None: no such line), so a save that does not set it keeps it.
fn stored_shuffle(path: &std::path::Path) -> Option<bool> {
    let text = String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned();
    text.lines().any(|l| l.split_once('=').is_some_and(|(k, _)| !l.trim_start().starts_with('#') && k.trim().eq_ignore_ascii_case("music_shuffle"))).then(|| crate::music::parse_shuffle(&text))
}
/// Same write pattern as the controller profiles (gamepad::save_profile): temp file, keep the previous version as .bak.
/// Mission 89: an existing `music_shuffle` line is kept (written after the music lines).
pub fn save_prefs(path: &std::path::Path, c: HighlightColor, theme: Option<&str>, music: Option<crate::music::MusicPrefs>) -> std::io::Result<()> {
    let shuffle = stored_shuffle(path);
    save_prefs_with(path, c, theme, music, shuffle)
}
/// Mission 89: `save_prefs` with the shuffle setting (Some: written after the music lines; None: not written).
pub fn save_prefs_with(path: &std::path::Path, c: HighlightColor, theme: Option<&str>, music: Option<crate::music::MusicPrefs>, shuffle: Option<bool>) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(path.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "Missing directory"))?)?;
    let tmp = path.with_extension("tmp");
    let bak = path.with_extension("bak");
    {
        let mut f = std::fs::File::create(&tmp)?;
        let mut text = format_prefs(c, theme, music);
        if let Some(on) = shuffle {
            text += &crate::music::format_shuffle(on);
        }
        // Mission 119 (C2): the media cache limit is set by hand in this file; a save keeps it
        if let Some(n) = std::fs::read(path).ok().and_then(|b| crate::spill::parse_limit(&String::from_utf8_lossy(&b))) {
            text += &format!("media_cache_mib={n}\n");
        }
        f.write_all(text.as_bytes())?;
        f.flush()?;
        let _ = f.sync_all();
    }
    if path.exists() {
        if bak.exists() {
            std::fs::remove_file(&bak)?;
        }
        std::fs::rename(path, &bak)?;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        if bak.exists() {
            let _ = std::fs::rename(&bak, path);
        }
        return Err(e);
    }
    Ok(())
}
pub fn load_prefs(path: &std::path::Path) -> HighlightColor {
    std::fs::read(path).map(|b| parse_prefs(&String::from_utf8_lossy(&b))).unwrap_or(HighlightColor::Red)
}

// ------------------------------------------------------------------ Mission 79 themes
/// Theme background files: `swfii_game_browser_4x3_BASE_<NAME>.png` (640 x 480) and
/// `swfii_game_browser_16x9_BASE_<NAME>.png` (854 x 480) in the app's themes/ folder. The two files with the same
/// NAME form one theme. Matching ignores case; NAME is 1-24 letters, digits, '_' or '-'.
pub const THEME_PREFIX: &str = "swfii_game_browser_";
/// At most this many themes are listed (a folder with more is cut, alphabetically).
pub const MAX_THEMES: usize = 32;
/// The theme used when no theme was chosen yet.
pub const DEFAULT_THEME: &str = "RED";
/// browser.txt value for the plain black background.
pub const THEME_NONE: &str = "none";

impl Aspect {
    pub fn index(self) -> usize {
        match self {
            Aspect::Standard => 0,
            Aspect::Wide => 1,
        }
    }
    /// The part of a theme file name that names the design ("4x3" / "16x9").
    pub fn theme_tag(self) -> &'static str {
        match self {
            Aspect::Standard => "4x3",
            Aspect::Wide => "16x9",
        }
    }
}

/// The file name a theme uses for a design, in the documented upper-case form.
pub fn theme_file_name(key: &str, a: Aspect) -> String {
    format!("{THEME_PREFIX}{}_BASE_{}.png", a.theme_tag(), key.to_ascii_uppercase())
}

fn valid_theme_key(k: &str) -> bool {
    (1..=24).contains(&k.len()) && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

/// `swfii_game_browser_16x9_BASE_RED.png` -> (Wide, "RED"). None for anything else (other files are ignored).
pub fn parse_theme_file(name: &str) -> Option<(Aspect, String)> {
    let lower = name.to_ascii_lowercase();
    let rest = lower.strip_prefix(THEME_PREFIX)?;
    let stem = rest.strip_suffix(".png")?;
    for a in ASPECTS {
        if let Some(key) = stem.strip_prefix(a.theme_tag()).and_then(|s| s.strip_prefix("_base_")) {
            return valid_theme_key(key).then(|| (a, key.to_ascii_uppercase()));
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// Upper-case NAME from the file names ("RED").
    pub key: String,
    /// The real file name for each design (Aspect::index), as found in the folder; None = not provided.
    pub files: [Option<String>; 2],
}
impl Theme {
    /// "RED" -> "Red", "DARK_BLUE" -> "Dark Blue".
    pub fn name(&self) -> String {
        self.key
            .split(['_', '-'])
            .filter(|w| !w.is_empty())
            .map(|w| {
                let mut c = w.chars();
                c.next().map(|f| f.to_ascii_uppercase().to_string() + &c.as_str().to_ascii_lowercase()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
    pub fn file(&self, a: Aspect) -> Option<&str> {
        self.files[a.index()].as_deref()
    }
    /// The name shown in Settings for the active design: a theme without this design's image says so.
    pub fn label(&self, a: Aspect) -> String {
        if self.file(a).is_some() { self.name() } else { format!("{} (no {} image)", self.name(), a.name()) }
    }
}

/// Groups the matching file names of one folder listing into themes, sorted by name (at most MAX_THEMES).
/// Nothing is opened or decoded here.
pub fn discover_themes<I: IntoIterator<Item = String>>(names: I) -> Vec<Theme> {
    let mut v: Vec<Theme> = Vec::new();
    for n in names {
        let Some((a, key)) = parse_theme_file(&n) else { continue };
        let i = match v.iter().position(|t| t.key == key) {
            Some(i) => i,
            None => {
                v.push(Theme { key, files: [None, None] });
                v.len() - 1
            }
        };
        // Two spellings of one file name (FAT ignores case): keep the first.
        v[i].files[a.index()].get_or_insert(n);
    }
    v.sort_by(|a, b| a.key.cmp(&b.key));
    v.truncate(MAX_THEMES);
    v
}

/// The theme to show at start: the saved one; with no saved choice, Red when present, else the first theme, else the
/// plain black background. Returns an index into `themes`, where `themes.len()` means "None (black)", and a note when
/// the saved theme is missing (shown in the status line).
pub fn initial_theme(themes: &[Theme], pref: Option<&str>) -> (usize, Option<String>) {
    match pref {
        Some(p) if p.eq_ignore_ascii_case(THEME_NONE) => (themes.len(), None),
        Some(p) => match themes.iter().position(|t| t.key.eq_ignore_ascii_case(p)) {
            Some(i) => (i, None),
            None => (themes.len(), Some(format!("Theme {p} not found in the themes folder: plain black background"))),
        },
        None => (themes.iter().position(|t| t.key == DEFAULT_THEME).unwrap_or(0).min(themes.len()), None),
    }
}

/// browser.txt `theme = <NAME>` (or `none`). None = no valid theme line (use the default).
pub fn parse_theme_pref(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("theme") {
                let v = v.trim();
                return (v.eq_ignore_ascii_case(THEME_NONE) || valid_theme_key(v)).then(|| if v.eq_ignore_ascii_case(THEME_NONE) { THEME_NONE.to_string() } else { v.to_ascii_uppercase() });
            }
        }
    }
    None
}
pub fn load_theme_pref(path: &std::path::Path) -> Option<String> {
    load_theme_pref_checked(path).ok().flatten()
}
/// Mission 155.1 (C1): Ok(None) = no saved choice; Err = the settings exist but could not be read (the caller tries again
/// and never takes the default theme for the owner's). A save that was cut between its two renames leaves only `.bak`.
pub fn load_theme_pref_checked(path: &std::path::Path) -> Result<Option<String>, String> {
    let text = match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match std::fs::read(path.with_extension("bak")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            r => r,
        },
        r => r,
    }
    .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(parse_theme_pref(&String::from_utf8_lossy(&text)))
}

// ------------------------------------------------------------------ interaction model
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    None,
    /// Visible row slot (0..rows), only rows that hold a game.
    Row(usize),
    Handle,
    TrackAbove,
    TrackBelow,
    Up,
    Down,
    Settings,
    Exit,
    Preview,
    /// Settings panel row.
    SetRow(usize),
    /// Settings panel colour swatch.
    Swatch(usize),
    /// Inside the settings panel but on nothing.
    Panel,
    /// Mission 88: Settings > Music Volume - and + buttons.
    VolDown,
    VolUp,
    /// Mission 89: Music Player rows, track list rows (visible slot), its Back row and page buttons.
    MusicRow(usize),
    TrackRow(usize),
    TrackBack,
    TrackPageUp,
    TrackPageDown,
}

/// Mission 89: Music Player commands for the Wii side (the Browser already shows the new state).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicCmd {
    /// Shuffle switched to this value (save it).
    Shuffle(bool),
    /// The user's pause switched to this value (true = paused).
    Pause(bool),
    Previous,
    Next,
    /// Play this track (index into `Browser::music_names`) now.
    Select(usize),
}

/// Mission 89: the Music Player panel's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicPanel {
    /// The player page, with the selected row (MUSIC_ROWS).
    Main(usize),
    /// The track list: the list position, and whether Back (below the list) is focused.
    Tracks(ListState, bool),
}

/// Mission 141 (H): one Developer Settings row (filled by the Wii side from src/devcfg.rs; the browser only shows and
/// edits the choice index).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevRow {
    pub label: String,
    pub group: String,
    pub help: String,
    pub applies: String,
    pub choices: Vec<String>,
    pub cur: usize,
    pub default: usize,
    /// e.g. "set by legacy file m140-tiles-on.txt"
    pub note: String,
}

/// Mission 141 (H): Settings > Developer Settings (button 2 on the Settings page). The rows, then Restore Defaults,
/// Save and Back; DEV_ROWS visible at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevPanel {
    pub rows: Vec<DevRow>,
    pub list: ListState,
    pub changed: bool,
    /// legacy marker files found on the card (shown on the Legacy row's help)
    pub legacy: Vec<String>,
}
pub const DEV_ROWS: usize = 7;
pub const DEV_ACTIONS: [&str; 4] = ["Restore Defaults", "Save", "Export Diagnostic Bundle", "Back"];

impl DevPanel {
    pub fn new(rows: Vec<DevRow>, legacy: Vec<String>) -> Self {
        let n = rows.len() + DEV_ACTIONS.len();
        Self { rows, list: ListState::new(n, 0, DEV_ROWS), changed: false, legacy }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// Game index; true = show the controller list first.
    Launch(usize, bool),
    Exit,
    Rescan,
    /// The highlight colour changed (already applied): save it.
    ColorChanged(HighlightColor),
    /// Mission 79: Settings > Theme changed to this entry of `Browser::themes` (the last entry = plain black).
    ThemeChanged(usize),
    /// Switch to the M76 console list (diagnostics).
    Classic,
    /// Mission 88: Settings > Music or Music Volume changed (already in `Browser::music`): apply and save.
    MusicChanged(crate::music::MusicPrefs),
    /// Mission 89: Music Player command.
    Music(MusicCmd),
    /// Mission 141 (H): open Developer Settings (the Wii side fills `Browser::dev`).
    DevOpen,
    /// Mission 141 (H): save the Developer Settings shown in `Browser::dev` (and apply what applies now).
    DevSave,
    /// Mission 155.1 (H1): write the diagnostic bundle (src/bundle.rs).
    DevBundle,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    pub down: u32,
    pub held: u32,
    /// Pointer in design coordinates (`View::to_design`), None when the Wii Remote points off screen.
    pub pointer: Option<(f32, f32)>,
}

/// Mission 79: "Choose Controller, then Play" became "Theme" (every launch now shows the controller list).
/// Mission 88: Music and Music Volume added before Back (the earlier rows keep their places).
/// Mission 89: Music Player added before Back.
pub const SETTINGS_ROWS: [&str; 7] = ["Selection Highlight Color", "Theme", "Classic Text Game List", "Music", "Music Volume", "Music Player", "Back"];
/// Mission 88: the rows of the two music settings.
pub const ROW_MUSIC: usize = 3;
pub const ROW_VOLUME: usize = 4;
/// Mission 89: Settings > Music Player.
pub const ROW_PLAYER: usize = 5;
/// Mission 89: the Music Player page's rows (drawn one slot lower: slot 0 shows the track playing).
pub const MUSIC_ROWS: [&str; 6] = ["Shuffle", "Play / Pause", "Previous Track", "Next Track", "Choose Track", "Back"];
pub const MROW_SHUFFLE: usize = 0;
pub const MROW_PAUSE: usize = 1;
pub const MROW_PREV: usize = 2;
pub const MROW_NEXT: usize = 3;
pub const MROW_TRACKS: usize = 4;
pub const MROW_BACK: usize = 5;
/// Mission 89: track rows visible at once in the track list (Back is the slot below them).
pub const TRACK_ROWS: usize = 6;
pub fn music_row_rect(panel: Rect, i: usize) -> Rect {
    settings_row_rect(panel, i + 1)
}
pub fn track_row_rect(panel: Rect, slot: usize) -> Rect {
    settings_row_rect(panel, slot)
}
pub fn track_back_rect(panel: Rect) -> Rect {
    settings_row_rect(panel, TRACK_ROWS)
}
/// Mission 89: the track list's page up / down buttons, at the right of the panel title.
pub fn track_page_rects(panel: Rect) -> (Rect, Rect) {
    let down = Rect::new(panel.right() - 16.0 - 26.0, panel.y + 9.0, 26.0, 26.0);
    let up = Rect::new(down.x - 8.0 - 26.0, panel.y + 9.0, 26.0, 26.0);
    (up, down)
}
/// The last Settings > Theme entry: no image.
pub const THEME_BLACK_LABEL: &str = "None (black)";
/// Settings panel width (centred on either canvas: `Layout::panel`).
pub const PANEL_W: f32 = 480.0;
pub fn settings_row_rect(panel: Rect, i: usize) -> Rect {
    Rect::new(panel.x + 16.0, panel.y + 46.0 + i as f32 * 42.0, panel.w - 32.0, 38.0)
}
pub fn swatch_rect(panel: Rect, i: usize) -> Rect {
    let r = settings_row_rect(panel, 0);
    Rect::new(r.right() - 5.0 * 30.0 - 6.0 + i as f32 * 30.0, r.y + 9.0, 22.0, 22.0)
}

/// Mission 88: Settings > Music Volume's - and + buttons (pointer), at the right of the row, the value between them.
pub fn volume_rects(panel: Rect) -> (Rect, Rect) {
    let r = settings_row_rect(panel, ROW_VOLUME);
    let plus = Rect::new(r.right() - 36.0, r.y + 6.0, 26.0, 26.0);
    let minus = Rect::new(plus.x - 26.0 - 64.0, r.y + 6.0, 26.0, 26.0);
    (minus, plus)
}

const REPEAT_DELAY: u32 = 18;
const REPEAT_EVERY: u32 = 4;

pub struct Browser {
    pub layout: Layout,
    pub list: ListState,
    pub color: HighlightColor,
    pub hover: Target,
    /// Target the A button went down on (pressed look until released).
    pub pressed: Option<Target>,
    /// Handle drag: pointer y minus handle top at grab time.
    pub drag: Option<f32>,
    pub settings: Option<usize>,
    pub message: Option<String>,
    pub pointer: Option<(f32, f32)>,
    /// Mission 79: Settings > Theme entries (labels; the last one is THEME_BLACK_LABEL) and the active entry.
    pub themes: Vec<String>,
    pub theme: usize,
    /// Mission 88: menu-music settings and the number of MP3 files found (shown in Settings).
    pub music: crate::music::MusicPrefs,
    pub music_tracks: usize,
    /// Mission 89: Settings > Music Player (None: the Settings page), the track names (file names without .mp3), the
    /// track playing, the user's pause and Shuffle.
    pub music_panel: Option<MusicPanel>,
    pub music_names: Vec<String>,
    pub music_now: Option<usize>,
    pub music_paused: bool,
    pub music_shuffle: bool,
    /// Mission 141 (H): Settings > Developer Settings (None: not open).
    pub dev: Option<DevPanel>,
    repeat: u32,
    a_repeat: u32,
    dirty: bool,
    /// Mission 111: pointer vs directional navigation, the same rules as the button-mapping screens (mapping::Nav,
    /// M83). Pointer: the highlight is exactly the item under the pointer (none over empty space or without IR) and A
    /// acts only on it. Directional: the D-pad focus is shown and A acts on it; the pointer takes over again only after
    /// it moves more than POINTER_SWITCH_PX from where it was when the D-pad took over (`anchor`).
    pub nav: mapping::Nav,
    anchor: Option<(f32, f32)>,
}

impl Browser {
    pub fn new(layout: Layout, count: usize, sel: usize, color: HighlightColor) -> Self {
        let list = ListState::new(count, sel, layout.rows);
        Self { layout, list, color, hover: Target::None, pressed: None, drag: None, settings: None, message: None, pointer: None,
               themes: vec![THEME_BLACK_LABEL.to_string()], theme: 0, music: crate::music::MusicPrefs::default(), music_tracks: 0,
               music_panel: None, music_names: Vec::new(), music_now: None, music_paused: false, music_shuffle: true, dev: None,
               repeat: 0, a_repeat: 0, dirty: true, nav: mapping::Nav::Directional, anchor: None }
    }
    /// Mission 89: the playlist (after startup or Rescan): names shown in the track list. Also sets `music_tracks`.
    pub fn set_music_tracks(&mut self, names: Vec<String>) {
        self.music_tracks = names.len();
        self.music_names = names;
        if let Some(MusicPanel::Tracks(l, back)) = self.music_panel.as_mut() {
            l.count = self.music_names.len();
            l.clamp();
            if l.count == 0 {
                *back = true;
            }
        }
        self.dirty = true;
    }
    /// Mission 89: what the music is doing now (called every frame; redraws only on a change).
    pub fn set_music_status(&mut self, now: Option<usize>, paused: bool, shuffle: bool) {
        if (self.music_now, self.music_paused, self.music_shuffle) != (now, paused, shuffle) {
            (self.music_now, self.music_paused, self.music_shuffle) = (now, paused, shuffle);
            self.dirty = true;
        }
    }
    /// Mission 79: the discovered themes' labels (THEME_BLACK_LABEL is added as the last entry) and the active one.
    pub fn set_themes(&mut self, labels: Vec<String>, active: usize) {
        self.themes = labels;
        self.themes.push(THEME_BLACK_LABEL.to_string());
        self.theme = active.min(self.themes.len() - 1);
        self.dirty = true;
    }
    fn step_theme(&mut self, d: i32) -> Action {
        if self.themes.len() <= 1 {
            self.message = Some("No themes found in the app's themes folder: plain black background".into());
            self.dirty = true;
            return Action::None;
        }
        self.theme = (self.theme as i32 + d).rem_euclid(self.themes.len() as i32) as usize;
        Action::ThemeChanged(self.theme)
    }
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }
    /// True once after anything visible changed.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::replace(&mut self.dirty, false)
    }
    pub fn set_count(&mut self, count: usize) {
        self.list.count = count;
        self.list.clamp();
        self.dirty = true;
    }
    pub fn handle_rect(&self) -> Rect {
        let t = self.layout.track();
        let (off, len) = self.list.handle(t.h, self.layout.min_handle);
        Rect::new(t.x, t.y + off, t.w, len)
    }
    /// Mission 78: the handle is shown (and can be grabbed) only when the list can scroll.
    pub fn handle_visible(&self) -> bool {
        self.list.count > self.list.rows
    }
    pub fn hit(&self, x: f32, y: f32) -> Target {
        if let (Some(_), Some(mp)) = (self.settings, self.music_panel) {
            // Mission 89: the Music Player panel (same rectangle as Settings).
            let panel = self.layout.panel();
            match mp {
                MusicPanel::Main(_) => {
                    for i in 0..MUSIC_ROWS.len() {
                        if music_row_rect(panel, i).contains(x, y) {
                            return Target::MusicRow(i);
                        }
                    }
                }
                MusicPanel::Tracks(l, _) => {
                    let (up, down) = track_page_rects(panel);
                    if up.contains(x, y) {
                        return Target::TrackPageUp;
                    }
                    if down.contains(x, y) {
                        return Target::TrackPageDown;
                    }
                    for slot in 0..TRACK_ROWS.min(l.count.saturating_sub(l.top)) {
                        if track_row_rect(panel, slot).contains(x, y) {
                            return Target::TrackRow(slot);
                        }
                    }
                    if track_back_rect(panel).contains(x, y) {
                        return Target::TrackBack;
                    }
                }
            }
            return if panel.contains(x, y) { Target::Panel } else { Target::None };
        }
        if self.settings.is_some() {
            let panel = self.layout.panel();
            let (minus, plus) = volume_rects(panel);
            if minus.contains(x, y) {
                return Target::VolDown;
            }
            if plus.contains(x, y) {
                return Target::VolUp;
            }
            for i in 0..COLORS.len() {
                if swatch_rect(panel, i).contains(x, y) {
                    return Target::Swatch(i);
                }
            }
            for i in 0..SETTINGS_ROWS.len() {
                if settings_row_rect(panel, i).contains(x, y) {
                    return Target::SetRow(i);
                }
            }
            return if panel.contains(x, y) { Target::Panel } else { Target::None };
        }
        let l = &self.layout;
        if l.up.contains(x, y) {
            return Target::Up;
        }
        if l.down.contains(x, y) {
            return Target::Down;
        }
        if l.settings.contains(x, y) {
            return Target::Settings;
        }
        if l.exit.contains(x, y) {
            return Target::Exit;
        }
        if l.scrollbar.contains(x, y) {
            if !self.handle_visible() {
                // Nothing to scroll: the track stays inert (A here does not launch a game).
                return Target::TrackAbove;
            }
            let h = self.handle_rect();
            return if y < h.y { Target::TrackAbove } else if y >= h.bottom() { Target::TrackBelow } else { Target::Handle };
        }
        if l.list.contains(x, y) {
            let slot = (((y - l.list.y) / l.row_h).floor().max(0.0) as usize).min(l.rows - 1);
            return if self.list.top + slot < self.list.count { Target::Row(slot) } else { Target::None };
        }
        if l.preview.contains(x, y) {
            return Target::Preview;
        }
        Target::None
    }

    /// Mission 111: is the game-list selection highlighted? Directional: always (the focus). Pointer: only while the
    /// pointer is over that very row.
    pub fn row_highlight(&self) -> bool {
        match self.nav {
            mapping::Nav::Directional => true,
            mapping::Nav::Pointer => matches!(self.hover, Target::Row(slot) if self.list.top + slot == self.list.sel),
        }
    }
    /// Mission 111: is a Settings / Music Player row highlight shown? Directional: always. Pointer: only while the
    /// pointer is over a row (or a control of a row) of that panel.
    pub fn panel_highlight(&self) -> bool {
        match self.nav {
            mapping::Nav::Directional => true,
            mapping::Nav::Pointer => matches!(self.hover, Target::SetRow(_) | Target::Swatch(_) | Target::VolDown | Target::VolUp
                | Target::MusicRow(_) | Target::TrackRow(_) | Target::TrackBack),
        }
    }

    pub fn update(&mut self, inp: &Input) -> Action {
        let before = (self.list, self.hover, self.pressed, self.settings, self.color, self.pointer.is_some(), self.music_panel, self.nav);
        let act = self.update_inner(inp);
        if before != (self.list, self.hover, self.pressed, self.settings, self.color, self.pointer.is_some(), self.music_panel, self.nav) {
            self.dirty = true;
        }
        act
    }

    fn nav_step(&mut self, down: u32, held: u32) -> u32 {
        let nav = bit::UP | bit::DOWN | bit::LEFT | bit::RIGHT;
        if down & nav != 0 {
            self.repeat = 0;
            down & nav
        } else if held & nav != 0 {
            self.repeat += 1;
            if self.repeat > REPEAT_DELAY && self.repeat % REPEAT_EVERY == 0 { held & nav } else { 0 }
        } else {
            self.repeat = 0;
            0
        }
    }

    fn update_inner(&mut self, inp: &Input) -> Action {
        let moved = match (self.pointer, inp.pointer) {
            (Some(a), Some(b)) => (a.0 - b.0).abs() >= 0.5 || (a.1 - b.1).abs() >= 0.5,
            (None, Some(_)) => true,
            _ => false,
        };
        if moved {
            self.dirty = true;
        }
        self.pointer = inp.pointer;
        // Mission 111: Directional -> Pointer only after a deliberate move away from the anchor (as mapping.rs).
        if self.nav == mapping::Nav::Directional {
            match (inp.pointer, self.anchor) {
                (None, _) => self.anchor = None,
                (Some(p), None) => self.anchor = Some(p),
                (Some(p), Some(a)) => {
                    if (p.0 - a.0).hypot(p.1 - a.1) > mapping::POINTER_SWITCH_PX {
                        self.nav = mapping::Nav::Pointer;
                        self.anchor = None;
                        self.dirty = true;
                    }
                }
            }
        }
        // The hover target is recomputed every frame from the live pointer and only exists in pointer mode: it is
        // never remembered, so A can never act on an item the pointer has left.
        self.hover = match (self.nav, inp.pointer) {
            (mapping::Nav::Pointer, Some((x, y))) => self.hit(x, y),
            _ => Target::None,
        };
        if inp.down & bit::HOME != 0 {
            return Action::Exit;
        }
        let dirs = bit::UP | bit::DOWN | bit::LEFT | bit::RIGHT;
        if inp.down & dirs != 0 {
            self.anchor = inp.pointer;
            if self.nav == mapping::Nav::Pointer && self.drag.is_none() {
                // Pointer -> Directional: this press only switches and reveals the focus (the item last under the
                // pointer); it neither moves it nor changes a value.
                self.nav = mapping::Nav::Directional;
                self.hover = Target::None;
                self.pressed = None;
                self.repeat = 0;
                self.dirty = true;
                return Action::None;
            }
        }
        if self.settings.is_some() {
            return self.update_settings(inp, moved);
        }
        // Pointer mode: the game under the pointer is the selection (every frame, so a list scrolled under a still
        // pointer follows it). Over anything else nothing is highlighted (see Browser::row_highlight).
        if self.nav == mapping::Nav::Pointer && self.drag.is_none() {
            if let Target::Row(slot) = self.hover {
                self.list.sel = self.list.top + slot;
            }
        }
        let a_down = inp.down & bit::A != 0;
        let a_held = inp.held & bit::A != 0;
        if a_down {
            self.a_repeat = 0;
            match self.hover {
                Target::Handle => {
                    let h = self.handle_rect();
                    self.drag = inp.pointer.map(|(_, y)| y - h.y);
                    self.pressed = Some(Target::Handle);
                }
                Target::Up | Target::Down | Target::TrackAbove | Target::TrackBelow => {
                    self.pressed = Some(self.hover);
                    self.scroll_action(self.hover);
                }
                Target::Row(_) | Target::Settings | Target::Exit => self.pressed = Some(self.hover),
                // Mission 111: directional navigation: A plays the focused game. Pointer mode with nothing selectable
                // under the pointer: A does nothing (until M110 it played the game last pointed at).
                _ => {
                    if self.nav == mapping::Nav::Directional && self.list.count > 0 {
                        return Action::Launch(self.list.sel, false);
                    }
                }
            }
        } else if a_held {
            if let (Some(grab), Some((_, y))) = (self.drag, inp.pointer) {
                let t = self.layout.track();
                let (_, len) = self.list.handle(t.h, self.layout.min_handle);
                let room = t.h - len;
                if room > 0.0 {
                    self.list.set_scroll_pos((y - grab - t.y) / room);
                }
            } else if let Some(p @ (Target::Up | Target::Down | Target::TrackAbove | Target::TrackBelow)) = self.pressed {
                self.a_repeat += 1;
                if self.a_repeat > REPEAT_DELAY && self.a_repeat % REPEAT_EVERY == 0 && self.hover == p {
                    self.scroll_action(p);
                }
            }
        } else if let Some(p) = self.pressed.take() {
            // Released: act if still over the same target.
            self.drag = None;
            let same = self.hover == p;
            match p {
                Target::Row(slot) if same && self.list.top + slot < self.list.count => {
                    self.list.sel = self.list.top + slot;
                    return Action::Launch(self.list.sel, false);
                }
                Target::Settings if same => {
                    self.settings = Some(0);
                    self.message = None;
                }
                Target::Exit if same => return Action::Exit,
                _ => {}
            }
        }
        if inp.down & bit::PLUS != 0 && self.list.count > 0 && self.row_highlight() {
            return Action::Launch(self.list.sel, true);
        }
        if inp.down & bit::TWO != 0 {
            return Action::Rescan;
        }
        if inp.down & bit::ONE != 0 {
            self.settings = Some(0);
            return Action::None;
        }
        let step = self.nav_step(inp.down, inp.held);
        if step & bit::UP != 0 {
            self.list.step(-1);
        } else if step & bit::DOWN != 0 {
            self.list.step(1);
        } else if step & bit::LEFT != 0 {
            self.list.page(-1);
        } else if step & bit::RIGHT != 0 {
            self.list.page(1);
        }
        Action::None
    }

    fn scroll_action(&mut self, t: Target) {
        match t {
            Target::Up => self.list.scroll_by(-1),
            Target::Down => self.list.scroll_by(1),
            Target::TrackAbove => self.list.scroll_by(-(self.list.rows as i32)),
            Target::TrackBelow => self.list.scroll_by(self.list.rows as i32),
            _ => {}
        }
    }

    /// Mission 88: Settings > Music: On <-> Off.
    fn toggle_music(&mut self) -> Action {
        self.music.enabled = !self.music.enabled;
        self.dirty = true;
        Action::MusicChanged(self.music)
    }
    /// Mission 88: Settings > Music Volume one step (5 %) up or down, never below 0 or above 100.
    fn step_volume(&mut self, up: bool) -> Action {
        match self.music.stepped(up) {
            Some(m) => {
                self.music = m;
                self.dirty = true;
                Action::MusicChanged(m)
            }
            None => Action::None,
        }
    }
    fn update_settings(&mut self, inp: &Input, moved: bool) -> Action {
        if self.dev.is_some() {
            return self.update_dev(inp);
        }
        if self.music_panel.is_some() {
            return self.update_music(inp, moved);
        }
        if inp.down & bit::TWO != 0 {
            return Action::DevOpen; // Mission 141 (H)
        }
        let _ = moved;
        let mut row = self.settings.unwrap_or(0);
        if self.nav == mapping::Nav::Pointer {
            match self.hover {
                Target::SetRow(i) => row = i,
                Target::Swatch(_) => row = 0,
                Target::VolDown | Target::VolUp => row = ROW_VOLUME,
                _ => {}
            }
        }
        let step = self.nav_step(inp.down, inp.held);
        if step & bit::UP != 0 {
            row = (row + SETTINGS_ROWS.len() - 1) % SETTINGS_ROWS.len();
        } else if step & bit::DOWN != 0 {
            row = (row + 1) % SETTINGS_ROWS.len();
        }
        self.settings = Some(row);
        if inp.down & (bit::B | bit::ONE) != 0 {
            self.settings = None;
            return Action::None;
        }
        if row == 0 && step & (bit::LEFT | bit::RIGHT) != 0 {
            self.color = self.color.cycled(if step & bit::LEFT != 0 { -1 } else { 1 });
            return Action::ColorChanged(self.color);
        }
        if row == 1 && step & (bit::LEFT | bit::RIGHT) != 0 {
            return self.step_theme(if step & bit::LEFT != 0 { -1 } else { 1 });
        }
        if row == ROW_MUSIC && step & (bit::LEFT | bit::RIGHT) != 0 {
            return self.toggle_music();
        }
        if row == ROW_VOLUME && step & (bit::LEFT | bit::RIGHT) != 0 {
            return self.step_volume(step & bit::RIGHT != 0);
        }
        if inp.down & bit::A != 0 {
            if let Target::Swatch(i) = self.hover {
                self.color = COLORS[i];
                return Action::ColorChanged(self.color);
            }
            match self.hover {
                Target::VolDown => return self.step_volume(false),
                Target::VolUp => return self.step_volume(true),
                _ => {}
            }
            match (self.nav == mapping::Nav::Pointer, self.hover) {
                // Pointer mode: A outside the panel closes it (the panel's documented default); inside the panel but
                // on no row it does nothing.
                (true, Target::None) => {
                    self.settings = None;
                    return Action::None;
                }
                (true, Target::Panel) => return Action::None,
                _ => {}
            }
            match row {
                0 => {
                    self.color = self.color.cycled(1);
                    return Action::ColorChanged(self.color);
                }
                1 => return self.step_theme(1),
                2 => {
                    self.settings = None;
                    return Action::Classic;
                }
                ROW_MUSIC => return self.toggle_music(),
                // A on the row itself (D-pad): one step up (the - button or LEFT turns it down).
                ROW_VOLUME => return self.step_volume(true),
                ROW_PLAYER => {
                    self.music_panel = Some(MusicPanel::Main(0));
                    return Action::None;
                }
                _ => self.settings = None,
            }
        }
        Action::None
    }
}

impl Browser {
    /// Mission 141 (H): Developer Settings input. UP/DOWN: row; LEFT/RIGHT (or A on a setting): change its value;
    /// A on Restore Defaults / Save / Back; B (or 1, 2): back to Settings (unsaved changes are dropped, with a note).
    fn update_dev(&mut self, inp: &Input) -> Action {
        let step = self.nav_step(inp.down, inp.held);
        if step != 0 || inp.down != 0 {
            self.dirty = true;
        }
        let Some(d) = self.dev.as_mut() else { return Action::None };
        let n = d.rows.len();
        if step & bit::UP != 0 {
            d.list.step(-1);
        } else if step & bit::DOWN != 0 {
            d.list.step(1);
        }
        let back = inp.down & (bit::B | bit::ONE | bit::TWO) != 0;
        let sel = d.list.sel;
        let lr = step & (bit::LEFT | bit::RIGHT);
        let a = inp.down & bit::A != 0;
        if sel < n && (lr != 0 || a) {
            let r = &mut d.rows[sel];
            let k = r.choices.len().max(1);
            r.cur = (r.cur + if lr & bit::LEFT != 0 { k - 1 } else { 1 }) % k;
            d.changed = true;
            return Action::None;
        }
        let act = if a { sel.checked_sub(n) } else { None };
        if back || act == Some(3) {
            let dropped = d.changed;
            self.dev = None;
            if dropped {
                self.message = Some("Developer Settings: changes not saved".into());
            }
            return Action::None;
        }
        match act {
            Some(0) => {
                for r in d.rows.iter_mut() {
                    r.cur = r.default;
                }
                d.changed = true;
                Action::None
            }
            Some(1) => Action::DevSave,
            Some(2) => Action::DevBundle,
            _ => Action::None,
        }
    }

    /// Mission 89: Settings > Music Player input (D-pad, pointer, A, B, LEFT / RIGHT). B goes back one page.
    fn update_music(&mut self, inp: &Input, moved: bool) -> Action {
        let step = self.nav_step(inp.down, inp.held);
        let a = inp.down & bit::A != 0;
        let back = inp.down & (bit::B | bit::ONE) != 0;
        let n = self.music_names.len();
        match self.music_panel {
            Some(MusicPanel::Main(mut row)) => {
                let _ = moved;
                if self.nav == mapping::Nav::Pointer {
                    if let Target::MusicRow(i) = self.hover {
                        row = i;
                    }
                }
                if step & bit::UP != 0 {
                    row = (row + MUSIC_ROWS.len() - 1) % MUSIC_ROWS.len();
                } else if step & bit::DOWN != 0 {
                    row = (row + 1) % MUSIC_ROWS.len();
                }
                self.music_panel = Some(MusicPanel::Main(row));
                if back {
                    self.music_panel = None;
                    self.settings = Some(ROW_PLAYER);
                    return Action::None;
                }
                let lr = step & (bit::LEFT | bit::RIGHT);
                if lr != 0 {
                    return match row {
                        MROW_SHUFFLE => self.music_cmd_shuffle(),
                        MROW_PAUSE => self.music_cmd_pause(),
                        MROW_PREV | MROW_NEXT => Action::Music(if lr & bit::LEFT != 0 { MusicCmd::Previous } else { MusicCmd::Next }),
                        _ => Action::None,
                    };
                }
                if a {
                    match (self.nav == mapping::Nav::Pointer, self.hover) {
                        (true, Target::None) => {
                            self.music_panel = None;
                            self.settings = Some(ROW_PLAYER);
                            return Action::None;
                        }
                        (true, Target::Panel) => return Action::None,
                        _ => {}
                    }
                    return match row {
                        MROW_SHUFFLE => self.music_cmd_shuffle(),
                        MROW_PAUSE => self.music_cmd_pause(),
                        MROW_PREV => Action::Music(MusicCmd::Previous),
                        MROW_NEXT => Action::Music(MusicCmd::Next),
                        MROW_TRACKS => {
                            let sel = self.music_now.filter(|i| *i < n).unwrap_or(0);
                            self.music_panel = Some(MusicPanel::Tracks(ListState::new(n, sel, TRACK_ROWS), n == 0));
                            Action::None
                        }
                        _ => {
                            self.music_panel = None;
                            self.settings = Some(ROW_PLAYER);
                            Action::None
                        }
                    };
                }
                Action::None
            }
            Some(MusicPanel::Tracks(mut l, mut on_back)) => {
                l.count = n;
                l.clamp();
                if n == 0 {
                    on_back = true;
                }
                if self.nav == mapping::Nav::Pointer {
                    match self.hover {
                        Target::TrackRow(slot) if l.top + slot < n => {
                            l.sel = l.top + slot;
                            on_back = false;
                        }
                        Target::TrackBack => on_back = true,
                        _ => {}
                    }
                }
                // UP / DOWN walk the tracks and then Back (wrapping); LEFT / RIGHT turn pages.
                let mut idx = if on_back { n } else { l.sel };
                if step & bit::UP != 0 {
                    idx = (idx + n) % (n + 1);
                } else if step & bit::DOWN != 0 {
                    idx = (idx + 1) % (n + 1);
                }
                if step & (bit::UP | bit::DOWN) != 0 {
                    on_back = idx == n;
                    if !on_back {
                        l.sel = idx;
                        l.ensure_visible();
                    }
                }
                if step & (bit::LEFT | bit::RIGHT) != 0 && n > 0 {
                    l.page(if step & bit::LEFT != 0 { -1 } else { 1 });
                    on_back = false;
                }
                self.music_panel = Some(MusicPanel::Tracks(l, on_back));
                if back {
                    self.music_panel = Some(MusicPanel::Main(MROW_TRACKS));
                    return Action::None;
                }
                if a {
                    match (self.nav == mapping::Nav::Pointer, self.hover) {
                        (_, Target::TrackPageUp) => {
                            l.scroll_by(-(TRACK_ROWS as i32));
                            self.music_panel = Some(MusicPanel::Tracks(l, on_back));
                            return Action::None;
                        }
                        (_, Target::TrackPageDown) => {
                            l.scroll_by(TRACK_ROWS as i32);
                            self.music_panel = Some(MusicPanel::Tracks(l, on_back));
                            return Action::None;
                        }
                        (true, Target::None) => {
                            self.music_panel = Some(MusicPanel::Main(MROW_TRACKS));
                            return Action::None;
                        }
                        (true, Target::Panel) => return Action::None,
                        _ => {}
                    }
                    if on_back {
                        self.music_panel = Some(MusicPanel::Main(MROW_TRACKS));
                        return Action::None;
                    }
                    if l.sel < n {
                        self.music_now = Some(l.sel);
                        self.music_paused = false;
                        self.dirty = true;
                        return Action::Music(MusicCmd::Select(l.sel));
                    }
                }
                Action::None
            }
            None => Action::None,
        }
    }
    fn music_cmd_shuffle(&mut self) -> Action {
        self.music_shuffle = !self.music_shuffle;
        self.dirty = true;
        Action::Music(MusicCmd::Shuffle(self.music_shuffle))
    }
    fn music_cmd_pause(&mut self) -> Action {
        if self.music_names.is_empty() {
            self.message = Some("No MP3 files found in SD:/wiiflash/music".into());
            self.dirty = true;
            return Action::None;
        }
        self.music_paused = !self.music_paused;
        self.dirty = true;
        Action::Music(MusicCmd::Pause(self.music_paused))
    }
}

// ------------------------------------------------------------------ text
pub struct Glyph {
    pub adv16: u16,
    pub x: i16,
    pub y: i16,
    pub w: u16,
    pub h: u16,
    pub off: u32,
}
pub struct Font {
    pub px: u8,
    pub ascent: i16,
    pub descent: i16,
    pub data: &'static [u8],
    pub glyphs: [Glyph; 95],
}
pub fn small_font() -> &'static Font {
    &font::SMALL
}
pub fn large_font() -> &'static Font {
    &font::LARGE
}
impl Font {
    fn glyph(&self, c: char) -> &Glyph {
        let i = if (' '..='~').contains(&c) { c as usize - 0x20 } else { '?' as usize - 0x20 };
        &self.glyphs[i]
    }
    pub fn height(&self) -> u32 {
        (self.ascent + self.descent) as u32
    }
    pub fn width(&self, s: &str) -> u32 {
        let adv: u32 = s.chars().map(|c| self.glyph(c).adv16 as u32).sum();
        adv.div_ceil(16)
    }
    /// `s`, or its longest prefix + "..." that fits `max_w` pixels.
    pub fn fit(&self, s: &str, max_w: u32) -> String {
        if self.width(s) <= max_w {
            return s.to_string();
        }
        let mut t: String = s.to_string();
        while !t.is_empty() {
            t.pop();
            let cand = format!("{}...", t.trim_end());
            if self.width(&cand) <= max_w {
                return cand;
            }
        }
        "...".into()
    }
    /// Greedy word wrap into at most `max_lines` lines (the last one shortened with "...").
    pub fn wrap(&self, s: &str, max_w: u32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let mut cur = String::new();
        for word in s.split(' ') {
            let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if self.width(&cand) <= max_w || cur.is_empty() {
                cur = cand;
            } else {
                lines.push(std::mem::take(&mut cur));
                cur = word.to_string();
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        if lines.len() > max_lines {
            let rest = lines[max_lines - 1..].join(" ");
            lines.truncate(max_lines - 1);
            lines.push(rest);
        }
        lines.into_iter().map(|l| self.fit(&l, max_w)).collect()
    }
    /// Premultiplied white coverage image (w, h multiples of 4).
    pub fn rasterize(&self, s: &str) -> (Vec<u8>, u32, u32) {
        let w = (self.width(s) + 2).next_multiple_of(4).max(4);
        let h = self.height().next_multiple_of(4);
        let mut img = vec![0u8; (w * h * 4) as usize];
        let mut pen16 = 16u32; // 1 px left margin
        for c in s.chars() {
            let g = self.glyph(c);
            let gx = (pen16 as i32 + 8) / 16 + g.x as i32;
            for yy in 0..g.h as i32 {
                for xx in 0..g.w as i32 {
                    let (px, py) = (gx + xx, g.y as i32 + yy);
                    if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
                        continue;
                    }
                    let cov = self.data[g.off as usize + (yy * g.w as i32 + xx) as usize];
                    let i = ((py as u32 * w + px as u32) * 4) as usize;
                    let v = img[i].saturating_add(cov);
                    img[i..i + 4].copy_from_slice(&[v, v, v, v]);
                }
            }
            pen16 += g.adv16 as u32;
        }
        (img, w, h)
    }
}

/// ASCII only (other characters as '?'), as the M76 list did.
pub fn ascii(s: &str) -> String {
    s.chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect()
}

/// List label of a game file: the file name without ".swf"; USB entries are marked.
pub fn display_name(file_name: &str, root: &str) -> String {
    let stem = if file_name.len() > 4 && file_name[file_name.len() - 4..].eq_ignore_ascii_case(".swf") { &file_name[..file_name.len() - 4] } else { file_name };
    let stem = ascii(stem);
    if root == "SD" { stem } else { format!("{stem} ({root})") }
}

pub struct Entry {
    /// Full name (display_name), used in the preview panel.
    pub label: String,
    /// Second line in the preview panel, e.g. "1234 KiB - SD card".
    pub detail: String,
    /// Row text: `label` shortened once to the list width (not every frame).
    pub row: String,
}
impl Entry {
    pub fn new(label: String, detail: String, layout: &Layout) -> Self {
        let row = small_font().fit(&label, (layout.list.w - 20.0).max(10.0) as u32);
        Self { label, detail, row }
    }
}

// ------------------------------------------------------------------ preview images
pub const PREVIEW_MAX_FILE: u64 = 2 << 20;
pub const PREVIEW_MAX_DIM: u32 = 2048;
/// Decodes a PNG / JPEG / GIF with Ruffle's own decoder (the one used for SWF bitmaps) and box-downscales it to fit
/// `max_w` x `max_h` (aspect kept, never enlarged here). Returns premultiplied RGBA.
pub fn prepare_preview(bytes: &[u8], max_w: u32, max_h: u32) -> Result<(Vec<u8>, u32, u32), String> {
    let (w, h) = ruffle_render::utils::decode_define_bits_jpeg_dimensions(bytes).map_err(|e| format!("not a PNG/JPEG/GIF ({e})"))?;
    if w == 0 || h == 0 || w > PREVIEW_MAX_DIM || h > PREVIEW_MAX_DIM {
        return Err(format!("image {w} x {h} is larger than {PREVIEW_MAX_DIM} x {PREVIEW_MAX_DIM}"));
    }
    let bmp = ruffle_render::utils::decode_define_bits_jpeg(bytes, None).map_err(|e| format!("decode failed ({e})"))?;
    let (w, h) = (bmp.width(), bmp.height());
    let rgba: Vec<u8> = match bmp.format() {
        ruffle_render::bitmap::BitmapFormat::Rgba => bmp.data().to_vec(),
        ruffle_render::bitmap::BitmapFormat::Rgb => bmp.data().chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        f => return Err(format!("unsupported pixel format {f:?}")),
    };
    Ok(fit_box(&rgba, w, h, max_w, max_h))
}
/// Box downscale (average of covered source pixels) so the image fits; smaller images are returned unchanged.
pub fn fit_box(rgba: &[u8], w: u32, h: u32, max_w: u32, max_h: u32) -> (Vec<u8>, u32, u32) {
    let k = (max_w as f32 / w as f32).min(max_h as f32 / h as f32);
    if k >= 1.0 {
        return (rgba[..(w * h * 4) as usize].to_vec(), w, h);
    }
    let nw = ((w as f32 * k).round() as u32).clamp(1, max_w);
    let nh = ((h as f32 * k).round() as u32).clamp(1, max_h);
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        let (sy0, sy1) = (y * h / nh, ((y + 1) * h / nh).max(y * h / nh + 1));
        for x in 0..nw {
            let (sx0, sx1) = (x * w / nw, ((x + 1) * w / nw).max(x * w / nw + 1));
            let mut acc = [0u32; 4];
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let i = ((sy * w + sx) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += rgba[i + c] as u32;
                    }
                }
            }
            let n = (sy1 - sy0) * (sx1 - sx0);
            let o = ((y * nw + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = ((acc[c] + n / 2) / n) as u8;
            }
        }
    }
    (out, nw, nh)
}
/// The artwork: must decode to exactly the layout's canvas (640 x 480 or 854 x 480). One GX RGBA8 texture
/// (1,228,800 or 1,643,520 bytes; the tiling pads 854 to 856), no other copy kept.
pub fn background_texture(png: &[u8], w: u32, h: u32) -> Result<TexImage, String> {
    let (dw, dh) = ruffle_render::utils::decode_define_bits_jpeg_dimensions(png).map_err(|e| format!("background is not a PNG ({e})"))?;
    if (dw as u32, dh as u32) != (w, h) {
        return Err(format!("background is {dw} x {dh}, expected {w} x {h}"));
    }
    let bmp = ruffle_render::utils::decode_define_bits_jpeg(png, None).map_err(|e| format!("background decode failed ({e})"))?;
    if (bmp.width(), bmp.height()) != (w, h) {
        return Err(format!("background is {} x {}, expected {w} x {h}", bmp.width(), bmp.height()));
    }
    // Mission 155.1 (C1): the decoder gives an EMPTY image for a damaged PNG (a bad read): not a theme picture
    let px = (w * h) as usize * if bmp.format() == ruffle_render::bitmap::BitmapFormat::Rgb { 3 } else { 4 };
    if bmp.data().len() < px {
        return Err(format!("background is damaged ({} of {px} bytes decoded)", bmp.data().len()));
    }
    let t = match bmp.format() {
        ruffle_render::bitmap::BitmapFormat::Rgb => TexImage::from_rgb(bmp.data(), w, h),
        ruffle_render::bitmap::BitmapFormat::Rgba => TexImage::from_rgba(bmp.data(), w, h),
        f => return Err(format!("unsupported background pixel format {f:?}")),
    };
    t.ok_or_else(|| format!("not enough memory for the {w} x {h} background texture"))
}

// ------------------------------------------------------------------ renderer
struct Label {
    text: String,
    large: bool,
    tex: TexImage,
    last_used: u64,
}

pub struct Renderer {
    /// Mission 79: the theme image for this canvas; None = plain black background with the fallback skin.
    bg: Option<TexImage>,
    /// Canvas (design space) the view is fitted to: 640 x 480 or 854 x 480.
    canvas: (f32, f32),
    labels: Vec<Label>,
    preview: Option<TexImage>,
    frame: u64,
    verts: Vec<GxVertex>,
    /// Texture texels sampled 1:1 (point sampling keeps the artwork and text exact).
    exact: bool,
    view: View,
    pub frames_drawn: u64,
}

const MAX_LABELS: usize = 48;
const LABELS_KEPT: usize = 28;
const TEXT_DARK: [u8; 3] = [28, 30, 36];
const TEXT_LIGHT: [u8; 3] = [236, 238, 242];
const TEXT_GREY: [u8; 3] = [110, 114, 124];

impl Renderer {
    /// `bg` is the active layout's artwork; its size is the canvas (640 x 480 or 854 x 480).
    pub fn new<D: GxDevice>(dev: &mut D, bg: TexImage) -> Self {
        let canvas = (bg.w, bg.h);
        Self::with_canvas(dev, canvas, Some(bg))
    }
    /// Mission 79: the view always follows the active layout's canvas, with or without a theme image.
    pub fn with_canvas<D: GxDevice>(dev: &mut D, canvas: (u32, u32), bg: Option<TexImage>) -> Self {
        let (lw, lh) = dev.dims();
        let view = View::fit(lw as f32, lh as f32, canvas.0 as f32, canvas.1 as f32);
        let exact = view.s == 1.0 && (dev.pixel_scale_x() - 1.0).abs() < 1e-6;
        let mut r = Self { bg: None, canvas: (canvas.0 as f32, canvas.1 as f32), labels: Vec::new(), preview: None, frame: 0, verts: Vec::with_capacity(1024), exact, view, frames_drawn: 0 };
        r.set_background(dev, bg);
        r
    }
    /// Mission 79: replace the theme image. A texture of another size is refused (never stretched): plain black.
    pub fn set_background<D: GxDevice>(&mut self, dev: &mut D, bg: Option<TexImage>) {
        self.bg = None; // the old texture is freed before the caller decodes a new one
        if let Some(t) = bg.filter(|t| (t.w as f32, t.h as f32) == self.canvas) {
            dev.flush(&t.data);
            self.bg = Some(t);
        }
    }
    /// Free the current theme image now (before a new one is decoded, so two never coexist).
    pub fn drop_background(&mut self) {
        self.bg = None;
    }
    pub fn has_background(&self) -> bool {
        self.bg.is_some()
    }
    pub fn view(&self) -> View {
        self.view
    }
    /// Premultiplied RGBA, already fitted to the preview area. None = fallback text.
    pub fn set_preview<D: GxDevice>(&mut self, dev: &mut D, img: Option<(&[u8], u32, u32)>) {
        self.preview = None; // free the old one first
        if let Some((rgba, w, h)) = img {
            if let Some(t) = TexImage::from_rgba(rgba, w, h) {
                dev.flush(&t.data);
                self.preview = Some(t);
            }
        }
    }
    pub fn has_preview(&self) -> bool {
        self.preview.is_some()
    }
    pub fn bytes(&self) -> usize {
        self.bg.as_ref().map_or(0, |b| b.data.len()) + self.preview.as_ref().map_or(0, |p| p.data.len()) + self.labels.iter().map(|l| l.tex.data.len()).sum::<usize>()
    }

    fn label<D: GxDevice>(&mut self, dev: &mut D, text: &str, large: bool) -> Option<usize> {
        if let Some(i) = self.labels.iter().position(|l| l.large == large && l.text == text) {
            self.labels[i].last_used = self.frame;
            return Some(i);
        }
        if self.labels.len() >= MAX_LABELS {
            // Drop the least recently used label.
            let (i, _) = self.labels.iter().enumerate().min_by_key(|(_, l)| l.last_used)?;
            if self.labels[i].last_used == self.frame {
                return None; // everything is in use this frame (cannot happen with the fixed screens)
            }
            self.labels.swap_remove(i);
        }
        let f = if large { large_font() } else { small_font() };
        let (img, w, h) = f.rasterize(text);
        let tex = TexImage::from_rgba(&img, w, h)?;
        dev.flush(&tex.data);
        self.labels.push(Label { text: text.to_string(), large, tex, last_used: self.frame });
        Some(self.labels.len() - 1)
    }

    fn params(&self) -> DrawParams {
        let mut p = DrawParams::new(self.view.matrix());
        p.blend = blend::NORMAL;
        p
    }
    fn draw_textured<D: GxDevice>(&self, dev: &mut D, tex: &TexImage, x: f32, y: f32, w: f32, h: f32, tint: [u8; 3], linear: bool) {
        let mut p = self.params();
        p.blend = blend::PREMULTIPLIED;
        p.tex = tex.data.as_ptr();
        p.tex_w = tex.w as u16;
        p.tex_h = tex.h as u16;
        p.linear = linear as u8;
        p.mul = [tint[0] as i16, tint[1] as i16, tint[2] as i16, 255];
        // Texture coordinates follow the design-space position: s = (X - x) / w, t = (Y - y) / h.
        p.tm = [1.0 / w, 0.0, -x / w, 0.0, 1.0 / h, -y / h];
        let c = [255; 4];
        let v = |x, y| GxVertex { x, y, rgba: c };
        let q = [v(x, y), v(x + w, y), v(x + w, y + h), v(x, y), v(x + w, y + h), v(x, y + h)];
        dev.draw(&p, Verts::Direct(&q));
    }
    /// Text at (x, y) = top-left of the line box, `align` 0 left, 1 centre, 2 right of x.
    fn text<D: GxDevice>(&mut self, dev: &mut D, s: &str, large: bool, x: f32, y: f32, align: u8, color: [u8; 3]) {
        let Some(i) = self.label(dev, s, large) else { return };
        let f = if large { large_font() } else { small_font() };
        let tw = f.width(s) as f32;
        let x = match align {
            1 => x - tw / 2.0,
            2 => x - tw,
            _ => x,
        }
        .round()
            - 1.0;
        let tex = &self.labels[i].tex;
        self.draw_textured(dev, tex, x, y.round(), tex.w as f32, tex.h as f32, color, !self.exact);
    }
    fn flush_verts<D: GxDevice>(&mut self, dev: &mut D) {
        if !self.verts.is_empty() {
            let p = self.params();
            dev.draw(&p, Verts::Direct(&self.verts));
            self.verts.clear();
        }
    }

    pub fn draw<D: GxDevice>(&mut self, dev: &mut D, b: &Browser, entries: &[Entry]) {
        self.frame += 1;
        let clear = [0, 0, 0, 255];
        let passes = dev.frame_passes().max(1);
        dev.begin_frame(clear);
        for pass in 0..passes {
            if pass > 0 {
                dev.next_pass(clear);
            }
            self.draw_all(dev, b, entries);
        }
        dev.end_frame();
        self.frames_drawn += 1;
    }

    fn draw_all<D: GxDevice>(&mut self, dev: &mut D, b: &Browser, entries: &[Entry]) {
        let l = &b.layout;
        // Mission 78: ONE accent colour (the saved Selection Highlight Color) for the selection, both panel borders,
        // the button glows, the scrollbar handle accents and the settings panel.
        let col = b.color.rgb();
        // 1. theme artwork, or (Mission 79) the plain fallback: black background, neutral panels, track and buttons
        match &self.bg {
            Some(bg) => self.draw_textured(dev, bg, 0.0, 0.0, bg.w as f32, bg.h as f32, [255; 3], !self.exact),
            None => {
                plain_skin(&mut self.verts, l);
                self.flush_verts(dev);
                let lf = large_font().height() as f32;
                let top = l.list_border.unwrap_or(l.list).y.min(l.preview_border.unwrap_or(l.preview).y);
                self.text(dev, "SWFii - Choose Game", true, l.list_border.unwrap_or(l.list).x + 4.0, ((top - lf) / 2.0).max(4.0), 0, TEXT_LIGHT);
                for (r, s) in [(l.settings, "Settings"), (l.exit, "Exit")] {
                    self.text(dev, s, true, r.x + r.w / 2.0, r.y + (r.h - lf) / 2.0, 1, TEXT_LIGHT);
                }
            }
        }
        // 1b. Mission 78: dynamic rounded accent borders over the artwork's neutral panel borders
        for (r, glow) in l.borders() {
            panel_border(&mut self.verts, r, col, glow);
        }
        self.flush_verts(dev);
        // 2. selection highlight (under the text), inside the list panel
        if b.list.count > 0 && b.list.sel >= b.list.top && b.list.sel < b.list.top + l.rows && b.row_highlight() {
            let r = l.row_rect(b.list.sel - b.list.top).inset(5.0, 3.0);
            selection_shape(&mut self.verts, r, col);
            self.flush_verts(dev);
        }
        // 3. game names
        let text_x = l.list.x + 10.0;
        let max_w = (l.list.w - 20.0).max(10.0) as u32;
        let fh = small_font().height() as f32;
        if entries.is_empty() {
            let lines = ["No SWF games found.", "Copy .swf files to", "SD:/wiiflash/games/", "then press 2 to rescan."];
            for (i, s) in lines.iter().enumerate() {
                let y = l.row_rect(i + 1).y + (l.row_h - fh) / 2.0;
                self.text(dev, s, false, l.list.x + l.list.w / 2.0, y, 1, TEXT_DARK);
            }
        }
        for slot in 0..l.rows {
            let i = b.list.top + slot;
            let Some(e) = entries.get(i) else { break };
            let y = l.row_rect(slot).y + (l.row_h - fh) / 2.0;
            if small_font().width(&e.row) <= max_w {
                self.text(dev, &e.row, false, text_x, y, 0, TEXT_DARK);
            } else {
                let s = small_font().fit(&e.row, max_w);
                self.text(dev, &s, false, text_x, y, 0, TEXT_DARK);
            }
        }
        // 4. scrollbar handle (the track is part of the artwork); none when the list cannot scroll
        if b.handle_visible() {
            let h = b.handle_rect();
            let hot = matches!(b.hover, Target::Handle) || b.drag.is_some();
            handle_shape(&mut self.verts, h, hot, col);
            self.flush_verts(dev);
        }
        // 5. button glows
        for (t, r, pill) in [(Target::Up, l.up, false), (Target::Down, l.down, false), (Target::Settings, l.settings, true), (Target::Exit, l.exit, true)] {
            let pressed = b.pressed == Some(t) && b.hover == t;
            if b.settings.is_none() && (b.hover == t || pressed) {
                button_glow(&mut self.verts, r, if pill { r.h / 2.0 } else { 7.0 }, col, pressed);
            }
        }
        self.flush_verts(dev);
        // 6. preview
        let inner = l.preview_inner();
        if let Some(pv) = &self.preview {
            let k = (inner.w / pv.w as f32).min(inner.h / pv.h as f32).min(2.0);
            let (w, h) = ((pv.w as f32 * k).round(), (pv.h as f32 * k).round());
            let (x, y) = ((inner.x + (inner.w - w) / 2.0).round(), (inner.y + (inner.h - h) / 2.0).round());
            let linear = !(self.exact && k == 1.0);
            self.draw_textured(dev, pv, x, y, w, h, [255; 3], linear);
        } else if let Some(e) = entries.get(b.list.sel) {
            let lf = large_font();
            let lines = lf.wrap(&e.label, inner.w as u32 - 8, 4);
            let lh = lf.height() as f32;
            let total = lines.len() as f32 * lh + 8.0 + 2.0 * fh;
            let mut y = inner.y + (inner.h - total) / 2.0;
            let cx = inner.x + inner.w / 2.0;
            for line in &lines {
                self.text(dev, line, true, cx, y, 1, TEXT_DARK);
                y += lh;
            }
            y += 8.0;
            let d = small_font().fit(&e.detail, inner.w as u32 - 8);
            self.text(dev, &d, false, cx, y, 1, TEXT_GREY);
            self.text(dev, "No preview image", false, cx, y + fh, 1, TEXT_GREY);
        }
        // 7. status line between the panels and the buttons
        let status_y = (l.list.bottom().max(l.preview.bottom()) + l.settings.y.min(l.exit.y)) / 2.0 - fh / 2.0;
        let status = match &b.message {
            Some(m) => m.clone(),
            None if b.list.count > 0 => format!("{} of {}    A: Play (choose controller)    1: Settings    2: Rescan    HOME: Exit", b.list.sel + 1, b.list.count),
            None => "2: Rescan    HOME: Exit".into(),
        };
        let status = small_font().fit(&ascii(&status), (l.cw - 40.0) as u32);
        self.text(dev, &status, false, l.cw / 2.0, status_y, 1, [200, 202, 208]);
        // 8. settings panel
        if let Some(row) = b.settings {
            let panel = l.panel();
            push_rect(&mut self.verts, Rect::new(-200.0, -200.0, l.cw + 400.0, l.ch + 400.0), [0, 0, 0, 150]);
            round_fill(&mut self.verts, panel, 14.0, [24, 24, 28, 245], [10, 10, 12, 245]);
            round_ring(&mut self.verts, panel, 14.0, 0.0, 2.0, [col[0], col[1], col[2], 255], [col[0], col[1], col[2], 255]);
            if let Some(dp) = b.dev.as_ref() {
                // Mission 141 (H): Settings > Developer Settings (same frame).
                self.draw_dev_panel(dev, dp, panel, col, fh);
            } else if let Some(mp) = b.music_panel {
                // Mission 89: Settings > Music Player (same frame).
                self.draw_music_panel(dev, b, mp, panel, col, fh);
            } else {
            let r = settings_row_rect(panel, row);
            if b.panel_highlight() {
                selection_shape(&mut self.verts, r, col);
            }
            for i in 0..COLORS.len() {
                let s = swatch_rect(panel, i);
                let c = COLORS[i].rgb();
                round_fill(&mut self.verts, s, 5.0, [c[0], c[1], c[2], 255], [c[0], c[1], c[2], 255]);
                let edge = if COLORS[i] == b.color { [255, 255, 255, 255] } else { [70, 70, 76, 255] };
                round_ring(&mut self.verts, s, 5.0, if COLORS[i] == b.color { 3.0 } else { 1.0 }, 0.0, edge, edge);
                if b.hover == Target::Swatch(i) {
                    round_ring(&mut self.verts, s, 5.0, 0.0, 4.0, [c[0], c[1], c[2], 200], [c[0], c[1], c[2], 0]);
                }
            }
            // Mission 88: Music Volume - / + buttons (styled like the colour swatches' frames).
            let (minus, plus) = volume_rects(panel);
            for (t, s) in [(Target::VolDown, minus), (Target::VolUp, plus)] {
                round_fill(&mut self.verts, s, 5.0, [70, 72, 80, 255], [44, 46, 52, 255]);
                round_ring(&mut self.verts, s, 5.0, 1.0, 0.0, [150, 152, 160, 255], [150, 152, 160, 255]);
                if b.hover == t {
                    round_ring(&mut self.verts, s, 5.0, 0.0, 4.0, [col[0], col[1], col[2], 200], [col[0], col[1], col[2], 0]);
                }
            }
            self.flush_verts(dev);
            self.text(dev, "Settings", true, panel.x + panel.w / 2.0, panel.y + 12.0, 1, TEXT_LIGHT);
            for (i, s) in SETTINGS_ROWS.iter().enumerate() {
                let rr = settings_row_rect(panel, i);
                let y = rr.y + (rr.h - fh) / 2.0;
                self.text(dev, s, false, rr.x + 10.0, y, 0, TEXT_LIGHT);
            }
            let rr = settings_row_rect(panel, 0);
            self.text(dev, b.color.name(), false, swatch_rect(panel, 0).x - 10.0, rr.y + (rr.h - fh) / 2.0, 2, TEXT_LIGHT);
            let rr = settings_row_rect(panel, 1);
            if let Some(t) = b.themes.get(b.theme) {
                let t = small_font().fit(&ascii(t), (rr.w * 0.62) as u32);
                self.text(dev, &t, false, rr.right() - 10.0, rr.y + (rr.h - fh) / 2.0, 2, TEXT_LIGHT);
            }
            // Mission 88: music values.
            let rr = settings_row_rect(panel, ROW_MUSIC);
            let state = match (b.music.enabled, b.music_tracks) {
                (false, _) => "Off".to_string(),
                (true, 0) => "On (no MP3 files)".to_string(),
                (true, n) => format!("On ({n} track{})", if n == 1 { "" } else { "s" }),
            };
            self.text(dev, &state, false, rr.right() - 10.0, rr.y + (rr.h - fh) / 2.0, 2, TEXT_LIGHT);
            let rr = settings_row_rect(panel, ROW_VOLUME);
            let y = rr.y + (rr.h - fh) / 2.0;
            self.text(dev, &format!("{}%", b.music.volume), false, (minus.right() + plus.x) / 2.0, y, 1, TEXT_LIGHT);
            self.text(dev, "-", false, minus.x + minus.w / 2.0, minus.y + (minus.h - fh) / 2.0, 1, TEXT_LIGHT);
            self.text(dev, "+", false, plus.x + plus.w / 2.0, plus.y + (plus.h - fh) / 2.0, 1, TEXT_LIGHT);
            let help = ["A: Select    LEFT/RIGHT: Change    B: Back", "HOME menu in a game: display, audio, controls.", "2: Developer Settings"];
            for (i, s) in help.iter().enumerate() {
                self.text(dev, s, false, panel.x + panel.w / 2.0, panel.bottom() - 3.0 * fh - 6.0 + i as f32 * fh, 1, [170, 172, 180]);
            }
            // Mission 89: Settings > Music Player opens the player page.
            let rr = settings_row_rect(panel, ROW_PLAYER);
            self.text(dev, ">", false, rr.right() - 10.0, rr.y + (rr.h - fh) / 2.0, 2, TEXT_LIGHT);
            }
        }
        // 9. pointer (same arrow as the game renderer's cursor), in logical pixels, unscaled
        if let Some((x, y)) = b.pointer {
            let (lx, ly) = self.view.to_logical(x, y);
            let v = |dx: f32, dy: f32, c: [u8; 4]| GxVertex { x: dx, y: dy, rgba: c };
            let (k, w) = ([0, 0, 0, 255], [255, 255, 255, 255]);
            let verts = [v(-1., -2., k), v(15., 13., k), v(-1., 20., k), v(1., 2., w), v(11., 12., w), v(1., 16., w)];
            let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, lx, ly]);
            p.blend = blend::NORMAL;
            dev.draw(&p, Verts::Direct(&verts));
        }
        // Labels not used for a while are freed (fixed screens use far fewer than MAX_LABELS).
        // A screen needs at most about 26 labels; anything not drawn this frame is freed beyond that.
        if self.labels.len() > LABELS_KEPT {
            let f = self.frame;
            self.labels.retain(|l| l.last_used == f);
        }
    }
}

impl Renderer {
    /// Mission 141 (H): the Developer Settings page inside the Settings panel frame already drawn.
    fn draw_dev_panel<D: GxDevice>(&mut self, dev: &mut D, d: &DevPanel, panel: Rect, col: [u8; 3], fh: f32) {
        const HELP: [u8; 3] = [170, 172, 180];
        const CHANGED: [u8; 3] = [255, 214, 120];
        let cx = panel.x + panel.w / 2.0;
        let mid = |r: Rect| r.y + (r.h - fh) / 2.0;
        let n = d.rows.len();
        let l = d.list;
        if l.sel >= l.top && l.sel < l.top + DEV_ROWS {
            selection_shape(&mut self.verts, settings_row_rect(panel, l.sel - l.top), col);
        }
        self.flush_verts(dev);
        let title = format!("Developer Settings{}", if d.changed { " (not saved)" } else { "" });
        self.text(dev, &title, true, cx, panel.y + 12.0, 1, TEXT_LIGHT);
        for slot in 0..DEV_ROWS {
            let i = l.top + slot;
            let rr = settings_row_rect(panel, slot);
            if i < n {
                let r = &d.rows[i];
                self.text(dev, &small_font().fit(&ascii(&r.label), (rr.w * 0.5) as u32), false, rr.x + 10.0, mid(rr), 0, TEXT_LIGHT);
                let v = r.choices.get(r.cur).map(String::as_str).unwrap_or("?");
                let v = small_font().fit(&format!("< {} >", ascii(v)), (rr.w * 0.46) as u32);
                self.text(dev, &v, false, rr.right() - 10.0, mid(rr), 2, if r.cur != r.default { CHANGED } else { TEXT_LIGHT });
            } else if let Some(s) = DEV_ACTIONS.get(i - n) {
                self.text(dev, s, false, rr.x + 10.0, mid(rr), 0, TEXT_LIGHT);
            }
        }
        let wmax = (panel.w - 30.0) as u32;
        let (h1, h2) = if l.sel < n {
            let r = &d.rows[l.sel];
            let extra = if !r.note.is_empty() {
                format!(" | {}", r.note)
            } else if r.group == "Legacy Marker Files" && !d.legacy.is_empty() {
                format!(" | on the card: {}", d.legacy.join(" "))
            } else {
                String::new()
            };
            (r.help.clone(), format!("{} | {}{extra}", r.group, r.applies))
        } else {
            match l.sel - n {
                0 => ("Every setting back to its default (then Save).".to_string(), String::new()),
                1 => ("Saves SD:/wiiflash/config/developer-settings.txt (previous copy kept as .bak).".to_string(), String::new()),
                2 => ("Copies all SWFii logs, crash reports and saved exports into one file: SD:/SWFii_Diagnostic_Bundle.txt.".to_string(), "Nothing is changed or deleted.".to_string()),
                _ => ("Back to Settings (changes not saved are dropped).".to_string(), String::new()),
            }
        };
        // the help over two lines (word wrap), then group / applies / note
        let (mut a1, mut a2) = (String::new(), String::new());
        for w in ascii(&h1).split(' ') {
            let t = if a1.is_empty() { w.to_string() } else { format!("{a1} {w}") };
            if a2.is_empty() && small_font().width(&t) <= wmax {
                a1 = t;
            } else {
                a2 = if a2.is_empty() { w.to_string() } else { format!("{a2} {w}") };
            }
        }
        let h2 = if h2.is_empty() { "LEFT/RIGHT: Change    A: Select    B: Back".to_string() } else { h2 };
        let lines = [a1, small_font().fit(&a2, wmax), small_font().fit(&ascii(&h2), wmax)];
        for (i, s) in lines.iter().enumerate() {
            self.text(dev, s, false, cx, panel.bottom() - 3.0 * fh - 6.0 + i as f32 * fh, 1, HELP);
        }
    }

    /// Mission 89: the Music Player page or its track list, inside the Settings panel frame already drawn.
    fn draw_music_panel<D: GxDevice>(&mut self, dev: &mut D, b: &Browser, mp: MusicPanel, panel: Rect, col: [u8; 3], fh: f32) {
        const HELP: [u8; 3] = [170, 172, 180];
        let cx = panel.x + panel.w / 2.0;
        let mid = |r: Rect| r.y + (r.h - fh) / 2.0;
        let n = b.music_names.len();
        let name = |i: usize| ascii(b.music_names.get(i).map(String::as_str).unwrap_or(""));
        match mp {
            MusicPanel::Main(row) => {
                if b.panel_highlight() {
                    selection_shape(&mut self.verts, music_row_rect(panel, row), col);
                }
                self.flush_verts(dev);
                self.text(dev, "Music Player", true, cx, panel.y + 12.0, 1, TEXT_LIGHT);
                // Slot 0: what plays now (clipped so it never reaches the label).
                let r0 = settings_row_rect(panel, 0);
                self.text(dev, "Now playing:", false, r0.x + 10.0, mid(r0), 0, HELP);
                let label_w = small_font().width("Now playing:") as f32 + 24.0;
                let now = if n == 0 {
                    "No MP3 files found".to_string()
                } else if !b.music.enabled {
                    "Music is Off".to_string()
                } else {
                    match b.music_now {
                        Some(i) => name(i),
                        None => "None".to_string(),
                    }
                };
                let now = small_font().fit(&now, (r0.w - label_w - 10.0).max(40.0) as u32);
                self.text(dev, &now, false, r0.right() - 10.0, mid(r0), 2, TEXT_LIGHT);
                for (i, s) in MUSIC_ROWS.iter().enumerate() {
                    let rr = music_row_rect(panel, i);
                    self.text(dev, s, false, rr.x + 10.0, mid(rr), 0, TEXT_LIGHT);
                    let value = match i {
                        MROW_SHUFFLE => if b.music_shuffle { "On".to_string() } else { "Off".to_string() },
                        MROW_PAUSE => if n == 0 { "No tracks".to_string() } else if !b.music.enabled { "Music Off".to_string() } else if b.music_paused { "Paused".to_string() } else { "Playing".to_string() },
                        MROW_PREV => "<".to_string(),
                        MROW_NEXT => ">".to_string(),
                        MROW_TRACKS => format!("{n} track{} >", if n == 1 { "" } else { "s" }),
                        _ => String::new(),
                    };
                    if !value.is_empty() {
                        self.text(dev, &value, false, rr.right() - 10.0, mid(rr), 2, TEXT_LIGHT);
                    }
                }
                let help = ["A: Select    LEFT/RIGHT: Change    B: Back", "MP3 files: SD:/wiiflash/music", "Press 2 in the game list to find new files."];
                for (i, s) in help.iter().enumerate() {
                    self.text(dev, s, false, cx, panel.bottom() - 3.0 * fh - 6.0 + i as f32 * fh, 1, HELP);
                }
            }
            MusicPanel::Tracks(l, on_back) => {
                if !b.panel_highlight() {
                } else if on_back || n == 0 {
                    selection_shape(&mut self.verts, track_back_rect(panel), col);
                } else if l.sel >= l.top && l.sel < l.top + TRACK_ROWS {
                    selection_shape(&mut self.verts, track_row_rect(panel, l.sel - l.top), col);
                }
                // Page buttons (styled like the Music Volume buttons), only when the list is longer than the panel.
                let pages = n > TRACK_ROWS;
                let (up, down) = track_page_rects(panel);
                if pages {
                    for (t, s) in [(Target::TrackPageUp, up), (Target::TrackPageDown, down)] {
                        round_fill(&mut self.verts, s, 5.0, [70, 72, 80, 255], [44, 46, 52, 255]);
                        round_ring(&mut self.verts, s, 5.0, 1.0, 0.0, [150, 152, 160, 255], [150, 152, 160, 255]);
                        if b.hover == t {
                            round_ring(&mut self.verts, s, 5.0, 0.0, 4.0, [col[0], col[1], col[2], 200], [col[0], col[1], col[2], 0]);
                        }
                    }
                }
                self.flush_verts(dev);
                self.text(dev, "Choose Track", true, cx, panel.y + 12.0, 1, TEXT_LIGHT);
                if pages {
                    self.text(dev, "^", false, up.x + up.w / 2.0, up.y + (up.h - fh) / 2.0, 1, TEXT_LIGHT);
                    self.text(dev, "v", false, down.x + down.w / 2.0, down.y + (down.h - fh) / 2.0, 1, TEXT_LIGHT);
                }
                if n == 0 {
                    for (i, s) in ["No MP3 files found", "Put MP3 files in SD:/wiiflash/music,", "then press 2 (Rescan) in the game list."].iter().enumerate() {
                        let rr = track_row_rect(panel, i);
                        self.text(dev, s, false, cx, mid(rr), 1, if i == 0 { TEXT_LIGHT } else { HELP });
                    }
                } else {
                    let tag_w = small_font().width("Playing").max(small_font().width("Paused")) as f32 + 20.0;
                    for slot in 0..TRACK_ROWS.min(n.saturating_sub(l.top)) {
                        let i = l.top + slot;
                        let rr = track_row_rect(panel, slot);
                        let playing = b.music_now == Some(i);
                        let room = rr.w - 20.0 - if playing { tag_w } else { 0.0 };
                        let label = small_font().fit(&format!("{}. {}", i + 1, name(i)), room.max(40.0) as u32);
                        self.text(dev, &label, false, rr.x + 10.0, mid(rr), 0, TEXT_LIGHT);
                        if playing {
                            let tag = if !b.music.enabled { "Off" } else if b.music_paused { "Paused" } else { "Playing" };
                            self.text(dev, tag, false, rr.right() - 10.0, mid(rr), 2, [col[0].max(150), col[1].max(150), col[2].max(150)]);
                        }
                    }
                }
                let br = track_back_rect(panel);
                self.text(dev, "Back", false, br.x + 10.0, mid(br), 0, TEXT_LIGHT);
                let pos = if n > 0 { format!("    {} of {n}", l.sel + 1) } else { String::new() };
                let help = if n == 0 {
                    ["A or B: Back".to_string(), "Music files are found when SWFii starts".to_string(), "and when you press 2 (Rescan) in the game list.".to_string()]
                } else {
                    [format!("A: Play    LEFT/RIGHT: Page    B: Back{pos}"), "The track starts at once. With Shuffle on, the rest".to_string(), "of the shuffled order continues after it.".to_string()]
                };
                for (i, s) in help.iter().enumerate() {
                    self.text(dev, s, false, cx, panel.bottom() - 3.0 * fh - 6.0 + i as f32 * fh, 1, HELP);
                }
            }
        }
    }
}

// ------------------------------------------------------------------ geometry builders (straight-alpha vertex colours)
const CORNER_SEGS: usize = 6;
/// Points of a rounded rectangle outline offset by `d` (outward > 0), clockwise from the top-left corner.
fn contour(r: Rect, rad: f32, d: f32, out: &mut [(f32, f32); 4 * (CORNER_SEGS + 1)]) {
    let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    let centers = [(r.x + rad, r.y + rad), (r.right() - rad, r.y + rad), (r.right() - rad, r.bottom() - rad), (r.x + rad, r.bottom() - rad)];
    let rr = (rad + d).max(0.0);
    let mut k = 0;
    for (ci, &(cx, cy)) in centers.iter().enumerate() {
        let a0 = std::f32::consts::PI * (1.0 + ci as f32 * 0.5);
        for s in 0..=CORNER_SEGS {
            let a = a0 + std::f32::consts::FRAC_PI_2 * s as f32 / CORNER_SEGS as f32;
            out[k] = (cx + rr * a.cos(), cy + rr * a.sin());
            k += 1;
        }
    }
}
/// Band between the outline offset by `d_in` and by `d_out` (both relative to `r`), colours per edge.
fn round_ring(v: &mut Vec<GxVertex>, r: Rect, rad: f32, d_in: f32, d_out: f32, c_in: [u8; 4], c_out: [u8; 4]) {
    let (mut a, mut b) = ([(0.0, 0.0); 4 * (CORNER_SEGS + 1)], [(0.0, 0.0); 4 * (CORNER_SEGS + 1)]);
    // d_in > 0 means inward for the inner edge.
    contour(r, rad, -d_in, &mut a);
    contour(r, rad, d_out, &mut b);
    let n = a.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let p = |q: (f32, f32), c: [u8; 4]| GxVertex { x: q.0, y: q.1, rgba: c };
        v.extend_from_slice(&[p(a[i], c_in), p(b[i], c_out), p(b[j], c_out), p(a[i], c_in), p(b[j], c_out), p(a[j], c_in)]);
    }
}
/// Filled rounded rectangle with a vertical gradient (top colour, bottom colour).
fn round_fill(v: &mut Vec<GxVertex>, r: Rect, rad: f32, top: [u8; 4], bottom: [u8; 4]) {
    let mut a = [(0.0, 0.0); 4 * (CORNER_SEGS + 1)];
    contour(r, rad, 0.0, &mut a);
    let lerp = |y: f32| {
        let t = if r.h > 0.0 { ((y - r.y) / r.h).clamp(0.0, 1.0) } else { 0.0 };
        let mut c = [0u8; 4];
        for k in 0..4 {
            c[k] = (top[k] as f32 + (bottom[k] as f32 - top[k] as f32) * t).round() as u8;
        }
        c
    };
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let n = a.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let p = |q: (f32, f32)| GxVertex { x: q.0, y: q.1, rgba: lerp(q.1) };
        v.extend_from_slice(&[p((cx, cy)), p(a[i]), p(a[j])]);
    }
}
/// Mission 79: the plain fallback (no theme image): on black, light panels where the artwork has its white panels,
/// light row dividers, a grey scrollbar track, dark arrow buttons with triangles and dark pill buttons, all at the
/// layout's own coordinates. The accent borders, selection, glows and handle are drawn over it as usual.
fn plain_skin(v: &mut Vec<GxVertex>, l: &Layout) {
    for (border, panel) in [(l.list_border, l.list), (l.preview_border, l.preview)] {
        let outer = border.unwrap_or(panel.inset(-6.0, -6.0));
        round_fill(v, outer, PANEL_RADIUS, [58, 58, 64, 255], [44, 44, 50, 255]);
        round_fill(v, outer.inset(4.5, 4.5), PANEL_RADIUS - 4.5, [250, 250, 252, 255], [238, 238, 242, 255]);
    }
    for k in 1..l.rows {
        let y = (l.list.y + k as f32 * l.row_h).round() - 1.0;
        push_rect(v, Rect::new(l.list.x + 6.0, y, l.list.w - 12.0, 1.0), [214, 214, 220, 255]);
    }
    round_fill(v, l.scrollbar, 6.0, [30, 30, 34, 255], [30, 30, 34, 255]);
    round_fill(v, l.track(), 3.0, [120, 120, 128, 255], [104, 104, 112, 255]);
    for (r, up) in [(l.up, true), (l.down, false)] {
        round_fill(v, r.inset(1.0, 1.0), 7.0, [52, 52, 58, 255], [30, 30, 34, 255]);
        let (cx, cy, s) = (r.x + r.w / 2.0, r.y + r.h / 2.0, r.w.min(r.h) * 0.22);
        let c = [236, 238, 242, 255];
        let (tip, base) = if up { (cy - s, cy + s * 0.7) } else { (cy + s, cy - s * 0.7) };
        // Same (clockwise on screen) winding as push_rect for both arrows.
        let (a, b) = if up { (cx + s * 1.2, cx - s * 1.2) } else { (cx - s * 1.2, cx + s * 1.2) };
        v.extend([GxVertex { x: cx, y: tip, rgba: c }, GxVertex { x: a, y: base, rgba: c }, GxVertex { x: b, y: base, rgba: c }]);
    }
    for r in [l.settings, l.exit] {
        round_fill(v, r, r.h / 2.0, [60, 60, 66, 255], [26, 26, 30, 255]);
    }
}
fn push_rect(v: &mut Vec<GxVertex>, r: Rect, c: [u8; 4]) {
    let p = |x, y| GxVertex { x, y, rgba: c };
    v.extend_from_slice(&[p(r.x, r.y), p(r.right(), r.y), p(r.right(), r.bottom()), p(r.x, r.y), p(r.right(), r.bottom()), p(r.x, r.bottom())]);
}
/// Moving game selection: translucent tint, 2 px bright outline, soft 3 px glow (all inside `r` + 3 px).
fn selection_shape(v: &mut Vec<GxVertex>, r: Rect, c: [u8; 3]) {
    let rad = 7.0;
    round_fill(v, r, rad, [c[0], c[1], c[2], 52], [c[0], c[1], c[2], 70]);
    round_ring(v, r, rad, 0.0, 3.0, [c[0], c[1], c[2], 150], [c[0], c[1], c[2], 0]);
    round_ring(v, r, rad, 2.0, 0.0, [c[0], c[1], c[2], 255], [c[0], c[1], c[2], 255]);
}
/// Hover: soft glow following the rounded button edge. Pressed: stronger glow, tinted face, thicker edge.
fn button_glow(v: &mut Vec<GxVertex>, r: Rect, rad: f32, c: [u8; 3], pressed: bool) {
    let r = r.inset(1.0, 1.0);
    let rad = (rad - 1.0).max(2.0);
    if pressed {
        round_fill(v, r, rad, [0, 0, 0, 60], [c[0], c[1], c[2], 70]);
        round_ring(v, r, rad, 0.0, 7.0, [c[0], c[1], c[2], 230], [c[0], c[1], c[2], 0]);
        round_ring(v, r, rad, 3.0, 0.0, [c[0], c[1], c[2], 255], [c[0], c[1], c[2], 255]);
    } else {
        round_ring(v, r, rad, 0.0, 6.0, [c[0], c[1], c[2], 170], [c[0], c[1], c[2], 0]);
        round_ring(v, r, rad, 2.0, 0.0, [c[0], c[1], c[2], 235], [c[0], c[1], c[2], 235]);
    }
}
/// Mission 78: accent border over a panel's neutral artwork border (rect = the JSON GAME_*_BORDER region).
/// - 3 px outline in the accent colour on the artwork's grey band (inset 1.5..4.5; the outermost grey pixel and the
///   white panel stay visible),
/// - a soft glow outside it, `glow` px wide (fading to 0; limited so it never reaches a neighbouring control),
/// - a faint 2 px inner glow on the band's inner edge (alpha 70 -> 0), no fill: the white panel is not covered.
/// Rounded with PANEL_RADIUS, never square. Everything stays within `r` expanded by `glow`.
fn panel_border(v: &mut Vec<GxVertex>, r: Rect, c: [u8; 3], glow: f32) {
    let base = r.inset(1.5, 1.5);
    let rad = PANEL_RADIUS - 1.5;
    if glow > 0.0 {
        round_ring(v, base, rad, 0.0, glow + 1.5, [c[0], c[1], c[2], 150], [c[0], c[1], c[2], 0]);
    }
    round_ring(v, base, rad, 3.0, 0.0, [c[0], c[1], c[2], 240], [c[0], c[1], c[2], 240]);
    let inner = base.inset(3.0, 3.0);
    round_ring(v, inner, (rad - 3.0).max(2.0), 2.0, 0.0, [c[0], c[1], c[2], 0], [c[0], c[1], c[2], 70]);
}
/// Silver handle with a dark edge and three grip lines in the accent colour; glows while hovered or dragged.
fn handle_shape(v: &mut Vec<GxVertex>, h: Rect, hot: bool, c: [u8; 3]) {
    let rad = 4.0;
    if hot {
        round_ring(v, h, rad, 0.0, 4.0, [c[0], c[1], c[2], 190], [c[0], c[1], c[2], 0]);
    }
    round_fill(v, h, rad, [250, 250, 252, 255], [168, 170, 178, 255]);
    round_ring(v, h, rad, 1.0, 0.0, [40, 40, 46, 255], [40, 40, 46, 255]);
    if h.h >= 18.0 {
        let cy = (h.y + h.h / 2.0).round();
        for k in [-4.0, 0.0, 4.0] {
            push_rect(v, Rect::new(h.x + 5.0, cy + k - 1.0, (h.w - 10.0).max(2.0), 2.0), [c[0], c[1], c[2], 255]);
        }
    }
}

#[cfg(test)]
mod tests;
