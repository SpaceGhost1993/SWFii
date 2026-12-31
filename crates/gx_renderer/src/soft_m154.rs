//! Mission 154 (B3): one-colour triangles of a windowed draw, without the per-triangle and per-row overhead of `tri` +
//! `m152_flat` (child module of soft_m152.rs).
//!
//! Why (PC probe, FPAW2 bee room): of 13.1 M rows visited 9.9 M hold no pixel and 53 % of the triangles paint nothing:
//! vector art is mostly slivers thinner than a pixel. Every such triangle paid two floorf and two ceilf calls, six
//! divisions and several atomic counters, every row six conversions from integer to float (a store and a load on the Wii).
//!
//! Same pixels, by construction: the same f32 operations in the same order, only the constant ones are done once:
//! * `edge(px) = c - k * ((px + 0.5 + 1/1024) - ax)`: the product is a constant of the triangle for the first and the last column.
//! * Sample positions advance by adding 1.0, exact below 4096 (12 bits before and 12 after the point).
//! * For a negative area both factors of an edge are negated: rounding is symmetric, so every edge value is exactly negated.
//! * Along a row an edge rejects a prefix or a suffix (see soft_m152.rs): both ends rejected by one edge = an empty row.
//! Anything unusual (textures, masks, odd blend modes, huge or non-finite corners) goes to `tri` unchanged.
use super::*;

/// Switch m154-tri-off.txt (PC WIIFLASH_M154_TRI_OFF).
pub static TRI_ON: AtomicBool = AtomicBool::new(true);

/// Blend modes whose equation needs only the target pixel and the source (`blend_channel`, `blend_alpha` as they are).
fn known(mode: u8) -> bool {
    matches!(mode, blend::NORMAL | blend::PREMULTIPLIED | blend::ADD | blend::ADD_PREMULTIPLIED | blend::MULTIPLY | blend::SCREEN | blend::SUBTRACT | blend::INVERT)
}
const COPY: u8 = 0;
const BLEND: u8 = 1;
const OTHER: u8 = 2;

/// What stays the same for all triangles of a mesh, and the counters.
pub(super) struct Flat {
    colour: Option<[u8; 4]>,
    s: [u8; 4],
    sa: [u32; 3],
    ia: u32,
    a: u32,
    mode: u8,
    kind: u8,
    /// window in pixels (first/last column and row) and as f32
    win: [i32; 4],
    wf: [f32; 4],
    n: [u32; 4],
}

impl SoftDevice {
    /// None = this mesh is not for the short path.
    pub(super) fn m154_flat_mesh(&self, p: &DrawParams) -> Option<Flat> {
        let all_rows = self.rows.0 <= self.oy && self.rows.1 >= self.oy + self.h;
        let ok = TRI_ON.load(Relaxed) && p.tex.is_null() && self.m152_target() && THIN_ON.load(Relaxed) && self.m150_flat
            && M50_SIGN_REJECT.load(Relaxed) && !self.windowed && self.rgba_buf.is_none() && self.alpha.is_some() && all_rows
            && p.zmode == zmode::OFF && p.color_write != 0 && known(p.blend)
            && self.ox + self.w <= 4096 && self.oy + self.h <= 4096 && self.w > 0 && self.h > 0;
        let (x1, y1) = (self.ox + self.w - 1, self.oy + self.h - 1);
        ok.then(|| Flat { colour: None, s: [0; 4], sa: [0; 3], ia: 0, a: 0, mode: 0, kind: 0, win: [self.ox as i32, self.oy as i32, x1 as i32, y1 as i32],
            wf: [self.ox as f32, self.oy as f32, x1 as f32, y1 as f32], n: [0; 4] })
    }

