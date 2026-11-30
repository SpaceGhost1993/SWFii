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
    /// GX_TF_RGBA8 tiled, 32-byte aligned, flushed (TEX recipe).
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
    /// `n` vertices (triangles) from `first` in `Frame::verts`.
    Draw { p: P3d, first: u32, n: u32 },
}

/// One presented Stage3D frame for the GX path.
#[derive(Default)]
pub struct Frame {
    /// Back-buffer size.
    pub w: u32,
    pub h: u32,
    pub ops: Vec<Op>,
    pub verts: Vec<V3d>,
    /// Texture buffers the draws read, and whether the CPU wrote them since they were last flushed.
    pub keep: Vec<(Rc<AlignedBuf>, bool)>,
}

/// Counters (whole run): see `NAMES`.
pub static C: [AtomicU32; 20] = [const { AtomicU32::new(0) }; 20];
pub const NAMES: [&str; 20] = [
    "GX draws", "GX triangles", "GX vertices", "clears", "subdivided draws", "not drawn: several textures",
    "not drawn: cube/large texture", "not drawn: not linear in the texel", "not drawn: flow control/depth output",
    "not drawn: kil varies in the draw", "not drawn: frame vertex limit", "approx: colour clamped", "approx: blend factor",
    "approx: stencil ignored", "approx: scissor ignored", "approx: partial colour mask", "render-to-texture draws (CPU)",
    "texture copies on write", "frames presented", "frames replayed",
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
        // m (24) + pointer + 2 x u16 + 12 x u8
        assert_eq!(std::mem::size_of::<P3d>(), (24 + std::mem::size_of::<usize>() + 4 + 12).next_multiple_of(std::mem::align_of::<usize>()));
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
