//! Mission 152 (A3): exact span filling for the software rasteriser's flat-colour triangles (child module of soft.rs).
//!
//! Why (SOURCE + PC): Fancy Pants Adventure World 2 pre-renders each level into 2880 x 1501 BitmapData. That CPU raster is
//! ~90 % of the measured draw time, and for a flat-colour pixel `tri` still evaluated three edge functions, three sign
//! tests, the depth/colour-write/blend mode branches and four integer divisions.
//!
//! Same pixels, by construction:
//! * Coverage. The general loop rejects a pixel when any `edge / area < 0.0` (M49 rule; M50 only shortcuts it). Along a
//!   row, `edge(x) = C - K * (x - a.x)` with C and K constant is a chain of correctly rounded f32 operations, each
//!   monotone in x, so the computed edge value is monotone in x, and "opposite sign to the area, not zero, and
//!   `edge / area < 0.0`" is true on a prefix or a suffix of the row. The span ends are found by evaluating exactly that
//!   predicate with exactly those operations (an estimate from 1/K only chooses where to look first).
//! * Colour. The caller computed the TEV output `s` once (flat triangle, M150 error bound) as before.
//! * Blending. floor(v / 255) for 0 <= v <= 65025 is (v + 1 + (v >> 8)) >> 8 (exhaustive unit test); a source alpha of
//!   255 or 0 makes the NORMAL and PREMULTIPLIED equations a copy or (NORMAL) a no-op. Every other blend mode, masked
//!   content and unusual targets go through the unchanged `shade_s`.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
#[path = "soft_m154.rs"]
pub mod m154;

/// Switch m152-span-off.txt / m152-off.txt (PC WIIFLASH_M152_SPAN_OFF): off = the beta 1.51.1 loops.
pub static SPAN_ON: AtomicBool = AtomicBool::new(true);
/// [flat triangles filled by spans, rows whose estimate needed the binary search, pixels copied, pixels blended,
/// pixels skipped (alpha 0)] (wrapping)
pub static SPAN_N: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];

/// floor(v / 255) for 0 <= v <= 65025.
#[inline(always)]
pub(super) fn div255(v: u32) -> u32 {
    (v + 1 + (v >> 8)) >> 8
}

/// One edge of the triangle for the row at sample height y.
struct Edge {
    c: f32,
    k: f32,
    ax: f32,
}

impl Edge {
    /// `edge(a, b, x, y)` of `tri` at the pixel's sample position, same operations in the same order.
    #[inline(always)]
    fn at(&self, px: i32) -> f32 {
        self.c - self.k * ((px as f32 + 0.5 + 1.0 / 1024.0) - self.ax)
    }
    #[inline(always)]
    fn rejects(&self, px: i32, area: f32, tiny: f32) -> bool {
        let e = self.at(px);
        (e < 0.0) != (area < 0.0) && e != 0.0 && (e.abs() > tiny || e / area < 0.0)
    }
}

/// The pixels lo..=hi of a row that no edge rejects (empty: hi < lo). `inv` = 1/K of each edge (estimate only).
#[inline(always)]
fn row_span(edges: &[Edge; 3], inv: &[f32; 3], area: f32, tiny: f32, mut lo: i32, mut hi: i32, searches: &mut u32) -> (i32, i32) {
    for (e, &iv) in edges.iter().zip(inv) {
        if lo > hi {
            return (0, -1);
        }
        let (rl, rh) = (e.rejects(lo, area, tiny), e.rejects(hi, area, tiny));
        if rl == rh {
            if rl {
                return (0, -1);
            }
            continue;
        }
        // The boundary lies in (lo, hi]: l is on lo's side, h on hi's side; the estimate narrows the pair first
        let (mut l, mut h) = (lo, hi);
        let g = ((e.ax + e.c * iv) - 0.5) as i32; // saturating; NaN = 0
        let g = g.clamp(lo, hi);
        for q in [g, g + 1, g - 1] {
            if q > l && q < h {
                if e.rejects(q, area, tiny) == rl { l = q } else { h = q }
            }
        }
        if h - l > 1 {
            *searches = searches.wrapping_add(1);
            while h - l > 1 {
                let m = l + (h - l) / 2;
                if e.rejects(m, area, tiny) == rl { l = m } else { h = m }
            }
        }
        if rl { lo = h } else { hi = l }
    }
    (lo, hi)
}

impl SoftDevice {
    /// Whether this target takes the span path (everything the plain CPU targets of BitmapData.draw, cached bitmaps and
    /// the PC picture are; not the AA sample model, the RGBA6 model, the audit or the true-stencil reference).
    #[inline(always)]
    pub(super) fn m152_target(&self) -> bool {
        self.sample.is_none() && !self.efb6 && !self.audit && !self.true_masks && SPAN_ON.load(Relaxed)
    }

    /// Fills the flat triangle `sp` (already clipped to minx..=maxx, miny..=maxy) with the TEV output `s`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn m152_flat(&mut self, p: &DrawParams, sp: &[(f32, f32); 3], area: f32, tiny: f32, b: [i32; 4], s: [u8; 4]) {
        let [minx, maxx, miny, maxy] = b;
        let miny = miny.max(self.rows.0.min(i32::MAX as u32) as i32);
        let maxy = maxy.min(self.rows.1.min(i32::MAX as u32) as i32 - 1);
        let a = s[3] as u32;
        SPAN_N[0].fetch_add(1, Relaxed);
        // What a pixel does, decided once per triangle
        const COPY: u8 = 0;
        const BLEND: u8 = 1;
        const MASK: u8 = 2;
        const SLOW: u8 = 3;
        let kind = if p.color_write == 0 && p.zmode == zmode::WRITE {
            MASK
        } else if p.color_write == 0 {
            return; // no depth write and no colour write: shade_s changes nothing
        } else if p.zmode != zmode::OFF {
            SLOW
        } else {
            match (p.blend, a) {
                (blend::NORMAL, 0) => {
                    SPAN_N[4].fetch_add(1, Relaxed);
                    return; // colour (0 + d * 255) / 255 = d, alpha 0 + da * 255 / 255 = da
                }
                (blend::NORMAL, 255) | (blend::PREMULTIPLIED, 255) => COPY,
                (blend::NORMAL, _) => BLEND,
                _ => SLOW,
            }
        };
        let vs = [(sp[1], sp[2]), (sp[2], sp[0]), (sp[0], sp[1])];
        let inv = vs.map(|(a, b)| 1.0 / (b.1 - a.1));
        let w = self.w as usize;
        let (ox, oy) = (self.ox as i32, self.oy as i32);
        let ia = 255 - a;
        let sa = [s[0] as u32 * a, s[1] as u32 * a, s[2] as u32 * a];
        if kind == MASK && self.z.is_empty() {
            let n = (self.w * self.h) as usize; // as shade_s
            m52_reserve(&mut self.z, n);
            self.z.resize(n, 0);
        }
        let (mut searches, mut npx) = (0u32, 0u32);
        for py in miny..=maxy {
            let y = py as f32 + 0.5 + 1.0 / 4096.0;
            let edges = [0, 1, 2].map(|i: usize| {
                let (a, b): ((f32, f32), (f32, f32)) = vs[i];
                Edge { c: (b.0 - a.0) * (y - a.1), k: b.1 - a.1, ax: a.0 }
            });
            let (lo, hi) = row_span(&edges, &inv, area, tiny, minx, maxx, &mut searches);
            if lo > hi {
                continue;
            }
            npx = npx.wrapping_add((hi - lo + 1) as u32);
            #[cfg(not(target_os = "rvl-ios"))]
            M56_RASTER[1].fetch_add((hi - lo + 1) as u64, Relaxed);
            let row = (py - oy) as usize * w;
            let (i0, i1) = (row + (lo - ox) as usize, row + (hi - ox) as usize + 1);
            match kind {
                MASK => self.z[i0..i1].fill(p.zlevel),
                SLOW => {
                    for px in lo..=hi {
                        self.shade_s(p, px as u32, py as u32, s);
                    }
                }
                _ => {
                    if let Some(buf) = self.rgba_buf.as_mut() {
                        for d in buf.as_mut_slice()[i0 * 4..i1 * 4].chunks_exact_mut(4) {
                            if kind == COPY {
                                d.copy_from_slice(&[s[0], s[1], s[2], 255]);
                            } else {
                                for k in 0..3 {
                                    d[k] = div255(sa[k] + d[k] as u32 * ia) as u8;
                                }
                                d[3] = (a + div255(d[3] as u32 * ia)) as u8;
                            }
                        }
                    } else if kind == COPY {
                        self.rgb[i0..i1].fill([s[0], s[1], s[2]]);
                        if let Some(al) = self.alpha.as_mut() {
                            al[i0..i1].fill(255);
                        }
                    } else {
                        for d in &mut self.rgb[i0..i1] {
                            *d = [div255(sa[0] + d[0] as u32 * ia) as u8, div255(sa[1] + d[1] as u32 * ia) as u8, div255(sa[2] + d[2] as u32 * ia) as u8];
                        }
                        if let Some(al) = self.alpha.as_mut() {
                            for d in &mut al[i0..i1] {
                                *d = (a + div255(*d as u32 * ia)) as u8;
                            }
                        }
                    }
                }
            }
        }
        if searches != 0 {
            SPAN_N[1].fetch_add(searches, Relaxed);
        }
        SPAN_N[if kind == COPY { 2 } else { 3 }].fetch_add(npx, Relaxed);
    }
}