    /// Draws triangle `q` with corners `sp` in target pixels. False = nothing done, the caller uses `tri`.
    #[inline(always)]
    pub(super) fn m154_flat_tri(&mut self, p: &DrawParams, f: &mut Flat, q: &[GxVertex; 3], sp: &[(f32, f32); 3]) -> bool {
        if q[0].rgba != q[1].rgba || q[1].rgba != q[2].rgba {
            return false;
        }
        let area = (sp[1].0 - sp[0].0) * (sp[2].1 - sp[0].1) - (sp[2].0 - sp[0].0) * (sp[1].1 - sp[0].1);
        // (NaN fails every comparison and goes to `tri`)
        if !sp.iter().all(|c| c.0.abs() < 1e6 && c.1.abs() < 1e6) {
            return false;
        }
        if area.abs() < 1e-12 {
            return true;
        }
        let lo3 = |a: f32, b: f32, c: f32| { let m = if a < b { a } else { b }; if m < c { m } else { c } };
        let hi3 = |a: f32, b: f32, c: f32| { let m = if a > b { a } else { b }; if m > c { m } else { c } };
        let minx = first(lo3(sp[0].0, sp[1].0, sp[2].0), f.wf[0], f.win[0]);
        let maxx = last(hi3(sp[0].0, sp[1].0, sp[2].0), f.wf[2], f.win[2]);
        let miny = first(lo3(sp[0].1, sp[1].1, sp[2].1), f.wf[1], f.win[1]);
        let maxy = last(hi3(sp[0].1, sp[1].1, sp[2].1), f.wf[3], f.win[3]);
        if minx > maxx || miny > maxy {
            return true;
        }
        if f.colour != Some(q[0].rgba) {
            let s: [u8; 4] = [0, 1, 2, 3].map(|k| tev(q[0].rgba[k], p.mul[k], p.add[k]));
            let a = s[3] as u32;
            (f.colour, f.s, f.a, f.ia, f.sa) = (Some(q[0].rgba), s, a, 255 - a, [s[0] as u32 * a, s[1] as u32 * a, s[2] as u32 * a]);
        }
        f.mode = p.blend;
        f.kind = match (p.blend, f.a) {
            (blend::NORMAL, 0) => {
                f.n[3] += 1;
                return true; // changes nothing
            }
            (blend::NORMAL | blend::PREMULTIPLIED, 255) => COPY,
            (blend::NORMAL, _) => BLEND,
            _ => OTHER,
        };
        f.n[0] += 1;
        self.m154_rows(f, sp, area, [minx, maxx, miny, maxy]);
        true
    }

    #[inline(never)]
    fn m154_rows(&mut self, f: &mut Flat, sp: &[(f32, f32); 3], area: f32, b: [i32; 4]) {
        let (w, ox, oy) = (self.w as usize, self.ox as i32, self.oy as i32);
        let Some(al) = self.alpha.as_mut() else { return };
        let (rgb, rows) = (&mut self.rgb, &mut self.m152_rows);
        let mut npx = 0u32;
        cover(sp, area, b, &mut f.n[2], |py, lo, hi, _| {
            let base = (py - oy) as usize * w;
            let (i0, i1) = (base + (lo - ox) as usize, base + (hi - ox) as usize + 1);
            let (rgb, al) = (&mut rgb[i0..i1], &mut al[i0..i1]);
            if npx == 0 {
                rows[0] = rows[0].min(py as u32);
            }
            rows[1] = rows[1].max(py as u32 + 1);
            npx += (i1 - i0) as u32;
            if f.kind == OTHER {
                let (s, a, m) = ([f.s[0] as i32, f.s[1] as i32, f.s[2] as i32], f.a as i32, f.mode);
                for (d, da) in rgb.iter_mut().zip(al) {
                    *d = [0, 1, 2].map(|k: usize| blend_channel(m, s[k], d[k] as i32, a));
                    *da = blend_alpha(m, a, *da as i32);
                }
            } else if f.kind == COPY {
                let c = [f.s[0], f.s[1], f.s[2]];
                if al.len() < 16 {
                    for (d, a) in rgb.iter_mut().zip(al) {
                        *d = c;
                        *a = 255;
                    }
                } else {
                    rgb.fill(c);
                    al.fill(255);
                }
            } else {
                for (d, a) in rgb.iter_mut().zip(al) {
                    *d = [div255(f.sa[0] + d[0] as u32 * f.ia) as u8, div255(f.sa[1] + d[1] as u32 * f.ia) as u8, div255(f.sa[2] + d[2] as u32 * f.ia) as u8];
                    *a = (f.a + div255(*a as u32 * f.ia)) as u8;
                }
            }
        });
        f.n[1] += npx;
        SPAN_N[if f.kind == COPY { 2 } else { 3 }].fetch_add(npx, Relaxed);
    }
}

