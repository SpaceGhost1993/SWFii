//! Mission 118 (R9-R13): Stage3D drawn by the GPU (GX/TEV) instead of the M114 CPU rasteriser.
//!
//! `s3d.rs` still runs the vertex programs and clips on the CPU. Each fragment program is then evaluated per vertex as a
//! function that is linear in its one texel: out = tex * m + a (m, a per vertex; programs without `tex` give out = a).
//! The vertices go to the device in screen space (back-buffer pixels, depth z/w) with projective texture coordinates
//! (u/w, v/w, 1/w), so texturing is perspective-correct per pixel. Colours m and a are interpolated by GX linearly in
//! screen space (the CPU path interpolates them perspective-correctly): an approximation, listed in the report.
//! A program whose texture coordinate is computed (not a plain varying) is evaluated on a subdivided triangle
//! (SUBDIV x SUBDIV): a piecewise-linear approximation of that coordinate, also listed.
//! `kil` is exact to the 8-bit texel alpha when its operand is k * texA + b with k, b the same for the whole draw.
//! Programs that do not fit (several textures, cube textures, a result not linear in the texel, flow control, depth
//! output) are not drawn and counted. m118-stage3d-gx-off.txt = the M114 CPU path.
//!
//! The presented frame is an immutable `Frame` (ops + vertices + the texture buffers it reads); the backend keeps it
//! alive until the GPU has finished (Mission 110 lists). Texture buffers are replaced, not rewritten, while a frame
//! that reads them may still be drawn (copy on write in s3d.rs).
use crate::device::AlignedBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Mission 118: on by default; m118-stage3d-gx-off.txt (read at boot) = the M114 CPU path.
pub static ON: AtomicBool = AtomicBool::new(true);
/// n x n subdivision for programs whose texture coordinate is computed.
pub const SUBDIV: usize = 8;
/// Vertices per presented frame at most (32 B each: 6 MiB); a draw beyond it is not drawn (counted).
pub const MAX_FRAME_VERTS: usize = 196_608;

/// One vertex for the device. Layout mirrors `wgx_v3d` (c/wiigx.h): 32 bytes.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct V3d {
    /// Back-buffer pixels (the draw's matrix maps them like a bitmap's pixels).
    pub x: f32,
    pub y: f32,
    /// View-space depth for the GX projection: `zv(z/w)`.
    pub z: f32,
    /// Projective texture coordinates: the texel at a pixel is (s/q, t/q).
    pub s: f32,
    pub t: f32,
    pub q: f32,
    /// TEX recipe: multiplier m; COLOR recipe: the colour.
    pub c0: [u8; 4],
    /// TEX recipe: adder a.
    pub c1: [u8; 4],
}

pub mod recipe {
    /// out = c0
    pub const COLOR: u8 = 0;
    /// out = tex * c0 + c1 (GX TEV 8-bit arithmetic)
    pub const TEX: u8 = 1;
}
pub mod kil {
    pub const NONE: u8 = 0;
    /// keep where texA >= kref
    pub const GE: u8 = 1;
    /// keep where texA <= kref
    pub const LE: u8 = 2;
}
/// GX_BL_* blend factors. As a source factor 2/3 are DSTCLR/INVDSTCLR, as a destination factor SRCCLR/INVSRCCLR.
pub mod bf {
    pub const ZERO: u8 = 0;
    pub const ONE: u8 = 1;
    pub const CLR: u8 = 2;
    pub const INVCLR: u8 = 3;
    pub const SRCALPHA: u8 = 4;
    pub const INVSRCALPHA: u8 = 5;
    pub const DSTALPHA: u8 = 6;
    pub const INVDSTALPHA: u8 = 7;
}
/// GX compare functions (GX_NEVER .. GX_ALWAYS).
pub mod zf {
    pub const NEVER: u8 = 0;
    pub const LESS: u8 = 1;
    pub const EQUAL: u8 = 2;
    pub const LEQUAL: u8 = 3;
    pub const GREATER: u8 = 4;
    pub const NEQUAL: u8 = 5;
    pub const GEQUAL: u8 = 6;
    pub const ALWAYS: u8 = 7;
}