/// Switch m152-tex-off.txt (PC WIIFLASH_M152_TEX_OFF).
pub static TEX_ON: AtomicBool = AtomicBool::new(true);
/// [textured triangles filled by spans, their pixels, pixels that reused all four texels] (wrapping)
pub static TEX_N: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

/// The bilinear sampler of `sample_m121` with the last four texels kept: a gradient texture of 256 texels stretched over
/// a level gives the same four texels for many pixels in a row. The interpolation itself is the same f32 expression; a
/// channel whose four texels are equal is that value (the expression's error is far below 1/2).
struct Texels<'a> {
    p: &'a DrawParams,
    data: &'a [u8],
    at: (i32, i32),
    /// a, b, c, d of sample_m121 as [texel][channel]
    t: [[u8; 4]; 4],
    f: [[f32; 4]; 4],
    same: [bool; 4],
    hits: u32,
}

impl<'a> Texels<'a> {
    fn new(p: &'a DrawParams) -> Self {
        // SAFETY: as in sample_m121: p.tex points to a live tiled RGBA8 texture of tex_w x tex_h for this draw
        let data = unsafe { std::slice::from_raw_parts(p.tex, crate::texfmt::size(0, p.tex_w as u32, p.tex_h as u32)) };
        Texels { p, data, at: (i32::MIN, i32::MIN), t: [[0; 4]; 4], f: [[0.0; 4]; 4], same: [false; 4], hits: 0 }
    }
    #[inline(always)]
    fn fetch(&self, x: i32, y: i32) -> [u8; 4] {
        let p = self.p;
        crate::texfmt::texel(0, self.data, p.tex_w as u32, wrap_coord(x, p.tex_w as u32, p.wrap_s), wrap_coord(y, p.tex_h as u32, p.wrap_t))
    }
    #[inline(always)]
    fn get(&mut self, s: f32, t: f32) -> [u8; 4] {
        let (fx, fy) = (s * self.p.tex_w as f32 - 0.5, t * self.p.tex_h as f32 - 0.5);
        let (x0, y0) = (floor_i32(fx), floor_i32(fy));
        if (x0, y0) == self.at {
            self.hits += 1;
        } else {
            self.load(x0, y0);
        }
        let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
        let [a, b, c, d] = &self.f;
        [0, 1, 2, 3].map(|k: usize| {
            if self.same[k] {
                return self.t[0][k];
            }
            let top = a[k] * (1.0 - ax) + b[k] * ax;
            let bot = c[k] * (1.0 - ax) + d[k] * ax;
            round_u8(top * (1.0 - ay) + bot * ay)
        })
    }
    #[inline(never)]
    fn load(&mut self, x0: i32, y0: i32) {
        // one texel to the right on the same rows: b and d become a and c (at = MIN never matches: x0 > MIN)
        if self.at.1 == y0 && x0.checked_sub(1) == Some(self.at.0) && self.at.0 != i32::MIN {
            (self.t[0], self.t[2]) = (self.t[1], self.t[3]);
        } else {
            (self.t[0], self.t[2]) = (self.fetch(x0, y0), self.fetch(x0, y0.wrapping_add(1)));
        }
        (self.t[1], self.t[3]) = (self.fetch(x0.wrapping_add(1), y0), self.fetch(x0.wrapping_add(1), y0.wrapping_add(1)));
        self.f = self.t.map(|t| t.map(|v| v as f32));
        self.same = [0, 1, 2, 3].map(|k: usize| self.t[1][k] == self.t[0][k] && self.t[2][k] == self.t[0][k] && self.t[3][k] == self.t[0][k]);
        // huge or non-finite coordinates (saturated casts) are not kept: ax/ay are not in 0..1 there
        let fine = x0.unsigned_abs() < 1 << 22 && y0.unsigned_abs() < 1 << 22;
        self.at = if fine { (x0, y0) } else { (i32::MIN, i32::MIN) };
        if !fine {
            self.same = [false; 4];
        }
    }
}

impl SoftDevice {
    /// Fills the textured triangle `sp` (object corners `v`), clipped to `b` = [minx, maxx, miny, maxy].
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn m152_tex(&mut self, p: &DrawParams, v: &[GxVertex; 3], sp: &[(f32, f32); 3], area: f32, tiny: f32, b: [i32; 4]) {
        let [minx, maxx, miny, maxy] = b;
        let miny = miny.max(self.rows.0.min(i32::MAX as u32) as i32);
        let maxy = maxy.min(self.rows.1.min(i32::MAX as u32) as i32 - 1);
        TEX_N[0].fetch_add(1, Relaxed);
        let premul = p._pad == crate::device::PAD_PREMUL_CT;
        let plain = !premul && p.mul == [255; 4] && p.add == [0; 4]; // tev(b, 255, 0) = b
        // straight into the planes: no depth test, colour written, one of the two usual blend equations
        let direct = p.zmode == zmode::OFF && p.color_write != 0 && self.rgba_buf.is_none() && self.alpha.is_some()
            && matches!(p.blend, blend::NORMAL | blend::PREMULTIPLIED);
        let normal = p.blend == blend::NORMAL;
        let vs = [(sp[1], sp[2]), (sp[2], sp[0]), (sp[0], sp[1])];
        let inv = vs.map(|(a, b)| 1.0 / (b.1 - a.1));
        let mut tx = Texels::new(p);
        let (w, ox, oy) = (self.w as usize, self.ox as i32, self.oy as i32);
        let (mut searches, mut npx) = (0u32, 0u32);
        for py in miny..=maxy {
            let y = py as f32 + 0.5 + 1.0 / 4096.0;
            let edges = [0, 1, 2].map(|i: usize| {
                let (a, b): ((f32, f32), (f32, f32)) = vs[i];
                Edge { c: (b.0 - a.0) * (y - a.1), k: b.1 - a.1, ax: a.0 }
            });
            let (lo, hi) = row_span(&edges, &inv, area, tiny, minx, maxx, &mut searches);
            if lo > hi {
                continue;
            }
            npx = npx.wrapping_add((hi - lo + 1) as u32);
            #[cfg(not(target_os = "rvl-ios"))]
            M56_RASTER[1].fetch_add((hi - lo + 1) as u64, Relaxed);
            let row = (py - oy) as usize * w;
            for px in lo..=hi {
                // the arithmetic of `tri` and `shade`, operation by operation
                let (w0, w1, w2) = (edges[0].at(px) / area, edges[1].at(px) / area, edges[2].at(px) / area);
                let x = w0 * v[0].x + w1 * v[1].x + w2 * v[2].x;
                let y = w0 * v[0].y + w1 * v[1].y + w2 * v[2].y;
                let s = p.tm[0] * x + p.tm[1] * y + p.tm[2];
                let t = p.tm[3] * x + p.tm[4] * y + p.tm[5];
                let src = if p.linear != 0 { tx.get(s, t) } else { sample_m121(p, s, t) };
                let c = if plain {
                    src
                } else if premul {
                    premul_ct_texel(src, p.mul, p.add)
                } else {
                    [0, 1, 2, 3].map(|k: usize| tev(src[k], p.mul[k], p.add[k]))
                };
                if !direct {
                    self.shade_s(p, px as u32, py as u32, c);
                    continue;
                }
                let i = row + (px - ox) as usize;
                let a = c[3] as u32;
                let d = &mut self.rgb[i];
                if a == 255 {
                    *d = [c[0], c[1], c[2]];
                } else if normal {
                    *d = [0, 1, 2].map(|k: usize| div255(c[k] as u32 * a + d[k] as u32 * (255 - a)) as u8);
                } else {
                    *d = [0, 1, 2].map(|k: usize| (c[k] as u32 + div255(d[k] as u32 * (255 - a))).min(255) as u8);
                }
                if let Some(al) = self.alpha.as_mut() {
                    al[i] = (a + div255(al[i] as u32 * (255 - a))) as u8;
                }
            }
        }
        TEX_N[1].fetch_add(npx, Relaxed);
        TEX_N[2].fetch_add(tx.hits, Relaxed);
    }
}