/// Calls `paint(row, first, last, edges)` for every row of the triangle that has pixels: the coverage of `tri`.
#[inline(always)]
fn cover(sp: &[(f32, f32); 3], area: f32, b: [i32; 4], searches: &mut u32, mut paint: impl FnMut(i32, i32, i32, &[Edge; 3])) {
    let [minx, maxx, miny, maxy] = b;
    let vs = [(sp[1], sp[2]), (sp[2], sp[0]), (sp[0], sp[1])];
    let neg = area < 0.0;
    let area = area.abs();
    let tiny = area * f32::from_bits(0x0380_0000); // 2^-120, as `tri`
    // (bx, k, ax, ay) of each edge, both factors negated for a negative area
    let e = vs.map(|(a, b)| if neg { (-(b.0 - a.0), -(b.1 - a.1), a.0, a.1) } else { (b.0 - a.0, b.1 - a.1, a.0, a.1) });
    let (xl, xh) = (minx as f32 + 0.5 + 1.0 / 1024.0, maxx as f32 + 0.5 + 1.0 / 1024.0);
    let kl = e.map(|e| e.1 * (xl - e.2));
    let kh = e.map(|e| e.1 * (xh - e.2));
    let rej = |v: f32| v < 0.0 && (v < -tiny || v / area < 0.0);
    let mut y = miny as f32 + 0.5 + 1.0 / 4096.0 - 1.0; // (py - 1/2 + 2^-12: exact)
    let mut py = miny - 1;
    let mut inv = None;
    while py < maxy {
        py += 1;
        y += 1.0;
        // each edge: rejected at both ends = an empty row; accepted at both = no cut
        let mut cut = false;
        let mut c = [0.0f32; 3];
        let mut empty = false;
        for i in 0..3 {
            c[i] = e[i].0 * (y - e[i].3);
            let l = c[i] - kl[i];
            let h = c[i] - kh[i];
            if l < 0.0 {
                if h < 0.0 && l < -tiny && h < -tiny {
                    empty = true;
                    break;
                }
                cut = true;
            } else if h < 0.0 {
                cut = true;
            }
        }
        if empty {
            continue;
        }
        let (mut lo, mut hi) = (minx, maxx);
        let ed = [0, 1, 2].map(|i: usize| Edge { c: c[i], k: e[i].1, ax: e[i].2 });
        if cut {
            if maxx - minx <= 8 {
                // a few columns: step inwards from both ends
                let out = |x: f32| ed.iter().any(|e| { let v = e.at_x(x); v < 0.0 && rej(v) });
                let (mut x0, mut x1) = (xl, xh);
                while lo <= hi && out(x0) {
                    lo += 1;
                    x0 += 1.0;
                }
                while lo < hi && out(x1) {
                    hi -= 1;
                    x1 -= 1.0;
                }
            } else {
                let iv = *inv.get_or_insert_with(|| e.map(|e| 1.0 / e.1));
                (lo, hi) = row_span(&ed, &iv, area, tiny, minx, maxx, searches);
            }
            if lo > hi {
                continue;
            }
        }
        paint(py, lo, hi, &ed);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
/// Textured fills (gradients, bitmaps) with a certainty filter. `m152_tex` spends, per pixel, three divisions, twelve
/// multiplications for the position in the texture and up to twelve for the colour, all to get 8-bit results.
///
/// Here the texture position comes from the draw's matrix in fixed point (one addition per pixel) and the colour from
/// integer arithmetic; `E` bounds how far the f32 position of `m152_tex` can be from it, `cell.ev` how far its colour
/// value can be from this one. Where the rounded colour cannot differ (nearly always), it is written; every other pixel
/// is computed by `m152_tex`'s own expression. So the result is the same, byte for byte, not approximately.
///
/// The bound, for each texture axis (u = 2^-24, M = largest matrix entry, V = largest object coordinate, W x H = the
/// triangle's box + 2, G = the largest |tm_x x| + |tm_y y| of the corners, all in texels):
/// * corners in target pixels: d <= 3.1 u (2 M V + max(|m4|, |m5|)). The weights of the general path sum to 1 for the
///   rounded corners, so this moves the sample by at most d in x and y, however thin the triangle is: the texture
///   position by (|d/dx| + |d/dy|) d.
/// * edge values: 4 u per term, two terms of at most W H; the same for the area: 16 u W H / |area| + u per weight.
/// * position: three products and two sums: (3 w_err + 4 u) G. Texture position: 4 u (G + |tm_0|), plus 2 u of the result.
/// Half as much is added to all of it; a triangle whose E exceeds 1/8 texel goes to `m152_tex`.
/// A ramp (all rows of the texture equal) has no second axis: neither its position nor its error matters.
///
/// Switch m154-tex-off.txt (PC WIIFLASH_M154_TEX_OFF).
pub static TEX_FAST: AtomicBool = AtomicBool::new(true);
/// [pixels written from the filter, pixels computed by the old expression, triangles left to the old path] (wrapping)
pub static TEXF_N: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

const FB: u32 = 20;
const ONE: i32 = 1 << FB;
const U: f64 = 1.0 / 16777216.0;

struct Cell {
    x0: i32,
    y0: i32,
    /// value of a channel = (a + b fx + c fy + d fx fy), as integers
    k: [[i32; 4]; 4],
    /// 2^19 - ev and 2^20 - 2 ev - 1: certain if (value mod 1) - ev, unsigned, is at most the second
    ev: i32,
    lim: u32,
    opaque: bool,
    /// no channel has a product term: along a row every channel grows by `d` per pixel, exactly
    line: bool,
    d: [i32; 4],
}

pub(super) struct Tex<'a> {
    tx: Texels<'a>,
    /// texture position in texels: d/dpx, d/dpy, constant
    u: [f64; 3],
    v: [f64; 3],
    /// for `bound`: largest matrix entries, |tm| in texels
    m: f64,
    mt: f64,
    g: [[f64; 3]; 2],
    /// the rows of the texture are all the same (None: not looked at yet)
    ramp: Option<bool>,
    step: [i32; 2],
    cell: Cell,
    /// E the cell's ev was made for
    e: [i32; 2],
    /// 0 = the texel itself, 1 = TEV multiply/add, 2 = the premultiplied colour transform
    ct: u8,
    /// unsmoothed bitmap fill
    near: bool,
    n: [u32; 4],
}

impl Edge {
    #[inline(always)]
    fn at_x(&self, x: f32) -> f32 {
        self.c - self.k * (x - self.ax)
    }
}

impl<'a> Tex<'a> {
    pub(super) fn new(p: &'a DrawParams) -> Option<Self> {
        let m = p.m.map(|v| v as f64);
        let t = p.tm.map(|v| v as f64);
        let det = m[0] * m[3] - m[1] * m[2];
        let big = m[0].abs().max(m[1].abs()).max(m[2].abs()).max(m[3].abs());
        // (a NaN fails these)
        if !(det.abs() > 1e-9 && big < 1e4 && m[4].abs() < 1e6 && m[5].abs() < 1e6 && t.iter().all(|v| v.abs() < 1e6)) {
            return None;
        }
        let i = [m[3] / det, -m[1] / det, -m[2] / det, m[0] / det]; // x = i0 X + i2 Y, y = i1 X + i3 Y
        let (tw, th) = (p.tex_w as f64, p.tex_h as f64);
        let half = if p.linear != 0 { 0.5 } else { 0.0 }; // unsmoothed: the texel the position lies in
        // the sample position of pixel (px, py) is (px + 1/2 + 2^-10, py + 1/2 + 2^-12)
        let at = |a: f64, b: f64, c: f64, n: f64| {
            let (dx, dy) = ((a * i[0] + b * i[1]) * n, (a * i[2] + b * i[3]) * n);
            [dx, dy, c * n - half + dx * (0.5 + 1.0 / 1024.0 - m[4]) + dy * (0.5 + 1.0 / 4096.0 - m[5])]
        };
        let (u, v) = (at(t[0], t[1], t[2], tw), at(t[3], t[4], t[5], th));
        if !(u[0].abs() < 1000.0 && v[0].abs() < 1000.0) {
            return None;
        }
        Some(Tex {
            tx: Texels::new(p), u, v, m: big, mt: m[4].abs().max(m[5].abs()), ramp: None,
            g: [[t[0].abs() * tw, t[1].abs() * tw, t[2].abs() * tw], [t[3].abs() * th, t[4].abs() * th, t[5].abs() * th]],
            step: [(u[0] * ONE as f64) as i32, (v[0] * ONE as f64) as i32],
            cell: Cell { x0: i32::MIN, y0: 0, k: [[0; 4]; 4], ev: 0, lim: 0, opaque: false, line: false, d: [0; 4] }, e: [0; 2], n: [0; 4],
            near: p.linear == 0,
            ct: if p._pad == crate::device::PAD_PREMUL_CT { 2 } else if p.mul == [255; 4] && p.add == [0; 4] { 0 } else { 1 },
        })
    }

    /// E of a triangle for both axes in units of 2^-20 texel, or None: not for this path.
    #[inline(always)]
    fn bound(&mut self, v: &[GxVertex; 3], sp: &[(f32, f32); 3], area: f32) -> Option<[i32; 2]> {
        let hi = |a: f32, b: f32| if a > b { a } else { b };
        let (vx, vy) = (hi(v[0].x.abs(), hi(v[1].x.abs(), v[2].x.abs())) as f64, hi(v[0].y.abs(), hi(v[1].y.abs(), v[2].y.abs())) as f64);
        let ext = |a: f32, b: f32, c: f32| hi((a - b).abs(), hi((b - c).abs(), (c - a).abs())) + 2.0;
        let wh = ext(sp[0].0, sp[1].0, sp[2].0) as f64 * ext(sp[0].1, sp[1].1, sp[2].1) as f64;
        let corner = 3.1 * U * (self.m * (vx + vy) + self.mt);
        let weight = 16.0 * U * wh / area.abs() as f64 + U;
        let ramp = match self.ramp {
            Some(r) => r,
            None => {
                // 64 bytes = 4 x 4 texels: four rows of alpha/red, four of green/blue
                let same = |t: &[u8]| (1..4).all(|r| t[r * 8..r * 8 + 8] == t[..8] && t[32 + r * 8..40 + r * 8] == t[32..40]);
                let r = self.tx.p.tex_h == 4 && self.tx.p.linear != 0 && self.tx.data.chunks_exact(64).all(same);
                *self.ramp.insert(r)
            }
        };
        let e = |s: &[f64; 3], g: &[f64; 3]| {
            let big = g[0] * vx + g[1] * vy;
            let e = (s[0].abs() + s[1].abs()) * corner + (3.0 * weight + 4.0 * U) * big + 4.0 * U * (big + g[2]) + 2.0 * U * 2048.0;
            // + the fixed-point steps (256 steps of at most 2^-20 each: the row start is rounded once, the step truncated)
            1.5 * e + 257.0 / ONE as f64
        };
        let (a, b) = (e(&self.u, &self.g[0]), if ramp { 0.0 } else { e(&self.v, &self.g[1]) });
        (a < 0.125 && b < 0.125).then(|| [(a * ONE as f64) as i32 + 1, (b * ONE as f64) as i32 + 1])
    }

    #[inline(never)]
    fn load(&mut self, x0: i32, y0: i32, e: [i32; 2]) {
        if self.near {
            self.tx.t = [self.tx.fetch(x0, y0); 4];
        } else {
            self.tx.load(x0, y0);
        }
        let t = &self.tx.t;
        let mut worst = 0i32; // ev in 2^-20
        let mut line = true;
        for k in 0..4 {
            let [a, b, c, d] = [t[0][k] as i32, t[1][k] as i32, t[2][k] as i32, t[3][k] as i32];
            let (bx, cy, dd) = (b - a, c - a, a - b - c + d);
            line &= dd == 0;
            self.cell.d[k] = bx.wrapping_mul(self.step[0]).wrapping_add(cy.wrapping_mul(if self.ramp == Some(true) { 0 } else { self.step[1] }));
            self.cell.k[k] = [(a << FB) + (ONE >> 1), bx, cy, dd];
            // position error times the slope, the product of the two fractions (cut to 2^-14 texel), and 8 u 255 of the f32 lerps
            let (sx, sy) = (bx.abs().max((bx + dd).abs()), cy.abs().max((cy + dd).abs()));
            let ev = if sx + sy == 0 { 0 } else { (sx as i64 * e[0] as i64 + sy as i64 * e[1] as i64 + dd.abs() as i64 * 160 + 400).min(ONE as i64 / 2) as i32 };
            worst = worst.max(ev);
        }
        self.cell.line = line;
        self.cell.opaque = (0..4).all(|i| t[i][3] == 255);
        (self.cell.x0, self.cell.y0) = (x0, y0);
        self.cell.ev = worst;
        self.cell.lim = (ONE - 2 * worst).max(0) as u32;
        self.e = e;
    }
}

impl SoftDevice {
    /// None = this mesh is not for the textured short path.
    pub(super) fn m154_tex_mesh<'a>(&self, p: &'a DrawParams) -> Option<Tex<'a>> {
        let all_rows = self.rows.0 <= self.oy && self.rows.1 >= self.oy + self.h;
        let ok = TEX_FAST.load(Relaxed) && !p.tex.is_null() && self.m152_target() && TEX_ON.load(Relaxed) && p.tex_w > 0 && p.tex_h > 0
            && M50_SIGN_REJECT.load(Relaxed) && M121_RASTER.load(Relaxed) && !self.windowed && self.rgba_buf.is_none() && self.alpha.is_some() && all_rows
            && p.zmode == zmode::OFF && p.color_write != 0 && known(p.blend)
            && S3D_FMT.with(|f| f.get()) == 0
            && self.ox + self.w <= 4096 && self.oy + self.h <= 4096 && self.w > 0 && self.h > 0 && self.w <= 256;
        if ok { Tex::new(p) } else { None }
    }

    /// Draws textured triangle `v` with corners `sp`. False = nothing done, the caller uses `tri`.
    #[inline(always)]
    pub(super) fn m154_tex_tri(&mut self, p: &DrawParams, t: &mut Tex, v: &[GxVertex; 3], sp: &[(f32, f32); 3]) -> bool {
        let area = (sp[1].0 - sp[0].0) * (sp[2].1 - sp[0].1) - (sp[2].0 - sp[0].0) * (sp[1].1 - sp[0].1);
        if !sp.iter().all(|c| c.0.abs() < 1e6 && c.1.abs() < 1e6) || !v.iter().all(|q| q.x.abs() < 1e6 && q.y.abs() < 1e6) {
            return false;
        }
        if area.abs() < 1e-12 {
            return true;
        }
        let lo3 = |a: f32, b: f32, c: f32| { let m = if a < b { a } else { b }; if m < c { m } else { c } };
        let hi3 = |a: f32, b: f32, c: f32| { let m = if a > b { a } else { b }; if m > c { m } else { c } };
        let (x0, y0, x1, y1) = (self.ox as i32, self.oy as i32, (self.ox + self.w) as i32 - 1, (self.oy + self.h) as i32 - 1);
        let b = [first(lo3(sp[0].0, sp[1].0, sp[2].0), x0 as f32, x0), last(hi3(sp[0].0, sp[1].0, sp[2].0), x1 as f32, x1),
            first(lo3(sp[0].1, sp[1].1, sp[2].1), y0 as f32, y0), last(hi3(sp[0].1, sp[1].1, sp[2].1), y1 as f32, y1)];
        if b[0] > b[1] || b[2] > b[3] {
            return true;
        }
        let Some(e) = t.bound(v, sp, area) else {
            t.n[2] += 1;
            return false;
        };
        self.m154_tex_rows(p, t, v, sp, area, b, e);
        true
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn m154_tex_rows(&mut self, p: &DrawParams, t: &mut Tex, v: &[GxVertex; 3], sp: &[(f32, f32); 3], area: f32, b: [i32; 4], e: [i32; 2]) {
        let (w, ox, oy) = (self.w as usize, self.ox as i32, self.oy as i32);
        let Some(al) = self.alpha.as_mut() else { return };
        let (rgb, rows) = (&mut self.rgb, &mut self.m152_rows);
        let (mut npx, mut exact, mut searches) = (0u32, 0u32, 0u32);
        let ab = area.abs();
        if t.e != e {
            t.cell.x0 = i32::MIN; // (ev belongs to E)
            t.e = e;
        }
        let inside = [(ONE - 2 * e[0]) as u32, (ONE - 2 * e[1]) as u32];
        let ramp = t.ramp == Some(true);
        let (du, dv) = (t.step[0], if ramp { 0 } else { t.step[1] });
        let (mode, ct) = (p.blend, t.ct);
        let usual = matches!(mode, blend::NORMAL | blend::PREMULTIPLIED);
        let plain = usual && ct == 0;
        cover(sp, area, b, &mut searches, |py, lo, hi, ed| {
            let base = (py - oy) as usize * w;
            let (i0, i1) = (base + (lo - ox) as usize, base + (hi - ox) as usize + 1);
            let (rgb, al) = (&mut rgb[i0..i1], &mut al[i0..i1]);
            if npx == 0 {
                rows[0] = rows[0].min(py as u32);
            }
            rows[1] = rows[1].max(py as u32 + 1);
            npx += (i1 - i0) as u32;
            let (x, y) = (lo as f64, py as f64);
            let (us, vs) = (t.u[0] * x + t.u[1] * y + t.u[2], t.v[0] * x + t.v[1] * y + t.v[2]);
            let n = (hi - lo) as f64;
            let far = |a: f64, d: f64| !(a.abs() < 2000.0 && (a + d * n).abs() < 2000.0);
            let all = far(us, t.u[0]) || (!ramp && far(vs, t.v[0])); // the whole row by the old expression
            let (mut fu, mut fv) = if all { (0, 0) } else { ((us * ONE as f64) as i32, if ramp { ONE / 2 } else { (vs * ONE as f64) as i32 }) };
            let n = rgb.len().min(al.len());
            let (rgb, al) = (&mut rgb[..n], &mut al[..n]);
            let mut i = 0;
            while i < n {
                // the short loop: opaque texels of one cell, no colour transform, the usual blending = copies
                if plain && !all && t.cell.x0 != i32::MIN && t.cell.line && t.cell.opaque {
                    let k = &t.cell;
                    let (mut x, mut y) = (fu.wrapping_sub(k.x0 << FB), fv.wrapping_sub(k.y0 << FB));
                    let q = |k: &[i32; 4]| k[0].wrapping_add(k[1].wrapping_mul(x)).wrapping_add(k[2].wrapping_mul(y));
                    if (x - e[0]) as u32 <= inside[0] && (y - e[1]) as u32 <= inside[1] {
                        let (mut r, mut g, mut b) = (q(&k.k[0]), q(&k.k[1]), q(&k.k[2]));
                        let ([dr, dg, db, _], ev, lim, i0) = (k.d, k.ev, k.lim, i);
                        for (d, da) in rgb[i0..].iter_mut().zip(&mut al[i0..]) {
                            if (x - e[0]) as u32 > inside[0] || (y - e[1]) as u32 > inside[1]
                                || ((r & (ONE - 1)) - ev) as u32 >= lim || ((g & (ONE - 1)) - ev) as u32 >= lim || ((b & (ONE - 1)) - ev) as u32 >= lim
                            {
                                break;
                            }
                            *d = [(r >> FB) as u8, (g >> FB) as u8, (b >> FB) as u8];
                            *da = 255;
                            (r, g, b) = (r.wrapping_add(dr), g.wrapping_add(dg), b.wrapping_add(db));
                            (x, y) = (x.wrapping_add(du), y.wrapping_add(dv));
                            i += 1;
                        }
                        let k = (i - i0) as i32;
                        fu = fu.wrapping_add(du.wrapping_mul(k));
                        fv = fv.wrapping_add(dv.wrapping_mul(k));
                        if i == n {
                            break;
                        }
                    }
                }
                let (d, da) = (&mut rgb[i], &mut al[i]);
                i += 1;
                let mut c = [0u8; 4];
                let mut ok = !all;
                let mut opaque = false;
                if ok {
                    let mut x = fu.wrapping_sub(t.cell.x0 << FB);
                    let mut y = fv.wrapping_sub(t.cell.y0 << FB);
                    if t.cell.x0 == i32::MIN || (x | y) as u32 >= ONE as u32 {
                        t.load(fu >> FB, fv >> FB, e);
                        (x, y) = (fu & (ONE - 1), fv & (ONE - 1));
                    }
                    ok = (x - e[0]) as u32 <= inside[0] && (y - e[1]) as u32 <= inside[1];
                    if ok {
                        let k = &t.cell;
                        let xy = ((x >> 5) * (y >> 5)) >> 10; // of 2^-20, at most 2^-14 too small
                        let q = |k: &[i32; 4]| k[0] + k[1] * x + k[2] * y + k[3] * xy;
                        let (r, g, b) = (q(&k.k[0]), q(&k.k[1]), q(&k.k[2]));
                        let part = |v: i32| (((v & (ONE - 1)) - k.ev) as u32) < k.lim;
                        ok = part(r) & part(g) & part(b);
                        c = [(r >> FB) as u8, (g >> FB) as u8, (b >> FB) as u8, 255];
                        opaque = k.opaque && plain;
                        if !k.opaque {
                            let a = q(&k.k[3]);
                            ok &= part(a);
                            c[3] = (a >> FB) as u8;
                        }
                    }
                    fu = fu.wrapping_add(du);
                    fv = fv.wrapping_add(dv);
                }
                if !ok {
                    // the expression of `m152_tex` (both signs of an edge and of the area turned: the same quotient)
                    exact += 1;
                    let px = lo + i as i32 - 1;
                    let (w0, w1, w2) = (ed[0].at(px) / ab, ed[1].at(px) / ab, ed[2].at(px) / ab);
                    let x = w0 * v[0].x + w1 * v[1].x + w2 * v[2].x;
                    let y = w0 * v[0].y + w1 * v[1].y + w2 * v[2].y;
                    let s = p.tm[0] * x + p.tm[1] * y + p.tm[2];
                    let q = p.tm[3] * x + p.tm[4] * y + p.tm[5];
                    c = if t.near { sample_m121(p, s, q) } else { t.tx.get(s, q) };
                    if !t.near && t.tx.at != (t.cell.x0, t.cell.y0) {
                        t.cell.x0 = i32::MIN;
                    }
                    opaque = false;
                }
                if opaque {
                    *d = [c[0], c[1], c[2]];
                    *da = 255;
                    continue;
                }
                match ct {
                    0 => {}
                    1 => c = [0, 1, 2, 3].map(|k: usize| tev(c[k], p.mul[k], p.add[k])),
                    _ => c = premul_ct_texel(c, p.mul, p.add),
                }
                let a = c[3] as u32;
                if !usual {
                    *d = [0, 1, 2].map(|k: usize| blend_channel(mode, c[k] as i32, d[k] as i32, a as i32));
                    *da = blend_alpha(mode, a as i32, *da as i32);
                    continue;
                }
                if a == 255 {
                    *d = [c[0], c[1], c[2]];
                } else if mode == blend::NORMAL {
                    *d = [0, 1, 2].map(|k: usize| div255(c[k] as u32 * a + d[k] as u32 * (255 - a)) as u8);
                } else {
                    *d = [0, 1, 2].map(|k: usize| (c[k] as u32 + div255(d[k] as u32 * (255 - a))).min(255) as u8);
                }
                *da = (a + div255(*da as u32 * (255 - a))) as u8;
            }
        });
        t.n[0] += npx - exact;
        t.n[1] += exact;
        t.n[3] += 1;
    }
}

