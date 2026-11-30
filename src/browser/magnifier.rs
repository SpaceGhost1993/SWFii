//! Mission 84: consistent compact callout labels and the illustration magnifier of the Vertical Wiimote + Nunchuk
//! mapping screen.
//!
//! Canonical labels (Vertical / Nunchuk illustration callouts only; the right-hand fields and lists keep their full
//! names, the Horizontal screen keeps its M83 callouts): every mapping value has exactly ONE compact label, used in
//! every callout box, on 4:3 and 16:9, in the normal picture and in the magnifier. It never depends on the box. All
//! labels fit the narrowest Vertical callout box (16 design px) in the 5 px pixel font.
//!
//! Magnifier: purely visual. It is shown only on the Vertical screen, in pointer navigation, with no modal open, while
//! the live pointer is inside the white illustration panel, outside the Nunchuk Mapping button's whole rectangle and
//! over no control. It is recomputed from the live state every frame (`MapEditor::lens`): nothing is remembered, so
//! it can never come back stale after a modal or IR loss, and it never takes part in hit testing, focus or A.
use super::*;

// ------------------------------------------------------------------ canonical compact labels
/// Ink width every canonical label must fit in the 5 px pixel font: the narrowest Vertical callout box (16 px).
pub const CANONICAL_MAX_W: i32 = 16;

/// Mission 84: the canonical compact label of a key code (illustration callouts of the Vertical screen).
pub fn canonical_key_label(code: u8) -> String {
    let s = |a: &str| a.to_string();
    match code {
        0 => s("--"),
        4..=39 | 45..=56 => key_names(code).1,
        40 => s("ENT"),
        41 => s("ESC"),
        42 => s("BSP"),
        43 => s("TAB"),
        44 => s("SPC"),
        57 => s("CAP"),
        58..=69 => format!("F{}", code - 57),
        73 => s("INS"),
        74 => s("HOM"),
        75 => s("PGU"),
        76 => s("DEL"),
        77 => s("END"),
        78 => s("PGD"),
        79 => s("RT"),
        80 => s("LT"),
        81 => s("DN"),
        82 => s("UP"),
        224 => s("CTL"),
        225 => s("SHF"),
        226 => s("ALT"),
        228 => s("RCTL"),
        229 => s("RSHF"),
        230 => s("RALT"),
        c => format!("K{c}"),
    }
}
/// Mission 84: the canonical label of a binding. A chord (only from older profiles; the lists never make one) joins
/// its parts with "+"; if that is wider than every box allows, it is the first part and "+" ("CTL+": more keys).
pub fn canonical_binding_label(b: Binding) -> String {
    let mut parts: Vec<String> = b.keys.iter().filter(|k| **k != 0).map(|k| canonical_key_label(*k)).collect();
    if b.mouse & 1 != 0 {
        parts.push("LMB".into());
    }
    if b.mouse & 2 != 0 {
        parts.push("RMB".into());
    }
    match parts.len() {
        0 => canonical_key_label(0),
        1 => parts.pop().unwrap(),
        _ => {
            let all = parts.join("+");
            if ink_w(micro_font(), &all) <= CANONICAL_MAX_W { all } else { format!("{}+", parts[0]) }
        }
    }
}
/// Mission 84: the canonical label of any value (None: HOME, whose callout stays empty on purpose).
pub fn canonical_label(v: Value) -> Option<String> {
    match v {
        Value::Reserved => None,
        Value::Pointer => Some("PTR".into()),
        Value::Bind(b) => Some(canonical_binding_label(b)),
    }
}
fn ink_w(f: &Font, s: &str) -> i32 {
    ink_bounds(f, s).map_or(0, |(x0, _, x1, _)| x1 - x0 + 1)
}

// ------------------------------------------------------------------ the illustration panel
/// Mission 84: the white controller-illustration panel of the Vertical artwork (4:3 design pixels): the light area
/// inside its 1 px grey border (border lines at x 21 / 346 and y 107 / 369 in both Vertical pictures; measured by
/// tools/measure_panel_m84.py and checked against the artwork by the tests). 16:9: the same panel + content_dx (107).
pub const VERTICAL_PANEL: Rect = Rect::new(22.0, 108.0, 324.0, 261.0);
/// Corner radius of the panel's inner edge.
pub const VERTICAL_PANEL_RADIUS: f32 = 9.0;