/// One draw's state. Layout mirrors `wgx_p3d` (c/wiigx.h).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct P3d {
    /// Back-buffer pixels -> logical pixels: x' = m0*x + m2*y + m4 ; y' = m1*x + m3*y + m5.
    pub m: [f32; 6],
    /// GX tiled in `tex_fmt` (Mission 118: always GX_TF_RGBA8), 32-byte aligned, flushed (TEX recipe).
    pub tex: *const u8,
    pub tex_w: u16,
    pub tex_h: u16,
    pub wrap_s: u8,
    pub wrap_t: u8,
    pub linear: u8,
    pub recipe: u8,
    pub kil: u8,
    pub kref: u8,
    /// 0 = no depth compare and no depth write.
    pub ztest: u8,
    pub zfunc: u8,
    pub zwrite: u8,
    /// colour writes (all of r, g, b; alpha is not stored by the frame buffer)
    pub cmask: u8,
    pub bsrc: u8,
    pub bdst: u8,
    /// Mission 119 (G3): crate::texfmt format of `tex` (0 RGBA8, 1 CMPR, 2 IA8, 3 RGB5A3).
    pub tex_fmt: u8,
}
impl Default for P3d {
    fn default() -> Self {
        P3d {
            m: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            tex: std::ptr::null(),
            tex_w: 0,
            tex_h: 0,
            wrap_s: 0,
            wrap_t: 0,
            linear: 0,
            recipe: recipe::COLOR,
            kil: kil::NONE,
            kref: 0,
            ztest: 0,
            zfunc: zf::ALWAYS,
            zwrite: 0,
            cmask: 1,
            bsrc: bf::ONE,
            bdst: bf::ZERO,
            tex_fmt: 0,
        }
    }
}

/// The GX view-space z of a Stage3D depth (z/w in 0..1): inside the 2D projection's 0..1024 range, clear of its
/// planes. Smaller depth = nearer, as in Stage3D.
#[inline]
pub fn zv(d: f32) -> f32 {
    -(0.5 + d.clamp(0.0, 1.0) * 1023.0)
}

pub enum Op {
    /// Clear of the back buffer: colour (alpha ignored: the frame buffer has none) and/or depth.
    Clear { rgba: [u8; 4], color: bool, depth: Option<f32> },
    /// `n` vertices (triangles) from `first` in block `seg` of `Frame::verts`.
    Draw { p: P3d, seg: u16, first: u16, n: u16 },
}

/// Mission 156 (J1/K1): a frame's vertices in blocks of 32 KiB (8 KiB when memory is short) instead of one list that
/// doubled up to 400 KiB and was refused in Run 3 (a refused list left draws out of the frame). A draw larger than a block
/// is stored as several draws of whole triangles, in the same order.
#[derive(Default)]
pub struct VSegs {
    segs: Vec<Vec<V3d>>,
    cur: usize,
    len: usize,
}
impl VSegs {
    /// triangles only: a multiple of 3
    pub const CAP: usize = 1023;
    const SMALL: usize = 255;
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn slice(&self, seg: u16, first: u16, n: u16) -> Option<&[V3d]> {
        self.segs.get(seg as usize)?.get(first as usize..first as usize + n as usize)
    }
    /// Empties it for the next frame; blocks the last frame did not need are given back.
    pub fn recycle(&mut self) {
        self.segs.truncate(if self.len == 0 { 0 } else { self.cur + 1 });
        self.segs.iter_mut().for_each(|s| s.clear());
        self.cur = 0;
        self.len = 0;
    }
    /// A block with room for `want` vertices (or, for a larger draw, for some triangles). None = no memory.
    fn room(&mut self, want: usize) -> Option<usize> {
        let fits = |s: &Vec<V3d>| {
            let free = (s.capacity().min(u16::MAX as usize) - s.len()) / 3 * 3;
            if free >= want.min(Self::CAP) || (want > Self::SMALL && free >= Self::SMALL / 2 && want > Self::CAP) { free } else { 0 }
        };
        while self.cur < self.segs.len() {
            let free = fits(&self.segs[self.cur]);
            if free != 0 {
                return Some(free);
            }
            if self.cur + 1 == self.segs.len() {
                break;
            }
            self.cur += 1;
        }
        if self.segs.len() >= u16::MAX as usize {
            return None;
        }
        self.segs.try_reserve(1).ok()?;
        let mut v = Vec::new();
        if v.try_reserve_exact(Self::CAP).is_err() {
            v.try_reserve_exact(Self::SMALL).ok()?;
        }
        let free = v.capacity().min(u16::MAX as usize) / 3 * 3;
        self.segs.push(v);
        self.cur = self.segs.len() - 1;
        Some(free)
    }
    /// Stores the triangles of one draw; `op(seg, first, n)` is called for each stored part, in order. false = no memory
    /// for the rest (the parts already stored stay).
    pub fn push(&mut self, mut v: &[V3d], mut op: impl FnMut(u16, u16, u16) -> bool) -> bool {
        while !v.is_empty() {
            let Some(free) = self.room(v.len()) else { return false };
            let n = v.len().min(free);
            let s = &mut self.segs[self.cur];
            let first = s.len();
            if !op(self.cur as u16, first as u16, n as u16) {
                return false;
            }
            s.extend_from_slice(&v[..n]);
            self.len += n;
            v = &v[n..];
        }
        true
    }
}