// floor(min).max(first) and ceil(max).min(last), as `tri`; the casts are of values below 1e6
#[inline(always)]
fn first(v: f32, w: f32, i: i32) -> i32 {
    if v <= w { i } else { unsafe { v.to_int_unchecked::<i32>() } }
}
#[inline(always)]
fn last(v: f32, w: f32, i: i32) -> i32 {
    if v >= w {
        return i;
    }
    let t = unsafe { v.to_int_unchecked::<i32>() };
    t + (v > t as f32) as i32
}

pub(super) fn done(f: &Flat) {
    SPAN_N[0].fetch_add(f.n[0], Relaxed);
    SPAN_N[1].fetch_add(f.n[2], Relaxed);
    SPAN_N[4].fetch_add(f.n[3], Relaxed);
}
pub(super) fn tex_done(t: &Tex) {
    TEX_N[0].fetch_add(t.n[3], Relaxed);
    TEX_N[1].fetch_add(t.n[0] + t.n[1], Relaxed);
    (0..3).for_each(|i| { TEXF_N[i].fetch_add(t.n[i], Relaxed); });
}
pub fn line() -> String {
    let n = |i: usize| TEXF_N[i].load(Relaxed);
    format!("one-colour triangles short path {} | textured fills short path {} (pixels {}, by the old expression {}, triangles left to the old path {})",
        TRI_ON.load(Relaxed) as u8, TEX_FAST.load(Relaxed) as u8, n(0), n(1), n(2))
}