/// The panel in the layout's own design space (None: not the Vertical screen).
pub fn illustration_panel(l: &MapLayout) -> Option<Rect> {
    (l.kind == MapKind::Vertical).then(|| Rect::new(VERTICAL_PANEL.x + content_dx(l), VERTICAL_PANEL.y, VERTICAL_PANEL.w, VERTICAL_PANEL.h))
}
/// `p` inside the rounded rectangle `r` (corner radius `rad`; half-open edges like Rect::contains).
pub fn in_rounded(r: Rect, rad: f32, p: (f32, f32)) -> bool {
    if !r.contains(p.0, p.1) {
        return false;
    }
    let cx = p.0.clamp(r.x + rad, r.right() - rad);
    let cy = p.1.clamp(r.y + rad, r.bottom() - rad);
    (p.0 - cx).hypot(p.1 - cy) <= rad
}
/// Mission 84: where the magnifier may appear: inside the illustration panel and outside the Nunchuk Mapping button's
/// whole interactive rectangle (from the layout JSON). Region only; `MapEditor::lens` adds the state rules.
pub fn magnifier_region_contains(l: &MapLayout, p: (f32, f32)) -> bool {
    illustration_panel(l).is_some_and(|r| in_rounded(r, VERTICAL_PANEL_RADIUS, p)) && !l.nunchuk_button.is_some_and(|b| b.contains(p.0, p.1))
}

// ------------------------------------------------------------------ lens configuration and geometry
/// Mission 84: the magnifier's settings, in one place. Diameter in design pixels (square on 4:3 and 16:9 TVs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MagnifierConfig {
    pub enabled: bool,
    pub diameter: f32,
    pub zoom: f32,
}
/// The shipped setting (chosen from the 1.5x / 2x / 2.5x previews; see the Mission 84 report).
pub const MAGNIFIER: MagnifierConfig = MagnifierConfig { enabled: true, diameter: 150.0, zoom: 2.0 };
/// Rim width inside the diameter (dark outline, silver band, inner line); the glass is inside it.
pub const LENS_RIM: f32 = 5.0;
/// Soft shadow outside the rim. The whole lens, shadow included, stays inside the panel.
pub const LENS_SHADOW: f32 = 3.0;
/// Clearance between the lens (shadow included) and the Nunchuk Mapping button.
pub const LENS_BUTTON_GAP: f32 = 3.0;
/// Segments of the lens circle (mask and rim): the polygon is within 0.1 px of the true circle at 150 px.
pub const LENS_SEGMENTS: usize = 72;

/// Mission 84: one frame's lens. `center`: where the lens is drawn; `source`: the design point shown at its centre;
/// a design point s appears at center + (s - source) * zoom. `radius`: outer rim radius; `glass`: magnified area radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    pub center: (f32, f32),
    pub source: (f32, f32),
    pub radius: f32,
    pub glass: f32,
    pub zoom: f32,
}
impl Lens {
    pub fn to_lens(&self, s: (f32, f32)) -> (f32, f32) {
        (self.center.0 + (s.0 - self.source.0) * self.zoom, self.center.1 + (s.1 - self.source.1) * self.zoom)
    }
    pub fn to_source(&self, q: (f32, f32)) -> (f32, f32) {
        (self.source.0 + (q.0 - self.center.0) / self.zoom, self.source.1 + (q.1 - self.center.1) / self.zoom)
    }
    /// A design rectangle as it appears magnified.
    pub fn rect_to_lens(&self, r: Rect) -> Rect {
        let (x, y) = self.to_lens((r.x, r.y));
        Rect::new(x, y, r.w * self.zoom, r.h * self.zoom)
    }
    /// Everything the lens draws (shadow included).
    pub fn bounds(&self) -> Rect {
        let r = self.radius + LENS_SHADOW;
        Rect::new(self.center.0 - r, self.center.1 - r, 2.0 * r, 2.0 * r)
    }
    /// The design area shown in the glass: a circle of radius glass / zoom around `source`.
    pub fn source_radius(&self) -> f32 {
        self.glass / self.zoom
    }
}