/// One presented Stage3D frame for the GX path.
#[derive(Default)]
pub struct Frame {
    /// Back-buffer size.
    pub w: u32,
    pub h: u32,
    pub ops: Vec<Op>,
    pub verts: VSegs,
    /// Texture buffers the draws read, and whether the CPU wrote them since they were last flushed.
    pub keep: Vec<(Rc<AlignedBuf>, bool)>,
}

/// Counters (whole run): see `NAMES`.
pub static C: [AtomicU32; 27] = [const { AtomicU32::new(0) }; 27];
pub const NAMES: [&str; 27] = [
    "GX draws", "GX triangles", "GX vertices", "clears", "subdivided draws", "not drawn: several textures",
    "not drawn: cube/large texture", "not drawn: not linear in the texel", "not drawn: flow control/depth output",
    "not drawn: kil varies in the draw", "not drawn: frame vertex limit", "approx: colour clamped", "approx: blend factor",
    "approx: stencil ignored", "approx: scissor ignored", "approx: partial colour mask", "render-to-texture draws (CPU)",
    "texture copies on write", "frames presented", "frames replayed",
    "M122 render-target full-size allocations", "M122 render-target twin reused", "M122 render-target copies (1 per write after a present)",
    "M122 render-target writes without copy (full clear)", "M122 render-target writes refused (no memory, draw skipped)",
    "M122 depth/stencil reused", "M122 depth/stencil allocated",
];
pub mod c {
    pub const DRAWS: usize = 0;
    pub const TRIS: usize = 1;
    pub const VERTS: usize = 2;
    pub const CLEARS: usize = 3;
    pub const SUBDIV: usize = 4;
    pub const NO_MULTI_TEX: usize = 5;
    pub const NO_TEX_KIND: usize = 6;
    pub const NO_NONLINEAR: usize = 7;
    pub const NO_FLOW: usize = 8;
    pub const NO_KIL_VARIES: usize = 9;
    pub const NO_LIMIT: usize = 10;
    pub const AP_CLAMP: usize = 11;
    pub const AP_BLEND: usize = 12;
    pub const AP_STENCIL: usize = 13;
    pub const AP_SCISSOR: usize = 14;
    pub const AP_CMASK: usize = 15;
    pub const RTT_CPU: usize = 16;
    pub const COW: usize = 17;
    pub const PRESENTS: usize = 18;
    pub const REPLAYS: usize = 19;
    pub const M122_FULL_ALLOC: usize = 20;
    pub const M122_TWIN: usize = 21;
    pub const M122_COPY: usize = 22;
    pub const M122_NOCOPY: usize = 23;
    pub const M122_REFUSED: usize = 24;
    pub const M122_DS_REUSE: usize = 25;
    pub const M122_DS_NEW: usize = 26;
}
#[inline]
pub fn cnt(i: usize, n: u32) {
    C[i].fetch_add(n, Relaxed);
}
/// One line for Measure Gameplay / Record Performance and the PC harness.
pub fn line() -> String {
    let parts: Vec<String> = NAMES.iter().zip(C.iter()).map(|(n, v)| (n, v.load(Relaxed))).filter(|(_, v)| *v != 0).map(|(n, v)| format!("{n} {v}")).collect();
    format!("M118 Stage3D on GX: {} | {}", if ON.load(Relaxed) { "on" } else { "off (CPU)" }, if parts.is_empty() { "nothing drawn".into() } else { parts.join(", ") })
}