/// Mission 152 (A4): a tiled BitmapData.draw executes the whole command list once per cell (72 cells for 2880 x 1501), so
/// every triangle of the level was fetched, transformed and rejected up to 72 times. The first cell records one box per
/// CHUNK triangles of each indexed draw; later cells skip chunks whose box is off the cell. The matrix of a draw is the
/// same for every cell (compared), so the boxes are kept in the target's pixels, in units of 2^shift pixels: 4 bytes.
/// Exact: a skipped chunk has no pixel in the window (its transformed box, grown by PAD pixels and rounded outwards,
/// misses the window; with every term below 1e6 the f32 error is below 1/4 pixel), and the order of what is drawn does
/// not change. Lives for one tiled draw only; shape buffers are neither rebuilt nor freed while a command list executes.
/// Switch m152-cull-off.txt (PC WIIFLASH_M152_CULL_OFF).
pub static CULL_ON: AtomicBool = AtomicBool::new(true);
/// Mission 152 (A5): cells a tiled draw does not touch keep their code or texture (no re-tiling, no encoding, no cache
/// flush); uniform cells start from their colour without decoding. Off with m152-cells-off.txt.
/// [cells skipped, uniform starts]
pub static CELLS_ON: AtomicBool = AtomicBool::new(true);
/// Mission 152 (A3b): one-colour triangles outside M150's rounding guard take the span fill (m152-thin-off.txt).
pub static THIN_ON: AtomicBool = AtomicBool::new(true);
pub static CELLS_N: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// [boxes tested, chunks skipped, draws without a box list (refused, full or changed order)] (wrapping)
pub static CULL_N: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
const CHUNK: usize = 4;
/// Boxes under one group box (the union of the next GROUP boxes)
const GROUP: usize = 16;
const PAD: f32 = 2.0;
/// Boxes kept for one draw (4 B each) with M154 off: 128 KiB, i.e. about 123,000 triangles; further meshes were not culled.
const MAX_BOXES: usize = 32768;
/// Mission 154 (B2): with M154 on. FPAW2's bee room (Bonus7) has ~350,000 triangles in one draw: under the M152 limit its
/// last 53 meshes ran whole in each of 135 windows (47.3 M triangles set up for 0.4 M useful ones = the owner's 84 s load).
/// Now: 512 KiB in pieces of 4 KiB, taken only as needed and freed after the draw; a mesh that does not fit, or whose
/// pieces are refused, gets one box per 16, 64 or 256 triangles; every mesh has a box of its own in any case.
pub static MAX_BOXES_M154: AtomicU32 = AtomicU32::new(131072);
/// Boxes per piece
const SEG: usize = if cfg!(test) { 256 } else { 1024 };
pub static BIG_ON: AtomicBool = AtomicBool::new(true);
/// [meshes skipped by their own box, meshes with coarser boxes, meshes with only their own box, most boxes in one draw]
pub static BIG_N: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// first/last column and row in units of 2^shift pixels, both inclusive
type Box8 = [u8; 4];
const ALL: Box8 = [0, 0, 255, 255];
const NONE: Box8 = [255, 255, 0, 0];
#[inline(always)]
fn join(a: Box8, b: &Box8) -> Box8 {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

struct Rec {
    /// (vertex buffer, index list, indices)
    key: (usize, usize, u32),
    m: [f32; 6],
    /// first box; u32::MAX = no boxes
    at: u32,
    /// triangles per box
    step: u16,
    /// the whole mesh
    all: Box8,
}

/// What `find` knows of a mesh: its first box, triangles per box, and the box of all of it.
#[derive(Clone, Copy)]
struct Found {
    at: Option<usize>,
    step: usize,
    all: Box8,
}

#[derive(Default)]
pub struct Chunks {
    draws: Vec<Rec>,
    /// SEG boxes each; a mesh's list starts at a multiple of GROUP, so a group lies in one piece
    segs: Vec<Vec<Box8>>,
    used: usize,
    next: usize,
    /// most boxes of this draw (M154 on)
    max: usize,
}

/// The unit of a w x h target's boxes: every pixel index >> shift fits a u8.
fn shift_of(w: u32, h: u32) -> u32 {
    let mut s = 3;
    while (w.max(h) >> s) > 255 {
        s += 1;
    }
    s
}

impl Chunks {
    /// A new cell: the same command list from its start.
    pub fn restart(&mut self) {
        self.next = 0;
    }

    /// The boxes of this mesh (recorded now when it is new). None = unknown mesh: draw everything.
    fn find(&mut self, buf: usize, idx: &[u16], v: usize, m: &[f32; 6], shift: u32, vx: &impl Fn(u16) -> GxVertex) -> Option<Found> {
        let key = (buf, idx.as_ptr() as usize, idx.len() as u32);
        let k = self.next;
        self.next += 1;
        if let Some(d) = self.draws.get(k) {
            let same = d.key == key && d.m.iter().zip(m).all(|(a, b)| a.to_bits() == b.to_bits());
            return same.then_some(Found { at: (d.at != u32::MAX).then_some(d.at as usize), step: d.step as usize, all: d.all });
        }
        if k != self.draws.len() || self.draws.try_reserve(1).is_err() {
            return None;
        }
        let big = BIG_ON.load(Relaxed);
        if k == 0 {
            // at most 1/16 of the memory that can be had now (the last reading; u32::MAX = none yet)
            let kib = crate::backend::m102s::AVAIL_KIB.load(Relaxed) as usize;
            self.max = (MAX_BOXES_M154.load(Relaxed) as usize).min(kib.saturating_mul(16));
        }
        let mut step = CHUNK;
        let mut at = None;
        loop {
            // one list of boxes, then (more than one group) one box per group; both start at a multiple of GROUP
            let n = idx.len().div_ceil(step * v);
            if big && n <= 1 {
                break; // the mesh's own box says the same
            }
            let all = Self::room(n);
            let left = if big { self.max.saturating_sub(self.used) } else { MAX_BOXES.saturating_sub(self.used) };
            // a fine list may take at most half of what is left, so that the following meshes get boxes too
            if (all <= left / 2 || (all <= left && (!big || step == 256 || self.used == 0))) && self.grow(self.used + all) {
                at = Some(self.used);
                self.used += all;
                break;
            }
            if !big || step == 256 {
                break;
            }
            step *= 4;
        }
        if big {
            BIG_N[3].fetch_max(self.used as u32, Relaxed);
            if step != CHUNK {
                BIG_N[1].fetch_add(1, Relaxed);
            }
            if at.is_none() && idx.len() > step * v {
                BIG_N[2].fetch_add(1, Relaxed);
            }
        }
        if at.is_none() && !big {
            self.draws.push(Rec { key, m: *m, at: u32::MAX, step: step as u16, all: ALL });
            return Some(Found { at, step, all: ALL });
        }
        let unit = 1.0 / (1u32 << shift) as f32;
        let mut all = NONE;
        let n = idx.len().div_ceil(step * v);
        let groups = at.map(|a| a + n.next_multiple_of(GROUP)).filter(|_| n > GROUP);
        let mut group = NONE;
        for (i, c) in idx.chunks(step * v).enumerate() {
            let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            let mut good = true;
            for &i in c {
                let v = vx(i);
                let (a, c, d, e) = (m[0] * v.x, m[2] * v.y, m[1] * v.x, m[3] * v.y);
                // large or not finite: never skipped
                good &= a.abs() + c.abs() + m[4].abs() < 1e6 && d.abs() + e.abs() + m[5].abs() < 1e6;
                let (x, y) = (a + c + m[4], d + e + m[5]);
                // Mission 154: plain comparisons, a NaN changes nothing just as with min/max (which cost 6 branches each on PowerPC)
                if x < b[0] { b[0] = x }
                if x > b[2] { b[2] = x }
                if y < b[1] { b[1] = y }
                if y > b[3] { b[3] = y }
            }
            // `as u8` truncates and saturates: below 0 -> 0 (first column), past the end -> 255
            let q = if good { [((b[0] - PAD) * unit) as u8, ((b[1] - PAD) * unit) as u8, ((b[2] + PAD) * unit) as u8, ((b[3] + PAD) * unit) as u8] } else { ALL };
            all = join(all, &q);
            if let Some(a) = at {
                self.put(a + i, q);
                if let Some(g) = groups {
                    group = join(group, &q);
                    if i % GROUP == GROUP - 1 || i == n - 1 {
                        self.put(g + i / GROUP, group);
                        group = NONE;
                    }
                }
            }
        }
        if !big {
            all = ALL; // 1.52: no box of the whole mesh
        }
        self.draws.push(Rec { key, m: *m, at: at.map_or(u32::MAX, |a| a as u32), step: step as u16, all });
        Some(Found { at, step, all })
    }

    /// Boxes taken by a list of n.
    fn room(n: usize) -> usize {
        n.next_multiple_of(GROUP) + if n > GROUP { n.div_ceil(GROUP).next_multiple_of(GROUP) } else { 0 }
    }
    /// Pieces for `total` boxes; false = refused.
    fn grow(&mut self, total: usize) -> bool {
        while self.segs.len() * SEG < total {
            let mut s: Vec<Box8> = Vec::new();
            #[cfg(test)]
            if tests::refuse_piece() {
                self.segs.truncate(self.used.div_ceil(SEG));
                return false;
            }
            if self.segs.try_reserve(1).is_err() || s.try_reserve_exact(SEG).is_err() {
                self.segs.truncate(self.used.div_ceil(SEG)); // memory is short: nothing is held back
                return false;
            }
            s.resize(SEG, ALL);
            self.segs.push(s);
        }
        true
    }
    #[inline(always)]
    fn put(&mut self, i: usize, b: Box8) {
        self.segs[i / SEG][i % SEG] = b;
    }
    /// `n` <= GROUP boxes from `i`, a multiple of GROUP.
    #[inline(always)]
    fn group(&self, i: usize, n: usize) -> &[Box8] {
        &self.segs[i / SEG][i % SEG..i % SEG + n]
    }
}

/// True when a triangle's three corners lie on the far side of one window edge (grown by a pixel): `tri` would reject it
/// after its area, minimum and rounding work. NaN and huge values compare false or are caught by the box test (ALL).
#[inline(always)]
fn off_window(q: &[GxVertex; 3], m: &[f32; 6], w: &[f32; 4]) -> bool {
    let x = |v: &GxVertex| m[0] * v.x + m[2] * v.y + m[4];
    let (a, b, c) = (x(&q[0]), x(&q[1]), x(&q[2]));
    if (a < w[0] && b < w[0] && c < w[0]) || (a > w[2] && b > w[2] && c > w[2]) {
        return true;
    }
    let y = |v: &GxVertex| m[1] * v.x + m[3] * v.y + m[5];
    let (a, b, c) = (y(&q[0]), y(&q[1]), y(&q[2]));
    (a < w[1] && b < w[1] && c < w[1]) || (a > w[3] && b > w[3] && c > w[3])
}

/// True when the box misses the window (both in box units, inclusive).
#[inline(always)]
fn misses(b: &Box8, w: &[u32; 4]) -> bool {
    (b[2] as u32) < w[0] || (b[0] as u32) > w[2] || (b[3] as u32) < w[1] || (b[1] as u32) > w[3]
}

impl SoftDevice {
    /// Turns this window target into a clip-only one that shares `c` with the draw's other cells.
    pub fn m152_set_chunks(&mut self, c: Box<Chunks>) {
        self.windowed = false; // the tiled draw covers the outside with its other cells: no overflow test needed
        self.m152_chunks = Some(c);
    }
    /// Mission 152 (B3): a window target over planes that already hold the window's pixels (backend_m152.rs).
    pub fn m152_window(full_w: u32, full_h: u32, r: [u32; 4], rgb: Vec<[u8; 3]>, alpha: Vec<u8>, z: Vec<u32>, own: (usize, usize)) -> Self {
        assert!(rgb.len() == (r[2] * r[3]) as usize && alpha.len() == rgb.len());
        // Mission 153 (C1): made as an empty target, then given the planes. Before, with_rgba_reusing reserved two more planes
        // (214 + 71 KiB, infallibly) for every window only to drop them here: FATAL of the 1.52 engine on the PC Wii memory
        // model in the 8th bonus-room entry of FPAW2, in the very path that exists for a full heap.
        let z = if z.capacity() < rgb.len() { Vec::new() } else { z };
        let mut d = Self::with_rgba_reusing(0, 0, &[], Vec::new(), Vec::new(), z);
        (d.w, d.h, d.normal) = (r[2], r[3], (r[2], 1.0));
        (d.rgb, d.alpha, d.m152_own) = (rgb, Some(alpha), own);
        (d.ox, d.oy, d.fw, d.fh) = (r[0], r[1], full_w, full_h);
        d
    }
    /// Mission 152 (A5): the rows that may have changed, written into the tiled RGBA8 texture `out` (w x h) of the cell
    /// at (cx, cy); the same bytes as into_rgba_parts + texels::tile_rgba8_region for those rows.
    pub fn m152_tile_rows(&self, cx: u32, cy: u32, w: u32, h: u32, out: &mut [u8]) {
        let (y0, y1) = (self.m152_rows[0].max(self.oy), self.m152_rows[1].min(self.oy + self.h));
        let Some(alpha) = self.alpha.as_ref() else { return };
        let x0 = (self.ox - cx) as usize;
        assert!(x0 + self.w as usize <= w as usize && y1 <= cy + h && out.len() >= crate::texels::tiled_size(w, h));
        let row_bytes = (w.next_multiple_of(4) / 4 * 64) as usize;
        for y in y0..y1 {
            let ty = (y - cy) as usize;
            let line = &mut out[ty / 4 * row_bytes..(ty / 4 + 1) * row_bytes];
            let sub = ty % 4 * 8;
            let s = ((y - self.oy) * self.w) as usize;
            let (rgb, al) = (&self.rgb[s..s + self.w as usize], &alpha[s..s + self.w as usize]);
            let mut k = 0;
            while k < rgb.len() {
                let tx = x0 + k;
                let i = tx / 4 * 64 + sub;
                if tx % 4 == 0 && k + 4 <= rgb.len() {
                    // four texels of one block
                    let b: &mut [u8; 40] = (&mut line[i..i + 40]).try_into().unwrap();
                    let c: &[[u8; 3]; 4] = rgb[k..k + 4].try_into().unwrap();
                    let a: &[u8; 4] = al[k..k + 4].try_into().unwrap();
                    for j in 0..4 {
                        b[2 * j] = a[j];
                        b[2 * j + 1] = c[j][0];
                        b[32 + 2 * j] = c[j][1];
                        b[33 + 2 * j] = c[j][2];
                    }
                    k += 4;
                    continue;
                }
                let (i, c) = (i + tx % 4 * 2, rgb[k]);
                line[i] = al[k];
                line[i + 1] = c[0];
                line[i + 32] = c[1];
                line[i + 33] = c[2];
                k += 1;
            }
        }
    }
    /// Mission 152 (A5): the planes back for the next cell, without the RGBA copy of into_rgba_parts.
    pub fn m152_into_planes(self) -> (Vec<[u8; 3]>, Vec<u8>, Vec<u32>) {
        (self.rgb, self.alpha.unwrap_or_default(), self.z)
    }
    pub fn m152_take_chunks(&mut self) -> Option<Box<Chunks>> {
        self.m152_chunks.take()
    }

    /// The triangles (or separate lines: the shapes' anti-aliasing edges) of an indexed draw, chunk by chunk. False = not this case (nothing drawn).
    pub(super) fn m152_tris(&mut self, p: &DrawParams, buf: usize, idx: &[u16], vx: impl Fn(u16) -> GxVertex) -> bool {
        if self.x_scale != 1.0 || self.view_left() != 0.0 {
            return false;
        }
        let Some(mut c) = self.m152_chunks.take() else { return false };
        let v = if matches!(p.prim, prim::LINES) { 2 } else { 3 }; // vertices per primitive
        let shift = shift_of(self.fw, self.fh);
        let f = c.find(buf, idx, v, &p.m, shift, &vx);
        let w = [self.ox >> shift, self.oy >> shift, (self.ox + self.w - 1) >> shift, (self.oy + self.h - 1) >> shift];
        if f.is_some_and(|f| misses(&f.all, &w)) {
            BIG_N[0].fetch_add(1, Relaxed); // Mission 154 (B2): the whole mesh lies elsewhere
            self.m152_chunks = Some(c);
            return true;
        }
        let (at, step) = f.map_or((None, CHUNK), |f| (f.at, f.step));
        let corners = at.is_some() || (f.is_some() && BIG_ON.load(Relaxed));
        let wf = [self.ox as f32 - 1.0, self.oy as f32 - 1.0, (self.ox + self.w) as f32 + 1.0, (self.oy + self.h) as f32 + 1.0];
        let (mut tested, mut skipped) = (0u32, 0u32);
        let mut ran = [0u32; 3]; // Mission 154 (A2)
        let mut flat = if v == 3 { self.m154_flat_mesh(p) } else { None };
        let mut tex = if v == 3 { self.m154_tex_mesh(p) } else { None };
        let n = idx.len().div_ceil(step * v);
        let groups = at.map(|a| a + n.next_multiple_of(GROUP)).filter(|_| n > GROUP);
        for (g, part) in idx.chunks(step * v * GROUP).enumerate() {
            if let Some(a) = groups {
                tested += 1;
                if misses(&c.group(a + g / GROUP * GROUP, GROUP)[g % GROUP], &w) {
                    skipped += part.len().div_ceil(CHUNK * v) as u32;
                    continue;
                }
            }
            let boxes = at.map_or(&[][..], |a| c.group(a + g * GROUP, GROUP.min(n - g * GROUP)));
            for (k, t) in part.chunks(step * v).enumerate() {
                if let Some(b) = boxes.get(k) {
                    tested += 1;
                    if misses(b, &w) {
                        skipped += t.len().div_ceil(CHUNK * v) as u32;
                        continue;
                    }
                }
                if v == 2 {
                    ran[2] += t.len() as u32 / 2;
                    for l in t.chunks_exact(2) {
                        self.line(p, vx(l[0]), vx(l[1]));
                    }
                } else {
                    for t in t.chunks_exact(3) {
                        let q = [vx(t[0]), vx(t[1]), vx(t[2])];
                        if flat.is_some() || tex.is_some() {
                            // Mission 154 (B3): the corners once for the window test and the drawing
                            let sp = q.map(|v| (p.m[0] * v.x + p.m[2] * v.y + p.m[4], p.m[1] * v.x + p.m[3] * v.y + p.m[5]));
                            if (sp[0].0 < wf[0] && sp[1].0 < wf[0] && sp[2].0 < wf[0]) || (sp[0].0 > wf[2] && sp[1].0 > wf[2] && sp[2].0 > wf[2])
                                || (sp[0].1 < wf[1] && sp[1].1 < wf[1] && sp[2].1 < wf[1]) || (sp[0].1 > wf[3] && sp[1].1 > wf[3] && sp[2].1 > wf[3])
                            {
                                ran[1] += 1;
                                continue;
                            }
                            if match (&mut flat, &mut tex) {
                                (Some(f), _) => self.m154_flat_tri(p, f, &q, &sp),
                                (_, Some(t)) => self.m154_tex_tri(p, t, &q, &sp),
                                _ => false,
                            } {
                                ran[0] += 1;
                                continue;
                            }
                        }
                        if corners && off_window(&q, &p.m, &wf) {
                            ran[1] += 1;
                            continue;
                        }
                        ran[0] += 1;
                        self.tri(p, q);
                    }
                }
            }
        }
        if let Some(f) = &flat {
            m154::done(f);
        }
        if let Some(t) = &tex {
            m154::tex_done(t);
        }
        (0..3).for_each(|i| { crate::m154::RUN_N[i].fetch_add(ran[i], Relaxed); });
        CULL_N[0].fetch_add(tested, Relaxed);
        CULL_N[1].fetch_add(skipped, Relaxed);
        if at.is_none() && n > 1 {
            CULL_N[2].fetch_add(1, Relaxed);
        }
        self.m152_chunks = Some(c);
        true
    }
}

pub fn line() -> String {
    let v: Vec<u32> = SPAN_N.iter().map(|a| a.load(Relaxed)).collect();
    format!("flat spans {} (triangles {}, row searches {}, pixels copied {}, pixels blended/masked {}, invisible triangles {}) | cell culling {} (boxes tested {}, chunks skipped {}, draws without boxes {}) | cells {} (untouched {}, uniform starts {}) | textured spans {} (triangles {}, pixels {}, with the same texels {})",
        SPAN_ON.load(Relaxed) as u8, v[0], v[1], v[2], v[3], v[4],
        CULL_ON.load(Relaxed) as u8, CULL_N[0].load(Relaxed), CULL_N[1].load(Relaxed), CULL_N[2].load(Relaxed),
        CELLS_ON.load(Relaxed) as u8, CELLS_N[0].load(Relaxed), CELLS_N[1].load(Relaxed),
        TEX_ON.load(Relaxed) as u8, TEX_N[0].load(Relaxed), TEX_N[1].load(Relaxed), TEX_N[2].load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Random flat triangles (slivers, huge, far translations, shared edges), every blend mode, masks, alphas incl. 0 and
    /// 255, both target kinds, whole images and windows: spans on = spans off = M150 off, byte for byte.
    #[test]
    fn m152_spans_match_the_general_path() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (w, h) = (157u32, 103u32);
        let init: Vec<u8> = (0..(w * h * 4) as usize).map(|i| (i * 29 % 253) as u8).collect();
        let modes = [blend::NORMAL, blend::PREMULTIPLIED, blend::ADD, blend::ADD_PREMULTIPLIED, blend::MULTIPLY, blend::SCREEN, blend::SUBTRACT, blend::INVERT];
        let n0 = SPAN_N[0].load(Relaxed);
        THIN_ON.store(false, Relaxed); // exact comparison (thin triangles: the next test)
        for case in 0..8u32 {
            let (scale, tx, ty) = [(1.0f32, 0.0f32, 0.0f32), (40.0, -2000.0, -1500.0), (0.05, 30.0, 20.0), (1.0, -2740.5, -1860.25)][case as usize % 4];
            let window = case >= 4;
            let mut out = Vec::new();
            for (span, flat) in [(true, true), (false, true), (false, false)] {
                SPAN_ON.store(span, Relaxed);
                let mut d = if window {
                    let r = [40u32, 30, 61, 50];
                    let px: Vec<u8> = init[..(r[2] * r[3] * 4) as usize].to_vec();
                    SoftDevice::with_rgba_window(w, h, r, &px, Vec::new(), Vec::new(), Vec::new())
                } else {
                    SoftDevice::with_rgba(w, h, &init)
                };
                d.m150_flat = flat;
                let mut seed = 0x9E37_79B9u32 ^ case;
                let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
                let mut last = [GxVertex { x: 0.0, y: 0.0, rgba: [0; 4] }; 3];
                for i in 0..6000usize {
                    let mut c = rnd().to_le_bytes();
                    match i % 4 { 0 => c[3] = 255, 1 => c[3] = [0, 1, 128, 254][i / 4 % 4], _ => {} }
                    let mut v = [GxVertex { x: 0.0, y: 0.0, rgba: c }; 3];
                    for q in v.iter_mut() {
                        q.x = (rnd() % 2000) as f32 / 10.0 - 20.0;
                        q.y = (rnd() % 1400) as f32 / 10.0 - 20.0;
                        if i % 3 == 0 { q.x = q.x.floor() + 0.5; q.y = q.y.floor() + 0.5; } // samples near edges
                    }
                    if case % 4 == 3 { for q in v.iter_mut() { q.x += 2740.5; q.y += 1860.25; } }
                    if i % 7 == 0 { v[2].x = v[1].x + 0.01; v[2].y = v[1].y + 0.003; }
                    if i % 5 == 0 { v[0] = GxVertex { rgba: c, ..last[1] }; v[1] = GxVertex { rgba: c, ..last[0] }; } // shared edge
                    last = v;
                    let mut p = DrawParams::new([scale, 0.0, 0.0, scale, tx, ty]);
                    p.blend = modes[i / 2 % modes.len()];
                    if i % 2 == 0 { p.blend = blend::NORMAL; }
                    match i % 11 {
                        0 => { p.zmode = zmode::WRITE; p.zlevel = 1 + (i as u32 / 11) % 2; p.color_write = 0; }
                        1 | 2 => { p.zmode = zmode::TEST_EQUAL; p.zlevel = (i as u32 / 11) % 3; }
                        _ => {}
                    }
                    d.draw(&p, Verts::Direct(&v[..]));
                }
                out.push(d.rgba_bytes());
            }
            SPAN_ON.store(true, Relaxed);
            assert!(out[1] == out[2], "case {case}: M150 differs from the general path");
            assert!(out[0] == out[1], "case {case}: spans differ");
        }
        THIN_ON.store(true, Relaxed);
        assert!(SPAN_N[0].load(Relaxed) > n0.wrapping_add(10_000), "span path not taken");
    }

    /// Textured triangles (A3c): the span path gives the general path's bytes: gradients stretched and shrunk, bitmaps 1:1,
    /// every wrap mode, nearest sampling, colour transforms, masks, all blend modes, far coordinates.
    #[test]
    fn m152_textured_spans_match_the_general_path() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (w, h) = (157u32, 103u32);
        let mut seed = 0x1520_7e87u32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let mut texs = Vec::new();
        for (tw, th, kind) in [(256u32, 4u32, 0), (64, 64, 1), (37, 13, 2), (256, 256, 3)] {
            let mut buf = crate::device::AlignedBuf::new(crate::texels::tiled_size(tw, th)).expect("texture");
            let img: Vec<u8> = (0..tw * th).flat_map(|i| {
                let (x, y) = (i % tw, i / tw);
                match kind {
                    0 => [x as u8, 255 - x as u8, 80, 255],
                    1 => { let v = rnd(); let a = (v >> 24) as u8 | 1; [(v as u8).min(a), ((v >> 8) as u8).min(a), ((v >> 16) as u8).min(a), a] }
                    2 => if (x / 5 + y / 4) % 2 == 0 { [200, 10, 30, 255] } else { [0, 0, 0, 0] },
                    _ => [y as u8 / 2, y as u8 / 2, x as u8 / 2, 128 + x as u8 / 2],
                }
            }).collect();
            crate::texels::tile_rgba8(&img, tw, th, tw as usize * 4, buf.as_mut_slice());
            texs.push((buf, tw, th));
        }
        let init: Vec<u8> = (0..(w * h * 4) as usize).map(|i| (i * 29 % 253) as u8).collect();
        let modes = [blend::NORMAL, blend::PREMULTIPLIED, blend::ADD, blend::ADD_PREMULTIPLIED, blend::MULTIPLY, blend::SCREEN, blend::SUBTRACT, blend::INVERT];
        let mut list = Vec::new();
        for i in 0..5000usize {
            let far = i % 3 == 0;
            let o = if far { (2740.5f32, 1860.25f32) } else { (0.0, 0.0) };
            let v = [0; 3].map(|_| GxVertex { x: o.0 + (rnd() % 2000) as f32 / 10.0 - 20.0, y: o.1 + (rnd() % 1400) as f32 / 10.0 - 20.0, rgba: [255; 4] });
            let (buf, tw, th) = &texs[i % texs.len()];
            let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, -o.0, -o.1]);
            (p.tex, p.tex_w, p.tex_h) = (buf.as_ptr(), *tw as u16, *th as u16);
            (p.wrap_s, p.wrap_t) = ([wrap::CLAMP, wrap::REPEAT, wrap::MIRROR][i / 4 % 3], [wrap::CLAMP, wrap::REPEAT, wrap::MIRROR][i / 12 % 3]);
            p.linear = (i % 5 != 0) as u8;
            let k = [1.0 / *tw as f32, 1.0 / 2000.0, 0.3, 1.0 / 150.0][i / 7 % 4];
            p.tm = [k, k * 0.1, -k * o.0, -k * 0.2, k, 0.25];
            p.blend = if i % 2 == 0 { modes[i / 2 % 2] } else { modes[i / 2 % modes.len()] };
            if i % 6 == 1 { p.mul = [200, 255, 128, 220]; p.add = [10, -20, 0, 0]; }
            if i % 6 == 2 { p._pad = crate::device::PAD_PREMUL_CT; p.mul = [255, 90, 255, 200]; p.add = [-30, 0, 40, 5]; }
            match i % 11 {
                0 => { p.zmode = zmode::WRITE; p.zlevel = 1 + (i as u32 / 11) % 2; p.color_write = 0; }
                1 | 2 => { p.zmode = zmode::TEST_EQUAL; p.zlevel = (i as u32 / 11) % 3; }
                _ => {}
            }
            list.push((p, v));
        }
        for window in [false, true] {
            let mut out = Vec::new();
            for on in [true, false] {
                TEX_ON.store(on, Relaxed);
                let r = if window { [40u32, 30, 61, 50] } else { [0, 0, w, h] };
                let mut d = SoftDevice::with_rgba_window(w, h, r, &init[..(r[2] * r[3] * 4) as usize], Vec::new(), Vec::new(), Vec::new());
                let n = TEX_N[2].load(Relaxed);
                let steps: Vec<Vec<u8>> = list.iter().enumerate().filter_map(|(i, (p, v))| { d.draw(p, Verts::Direct(&v[..])); (i % 50 == 49).then(|| d.rgba_bytes()) }).collect();
                assert_eq!(TEX_N[2].load(Relaxed) != n, on, "path taken");
                out.push(steps);
            }
            TEX_ON.store(true, Relaxed);
            for (k, (a, b)) in out[0].iter().zip(&out[1]).enumerate() {
                assert!(a == b, "window {window}: draws {}..{} differ", k * 50, k * 50 + 50);
            }
        }
    }

    /// Thin / far triangles (A3b): exactly the general path's coverage (depth writes), and one colour inside it.
    #[test]
    fn m152_thin_triangles_cover_the_same_pixels() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (w, h) = (252u32, 252u32);
        let mut seed = 0x1520_0A3Bu32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let (mut covered, mut thin) = (0usize, 0usize);
        for i in 0..4000u32 {
            let c = [10, 200, 90, 255];
            let (x, y) = (2600.0 + (rnd() % 2520) as f32 / 10.0, 1200.0 + (rnd() % 2520) as f32 / 10.0);
            let (dx, dy) = ((rnd() % 4000) as f32 / 10.0 - 200.0, (rnd() % 4000) as f32 / 10.0 - 200.0);
            let e = (rnd() % 100) as f32 / 50.0;
            let v = [(x, y), (x + dx, y + dy), (x + dx * 0.5 + e, y + dy * 0.5 - e * 0.7)].map(|(x, y)| GxVertex { x, y, rgba: c });
            let run = |on: bool, mask: bool| {
                THIN_ON.store(on, Relaxed);
                let mut d = SoftDevice::with_rgba_window(2880, 1501, [2600, 1200, w, h], &vec![0; (w * h * 4) as usize], Vec::new(), Vec::new(), Vec::new());
                let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                if mask { p.zmode = zmode::WRITE; p.zlevel = 1; p.color_write = 0; }
                d.draw(&p, Verts::Direct(&v[..]));
                (d.z.clone(), d.rgba_bytes())
            };
            let n = SPAN_N[0].load(Relaxed);
            let (z0, _) = run(false, true);
            if SPAN_N[0].load(Relaxed) == n { thin += 1; }
            let (z1, _) = run(true, true);
            let z = |v: &Vec<u32>, k: usize| v.get(k).copied().unwrap_or(0);
            let (_, px) = run(true, false);
            for k in 0..(w * h) as usize {
                assert!(z(&z0, k) == z(&z1, k), "triangle {i}: coverage differs");
                assert!(px[k * 4..k * 4 + 4] == if z(&z0, k) == 1 { c } else { [0; 4] }, "triangle {i}: colour");
                covered += z(&z0, k) as usize;
            }
        }
        THIN_ON.store(true, Relaxed);
        assert!(thin > 1000 && covered > 10_000, "weak test: thin {thin} covered {covered}");
    }

    /// Pieces of boxes that may still be had (u32::MAX = all), and pieces refused: the forced refusal of `grow`.
    static PIECES_LEFT: AtomicU32 = AtomicU32::new(u32::MAX);
    static REFUSED: AtomicU32 = AtomicU32::new(0);
    pub(super) fn refuse_piece() -> bool {
        match PIECES_LEFT.load(Relaxed) {
            u32::MAX => false,
            0 => { REFUSED.fetch_add(1, Relaxed); true }
            n => { PIECES_LEFT.store(n - 1, Relaxed); false }
        }
    }

    /// Cells drawn with shared chunk boxes = the same region of one whole render (two draws, masks, lines between).
    #[test]
    fn m152_culled_cells_match_the_whole_render() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (w, h, ts) = (400u32, 300u32, 100u32);
        let mut seed = 0x1521_1521u32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let mut lists = Vec::new();
        for _ in 0..3 {
            let n = 900usize;
            let mut buf = crate::device::AlignedBuf::new(n * 12).expect("test buffer");
            for i in 0..n {
                // neighbouring triangles, as a tessellator emits them, with a few huge ones and one NaN vertex
                let (cx, cy) = ((i / 3 * 7 % 400) as f32, (i / 9 * 3) as f32);
                let k = if i / 3 % 97 == 0 { 40.0 } else { 1.0 };
                let mut v = GxVertex { x: cx + (rnd() % 300) as f32 / 10.0 * k, y: cy + (rnd() % 300) as f32 / 10.0 * k, rgba: [i as u8 / 3 * 3, 90, 200, if i / 3 % 2 == 0 { 255 } else { 120 }] };
                v.rgba[0] = (i / 3) as u8;
                if i == 500 { v.x = f32::NAN; }
                buf.as_mut_slice()[i * 12..i * 12 + 4].copy_from_slice(&v.x.to_ne_bytes());
                buf.as_mut_slice()[i * 12 + 4..i * 12 + 8].copy_from_slice(&v.y.to_ne_bytes());
                buf.as_mut_slice()[i * 12 + 8..i * 12 + 12].copy_from_slice(&v.rgba);
            }
            lists.push((buf, (0..n as u16).collect::<Vec<u16>>()));
        }
        let draw = |d: &mut SoftDevice| {
            for (k, (buf, idx)) in lists.iter().enumerate() {
                let mut p = DrawParams::new([1.1, 0.1, -0.2, 0.9, 5.0, -3.0]);
                if k == 0 { p.zmode = zmode::WRITE; p.zlevel = 1; p.color_write = 0; }
                if k == 1 { p.zmode = zmode::TEST_EQUAL; p.zlevel = 1; }
                d.draw(&p, Verts::Indexed { buf, count: idx.len(), idx, uni: None });
                p.prim = prim::LINES; // the same vertices as separate lines (long ones and a NaN end among them)
                d.draw(&p, Verts::Indexed { buf, count: idx.len(), idx, uni: None });
            }
        };
        let init = vec![0u8; (w * h * 4) as usize];
        let mut whole = SoftDevice::with_rgba(w, h, &init);
        draw(&mut whole);
        let whole = whole.rgba_bytes();
        // Mission 154 (B2): the 1.52 limit, no memory for boxes at all, coarse boxes, all boxes; then every piece refused, and
        // the second and every later one, as by a full heap (`grow`)
        let s0 = CULL_N[1].load(Relaxed);
        for (big, max, ok) in [(false, 0, u32::MAX), (true, 0, u32::MAX), (true, 16, u32::MAX), (true, 64, u32::MAX), (true, 200, u32::MAX),
            (true, 131072, u32::MAX), (true, 131072, 0), (true, 131072, 1), (false, 0, 0)] {
        PIECES_LEFT.store(ok, Relaxed);
        let r0 = REFUSED.load(Relaxed);
        BIG_ON.store(big, Relaxed);
        MAX_BOXES_M154.store(max, Relaxed);
        let mut c = Box::new(Chunks::default());
        for j in 0..h / ts {
            for i in 0..w / ts {
                let r = [i * ts, j * ts, ts, ts];
                let mut d = SoftDevice::with_rgba_window(w, h, r, &init[..(ts * ts * 4) as usize], Vec::new(), Vec::new(), Vec::new());
                c.restart();
                d.m152_set_chunks(c);
                draw(&mut d);
                c = d.m152_take_chunks().expect("the boxes come back");
                let px = d.rgba_bytes();
                for y in 0..ts as usize {
                    let a = ((r[1] as usize + y) * w as usize + r[0] as usize) * 4;
                    let b = y * ts as usize * 4;
                    assert!(px[b..b + ts as usize * 4] == whole[a..a + ts as usize * 4], "cell {i},{j} row {y} big {big} max {max}");
                }
            }
        }
        assert_eq!(REFUSED.load(Relaxed) > r0, ok != u32::MAX, "refusals big {big} pieces {ok}");
        }
        PIECES_LEFT.store(u32::MAX, Relaxed);
        MAX_BOXES_M154.store(131072, Relaxed);
        BIG_ON.store(true, Relaxed);
        assert!(CULL_N[1].load(Relaxed) > s0.wrapping_add(50), "nothing was skipped");
    }

    /// Mission 154 (B3): the short path = `tri` + `m152_flat`, pixel for pixel: slivers as a tessellator makes them, tiny and
    /// huge triangles, corners exactly on sample points and pixel borders, degenerate ones, windows off the origin.
    #[test]
    fn m154_short_path_matches_tri() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut seed = 0x1540_0b33u32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let (fw, fh) = (3000u32, 2000u32);
        let mut painted = 0u64;
        for round in 0..400u32 {
            let win = [rnd() % 2700, rnd() % 1700, 1 + rnd() % 252, 1 + rnd() % 252];
            let (w0, h0) = (win[0] as f32, win[1] as f32);
            let n = 600usize;
            let mut buf = crate::device::AlignedBuf::new(n * 12).expect("test buffer");
            let mut at = (0.0f32, 0.0f32);
            for i in 0..n {
                let unit = [1.0f32, 0.05, 1.0 / 1024.0, 0.5, 1.0 / 4096.0][(round % 5) as usize];
                let size = [3.0f32, 30.0, 300.0, 1.0, 3000.0][(i / 3 % 5) as usize];
                let r = |v: u32| (v % 20001) as f32 / 10000.0 - 1.0;
                if i % 3 == 0 { at = (w0 + (rnd() % (win[2] * 4)) as f32 / 4.0, h0 + (rnd() % (win[3] * 4)) as f32 / 4.0); }
                let thin = if i / 3 % 3 == 0 { 0.02 } else { 1.0 };
                let (mut x, mut y) = (at.0 + r(rnd()) * size * thin, at.1 + r(rnd()) * size);
                if i / 3 % 7 == 0 { std::mem::swap(&mut x, &mut y); (x, y) = (x - at.1 + at.0, y - at.0 + at.1); }
                if i / 3 % 2 == 0 { x = (x / unit).round() * unit; y = (y / unit).round() * unit; }
                if i / 3 % 11 == 0 { x += 1.0 / 1024.0; y += 1.0 / 4096.0; }
                if i / 3 % 97 == 0 && i % 3 == 2 { x = [f32::NAN, f32::INFINITY, 5e6][i / 3 % 3]; }
                let rgba = [(i / 3) as u8, 200, 7, [255u8, 255, 120, 0, 1, 254][i / 3 % 6]];
                buf.as_mut_slice()[i * 12..i * 12 + 4].copy_from_slice(&x.to_ne_bytes());
                buf.as_mut_slice()[i * 12 + 4..i * 12 + 8].copy_from_slice(&y.to_ne_bytes());
                buf.as_mut_slice()[i * 12 + 8..i * 12 + 12].copy_from_slice(&rgba);
            }
            let idx: Vec<u16> = (0..n as u16).collect();
            let init: Vec<u8> = (0..win[2] * win[3]).flat_map(|k| { let a = if k % 3 == 0 { 255 } else { (k * 37) as u8 }; [(k * 91) as u8, (k * 13) as u8, (k * 7) as u8, a] }).collect();
            let mut out = Vec::new();
            for on in [false, true] {
                m154::TRI_ON.store(on, Relaxed);
                let mut d = SoftDevice::with_rgba_window(fw, fh, win, &init, Vec::new(), Vec::new(), Vec::new());
                d.m152_set_chunks(Box::new(Chunks::default()));
                let mut p = DrawParams::new(if round % 4 == 0 { [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] } else { [0.8, 0.013, -0.021, 0.5891, w0 * 0.2 + 1.7, h0 * 0.4 + 0.3] });
                if round % 6 == 0 { p.mul = [200, 255, 90, 180]; p.add = [3, 0, -5, 20]; }
                if round % 3 == 0 { p.blend = MODES[(round / 3 % 8) as usize]; }
                d.draw(&p, Verts::Indexed { buf: &buf, count: n, idx: &idx, uni: None });
                out.push((d.rgba_bytes(), d.m152_rows));
            }
            m154::TRI_ON.store(true, Relaxed);
            assert!(out[0].0 == out[1].0, "round {round}: pixels differ");
            let row = |y: u32| { let a = ((y - win[1]) * win[2] * 4) as usize; a..a + (win[2] * 4) as usize };
            for y in win[1]..win[1] + win[3] {
                let changed = out[1].0[row(y)] != init[row(y)];
                assert!(!changed || (out[1].1[0]..out[1].1[1]).contains(&y), "round {round}: row {y} changed but not reported");
                painted += changed as u64;
            }
        }
        assert!(painted > 5_000, "weak test: {painted}");
    }

    /// Mission 154 (B3): textured fills through the certainty filter = `m152_tex`, byte for byte: ramps, noise (steep
    /// texels), alpha, small and large textures, every wrap mode, rotated and far away matrices, slivers, texel borders.
    #[test]
    fn m154_textured_filter_matches_the_old_expression() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut seed = 0x1540_7e87u32;
        let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let mut texs = Vec::new();
        for (tw, th, kind) in [(256u32, 4u32, 0), (256, 4, 1), (64, 64, 2), (37, 13, 3), (256, 256, 4), (1, 1, 0), (128, 128, 5)] {
            let mut buf = crate::device::AlignedBuf::new(crate::texels::tiled_size(tw, th)).expect("texture");
            let img: Vec<u8> = (0..tw * th).flat_map(|i| {
                let (x, y) = (i % tw, i / tw);
                match kind {
                    0 => [x as u8, 255 - x as u8, 80 + x as u8 / 3, 255],
                    1 => { let a = 255 - x as u8 / 2; [a / 2, a / 3, a, a] }
                    2 => { let v = rnd(); let a = (v >> 24) as u8 | 1; [(v as u8).min(a), ((v >> 8) as u8).min(a), ((v >> 16) as u8).min(a), a] }
                    3 => if (x / 5 + y / 4) % 2 == 0 { [200, 10, 30, 255] } else { [0, 0, 0, 0] },
                    4 => [y as u8 / 2, y as u8 / 2, x as u8 / 2, 128 + x as u8 / 2],
                    _ => { let r = (((x as f32 - 64.0).powi(2) + (y as f32 - 64.0).powi(2)).sqrt() * 3.0).min(255.0) as u8; [r, 255 - r, r / 2, 255] }
                }
            }).collect();
            crate::texels::tile_rgba8(&img, tw, th, tw as usize * 4, buf.as_mut_slice());
            texs.push((buf, tw, th));
        }
        let (n0, mut painted) = ([0, 1, 2].map(|i| m154::TEXF_N[i].load(Relaxed)), 0usize);
        for round in 0..900u32 {
            let win = [rnd() % 2700, rnd() % 1700, 40 + rnd() % 213, 40 + rnd() % 213];
            let (tex, tw, th) = &texs[round as usize % texs.len()];
            // object space -> target: identity far away, the bee room's kind of scale, a rotation, a tiny scale
            let m = [[1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0], [0.8032, 0.013, -0.021, 0.5891, 300.25, 120.6], [0.6, 0.8, -0.8, 0.6, 900.0, -400.0], [0.05, 0.0, 0.0, 0.05, 10.0, 4.0], [1.0, 0.0, 0.0, 1.0, -2740.5, -1860.25]][(round / 7 % 5) as usize];
            let det = m[0] * m[3] - m[1] * m[2];
            let n = 120usize;
            let mut buf = crate::device::AlignedBuf::new(n * 12).expect("test buffer");
            let mut at = (0.0f32, 0.0f32);
            for i in 0..n {
                let size = [30.0f32, 200.0, 8.0, 2000.0][i / 3 % 4];
                let r = |v: u32| (v % 20001) as f32 / 10000.0 - 1.0;
                if i % 3 == 0 { at = (win[0] as f32 + (rnd() % win[2]) as f32, win[1] as f32 + (rnd() % win[3]) as f32); }
                let thin = if i / 3 % 5 == 0 { 0.01 } else { 1.0 };
                let (sx, sy) = (at.0 + r(rnd()) * size, at.1 + r(rnd()) * size * thin);
                let (dx, dy) = (sx - m[4], sy - m[5]);
                let (x, y) = ((m[3] * dx - m[2] * dy) / det, (m[0] * dy - m[1] * dx) / det);
                buf.as_mut_slice()[i * 12..i * 12 + 4].copy_from_slice(&x.to_ne_bytes());
                buf.as_mut_slice()[i * 12 + 4..i * 12 + 8].copy_from_slice(&y.to_ne_bytes());
                buf.as_mut_slice()[i * 12 + 8..i * 12 + 12].copy_from_slice(&[255; 4]);
            }
            let mut p = DrawParams::new(m);
            (p.tex, p.tex_w, p.tex_h, p.linear) = (tex.as_ptr(), *tw as u16, *th as u16, (round % 9 < 6) as u8);
            (p.wrap_s, p.wrap_t) = ([wrap::CLAMP, wrap::REPEAT, wrap::MIRROR][(round / 3 % 3) as usize], [wrap::CLAMP, wrap::REPEAT, wrap::MIRROR][(round / 11 % 3) as usize]);
            let k = [1.0 / 900.0f32, 1.0 / 3000.0, 1.0 / 20.0, 1.0 / *tw as f32, 1.0 / 256.0][(round / 2 % 5) as usize] * m[0].hypot(m[1]);
            p.tm = if round % 3 == 0 { [k, 0.0, 0.2, 0.0, 0.0, 0.5] } else { [k * 0.9, k * 0.3, -0.1, -k * 0.3, k * 0.9, 0.25] };
            p.blend = MODES[(round / 5 % 8) as usize];
            if round % 4 == 1 { p.mul = [200, 255, 128, 220]; p.add = [10, -20, 0, 0]; }
            if round % 4 == 2 { p._pad = crate::device::PAD_PREMUL_CT; p.mul = [255, 90, 255, 200]; p.add = [-30, 0, 40, 5]; }
            let idx: Vec<u16> = (0..n as u16).collect();
            let init: Vec<u8> = (0..win[2] * win[3]).flat_map(|k| [(k * 91) as u8, (k * 13) as u8, (k * 7) as u8, (k * 37) as u8]).collect();
            let out = [false, true].map(|on| {
                m154::TEX_FAST.store(on, Relaxed);
                let mut d = SoftDevice::with_rgba_window(3000, 2000, win, &init, Vec::new(), Vec::new(), Vec::new());
                d.m152_set_chunks(Box::new(Chunks::default()));
                d.draw(&p, Verts::Indexed { buf: &buf, count: n, idx: &idx, uni: None });
                d.rgba_bytes()
            });
            m154::TEX_FAST.store(true, Relaxed);
            if let Some(i) = (0..init.len()).find(|&i| out[0][i] != out[1][i]) {
                panic!("round {round}: byte {i} differs: {} {}", out[0][i], out[1][i]);
            }
            painted += (0..init.len()).filter(|&i| out[0][i] != init[i]).count() / 4;
        }
        let n1 = [0, 1, 2].map(|i| m154::TEXF_N[i].load(Relaxed).wrapping_sub(n0[i]));
        println!("m154 textured filter: changed {painted}, from the filter {}, old expression {}, triangles left {}", n1[0], n1[1], n1[2]);
        assert!(painted > 1_000_000 && n1[0] > n1[1], "weak test: {painted} {n1:?}");
    }

    const MODES: [u8; 8] = [blend::NORMAL, blend::PREMULTIPLIED, blend::ADD, blend::ADD_PREMULTIPLIED, blend::MULTIPLY, blend::SCREEN, blend::SUBTRACT, blend::INVERT];
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn m152_div255_is_exact() {
        for v in 0..=65025u32 {
            assert_eq!(div255(v), v / 255, "{v}");
        }
    }
}