/// Mission 84: edge handling. The nearest position to `want` for a circle of radius `r` that lies inside `panel` (the
/// corner radius is smaller than r, so the inset rectangle is exact) and keeps `gap` from `button`, pushed straight up
/// (the button sits at the panel's bottom edge). Beside the button the limit is the 45-degree tangent of the exact
/// "touching the corner" curve: it never lets the circle reach the button, and its slope is 1, so the lens never moves
/// faster than the pointer (the exact curve is vertical where it meets the corner: a 2 px move could jump ~18 px).
pub fn place_circle(want: (f32, f32), r: f32, panel: Rect, button: Option<Rect>, gap: f32) -> (f32, f32) {
    let x = if panel.w >= 2.0 * r { want.0.clamp(panel.x + r, panel.right() - r) } else { panel.x + panel.w / 2.0 };
    let top = panel.y + r;
    let mut y = if panel.h >= 2.0 * r { want.1.clamp(top, panel.bottom() - r) } else { panel.y + panel.h / 2.0 };
    if let Some(b) = button {
        let rr = r + gap;
        let dx = (b.x - x).max(x - b.right()).max(0.0);
        let ymax = b.y - rr + (dx - rr * (std::f32::consts::SQRT_2 - 1.0)).max(0.0);
        if y > ymax {
            y = ymax.max(top);
        }
    }
    (x, y)
}

impl MapEditor {
    /// Mission 84: the magnifier this frame, from the live state only (None = not shown; the normal pointer is drawn).
    pub fn lens(&self) -> Option<Lens> {
        let cfg = self.magnifier;
        if !cfg.enabled || !matches!(self.modal, Modal::None) || self.nav != Nav::Pointer || self.hover != Hit::None {
            return None;
        }
        let p = self.pointer?;
        if !magnifier_region_contains(&self.layout, p) {
            return None;
        }
        let panel = illustration_panel(&self.layout)?;
        let radius = cfg.diameter / 2.0;
        let glass = radius - LENS_RIM;
        let zoom = cfg.zoom.max(1.0);
        let button = self.layout.nunchuk_button;
        // The lens (shadow included) stays inside the panel and clear of the button. The source circle (what the glass
        // shows) also stays inside the panel and clear of the button (which is drawn by SWFii, not in the artwork, so a
        // magnified picture of that spot would show empty panel): content under the pointer is shown at the centre,
        // and near an edge it moves off-centre instead of the lens leaving the panel.
        let center = place_circle(p, radius + LENS_SHADOW, panel, button, LENS_BUTTON_GAP);
        let source = place_circle(p, glass / zoom, panel, button, LENS_BUTTON_GAP);
        Some(Lens { center, source, radius, glass, zoom })
    }
}

// ------------------------------------------------------------------ lens text
/// Mission 84: candidate fonts for the redrawn labels inside the lens, largest first: bold 16 / 14 / 12, the 11 px
/// field font, the 8 px and 7 px callout fonts (all smooth). Never the 5 px pixel font enlarged.
pub const LENS_FONTS: [u8; 6] = [8, 7, 6, 0, 1, 4];
/// Every canonical label a Vertical callout can show (all supported values).
pub fn all_canonical_labels() -> Vec<String> {
    let mut v: Vec<String> = (0..CATEGORIES.len()).flat_map(category_items).map(canonical_binding_label).collect();
    v.push("PTR".into());
    v
}
/// Mission 84: ONE font for all magnified labels at `zoom`: the largest candidate in which EVERY canonical label fits
/// EVERY magnified callout box (1 px clear at each side; vertically the tallest glyphs such as [ Q J may touch the
/// box, most labels have room), so the lens never changes font from box to box or value to value. If none fits (a zoom
/// too low for larger text) the labels keep the 5 px pixel font at its normal size (5): never enlarged pixels.
/// Smallest Vertical box 16 x 5: 1.5x -> 7 px font, 2x and 2.5x -> the 11 px field font.
pub fn lens_font(boxes: &[Rect], zoom: f32) -> u8 {
    let (mut mw, mut mh) = (f32::MAX, f32::MAX);
    for b in boxes {
        mw = mw.min(b.w);
        mh = mh.min(b.h);
    }
    if boxes.is_empty() {
        return 5;
    }
    let (aw, ah) = ((mw * zoom - 2.0).floor(), (mh * zoom).floor());
    let labels = all_canonical_labels();
    for f in LENS_FONTS {
        let font = font_of(f);
        let fits = labels.iter().all(|s| ink_bounds(font, s).is_none_or(|(x0, y0, x1, y1)| ((x1 - x0 + 1) as f32) <= aw && ((y1 - y0 + 1) as f32) <= ah));
        if fits {
            return f;
        }
    }
    5
}
/// Mission 84: where a label goes inside its magnified box: ink centred both ways, whole design pixels.
pub fn lens_text_pos(text: &str, font: u8, mb: Rect) -> Option<(f32, f32)> {
    let (x0, y0, x1, y1) = ink_bounds(font_of(font), text)?;
    let (iw, ih) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
    // centred, on whole pixels, and never past the box (a flush fit can be half a pixel off-centre)
    let place = |start: f32, len: f32, ink: f32| {
        let p = (start + (len - ink) / 2.0).round();
        if ink <= len { p.min((start + len).floor() - ink).max(start.ceil()) } else { p }
    };
    Some((place(mb.x, mb.w, iw) - x0 as f32, place(mb.y, mb.h, ih) - y0 as f32))
}