/// Writes one texel into a GX RGBA8 tiled image (the inverse of `texels::tiled_texel`).
#[inline]
pub fn tiled_put(data: &mut [u8], w: u32, x: u32, y: u32, px: [u8; 4]) {
    let bw = w.next_multiple_of(4) / 4;
    let block = (((y / 4) * bw + x / 4) * 64) as usize;
    let i = (((y % 4) * 4 + x % 4) * 2) as usize;
    data[block + i] = px[3];
    data[block + i + 1] = px[0];
    data[block + 32 + i] = px[1];
    data[block + 32 + i + 1] = px[2];
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layouts_match_the_c_structs() {
        assert_eq!(std::mem::size_of::<V3d>(), 32);
        // m (24) + pointer + 2 x u16 + 13 x u8 (Mission 119: + tex_fmt, the last byte, as in wiigx.h)
        assert_eq!(std::mem::size_of::<P3d>(), (24 + std::mem::size_of::<usize>() + 4 + 13).next_multiple_of(std::mem::align_of::<usize>()));
        assert_eq!(std::mem::offset_of!(P3d, tex_fmt), 24 + std::mem::size_of::<usize>() + 4 + 12);
    }
    #[test]
    fn m156_vertex_blocks_keep_every_draw_in_order() {
        let mut segs = VSegs::default();
        let mut r = 7u32;
        for round in 0..3 {
            let (mut all, mut ops) = (Vec::new(), Vec::new());
            for k in 0..400 {
                r = r.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = if k % 50 == 7 { 3 * 1700 } else { 3 * (1 + (r >> 16) as usize % 90) };
                let d: Vec<V3d> = (0..n).map(|i| V3d { x: (all.len() + i) as f32, ..V3d::default() }).collect();
                assert!(segs.push(&d, |s, f, n| { assert!(n % 3 == 0 && n != 0); ops.push((s, f, n)); true }));
                all.extend(d.iter().map(|v| v.x));
            }
            let got: Vec<f32> = ops.iter().flat_map(|&(s, f, n)| segs.slice(s, f, n).unwrap().iter().map(|v| v.x)).collect();
            assert_eq!(got, all, "round {round}");
            assert!(segs.segs.iter().all(|s| s.capacity() <= VSegs::CAP));
            assert_eq!(segs.len(), all.len());
            assert!(ops.len() < 400 + 8 * 8, "{}", ops.len());
            segs.recycle();
        }
    }
    #[test]
    fn tiled_put_inverts_tiled_texel() {
        let (w, h) = (9u32, 6u32);
        let mut d = vec![0u8; crate::texels::tiled_size(w, h)];
        for y in 0..h {
            for x in 0..w {
                tiled_put(&mut d, w, x, y, [x as u8, y as u8, (x * y) as u8, 200]);
            }
        }
        for y in 0..h {
            for x in 0..w {
                assert_eq!(crate::texels::tiled_texel(&d, w, x, y), [x as u8, y as u8, (x * y) as u8, 200]);
            }
        }
    }
    #[test]
    fn depth_order_is_kept() {
        assert!(zv(0.0) > zv(0.5) && zv(0.5) > zv(1.0));
        assert!(zv(0.0) < -0.0 && zv(1.0) > -1024.0);
    }
}