// ------------------------------------------------------------------ 16:9 text: area squeeze onto the EFB grid
/// Mission 84: on a 16:9 Wii the 854-wide design is drawn into a 640-wide EFB (x scale 640 / 854) and the TV stretches
/// it back. A label texture drawn there is minified by the GPU's 2-tap bilinear filter at a fractional position, so a
/// 1 px stroke can end up as two faint grey pixels. Instead the label is resampled ONCE (when its texture is made) to
/// EFB columns and drawn 1:1 on whole EFB pixels. Each EFB pixel receives the summed coverage of the design pixels it
/// spans (not their average, which would turn every 1 px stroke ~75 % grey): a stroke inside one EFB column stays
/// fully dark as on 4:3, and after the TV's stretch (x 854 / 640) each stroke has the same ink as the 4:3 picture.
/// Premultiplied RGBA in, premultiplied RGBA out (clamped); columns beyond the image count as transparent.
pub fn squeeze_columns(src: &[u8], w: u32, h: u32, sx: f32) -> (Vec<u8>, u32) {
    squeeze_phase(src, w, h, sx, 0.0)
}
/// The squeeze with the image starting `phase` design pixels (0 <= phase < 1 / sx) into its first EFB column.
pub fn squeeze_phase(src: &[u8], w: u32, h: u32, sx: f32, phase: f32) -> (Vec<u8>, u32) {
    let tw = (((w as f32 + phase) * sx).ceil() as u32).max(1);
    let span = 1.0 / sx;
    let mut out = vec![0u8; (tw * h * 4) as usize];
    for j in 0..tw {
        // EFB column j covers source x [a, b)
        let (a, b) = (j as f32 * span - phase, (j + 1) as f32 * span - phase);
        for y in 0..h {
            let mut c = [0f32; 4];
            let mut i = a.max(0.0).floor() as u32;
            while (i as f32) < b && i < w {
                let ov = (b.min(i as f32 + 1.0) - a.max(i as f32)).max(0.0);
                let k = ((y * w + i) * 4) as usize;
                for ch in 0..4 {
                    c[ch] += src[k + ch] as f32 * ov;
                }
                i += 1;
            }
            let o = ((y * tw + j) * 4) as usize;
            for ch in 0..4 {
                out[o + ch] = c[ch].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    (out, tw)
}
/// Phases tried by `squeeze_hinted`.
pub const SQUEEZE_PHASES: u32 = 8;
/// Mission 84: horizontal hinting for the squeeze: of SQUEEZE_PHASES sub-pixel phases, the one whose result is
/// sharpest (largest sum of squared coverage: strokes on single EFB columns rather than split across two). Done once
/// per label, when its texture is made. Returns (image, width, phase in design pixels).
pub fn squeeze_hinted(src: &[u8], w: u32, h: u32, sx: f32) -> (Vec<u8>, u32, f32) {
    let span = 1.0 / sx;
    let mut best: Option<(u64, Vec<u8>, u32, f32)> = None;
    for k in 0..SQUEEZE_PHASES {
        let phase = span * k as f32 / SQUEEZE_PHASES as f32;
        let (img, tw) = squeeze_phase(src, w, h, sx, phase);
        let score: u64 = img.chunks(4).map(|p| (p[3] as u64) * (p[3] as u64)).sum();
        if best.as_ref().is_none_or(|b| score > b.0) {
            best = Some((score, img, tw, phase));
        }
    }
    let (_, img, tw, phase) = best.unwrap();
    (img, tw, phase)
}

// ------------------------------------------------------------------ lens drawing geometry
/// Unit circle points (cos, sin), LENS_SEGMENTS of them, clockwise on screen from the left; made once per renderer.
pub fn unit_circle() -> Vec<(f32, f32)> {
    (0..LENS_SEGMENTS)
        .map(|k| {
            let a = std::f32::consts::PI + std::f32::consts::TAU * k as f32 / LENS_SEGMENTS as f32;
            (a.cos(), a.sin())
        })
        .collect()
}
/// A filled circle as a triangle fan (the depth mask).
pub fn circle_fan(v: &mut Vec<GxVertex>, unit: &[(f32, f32)], c: (f32, f32), r: f32) {
    let n = unit.len();
    let col = [255; 4];
    for k in 0..n {
        let (a, b) = (unit[k], unit[(k + 1) % n]);
        v.extend_from_slice(&[
            GxVertex { x: c.0, y: c.1, rgba: col },
            GxVertex { x: c.0 + a.0 * r, y: c.1 + a.1 * r, rgba: col },
            GxVertex { x: c.0 + b.0 * r, y: c.1 + b.1 * r, rgba: col },
        ]);
    }
}
/// A band between radii `r_in` and `r_out`, colours per point from `col(cos, sin, outer_edge)`.
pub fn circle_band(v: &mut Vec<GxVertex>, unit: &[(f32, f32)], c: (f32, f32), r_in: f32, r_out: f32, col: &dyn Fn(f32, f32, bool) -> [u8; 4]) {
    let n = unit.len();
    for k in 0..n {
        let (a, b) = (unit[k], unit[(k + 1) % n]);
        let p = |u: (f32, f32), r: f32, outer: bool| GxVertex { x: c.0 + u.0 * r, y: c.1 + u.1 * r, rgba: col(u.0, u.1, outer) };
        v.extend_from_slice(&[p(a, r_in, false), p(a, r_out, true), p(b, r_out, true), p(a, r_in, false), p(b, r_out, true), p(b, r_in, false)]);
    }
}
/// Mission 84: the lens rim in SWFii's silver button style: soft shadow, dark outline, a silver band lit from the top
/// left, and a thin dark inner line that also covers the depth mask's pixel steps. Nothing outside radius + LENS_SHADOW.
pub fn lens_rim(v: &mut Vec<GxVertex>, unit: &[(f32, f32)], c: (f32, f32), r: f32) {
    let shade = |cx: f32, cy: f32| ((-cx - cy) * std::f32::consts::FRAC_1_SQRT_2 * 0.5 + 0.5).clamp(0.0, 1.0); // 1 top-left
    let mix = |a: [u8; 3], b: [u8; 3], t: f32, alpha: u8| {
        let m = |k: usize| (b[k] as f32 + (a[k] as f32 - b[k] as f32) * t).round() as u8;
        [m(0), m(1), m(2), alpha]
    };
    // shadow
    circle_band(v, unit, c, r, r + LENS_SHADOW, &|_, _, outer| if outer { [0, 0, 0, 0] } else { [0, 0, 0, 80] });
    // dark outline (1.5 px) with a soft outer edge
    circle_band(v, unit, c, r - 1.5, r, &|_, _, _| [36, 38, 44, 255]);
    // silver band, lit from the top left
    circle_band(v, unit, c, r - LENS_RIM + 1.0, r - 1.5, &|cx, cy, outer| {
        let t = shade(cx, cy);
        if outer { mix([246, 247, 250], [150, 155, 166], t, 255) } else { mix([214, 217, 224], [120, 125, 136], t, 255) }
    });
    // inner line over the glass edge (covers the mask's pixel steps), fading into the glass
    circle_band(v, unit, c, r - LENS_RIM - 0.6, r - LENS_RIM + 1.0, &|_, _, outer| if outer { [70, 74, 84, 255] } else { [70, 74, 84, 150] });
    circle_band(v, unit, c, r - LENS_RIM - 1.8, r - LENS_RIM - 0.6, &|_, _, outer| if outer { [70, 74, 84, 150] } else { [70, 74, 84, 0] });
    // subtle glass highlight, top left only
    circle_band(v, unit, c, r - LENS_RIM - 6.0, r - LENS_RIM - 2.5, &|cx, cy, _| {
        let t = shade(cx, cy);
        let a = ((t - 0.75) / 0.25).clamp(0.0, 1.0);
        [255, 255, 255, (a * 46.0) as u8]
    });
}
