//! Mission 114 (O3): Stage3D (`Context3D`) for the GX backend.
//!
//! Every Context3D command is executed on the CPU: AGAL vertex programs run per vertex, triangles are clipped (near,
//! far and a guard band) in clip space, rasterised with exact fixed-point edge functions (top-left rule) and
//! perspective-correct varyings, AGAL fragment programs run per pixel, then depth / stencil / blending / colour mask
//! write an RGBA back buffer (or a render-to-texture target). `present` copies the back buffer to the front image; the
//! GX backend draws that image as a texture under the display list (`render_stage3d`). The same object records the
//! Stage3D inventory (every command kind, programs, textures, states) and, on the PC, dumps every AGAL program.
//!
//! Clean-room: written from the public AGAL bytecode format (header A0 / version / A1 / type, 24-byte tokens); no
//! other implementation was used. Approximations (counted): mip levels other than 0 are not used (level 0 sampled),
//! ddx/ddy read 0, anisotropic filters sample bilinearly, drawToBitmapData is not available (no back-buffer handle).
//! Switch: m114-stage3d-off.txt (= Mission 113: createContext3D fails).
use ruffle_render::backend::{
    BufferUsage, Context3D, Context3DBlendFactor, Context3DCommand, Context3DCompareMode, Context3DProfile,
    Context3DStencilAction, Context3DTextureFilter, Context3DTextureFormat, Context3DTriangleFace,
    Context3DVertexBufferFormat, Context3DWrapMode, IndexBuffer, ProgramType, ShaderModule, Texture, VertexBuffer,
};
use ruffle_render::bitmap::{BitmapHandle, BitmapHandleImpl};
use ruffle_render::error::Error;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// Stage3D on (default) / off (m114-stage3d-off.txt: createContext3D fails as before).
pub static ON: AtomicBool = AtomicBool::new(true);
/// PC only: directory for AGAL program dumps (WIIFLASH_M114_AGAL_DIR).
pub static AGAL_DIR: Mutex<Option<String>> = Mutex::new(None);
/// Texture memory limit (bytes of RGBA8 texels over all live Stage3D textures); a texture over it is refused.
pub static TEX_LIMIT: AtomicU32 = AtomicU32::new(24 << 20);
/// Front face: false (default) = counter-clockwise in clip space (y up), true = clockwise. PC experiments only.
pub static FRONT_CW: AtomicBool = AtomicBool::new(false);

/// Mission 126 (B, gxrtt): render-to-texture draws on the GPU (EFB + texture copy) instead of the CPU rasteriser, for
/// the draws the RGB8 EFB represents (see `gxrtt_draw`). Switch m126-gxrtt-off.txt (= Mission 125: CPU rasteriser).
pub static M126_GXRTT: AtomicBool = AtomicBool::new(true);
/// Mission 126 (B5): opt-in check (m126-gxrtt-verify.txt; PC WIIFLASH_M126_GXRTT_VERIFY): every GPU draw is also
/// rasterised by the CPU into a reference copy of the target; at the copy the texels are compared (counters
/// GXRTT_VERIFY_*). Costs one target-sized buffer per session; never on by default.
pub static M126_GXRTT_VERIFY: AtomicBool = AtomicBool::new(false);
/// Mission 126 (A3, rttinplace): GPU render-to-texture copies write the target's tiles in place (`gx_gpu_target`).
pub static M126_RTTINPLACE: AtomicBool = AtomicBool::new(true);
/// Mission 126 (B): why a render-to-texture draw stayed on the CPU (whole run). See `GXRTT_WHY_NAMES`.
pub static GXRTT_WHY: [AtomicU32; 12] = [const { AtomicU32::new(0) }; 12];
pub const GXRTT_WHY_NAMES: [&str; 12] = [
    "switch off", "no GPU", "target kind or size", "target not cleared first (its texels are needed)", "depth/stencil in use",
    "program or texture not on the GX path", "not exact on GX (colour mask, blend, scissor, stencil, computed coordinate, clamp, colours that vary)",
    "target would not stay opaque", "samples its own target", "GPU refused the session", "(unused)", "texture not ready",
];
mod why {
    pub const OFF: usize = 0;
    pub const NO_GPU: usize = 1;
    pub const KIND: usize = 2;
    pub const NOT_CLEARED: usize = 3;
    pub const DEPTH: usize = 4;
    pub const PROGRAM: usize = 5;
    pub const INEXACT: usize = 6;
    pub const ALPHA: usize = 7;
    pub const FEEDBACK: usize = 8;
    pub const REFUSED: usize = 9;
    pub const TEX: usize = 11;
}

/// Mission 126 (B): the GPU side of a render-to-texture session (one bound target, between frames): begin clears a
/// w x h RGB8 EFB view, draws take `wgx_s3d_draw` triangles in target pixels, end copies the view into the target's GX
/// RGBA8 tiles (alpha 255) and returns when the texels are in memory.
pub trait RttGpu {
    fn begin(&mut self, w: u32, h: u32, clear: [u8; 4]) -> bool;
    fn draw(&mut self, p: &crate::s3dgx::P3d, v: &[crate::s3dgx::V3d]);
    fn end(&mut self, dst: &mut [u8], w: u32, h: u32);
    /// CPU writes to `b` made visible to the GPU (Wii: data-cache flush).
    fn flush(&mut self, b: &crate::device::AlignedBuf);
    /// The same for a slice (verify mode's sentinel fill).
    fn flush_slice(&mut self, _d: &[u8]) {}
}

#[cfg(target_os = "rvl-ios")]
mod wii_rtt {
    unsafe extern "C" {
        fn wgx_s3drtt_begin(w: u32, h: u32, clear: *const u8) -> i32;
        fn wgx_s3drtt_end(dst: *mut u8, w: u32, h: u32);
        fn wgx_s3d_draw(p: *const crate::s3dgx::P3d, v: *const crate::s3dgx::V3d, n: u32);
        fn wgx_flush(p: *const u8, len: u32);
        pub fn wgx_s3drtt_counts(out: *mut u32);
        pub fn wgx_s3drtt_set_diag(on: i32);
        pub fn wgx_s3drtt_peek(out: *mut u32);
    }
    pub struct OgcRtt;
    impl super::RttGpu for OgcRtt {
        fn begin(&mut self, w: u32, h: u32, clear: [u8; 4]) -> bool {
            unsafe { wgx_s3drtt_begin(w, h, clear.as_ptr()) != 0 }
        }
        fn draw(&mut self, p: &crate::s3dgx::P3d, v: &[crate::s3dgx::V3d]) {
            unsafe { wgx_s3d_draw(p, v.as_ptr(), v.len() as u32) }
        }
        fn end(&mut self, dst: &mut [u8], w: u32, h: u32) {
            unsafe { wgx_s3drtt_end(dst.as_mut_ptr(), w, h) }
        }
        fn flush(&mut self, b: &crate::device::AlignedBuf) {
            unsafe { wgx_flush(b.as_ptr(), b.capacity() as u32) }
        }
        fn flush_slice(&mut self, d: &[u8]) {
            unsafe { wgx_flush(d.as_ptr(), d.len() as u32) }
        }
    }
}

/// Mission 126 (B): the platform's GPU for render-to-texture sessions. Wii: the GX (wiigx.c). PC: the SoftDevice model
/// of the GX Stage3D draw (a model: GX rasterisation and texture-coordinate precision may differ from the hardware).
fn rtt_gpu() -> Box<dyn RttGpu> {
    #[cfg(target_os = "rvl-ios")]
    return Box::new(wii_rtt::OgcRtt);
    #[cfg(not(target_os = "rvl-ios"))]
    Box::new(crate::soft::SoftRtt::default())
}

/// Mission 126 (B5 diagnostics, opt-in m126-gxrtt-redclear.txt): GPU sessions start from opaque red instead of the
/// target's clear colour (shows whether the clear and the copy work; the picture is wrong on purpose). Never default.
pub static M126_GXRTT_REDCLEAR: AtomicBool = AtomicBool::new(false);
/// Mission 126 (B5 diagnostics, opt-in m126-gxrtt-m60clear.txt): GPU sessions clear with the Mission 60 2D clear quad.
pub static M126_GXRTT_M60CLEAR: AtomicBool = AtomicBool::new(false);
/// Mission 126 (B5): the Wii's EFB pixels read just before the last copy (verify mode) and that session's clear (ARGB /
/// RGBA as the C side stores them; 0 on the PC).
pub fn gxrtt_device_peek() -> [u32; 8] {
    #[allow(unused_mut)]
    let mut o = [0u32; 8];
    #[cfg(target_os = "rvl-ios")]
    unsafe {
        wii_rtt::wgx_s3drtt_peek(o.as_mut_ptr())
    };
    o
}
/// Mission 126 (B): [sessions, refused begins, copies, refused copies] as the Wii's C side counts them (0 on the PC).
pub fn gxrtt_device_counts() -> [u32; 4] {
    #[allow(unused_mut)]
    let mut o = [0u32; 4];
    #[cfg(target_os = "rvl-ios")]
    unsafe {
        wii_rtt::wgx_s3drtt_counts(o.as_mut_ptr())
    };
    o
}

/// Mission 126 (B): an open GPU render-to-texture session (the bound target's texels are in the EFB until `end`).
/// Held in `OPEN`, not in the context: the backend ends it (`gxrtt_end_open`) before anything else uses the EFB (a
/// frame, a Mission 60 render-to-texture), because a game may leave its render target bound across ticks.
struct GxRtt {
    target: Rc<S3dTexture>,
    gpu: Box<dyn RttGpu>,
    /// The source tiles the GPU may still read (kept alive, and not rewritten in place, until the copy has finished).
    keep: Vec<Rc<crate::device::AlignedBuf>>,
    draws: u32,
    /// Verify mode: the CPU rasteriser's copy of the target (GX RGBA8 tiles).
    vref: Option<Vec<u8>>,
    clear: [u8; 4],
}
thread_local! {
    static OPEN: RefCell<Option<GxRtt>> = const { RefCell::new(None) };
}
fn gxrtt_open() -> bool {
    OPEN.with(|o| o.borrow().is_some())
}
/// Mission 126 (B): ends the open GPU render-to-texture session, if any: one copy of the EFB into its target's tiles and
/// a GPU wait (verify mode: compared with the CPU rasteriser's copy). The backend calls it before a frame or any other
/// EFB use; contexts call it before anything that reads or changes the target otherwise. Afterwards the target holds the
/// texels; later draws into it use the CPU rasteriser until the target is cleared again.
/// Mission 126 (B5, verify mode): the GPU's copy `b` against the CPU rasteriser's `v` (GX RGBA8 tiles of a w x h target).
fn gxrtt_compare(b: &[u8], v: &[u8], clear: [u8; 4], w: u32, h: u32) {
    let (mut n, mut diff, mut maxd) = (0u32, 0u32, 0u32);
    let (mut sent, mut gclr, mut cclr) = (0u32, 0u32, 0u32);
    let px = |blk: &[u8], i: usize| [blk[2 * i + 1], blk[32 + 2 * i], blk[33 + 2 * i], blk[2 * i]];
    let pack = |p: [u8; 4]| u32::from_be_bytes(p);
    for (bi, (blk_g, blk_c)) in b.chunks_exact(64).zip(v.chunks_exact(64)).enumerate() {
        for i in 0..16 {
            let (g, c_) = (px(blk_g, i), px(blk_c, i));
            let d = (0..4).map(|k| (g[k] as i32 - c_[k] as i32).unsigned_abs()).max().unwrap_or(0);
            sent += (g == [0x5a; 4]) as u32;
            gclr += (g[..3] == clear[..3]) as u32;
            cclr += (c_[..3] == clear[..3]) as u32;
            if d != 0 && diff == 0 && GXRTT_VDIAG[6].load(Relaxed) == 0 {
                GXRTT_VDIAG[3].store((bi * 16 + i) as u32, Relaxed);
                GXRTT_VDIAG[4].store(pack(g), Relaxed);
                GXRTT_VDIAG[5].store(pack(c_), Relaxed);
                GXRTT_VDIAG[6].store(w | h << 16, Relaxed);
            }
            n += 1;
            if d != 0 {
                diff += 1;
                maxd = maxd.max(d);
            }
        }
    }
    GXRTT_VDIAG[0].fetch_add(sent, Relaxed);
    GXRTT_VDIAG[1].fetch_add(gclr, Relaxed);
    GXRTT_VDIAG[2].fetch_add(cclr, Relaxed);
    cnt(c::GXRTT_VERIFY_TEXELS, n);
    cnt(c::GXRTT_VERIFY_DIFF, diff);
    c::C[c::GXRTT_VERIFY_MAXD].fetch_max(maxd, Relaxed);
}

pub fn gxrtt_end_open() {
    let Some(mut s) = OPEN.with(|o| o.borrow_mut().take()) else { return };
    let t0 = std::time::Instant::now();
    let tex = s.target.clone();
    let (w, h) = (tex.w, tex.h);
    let gpu = &mut s.gpu;
    let verify = s.vref.is_some();
    let done = tex.gx_gpu_target(|d| {
        if verify {
            // sentinel: texels the copy does not write stay 0x5a5a5a5a
            let n = crate::texels::tiled_size(w, h).min(d.len());
            d[..n].fill(0x5a);
            gpu.flush_slice(&d[..n]);
        }
        gpu.end(d, w, h)
    });
    if done.is_none() {
        // no writable tiles (memory): the GPU state is restored; the target keeps its old texels (counted)
        s.gpu.end(&mut [], 0, 0);
        cnt(c::ALLOC_REFUSED, 1);
    } else {
        tex.opaque.set(true);
        tex.retry.set(rtpack_now());
        rtpack_register(&tex);
    }
    if let (Some(v), Some(b)) = (s.vref.as_ref(), tex.gx.borrow().as_ref()) {
        gxrtt_compare(b.as_slice(), v, s.clear, w, h);
    }
    drop(s);
    cnt(c::GXRTT_END_US, t0.elapsed().as_micros().min(u32::MAX as u128) as u32);
}

/// Mission 126 (B5 diagnostics, verify mode): texels the copy left at the sentinel, GPU texels equal to the session's
/// clear colour, CPU texels equal to it, and the first differing texel: [index, GPU RGBA, CPU RGBA, target w | h << 16].
pub static GXRTT_VDIAG: [AtomicU32; 7] = [const { AtomicU32::new(0) }; 7];

/// Counters (whole run): see `line`.
pub mod c {
    use std::sync::atomic::AtomicU32;
    pub const CONTEXTS: usize = 0;
    pub const DRAWS: usize = 1;
    pub const TRIS_IN: usize = 2;
    pub const TRIS_DRAWN: usize = 3;
    pub const FRAGS: usize = 4;
    pub const VERTS: usize = 5;
    pub const PRESENTS: usize = 6;
    pub const PROGRAMS: usize = 7;
    pub const PROGRAM_ERRORS: usize = 8;
    pub const TEXTURES: usize = 9;
    pub const TEX_REFUSED: usize = 10;
    pub const UNSUPPORTED_OPS: usize = 11;
    pub const MIP_UPLOADS: usize = 12;
    pub const RTT_DRAWS: usize = 13;
    pub const CULLED: usize = 14;
    pub const CLIPPED: usize = 15;
    pub const KILLED: usize = 16;
    pub const SHADE_US: usize = 17;
    pub const VERTEX_US: usize = 18;
    pub const RASTER_US: usize = 19;
    /// Stage3D buffers the allocator refused (the resource stays empty / the frame is skipped; counted, never a FATAL).
    pub const ALLOC_REFUSED: usize = 20;
    /// Mission 124 (E2): microseconds in Context3D commands (every path, GX and CPU; Wii and PC)
    pub const CMD_US: usize = 21;
    /// Mission 124 (G2): render-to-texture on the GX path, per band: untile, rasterise, re-tile (microseconds), bands,
    /// triangles submitted to render-to-texture draws
    pub const RTT_UNTILE_US: usize = 22;
    pub const RTT_RASTER_US: usize = 23;
    pub const RTT_TILE_US: usize = 24;
    pub const RTT_BANDS: usize = 25;
    pub const RTT_TRIS: usize = 26;
    /// Mission 125 (C5): render-to-texture draws rasterised straight into the target's GX tiles (no untile / re-tile,
    /// no bands), their microseconds; clears of tiled render targets by pattern fill, their microseconds.
    pub const RTT_TILED: usize = 27;
    pub const RTT_TILED_US: usize = 28;
    pub const RTT_CLEAR_FILL: usize = 29;
    pub const RTT_CLEAR_US: usize = 30;
    /// Mission 125 (C6): subdivided GX-path triangles through the shared grid: sub-triangles wholly inside (no clip
    /// copies), sub-triangles clipped as before, grid vertices evaluated (gx_vertex), evaluations saved by the grid.
    pub const SUB_INSIDE: usize = 31;
    pub const SUB_CLIPPED: usize = 32;
    pub const SUB_EVALS: usize = 33;
    pub const SUB_SAVED: usize = 34;
    /// Mission 125 (C6): whole triangles clipped straight from the shaded vertices; clip passes skipped (no plane cut).
    pub const CLIP_DIRECT: usize = 35;
    pub const CLIP_SKIPPED: usize = 36;
    /// Mission 125 (D3): vertices shaded by the plain m44 (+ mov) path.
    pub const VSIMPLE: usize = 37;
    /// Mission 126 (B, gxrtt): GPU render-to-texture sessions, draws and triangles sent to the GPU, draws left on the
    /// CPU (reasons in GXRTT_WHY), microseconds preparing GPU draws (CPU vertex work, submission), microseconds of the
    /// session ends (texture copy + GPU wait), clears turned into EFB clears, CPU clears of a deferred clear.
    pub const GXRTT_SESSIONS: usize = 38;
    pub const GXRTT_DRAWS: usize = 39;
    pub const GXRTT_TRIS: usize = 40;
    pub const GXRTT_FALLBACK: usize = 41;
    pub const GXRTT_US: usize = 42;
    pub const GXRTT_END_US: usize = 43;
    pub const GXRTT_CLEARS: usize = 44;
    pub const GXRTT_CPU_CLEARS: usize = 45;
    /// Mission 126 (B5, verify mode): texels compared, texels that differ, the largest channel difference.
    pub const GXRTT_VERIFY_TEXELS: usize = 46;
    pub const GXRTT_VERIFY_DIFF: usize = 47;
    pub const GXRTT_VERIFY_MAXD: usize = 48;
    /// Mission 126 (A3): render-target twins freed by an in-place GPU copy.
    pub const GXRTT_TWIN_FREED: usize = 49;
    pub const N: usize = 50;
    #[allow(clippy::declare_interior_mutable_const)]
    const Z: AtomicU32 = AtomicU32::new(0);
    pub static C: [AtomicU32; N] = [Z; N];
}
#[inline]
fn cnt(i: usize, n: u32) {
    c::C[i].fetch_add(n, Relaxed);
}
/// Commands seen, by kind (index = `cmd_index`).
pub static CMDS: [AtomicU32; 19] = [const { AtomicU32::new(0) }; 19];
pub const CMD_NAMES: [&str; 19] = [
    "clear", "configureBackBuffer", "setRenderToTexture", "setRenderToBackBuffer", "uploadIndexBuffer",
    "uploadVertexBuffer", "drawTriangles", "setVertexBufferAt", "setProgram", "setProgramConstants", "setCulling",
    "uploadTexture", "setTextureAt", "setColorMask", "setDepthTest", "setBlendFactors", "setSamplerStateAt",
    "setScissorRectangle", "setStencil*",
];
/// Texture memory in use (bytes) and live Stage3D texture objects.
pub static TEX_BYTES: AtomicU32 = AtomicU32::new(0);
pub static TEX_PEAK: AtomicU32 = AtomicU32::new(0);

/// Inventory details (distinct states and resources), for the report.
#[derive(Default)]
pub struct Inventory {
    pub textures: Vec<String>,
    pub programs: Vec<String>,
    pub blends: Vec<String>,
    pub depth: Vec<String>,
    pub culling: Vec<String>,
    pub samplers: Vec<String>,
    pub formats: Vec<String>,
    pub opcodes: Vec<u32>,
    pub max_tris_per_draw: u32,
    pub max_draws_per_frame: u32,
    pub draws_this_frame: u32,
    pub stencil_used: bool,
    pub scissor_used: bool,
    pub rtt_used: bool,
    pub back_buffers: Vec<String>,
    /// Mission 118: per program (hash of vertex+fragment bytes, as in the AGAL dumps): [draws, triangles, draws to textures].
    pub prog_draws: Vec<(u64, [u32; 3])>,
}
pub static INV: Mutex<Option<Inventory>> = Mutex::new(None);

/// Mission 142 (A2): see backend::m142_prewarm.
pub fn m1551_prewarm() {
    OPEN.with(|_| ());
}
pub fn m142_prewarm() {
    drop(AGAL_DIR.lock());
    drop(INV.lock());
    #[cfg(not(target_os = "rvl-ios"))]
    drop(M127_VPROF.lock());
    drop(DUMPED.lock());
}
fn inv<R>(f: impl FnOnce(&mut Inventory) -> R) -> R {
    let mut g = INV.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Default::default))
}
/// Mission 129 (K3): `note` for per-draw state commands without the String and the inventory lock when the value is
/// the one this site noted last (the inventory is a set: noting it again changes nothing). `end_session` empties the
/// inventory and bumps NOTE_EPOCH, so every site notes its next value again.
static NOTE_EPOCH: AtomicU32 = AtomicU32::new(0);
pub static M129_NOTEKEY: AtomicBool = AtomicBool::new(true);
/// `key` < 0x10000 (enum indexes); the remembered word is epoch (low 16 bits) << 16 | key.
/// Mission 130 (D3): the keys a `note_key` site has already noted in this epoch (16 entries, direct-mapped; a key
/// evicted by another is only formatted again, and `note` de-duplicates the text anyway). Mission 129 kept only the
/// last key, so alternating values (Run 3's vertex formats) formatted a string on every call.
pub(crate) struct NoteSeen([AtomicU32; 16]);
impl NoteSeen {
    pub(crate) const fn new() -> Self {
        NoteSeen([const { AtomicU32::new(u32::MAX) }; 16])
    }
}
fn note_key(seen: &NoteSeen, key: u32, list: fn(&mut Inventory) -> &mut Vec<String>, s: impl FnOnce() -> String) {
    let k = (NOTE_EPOCH.load(Relaxed) << 16) | (key & 0xffff);
    if M129_NOTEKEY.load(Relaxed) {
        let slot = &seen.0[(key.wrapping_mul(0x9E37_79B1) >> 28) as usize];
        if slot.swap(k, Relaxed) == k {
            return;
        }
    }
    note(list, s());
}
fn note(list: fn(&mut Inventory) -> &mut Vec<String>, s: String) {
    inv(|i| {
        let l = list(i);
        if !l.contains(&s) && l.len() < 64 {
            l.push(s);
        }
    });
}

// ---------------------------------------------------------------------------------------------------------------
// AGAL bytecode
// ---------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
pub struct Src {
    pub reg: u16,
    pub ty: u8,
    pub swz: [u8; 4],
    pub indirect: bool,
    pub ind_ty: u8,
    pub ind_sel: u8,
    pub ind_off: u8,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Dst {
    pub reg: u16,
    pub ty: u8,
    pub mask: u8,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Smp {
    pub reg: u16,
    pub dim: u8,
    pub special: u8,
    pub wrap: u8,
    pub mip: u8,
    pub filter: u8,
}
#[derive(Clone, Copy, Debug)]
pub struct Ins {
    pub op: u8,
    pub d: Dst,
    pub s1: Src,
    pub s2: Src,
    pub smp: Smp,
}
#[derive(Debug)]
pub struct Program {
    pub fragment: bool,
    pub version: u32,
    pub ins: Vec<Ins>,
    /// Highest varying register written (vertex) or read (fragment) + 1.
    pub varyings: usize,
    /// Fragment fast path: 0 = interpreter, 1 = `mov oc0, v0`, 2 = `tex oc0, v0, fs0` (same arithmetic as the
    /// interpreter, so the same result).
    pub fast: u8,
    /// The fragment program writes `od` (depth): the depth test runs after the program.
    pub writes_depth: bool,
    /// Mission 123 (s3dfast): the same instructions decoded for `exec_fast`.
    pub fx: FastProg,
}

pub mod op {
    pub const MOV: u8 = 0x00;
    pub const ADD: u8 = 0x01;
    pub const SUB: u8 = 0x02;
    pub const MUL: u8 = 0x03;
    pub const DIV: u8 = 0x04;
    pub const RCP: u8 = 0x05;
    pub const MIN: u8 = 0x06;
    pub const MAX: u8 = 0x07;
    pub const FRC: u8 = 0x08;
    pub const SQT: u8 = 0x09;
    pub const RSQ: u8 = 0x0a;
    pub const POW: u8 = 0x0b;
    pub const LOG: u8 = 0x0c;
    pub const EXP: u8 = 0x0d;
    pub const NRM: u8 = 0x0e;
    pub const SIN: u8 = 0x0f;
    pub const COS: u8 = 0x10;
    pub const CRS: u8 = 0x11;
    pub const DP3: u8 = 0x12;
    pub const DP4: u8 = 0x13;
    pub const ABS: u8 = 0x14;
    pub const NEG: u8 = 0x15;
    pub const SAT: u8 = 0x16;
    pub const M33: u8 = 0x17;
    pub const M44: u8 = 0x18;
    pub const M34: u8 = 0x19;
    pub const DDX: u8 = 0x1a;
    pub const DDY: u8 = 0x1b;
    pub const IFE: u8 = 0x1c;
    pub const INE: u8 = 0x1d;
    pub const IFG: u8 = 0x1e;
    pub const IFL: u8 = 0x1f;
    pub const ELS: u8 = 0x20;
    pub const EIF: u8 = 0x21;
    pub const KIL: u8 = 0x27;
    pub const TEX: u8 = 0x28;
    pub const SGE: u8 = 0x29;
    pub const SLT: u8 = 0x2a;
    pub const SGN: u8 = 0x2b;
    pub const SEQ: u8 = 0x2c;
    pub const SNE: u8 = 0x2d;
    pub const NAMES: [&str; 0x2e] = [
        "mov", "add", "sub", "mul", "div", "rcp", "min", "max", "frc", "sqt", "rsq", "pow", "log", "exp", "nrm", "sin",
        "cos", "crs", "dp3", "dp4", "abs", "neg", "sat", "m33", "m44", "m34", "ddx", "ddy", "ife", "ine", "ifg", "ifl",
        "els", "eif", "?22", "?23", "?24", "?25", "?26", "kil", "tex", "sge", "slt", "sgn", "seq", "sne",
    ];
}
/// Register types.
pub mod rt {
    pub const ATTR: u8 = 0;
    pub const CONST: u8 = 1;
    pub const TEMP: u8 = 2;
    pub const OUT: u8 = 3;
    pub const VARY: u8 = 4;
    pub const SAMPLER: u8 = 5;
    pub const DEPTH: u8 = 6;
}

fn src_of(v: u64) -> Src {
    let swz = (v >> 24) as u8;
    Src {
        reg: v as u16,
        ind_off: (v >> 16) as u8,
        swz: [swz & 3, (swz >> 2) & 3, (swz >> 4) & 3, (swz >> 6) & 3],
        ty: ((v >> 32) & 0xf) as u8,
        ind_ty: ((v >> 40) & 0xf) as u8,
        ind_sel: ((v >> 48) & 3) as u8,
        indirect: (v >> 63) != 0,
    }
}

/// Parses an AGAL program (header + 24-byte tokens).
pub fn parse(b: &[u8]) -> Result<Program, String> {
    if b.len() < 7 || b[0] != 0xa0 || b[5] != 0xa1 {
        return Err(format!("bad AGAL header ({} bytes)", b.len()));
    }
    let version = u32::from_le_bytes([b[1], b[2], b[3], b[4]]);
    let fragment = b[6] == 1;
    let body = &b[7..];
    if body.len() % 24 != 0 {
        return Err(format!("AGAL body {} bytes is not a whole number of 24-byte tokens", body.len()));
    }
    let mut ins = Vec::with_capacity(body.len() / 24);
    let mut varyings = 0usize;
    for t in body.chunks_exact(24) {
        let u32_at = |o: usize| u32::from_le_bytes([t[o], t[o + 1], t[o + 2], t[o + 3]]);
        let u64_at = |o: usize| u32_at(o) as u64 | (u32_at(o + 4) as u64) << 32;
        let opc = u32_at(0);
        if opc > 0x2d {
            return Err(format!("unknown AGAL opcode {opc:#x}"));
        }
        let dv = u32_at(4);
        let d = Dst { reg: dv as u16, mask: ((dv >> 16) & 0xf) as u8, ty: ((dv >> 24) & 0xf) as u8 };
        let s1 = src_of(u64_at(8));
        let v2 = u64_at(16);
        let s2 = src_of(v2);
        let smp = Smp {
            reg: v2 as u16,
            dim: ((v2 >> 40) & 0xf) as u8,
            special: ((v2 >> 44) & 0xf) as u8,
            wrap: ((v2 >> 48) & 0xf) as u8,
            mip: ((v2 >> 52) & 0xf) as u8,
            filter: ((v2 >> 56) & 0xf) as u8,
        };
        let op = opc as u8;
        if !fragment && d.ty == rt::VARY {
            varyings = varyings.max(d.reg as usize + 1);
        }
        if fragment {
            if s1.ty == rt::VARY {
                varyings = varyings.max(s1.reg as usize + 1);
            }
            if s2.ty == rt::VARY && op != op::TEX {
                varyings = varyings.max(s2.reg as usize + 1);
            }
        }
        ins.push(Ins { op, d, s1, s2, smp });
    }
    if varyings > MAX_V {
        return Err(format!("{varyings} varyings (max {MAX_V})"));
    }
    let writes_depth = ins.iter().any(|i| i.d.ty == rt::DEPTH && !matches!(i.op, op::KIL | op::IFE | op::INE | op::IFG | op::IFL | op::ELS | op::EIF));
    let ident = |x: &Src| x.ty == rt::VARY && x.reg == 0 && !x.indirect && x.swz == [0, 1, 2, 3];
    let fast = match ins.as_slice() {
        [i] if fragment && i.d.ty == rt::OUT && i.d.reg == 0 && i.d.mask == 0xf && ident(&i.s1) => match i.op {
            op::MOV => 1,
            op::TEX => 2,
            _ => 0,
        },
        _ => 0,
    };
    let fx = fast_prog(&ins, fragment);
    Ok(Program { fragment, version, ins, varyings, fast, writes_depth, fx })
}

fn reg_name(ty: u8, fragment: bool) -> &'static str {
    match (ty, fragment) {
        (rt::ATTR, _) => "va",
        (rt::CONST, false) => "vc",
        (rt::CONST, true) => "fc",
        (rt::TEMP, false) => "vt",
        (rt::TEMP, true) => "ft",
        (rt::OUT, false) => "op",
        (rt::OUT, true) => "oc",
        (rt::VARY, _) => "v",
        (rt::SAMPLER, _) => "fs",
        (rt::DEPTH, _) => "od",
        _ => "?",
    }
}

/// Text disassembly (for the PC dumps and the report).
pub fn disassemble(p: &Program) -> String {
    let comp = |i: u8| ['x', 'y', 'z', 'w'][i as usize & 3];
    let src = |s: &Src| {
        let base = if s.indirect {
            format!("{}[{}{}.{}+{}]", reg_name(s.ty, p.fragment), reg_name(s.ind_ty, p.fragment), "", comp(s.ind_sel), s.ind_off)
        } else {
            format!("{}{}", reg_name(s.ty, p.fragment), s.reg)
        };
        if s.swz == [0, 1, 2, 3] { base } else { format!("{base}.{}", s.swz.iter().map(|&c| comp(c)).collect::<String>()) }
    };
    let mut out = format!("; AGAL v{} {} program, {} instructions\n", p.version, if p.fragment { "fragment" } else { "vertex" }, p.ins.len());
    for i in &p.ins {
        let name = op::NAMES.get(i.op as usize).copied().unwrap_or("?");
        let dst = {
            let m: String = (0..4).filter(|k| i.d.mask >> k & 1 != 0).map(|k| comp(k)).collect();
            let b = format!("{}{}", reg_name(i.d.ty, p.fragment), i.d.reg);
            if i.d.mask == 0xf || i.d.mask == 0 { b } else { format!("{b}.{m}") }
        };
        let line = match i.op {
            op::TEX => format!(
                "tex {dst}, {}, fs{} <dim {} special {} wrap {} mip {} filter {}>",
                src(&i.s1), i.smp.reg, i.smp.dim, i.smp.special, i.smp.wrap, i.smp.mip, i.smp.filter
            ),
            op::KIL => format!("kil {}", src(&i.s1)),
            op::ELS | op::EIF => name.to_string(),
            op::IFE | op::INE | op::IFG | op::IFL => format!("{name} {}, {}", src(&i.s1), src(&i.s2)),
            op::MOV | op::RCP | op::FRC | op::SQT | op::RSQ | op::LOG | op::EXP | op::NRM | op::SIN | op::COS | op::ABS
            | op::NEG | op::SAT | op::DDX | op::DDY => format!("{name} {dst}, {}", src(&i.s1)),
            _ => format!("{name} {dst}, {}, {}", src(&i.s1), src(&i.s2)),
        };
        out += &line;
        out.push('\n');
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Resources
// ---------------------------------------------------------------------------------------------------------------

pub struct S3dIndexBuffer {
    data: RefCell<Vec<u16>>,
}
impl IndexBuffer for S3dIndexBuffer {}
pub struct S3dVertexBuffer {
    /// Raw 32-bit words (floats as bits, or 4 packed bytes).
    data: RefCell<Vec<u32>>,
    per: usize,
}
impl VertexBuffer for S3dVertexBuffer {}
pub struct S3dShader {
    vp: Program,
    fp: Program,
    /// Mission 118: what the GX path can do with the fragment program.
    gx: GxProg,
    /// Mission 118: FNV-1a of the vertex and fragment bytes (the AGAL dump name).
    id: u64,
}

fn prog_hash(v: &[u8], f: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in v.iter().chain(f.iter()) {
        h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
    }
    h
}
impl ShaderModule for S3dShader {}

pub struct S3dTexture {
    w: u32,
    h: u32,
    faces: u32,
    /// RGBA8, level 0 of each face (face-major). Empty when `gx` holds the texture.
    data: RefCell<Vec<u8>>,
    /// Mission 118: the texture as GX RGBA8 tiles (GX path, 2D textures up to 1024 x 1024). Replaced, never rewritten,
    /// while a presented frame holds it (copy on write).
    gx: RefCell<Option<Rc<crate::device::AlignedBuf>>>,
    /// Written by the CPU since a frame last took it (the backend flushes it from the data cache before the GPU reads).
    gx_dirty: Cell<bool>,
    /// Mission 119 (G3): the GX format of `gx` (crate::texfmt: RGBA8, CMPR, IA8, RGB5A3).
    fmt: Cell<u8>,
    /// Mission 119 (G2): a GX texture whose memory is not allocated yet (never uploaded: all transparent black).
    pending: Cell<bool>,
    /// Mission 122 (C3, rttres): a render target's second set of tiles. When a presented frame still holds the current
    /// tiles, the next write takes this one (once the frame before let go of it) instead of a new full-size allocation,
    /// and the held tiles become the twin. At most one per texture; freed with the texture.
    twin: RefCell<Option<Rc<crate::device::AlignedBuf>>>,
    /// Mission 122 (C3, rttres): the depth/stencil buffers of this render target between SetRenderToTexture calls
    /// (reset to 1.0 / 0 at each bind exactly as a new buffer; kept instead of freed and allocated again).
    ds: RefCell<(Vec<f32>, Vec<u8>)>,
    /// Mission 126 (B, gxrtt): every texel's alpha is 255 (set by whole uploads that are opaque, opaque clears and GPU
    /// render-to-texture copies; every other write clears it). A GPU render-to-texture draw sampling this texture keeps
    /// an opaque target opaque.
    opaque: Cell<bool>,
    /// Mission 156 (rtpack): the tiles in packed form while nobody uses the texture (then `gx` is None, `pending` false).
    packed: RefCell<Option<crate::rtpack::Packed>>,
    /// rtpack::NOW of the last use; packing / restoring is not tried again before `retry`
    last_use: Cell<u32>,
    retry: Cell<u32>,
}
thread_local! {
    /// Mission 156 (rtpack): the textures the GPU has drawn into (emptied with the Stage3D context).
    static TARGETS: RefCell<Vec<std::rc::Weak<S3dTexture>>> = const { RefCell::new(Vec::new()) };
}
fn rtpack_now() -> u32 {
    crate::rtpack::NOW.load(Relaxed)
}
/// Packs `t` and returns its tiles. None = left as it was.
fn rtpack_take(t: &S3dTexture) -> Option<Rc<crate::device::AlignedBuf>> {
    let t0 = std::time::Instant::now();
    let buf = t.gx.borrow().clone()?;
    match crate::rtpack::Packed::new(buf.as_slice()) {
        Ok(p) => {
            crate::rtpack::count(0, 1);
            crate::rtpack::count(5, (buf.len().saturating_sub(p.size()) >> 10) as u32);
            *t.packed.borrow_mut() = Some(p);
            *t.gx.borrow_mut() = None;
            // the second set of tiles and the depth/stencil buffers (reset at every bind) are only kept for speed
            *t.twin.borrow_mut() = None;
            *t.ds.borrow_mut() = (Vec::new(), Vec::new());
            crate::rtpack::count(6, t0.elapsed().as_micros().min(u32::MAX as u128) as u32);
            Some(buf)
        }
        Err(e) => {
            // noise: not again before the texture was idle for a long time once more; no memory: soon
            crate::rtpack::count(4, 1);
            t.retry.set(rtpack_now().wrapping_add(if e == crate::rtpack::No::Large { 1 << 14 } else { 240 }));
            None
        }
    }
}
/// The target unused for the longest time (at least `idle` presents) with at least `len` bytes of tiles.
fn rtpack_victim(len: usize, idle: u32, shared: bool) -> Option<Rc<S3dTexture>> {
    let now = rtpack_now();
    TARGETS.with(|r| {
        r.borrow().iter().filter_map(|w| w.upgrade()).filter(|t| {
            now.wrapping_sub(t.last_use.get()) >= idle.max(1)
                && now.wrapping_sub(t.retry.get()) as i32 >= 0
                && t.fmt.get() == crate::texfmt::RGBA8
                && t.gx.borrow().as_ref().is_some_and(|b| b.len() >= len && (shared || Rc::strong_count(b) == 1))
        }).max_by_key(|t| now.wrapping_sub(t.last_use.get()))
    })
}
/// Tiles for a texture: from the allocator, else the block of an idle render target. `shared` = a presented frame may
/// still hold the block (only for a GPU copy that rewrites every texel, see `gx_gpu_target`). The contents are undefined.
fn rtpack_tiles(len: usize, idle: u32, shared: bool) -> Option<Rc<crate::device::AlignedBuf>> {
    if let Some(b) = crate::device::AlignedBuf::new(len) {
        return Some(Rc::new(b));
    }
    if !crate::rtpack::ON.load(Relaxed) {
        return None;
    }
    for _ in 0..3 {
        let v = rtpack_victim(len, idle, shared)?;
        let Some(b) = rtpack_take(&v) else { continue };
        if b.len() == len {
            crate::rtpack::count(2, 1);
            return Some(b);
        }
        drop(b);
        if let Some(b) = crate::device::AlignedBuf::new(len) {
            return Some(Rc::new(b));
        }
    }
    None
}
/// Once per present: at most one long-unused target is packed.
fn rtpack_tick() {
    crate::rtpack::NOW.fetch_add(1, Relaxed);
    if crate::rtpack::ON.load(Relaxed) {
        if let Some(t) = rtpack_victim(256 << 10, crate::rtpack::IDLE.load(Relaxed), false) {
            rtpack_take(&t);
        }
    }
}
fn rtpack_register(t: &Rc<S3dTexture>) {
    TARGETS.with(|r| {
        let mut r = r.borrow_mut();
        if r.iter().any(|w| std::ptr::eq(w.as_ptr(), Rc::as_ptr(t))) {
            return;
        }
        r.retain(|w| w.strong_count() != 0);
        if r.try_reserve(1).is_ok() {
            r.push(Rc::downgrade(t));
        }
    });
}
/// Mission 119 (G2): m119-texmem-off.txt = Mission 118 (GX tiles allocated at createTexture, after a CPU-sized zeroed
/// buffer was allocated and dropped).
pub static M119_TEXMEM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 122 (C3): render-target residency (twin tiles, no copy before a full clear, depth/stencil kept with the
/// target, no aborting fallback copy). Switch m122-rttres-off.txt (= Mission 121).
/// Mission 122 (s3dslots): free vertex-buffer slots are reused and trailing ones dropped (m122-s3dslots-off.txt;
/// off = Mission 121: every new buffer appended for the rest of the session).
pub static M122_S3DSLOTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 122: the most vertex-buffer slots a Stage3D context held (diagnostic gauge).
pub static M122_SLOTS_MAX: AtomicU32 = AtomicU32::new(0);
pub static M122_RTTRES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
impl S3dTexture {
    /// Mission 119: the texture lives on the GX path (tiles allocated, or not yet).
    fn is_gx(&self) -> bool {
        self.pending.get() || self.gx.borrow().is_some() || self.packed.borrow().is_some()
    }
    /// Mission 156 (rtpack): marks the texture used and brings packed tiles back. false = no memory (it stays packed; the
    /// next tries come 8 presents apart, not at every draw).
    fn restore(&self) -> bool {
        let now = rtpack_now();
        self.last_use.set(now);
        let mut p = self.packed.borrow_mut();
        let Some(k) = p.as_ref() else { return true };
        if (now.wrapping_sub(self.retry.get()) as i32) < 0 {
            return false;
        }
        let t0 = std::time::Instant::now();
        // (a target used within the last 30 presents keeps its tiles: no exchange at every frame)
        let Some(mut b) = rtpack_tiles(k.len(), 30, false) else {
            cnt(c::ALLOC_REFUSED, 1);
            crate::rtpack::count(3, 1);
            self.retry.set(now.wrapping_add(8));
            return false;
        };
        let Some(d) = Rc::get_mut(&mut b) else { return false };
        k.unpack(d.as_mut_slice());
        *p = None;
        *self.gx.borrow_mut() = Some(b);
        self.gx_dirty.set(true);
        crate::rtpack::count(1, 1);
        crate::rtpack::count(6, t0.elapsed().as_micros().min(u32::MAX as u128) as u32);
        true
    }
    /// Mission 156 (rtpack): RGBA8 tiles whose every texel is rewritten next by a GPU copy: no old texels, no zeroing.
    fn overwrite_rgba8(&self) -> bool {
        self.last_use.set(rtpack_now());
        let n = crate::texels::tiled_size(self.w, self.h);
        if !(self.pending.get() || self.packed.borrow().is_some()) || self.w % 4 != 0 || self.h % 4 != 0 {
            return self.ensure_rgba8();
        }
        let Some(b) = rtpack_tiles(n, 1, true) else {
            cnt(c::ALLOC_REFUSED, 1);
            return false;
        };
        *self.gx.borrow_mut() = Some(b);
        *self.packed.borrow_mut() = None;
        self.pending.set(false);
        self.fmt.set(crate::texfmt::RGBA8);
        self.opaque.set(false);
        true
    }
    /// Mission 119: makes the tiles RGBA8 (allocates the zeroed tiles of a never-uploaded texture; decodes a compressed
    /// one). false = no memory (counted).
    fn ensure_rgba8(&self) -> bool {
        if !self.restore() {
            return false;
        }
        if self.pending.get() {
            let Some(b) = crate::device::AlignedBuf::new(crate::texels::tiled_size(self.w, self.h)) else {
                cnt(c::ALLOC_REFUSED, 1);
                return false;
            };
            *self.gx.borrow_mut() = Some(Rc::new(b));
            self.pending.set(false);
            self.fmt.set(crate::texfmt::RGBA8);
            self.gx_dirty.set(true);
            self.opaque.set(false);
            return true;
        }
        let f = self.fmt.get();
        if f == crate::texfmt::RGBA8 {
            return true;
        }
        let Some(old) = self.gx.borrow().clone() else { return true };
        let Some(mut nb) = crate::device::AlignedBuf::new(crate::texels::tiled_size(self.w, self.h)) else {
            cnt(c::ALLOC_REFUSED, 1);
            return false;
        };
        {
            let d = nb.as_mut_slice();
            for y in 0..self.h {
                for x in 0..self.w {
                    crate::s3dgx::tiled_put(d, self.w, x, y, crate::texfmt::texel(f, old.as_slice(), self.w, x, y));
                }
            }
        }
        drop(old);
        *self.gx.borrow_mut() = Some(Rc::new(nb));
        self.fmt.set(crate::texfmt::RGBA8);
        self.gx_dirty.set(true);
        crate::texfmt::EXPANDED.fetch_add(1, Relaxed);
        true
    }
    /// Mission 119 (G3): a full upload of `source` (`bpp` 3 = RGB, 4 = RGBA rows of `sw` texels) in the format its
    /// content allows. false = no memory (the texture is then transparent black, as a refused upload).
    fn upload_full(&self, source: &[u8], bpp: usize, sw: usize) -> bool {
        // Mission 126 (B): opaque = every uploaded texel has alpha 255 (RGB rows always)
        let opaque = bpp == 3 || (0..self.h as usize).all(|y| source.get(y * sw * 4..(y * sw + self.w as usize) * 4).is_some_and(|r| r.chunks_exact(4).all(|p| p[3] == 255)));
        self.opaque.set(false);
        let fmt = crate::texfmt::choose(source, bpp, sw, self.w, self.h);
        let size = crate::texfmt::size(fmt, self.w, self.h);
        *self.packed.borrow_mut() = None; // Mission 156: replaced as a whole
        self.last_use.set(rtpack_now());

        let mut g = self.gx.borrow_mut();
        // the same format in tiles no frame holds: rewritten in place
        if self.fmt.get() == fmt {
            if let Some(b) = g.as_mut().and_then(Rc::get_mut) {
                let d = b.as_mut_slice();
                d.fill(0);
                crate::texfmt::encode(fmt, source, bpp, sw, self.w, self.h, d);
                self.gx_dirty.set(true);
                self.opaque.set(opaque);
                crate::texfmt::COUNT[fmt as usize].fetch_add(1, Relaxed);
                return true;
            }
        }
        *g = None; // a presented frame keeps its own reference
        let Some(mut nb) = crate::device::AlignedBuf::new(size).or_else(|| Rc::try_unwrap(rtpack_tiles(size, 2, false)?).ok().map(|mut b| { b.as_mut_slice().fill(0); b })) else {
            cnt(c::ALLOC_REFUSED, 1);
            self.pending.set(true);
            self.fmt.set(crate::texfmt::RGBA8);
            return false;
        };
        let t0 = std::time::Instant::now();
        crate::texfmt::encode(fmt, source, bpp, sw, self.w, self.h, nb.as_mut_slice());
        if crate::texfmt::LOG.load(Relaxed) {
            // PC harness diagnosis: per-texture table (format, bytes, error against the uploaded pixels, encode time)
            let us = t0.elapsed().as_micros();
            let (mut sum, mut max) = (0u64, 0u32);
            for y in 0..self.h as usize {
                for x in 0..self.w as usize {
                    let t = crate::texfmt::texel(fmt, nb.as_slice(), self.w, x as u32, y as u32);
                    let o = (y * sw + x) * bpp;
                    let src = [source[o], source[o + 1], source[o + 2], if bpp == 4 { source[o + 3] } else { 255 }];
                    for i in 0..4 {
                        let d = (t[i] as i32 - src[i] as i32).unsigned_abs();
                        sum += d as u64;
                        max = max.max(d);
                    }
                }
            }
            eprintln!(
                "m119 texupload {}x{} {} bytes {} -> {} | error mean {:.3} max {} | encode {} us (PC)",
                self.w, self.h, crate::texfmt::NAMES[fmt as usize], crate::texels::tiled_size(self.w, self.h), size,
                sum as f64 / (self.w as f64 * self.h as f64 * 4.0), max, us
            );
        }
        *g = Some(Rc::new(nb));
        self.pending.set(false);
        self.fmt.set(fmt);
        self.gx_dirty.set(true);
        self.opaque.set(opaque);
        crate::texfmt::COUNT[fmt as usize].fetch_add(1, Relaxed);
        let full = crate::texels::tiled_size(self.w, self.h);
        crate::texfmt::SAVED_KIB.fetch_add((full.saturating_sub(size) / 1024) as u32, Relaxed);
        true
    }
    /// Mission 155.2 (H): `upload_full` from random-access rows: the same format choice and bytes, with an 8-row window
    /// instead of the whole image. false = memory refused (the texture keeps what it had).
    fn upload_rows(&self, rows: &dyn ruffle_render::bitmap::WiiflashRows) -> bool {
        let w = self.w as usize;
        let mut win: Vec<u8> = Vec::new();
        if win.try_reserve_exact(w * 32).is_err() {
            return false;
        }
        win.resize(w * 32, 0);
        let (mut y0, mut bad) = (usize::MAX, false);
        let h = self.h as usize;
        let mut get = |x: usize, y: usize| -> [u8; 4] {
            if y / 8 != y0 {
                y0 = y / 8;
                let n = (h - y0 * 8).min(8);
                bad |= !matches!(rows.wiiflash_rows_at(0, (y0 * 8) as u32, w as u32, &mut win[..n * w * 4]), Some(Ok(())));
            }
            let o = ((y % 8) * w + x) * 4;
            [win[o], win[o + 1], win[o + 2], win[o + 3]]
        };
        let fmt = crate::texfmt::choose_by(&mut get, self.w, self.h);
        let mut opaque = true;
        let size = crate::texfmt::size(fmt, self.w, self.h);
        self.last_use.set(rtpack_now());
        let Some(mut nb) = crate::device::AlignedBuf::new(size).or_else(|| Rc::try_unwrap(rtpack_tiles(size, 2, false)?).ok().map(|mut b| { b.as_mut_slice().fill(0); b })) else {
            cnt(c::ALLOC_REFUSED, 1);
            return false;
        };
        crate::texfmt::encode_by(fmt, |x, y| { let p = get(x, y); opaque &= p[3] == 255; p }, self.w, self.h, nb.as_mut_slice());
        if bad {
            return false;
        }
        *self.gx.borrow_mut() = Some(Rc::new(nb)); // a presented frame keeps its own reference
        *self.packed.borrow_mut() = None;
        self.pending.set(false);
        self.fmt.set(fmt);
        self.gx_dirty.set(true);
        self.opaque.set(opaque);
        crate::texfmt::COUNT[fmt as usize].fetch_add(1, Relaxed);
        let full = crate::texels::tiled_size(self.w, self.h);
        crate::texfmt::SAVED_KIB.fetch_add((full.saturating_sub(crate::texfmt::size(fmt, self.w, self.h)) / 1024) as u32, Relaxed);
        true
    }
    /// Mission 118: runs `f` on the writable tiles (a copy when a frame still holds the current ones). None = no tiles
    /// or no memory for the copy (counted).
    fn gx_write<R>(&self, f: impl FnOnce(&mut [u8]) -> R) -> Option<R> {
        if !self.ensure_rgba8() {
            return None;
        }
        let mut g = self.gx.borrow_mut();
        let rc = g.as_mut()?;
        if Rc::get_mut(rc).is_none() {
            let Some(mut nb) = crate::device::AlignedBuf::new(rc.len()) else {
                cnt(c::ALLOC_REFUSED, 1);
                return None;
            };
            nb.as_mut_slice().copy_from_slice(rc.as_slice());
            *rc = Rc::new(nb);
            crate::s3dgx::cnt(crate::s3dgx::c::COW, 1);
        }
        self.gx_dirty.set(true);
        self.opaque.set(false);
        Rc::get_mut(rc).map(|b| f(b.as_mut_slice()))
    }
    /// Mission 126 (A3/B, rttinplace): the tiles a GPU render-to-texture copy writes, in place: no copy-on-write twin
    /// and no new full-size buffer. Safe because no GPU work reads these tiles during a GPU session (it starts after
    /// the overlapped frame finished and ends before the next frame); a replayed earlier frame simply shows the new
    /// texels. The twin, if any, is freed (Run 3: 1 MiB of contiguous memory). Off (m126-rttinplace-off.txt) =
    /// `gx_write_rtt`.
    fn gx_gpu_target<R>(&self, f: impl FnOnce(&mut [u8]) -> R) -> Option<R> {
        if !M126_RTTINPLACE.load(Relaxed) {
            return self.gx_write_rtt(false, f);
        }
        if !(if crate::rtpack::ON.load(Relaxed) { self.overwrite_rgba8() } else { self.ensure_rgba8() }) {
            return None;
        }
        let g = self.gx.borrow();
        let rc = g.as_ref()?;
        // SAFETY: AlignedBuf owns a raw allocation (NonNull); no slice of it is alive while `f` runs (the hardware or
        // the PC model writes the copy), and nothing reads it concurrently (single thread, no GPU reader in flight).
        let d = unsafe { std::slice::from_raw_parts_mut(rc.as_ptr() as *mut u8, rc.len()) };
        let r = f(d);
        drop(g);
        if self.twin.borrow_mut().take().is_some() {
            cnt(c::GXRTT_TWIN_FREED, 1);
        }
        // Mission 156: the copy left no CPU cache line of these tiles (wgx_s3drtt_end invalidates them before and after):
        // nothing to flush (1 MiB = 32,768 lines at every use). Off = flushed as before.
        self.gx_dirty.set(!crate::rtpack::ON.load(Relaxed));
        Some(r)
    }
    /// Mission 122 (C3, rttres): `gx_write` for a render target. When a presented frame still holds the current tiles,
    /// the write goes to the texture's twin (free once the frame before was replaced), so a target that is drawn again
    /// and again needs no new full-size allocation after its first copy; the held tiles become the twin. `copy` = false
    /// when `f` rewrites every texel (a full clear): the old texels are not copied first. m122-rttres-off.txt =
    /// `gx_write` (a new allocation for every copy on write).
    fn gx_write_rtt<R>(&self, copy: bool, f: impl FnOnce(&mut [u8]) -> R) -> Option<R> {
        if !M122_RTTRES.load(Relaxed) {
            return self.gx_write(f);
        }
        if !self.ensure_rgba8() {
            return None;
        }
        let mut g = self.gx.borrow_mut();
        let rc = g.as_mut()?;
        if Rc::get_mut(rc).is_none() {
            use crate::s3dgx::{c as gc, cnt as gcnt};
            let len = rc.len();
            let mut tw = self.twin.borrow_mut();
            let free_twin = match tw.as_mut() {
                Some(t) => t.len() == len && Rc::get_mut(t).is_some(),
                None => false,
            };
            let mut nb = if free_twin {
                gcnt(gc::M122_TWIN, 1);
                tw.take().unwrap()
            } else {
                let Some(b) = crate::device::AlignedBuf::new(len) else {
                    cnt(c::ALLOC_REFUSED, 1);
                    gcnt(gc::M122_REFUSED, 1);
                    return None;
                };
                gcnt(gc::COW, 1);
                gcnt(gc::M122_FULL_ALLOC, 1);
                Rc::new(b)
            };
            // every byte of the buffer is a texel when both sides are multiples of the 4 x 4 tile
            if copy || self.w % 4 != 0 || self.h % 4 != 0 {
                Rc::get_mut(&mut nb).unwrap().as_mut_slice().copy_from_slice(rc.as_slice());
                gcnt(gc::M122_COPY, 1);
            } else {
                gcnt(gc::M122_NOCOPY, 1);
            }
            let held = std::mem::replace(rc, nb);
            *tw = Some(held);
        }
        self.gx_dirty.set(true);
        self.opaque.set(false);
        Rc::get_mut(rc).map(|b| f(b.as_mut_slice()))
    }
    /// Mission 122 (C3): `linear` without an aborting allocation (None = no memory, counted).
    fn linear_try(&self) -> Option<Vec<u8>> {
        let n = (self.w * self.h * 4) as usize;
        if self.is_gx() {
            let mut out: Vec<u8> = Vec::new();
            if out.try_reserve_exact(n).is_err() {
                cnt(c::ALLOC_REFUSED, 1);
                crate::s3dgx::cnt(crate::s3dgx::c::M122_REFUSED, 1);
                return None;
            }
            drop(out);
            return Some(self.linear());
        }
        let d = self.data.borrow();
        let mut out: Vec<u8> = Vec::new();
        if out.try_reserve_exact(d.len()).is_err() {
            cnt(c::ALLOC_REFUSED, 1);
            crate::s3dgx::cnt(crate::s3dgx::c::M122_REFUSED, 1);
            return None;
        }
        out.extend_from_slice(&d);
        Some(out)
    }
    /// Face 0..faces as plain RGBA rows (a copy for GX textures).
    fn linear(&self) -> Vec<u8> {
        if self.pending.get() {
            return vec![0u8; (self.w * self.h * 4) as usize];
        }
        if let Some(b) = self.gx.borrow().as_ref() {
            let mut out = vec![0u8; (self.w * self.h * 4) as usize];
            let f = self.fmt.get();
            if f == crate::texfmt::RGBA8 {
                crate::texels::untile_rgba8(b.as_slice(), self.w, self.h, &mut out);
            } else {
                for y in 0..self.h {
                    for x in 0..self.w {
                        let o = ((y * self.w + x) * 4) as usize;
                        out[o..o + 4].copy_from_slice(&crate::texfmt::texel(f, b.as_slice(), self.w, x, y));
                    }
                }
            }
            return out;
        }
        if let Some(p) = self.packed.borrow().as_ref() {
            // a 4 x 4 tile = one line of A,R pairs and one of G,B pairs
            let (w, h) = (self.w as usize, self.h as usize);
            let mut out = vec![0u8; w * h * 4];
            let across = w.div_ceil(4);
            p.lines(|n, l| {
                let (t, gb) = (n / 2, n & 1);
                for i in 0..16 {
                    let (x, y) = (t % across * 4 + i % 4, t / across * 4 + i / 4);
                    if x < w && y < h {
                        let o = (y * w + x) * 4;
                        if gb == 0 {
                            out[o + 3] = l[i * 2];
                            out[o] = l[i * 2 + 1];
                        } else {
                            out[o + 1] = l[i * 2];
                            out[o + 2] = l[i * 2 + 1];
                        }
                    }
                }
            });
            return out;
        }
        self.data.borrow().clone()
    }
}
impl std::fmt::Debug for S3dTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "S3dTexture({}x{}x{})", self.w, self.h, self.faces)
    }
}
impl Texture for S3dTexture {
    fn width(&self) -> u32 {
        self.w
    }
    fn height(&self) -> u32 {
        self.h
    }
}
impl Drop for S3dTexture {
    fn drop(&mut self) {
        TEX_BYTES.fetch_sub(self.w * self.h * 4 * self.faces, Relaxed);
    }
}

/// The presented frame: RGBA8 (alpha 255), handed to the GX backend through `BitmapHandle`.
pub struct S3dFront {
    pub img: RefCell<Vec<u8>>,
    pub size: Cell<(u32, u32)>,
    /// Incremented by every present (the backend re-uploads its texture when it changes).
    pub frame_no: Cell<u64>,
    /// Mission 118: the presented frame for the GX path (then `img` is empty).
    pub gx: RefCell<Option<Rc<crate::s3dgx::Frame>>>,
}
impl std::fmt::Debug for S3dFront {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "S3dFront({:?})", self.size.get())
    }
}
impl BitmapHandleImpl for S3dFront {}

// ---------------------------------------------------------------------------------------------------------------
// The context
// ---------------------------------------------------------------------------------------------------------------

const MAX_V: usize = 10;
const MAX_T: usize = 26;
const MAX_VC: usize = 256;
const MAX_FC: usize = 256;
type V4 = [f32; 4];

#[derive(Clone, Copy)]
struct Attr {
    slot: usize,
    fmt: Context3DVertexBufferFormat,
    offset: usize,
}

#[derive(Clone, Copy)]
struct SamplerState {
    wrap: u8,
    filter: u8,
}

#[derive(Clone, Copy)]
struct Stencil {
    compare: Context3DCompareMode,
    pass: Context3DStencilAction,
    depth_fail: Context3DStencilAction,
    fail: Context3DStencilAction,
}

struct Target {
    w: u32,
    h: u32,
    color: Vec<u8>,
    depth: Vec<f32>,
    stencil: Vec<u8>,
}
/// A zero-filled buffer from a fallible allocation (None = refused, counted).
fn try_vec<T: Clone>(n: usize, v: T) -> Option<Vec<T>> {
    let mut x = Vec::new();
    if x.try_reserve_exact(n).is_err() {
        cnt(c::ALLOC_REFUSED, 1);
        return None;
    }
    x.resize(n, v);
    Some(x)
}
/// A render target's colour cleared by the CPU (its GX tiles; Mission 125 C5 pattern fill when the sides are multiples of
/// 4). Mission 126: a whole-target clear with alpha 255 leaves the texture opaque.
fn cpu_clear_tiles(tex: &S3dTexture, col: [u8; 4]) {
    let tw = tex.w;
    let th = tex.h;
    let t0 = std::time::Instant::now();
    // Mission 125 (C5): sides that are multiples of 4 = every tile byte is a texel: the tiles are filled with the
    // 64-byte block pattern (AR pairs, then GB pairs), the same bytes as tiled_put for every texel
    let fill = M125_TILED.load(Relaxed) && tw % 4 == 0 && th % 4 == 0;
    // Mission 122 (C3): every texel is written: no copy of the held tiles first
    let done = tex.gx_write_rtt(false, |d| {
        if fill {
            let mut blk = [0u8; 64];
            for i in 0..16 {
                blk[2 * i] = col[3];
                blk[2 * i + 1] = col[0];
                blk[32 + 2 * i] = col[1];
                blk[32 + 2 * i + 1] = col[2];
            }
            let n = crate::texels::tiled_size(tw, th).min(d.len());
            for ch in d[..n].chunks_exact_mut(64) {
                ch.copy_from_slice(&blk);
            }
            return;
        }
        for y in 0..th {
            for x in 0..tw {
                crate::s3dgx::tiled_put(d, tw, x, y, col);
            }
        }
    });
    if done.is_some() && col[3] == 255 {
        tex.opaque.set(true);
    }
    if fill {
        cnt(c::RTT_CLEAR_FILL, 1);
    }
    cnt(c::RTT_CLEAR_US, t0.elapsed().as_micros().min(u32::MAX as u128) as u32);
}
/// Mission 126 (B): a render target the GPU session can hold: a GX 2D texture whose sides are multiples of 4 (the copy
/// fills whole tiles) and fit the EFB.
fn gxrtt_kind_ok(t: &S3dTexture) -> bool {
    t.is_gx() && t.faces == 1 && t.w % 4 == 0 && t.h % 4 == 0 && t.w <= 640 && t.h <= 528
}
impl Target {
    fn new(w: u32, h: u32, depth: bool) -> Option<Self> {
        let n = (w * h) as usize;
        let color = try_vec(n * 4, 0u8)?;
        let (depth, stencil) = if depth { (try_vec(n, 1.0f32)?, try_vec(n, 0u8)?) } else { (Vec::new(), Vec::new()) };
        Some(Target { w, h, color, depth, stencil })
    }
}

pub struct S3dContext {
    profile: Context3DProfile,
    front: Arc<S3dFront>,
    back: Option<Target>,
    back_depth: bool,
    /// Render-to-texture target: the texture and its depth/stencil target (colour lives in the texture).
    rtt: Option<(Rc<S3dTexture>, u32, Target)>,
    cleared: bool,
    presented: bool,
    disposed_ib: Rc<dyn IndexBuffer>,
    disposed_vb: Rc<dyn VertexBuffer>,
    buffers: Vec<Option<Rc<dyn VertexBuffer>>>,
    attrs: [Option<Attr>; 8],
    shader: Option<Rc<dyn ShaderModule>>,
    vc: Vec<V4>,
    fc: Vec<V4>,
    textures: [Option<Rc<dyn Texture>>; 8],
    sampler_override: [Option<SamplerState>; 8],
    culling: Context3DTriangleFace,
    color_mask: [bool; 4],
    depth_mask: bool,
    depth_cmp: Context3DCompareMode,
    blend: (Context3DBlendFactor, Context3DBlendFactor),
    scissor: Option<[i32; 4]>,
    stencil_front: Stencil,
    stencil_back: Stencil,
    stencil_ref: u8,
    stencil_read: u8,
    stencil_write: u8,
    // per-draw scratch (kept)
    vout: Vec<VOut>,
    vstamp: Vec<u32>,
    stamp: u32,
    /// Mission 118: the GX path (decided when the context is made), the frame being built, the back-buffer size, and the
    /// per-vertex evaluation cache (by index, valid where `gstamp` == `stamp`).
    gx: bool,
    gxf: crate::s3dgx::Frame,
    back_size: (u32, u32),
    gcache: Vec<GV>,
    gstamp: Vec<u32>,
    gout: Vec<crate::s3dgx::V3d>,
    /// Mission 130 (D1): per-draw temporaries kept between draws (taken at use, cleared, given back at the normal end;
    /// a path that returns early just drops its copy, so nothing depends on them being here)
    m130: M130Scratch,
    /// Mission 122 (rttres): the render-to-texture band buffer, kept between draws (at most M120_RTT_BAND_BYTES plus
    /// one row group) instead of a new 128 KiB allocation per banded draw.
    rtt_band: Vec<u8>,
    /// Mission 123 (s3dfast): the register file kept between vertex/fragment evaluations (taken while in use).
    fregs: Option<Box<FastRegs>>,
    /// Mission 126 (B, gxrtt): a clear of the bound target not applied yet (the colour; the GPU session starts with it,
    /// or the CPU applies it before anything else). The open GPU session itself is in `OPEN`.
    rtt_clear: Option<[u8; 4]>,
}

/// Mission 126 (B): a context dropped during a GPU render-to-texture session ends it (GPU state restored, texels copied).
impl Drop for S3dContext {
    fn drop(&mut self) {
        self.gxrtt_flush();
        let _ = TARGETS.try_with(|r| *r.borrow_mut() = Vec::new());
    }
}

#[derive(Clone, Copy, Default)]
struct VOut {
    pos: V4,
    v: [V4; MAX_V],
}

impl S3dContext {
    pub fn new(profile: Context3DProfile) -> Self {
        cnt(c::CONTEXTS, 1);
        let st = Stencil { compare: Context3DCompareMode::Always, pass: Context3DStencilAction::Keep, depth_fail: Context3DStencilAction::Keep, fail: Context3DStencilAction::Keep };
        S3dContext {
            profile,
            front: Arc::new(S3dFront { img: RefCell::new(Vec::new()), size: Cell::new((0, 0)), frame_no: Cell::new(0), gx: RefCell::new(None) }),
            back: None,
            back_depth: false,
            rtt: None,
            cleared: false,
            presented: false,
            disposed_ib: Rc::new(S3dIndexBuffer { data: RefCell::new(Vec::new()) }),
            disposed_vb: Rc::new(S3dVertexBuffer { data: RefCell::new(Vec::new()), per: 0 }),
            buffers: Vec::new(),
            attrs: [None; 8],
            shader: None,
            vc: vec![[0.0; 4]; MAX_VC],
            fc: vec![[0.0; 4]; MAX_FC],
            textures: Default::default(),
            sampler_override: [None; 8],
            culling: Context3DTriangleFace::None,
            color_mask: [true; 4],
            depth_mask: true,
            depth_cmp: Context3DCompareMode::Less,
            blend: (Context3DBlendFactor::One, Context3DBlendFactor::Zero),
            scissor: None,
            stencil_front: st,
            stencil_back: st,
            stencil_ref: 0,
            stencil_read: 0xff,
            stencil_write: 0xff,
            vout: Vec::new(),
            vstamp: Vec::new(),
            stamp: 0,
            gx: crate::s3dgx::ON.load(Relaxed),
            gxf: Default::default(),
            back_size: (0, 0),
            gcache: Vec::new(),
            gstamp: Vec::new(),
            gout: Vec::new(),
            m130: M130Scratch::default(),
            rtt_band: Vec::new(),
            fregs: Some(FastRegs::new()),
            rtt_clear: None,
        }
    }

    /// Mission 122 (C3): ends render-to-texture; the target keeps its depth/stencil buffers for its next bind (with
    /// m122-rttres-off.txt they are freed, as in Mission 121).
    fn release_rtt(&mut self) {
        if let Some((t, _, tg)) = self.rtt.take() {
            if M122_RTTRES.load(Relaxed) && !tg.depth.is_empty() && tg.depth.len() == tg.stencil.len() {
                *t.ds.borrow_mut() = (tg.depth, tg.stencil);
            }
        }
    }

    fn cmd_index(c: &Context3DCommand<'_>) -> usize {
        use Context3DCommand as C;
        match c {
            C::Clear { .. } => 0,
            C::ConfigureBackBuffer { .. } => 1,
            C::SetRenderToTexture { .. } => 2,
            C::SetRenderToBackBuffer => 3,
            C::UploadToIndexBuffer { .. } => 4,
            C::UploadToVertexBuffer { .. } => 5,
            C::DrawTriangles { .. } => 6,
            C::SetVertexBufferAt { .. } => 7,
            C::SetShaders { .. } => 8,
            C::SetProgramConstants { .. } => 9,
            C::SetCulling { .. } => 10,
            C::CopyBitmapToTexture { .. } => 11,
            C::SetTextureAt { .. } => 12,
            C::SetColorMask { .. } => 13,
            C::SetDepthTest { .. } => 14,
            C::SetBlendFactors { .. } => 15,
            C::SetSamplerStateAt { .. } => 16,
            C::SetScissorRectangle { .. } => 17,
            C::SetStencilActions { .. } | C::SetStencilReferenceValue { .. } => 18,
        }
    }

    /// The current render target: (colour buffer, width, height, depth/stencil target).
    fn with_target<R>(&mut self, f: impl FnOnce(&mut [u8], u32, u32, &mut Vec<f32>, &mut Vec<u8>, &mut Self2) -> R) -> Option<R> {
        let mut s2 = Self2 { stamp: 0 };
        if let Some((tex, face, t)) = &mut self.rtt {
            let (w, h) = (tex.w, tex.h);
            let mut data = tex.data.borrow_mut();
            let o = (*face as usize) * (w * h * 4) as usize;
            let len = (w * h * 4) as usize;
            if data.len() < o + len {
                return None;
            }
            let (d, s) = (&mut t.depth, &mut t.stencil);
            return Some(f(&mut data[o..o + len], w, h, d, s, &mut s2));
        }
        let t = self.back.as_mut()?;
        Some(f(&mut t.color, t.w, t.h, &mut t.depth, &mut t.stencil, &mut s2))
    }
}
/// (placeholder for future per-target state)
struct Self2 {
    #[allow(dead_code)]
    stamp: u32,
}

fn f32s(b: &[u8; 4]) -> f32 {
    f32::from_le_bytes(*b)
}

fn wrap_bits(w: Context3DWrapMode) -> u8 {
    // bit 0: repeat u, bit 1: repeat v
    match w {
        Context3DWrapMode::Clamp => 0,
        Context3DWrapMode::Repeat => 3,
        Context3DWrapMode::ClampURepeatV => 2,
        Context3DWrapMode::RepeatUClampV => 1,
    }
}

impl Context3D for S3dContext {
    fn profile(&self) -> Context3DProfile {
        self.profile
    }
    fn bitmap_handle(&self) -> BitmapHandle {
        BitmapHandle(self.front.clone())
    }
    fn back_buffer_handle(&self) -> Option<BitmapHandle> {
        None
    }
    fn back_buffer_size(&self) -> Option<(u32, u32)> {
        if self.gx {
            return (self.back_size.0 != 0).then_some(self.back_size);
        }
        self.back.as_ref().map(|t| (t.w, t.h))
    }
    fn buffers_cleared(&self) -> bool {
        self.cleared
    }
    fn should_render(&self) -> bool {
        self.presented
    }
    fn disposed_index_buffer_handle(&self) -> Rc<dyn IndexBuffer> {
        self.disposed_ib.clone()
    }
    fn disposed_vertex_buffer_handle(&self) -> Rc<dyn VertexBuffer> {
        self.disposed_vb.clone()
    }
    fn create_index_buffer(&mut self, _usage: BufferUsage, num_indices: u32) -> Box<dyn IndexBuffer> {
        Box::new(S3dIndexBuffer { data: RefCell::new(try_vec(num_indices as usize, 0).unwrap_or_default()) })
    }
    fn create_vertex_buffer(&mut self, _usage: BufferUsage, num_vertices: u32, data_32_per_vertex: u8) -> Rc<dyn VertexBuffer> {
        let per = data_32_per_vertex as usize;
        Rc::new(S3dVertexBuffer { data: RefCell::new(try_vec(num_vertices as usize * per, 0).unwrap_or_default()), per })
    }
    fn create_texture(&mut self, width: u32, height: u32, format: Context3DTextureFormat, rtt: bool, _levels: u32) -> Result<Rc<dyn Texture>, Error> {
        self.new_texture(width, height, 1, format, rtt)
    }
    fn create_cube_texture(&mut self, size: u32, format: Context3DTextureFormat, rtt: bool, _levels: u32) -> Result<Rc<dyn Texture>, Error> {
        self.new_texture(size, size, 6, format, rtt)
    }
    fn upload_shaders(&mut self, module: &RefCell<Option<Rc<dyn ShaderModule>>>, vertex: Vec<u8>, fragment: Vec<u8>) -> Result<(), naga_agal::AgalError> {
        cnt(c::PROGRAMS, 1);
        dump_program(&vertex, &fragment);
        match (parse(&vertex), parse(&fragment)) {
            (Ok(vp), Ok(fp)) if !vp.fragment && fp.fragment => {
                inv(|i| {
                    for p in [&vp, &fp] {
                        for x in &p.ins {
                            if i.opcodes.len() < 64 {
                                i.opcodes.resize(64, 0);
                            }
                            i.opcodes[(x.op & 63) as usize] += 1;
                        }
                    }
                    let s = format!("v{} {}+{} instructions, varyings {}", vp.version, vp.ins.len(), fp.ins.len(), vp.varyings.max(fp.varyings));
                    if i.programs.len() < 64 {
                        i.programs.push(s);
                    }
                });
                let id = prog_hash(&vertex, &fragment);
                let gx = gx_analyse(&fp);
                *module.borrow_mut() = Some(Rc::new(S3dShader { vp, fp, gx, id }));
                Ok(())
            }
            (a, b) => {
                cnt(c::PROGRAM_ERRORS, 1);
                note(|i| &mut i.programs, format!("REFUSED: vertex {:?} fragment {:?}", a.err(), b.err()));
                Err(naga_agal::AgalError::EmptyProgram)
            }
        }
    }

    fn wiiflash_texture_refused(&self, texture: &Rc<dyn Texture>) -> bool {
        let any: Rc<dyn Any> = texture.clone();
        any.downcast::<S3dTexture>().is_ok_and(|t| t.pending.get() && t.gx.borrow().is_none())
    }

    fn wiiflash_copy_rows_to_texture(&mut self, rows: &dyn ruffle_render::bitmap::WiiflashRows, dest: Rc<dyn Texture>) -> bool {
        let any: Rc<dyn Any> = dest.clone();
        let Ok(t) = any.downcast::<S3dTexture>() else { return false };
        if !t.is_gx() || rows.width() < t.w || rows.height() < t.h {
            return false;
        }
        // the same order against an open GPU session as the command it stands for
        let cmd = Context3DCommand::CopyBitmapToTexture { source: &[], source_width: rows.width(), source_height: rows.height(), dest, layer: 0 };
        CMDS[Self::cmd_index(&cmd)].fetch_add(1, Relaxed);
        if (self.rtt_clear.is_some() || gxrtt_open()) && !Self::gxrtt_keeps(&cmd) {
            self.gxrtt_flush();
        }
        t.upload_rows(rows)
    }

    fn process_command(&mut self, command: Context3DCommand<'_>) {
        // Mission 124 (E2): time of every command, on the Wii too (the CPU timers below are PC-only)
        struct T(std::time::Instant);
        impl Drop for T {
            fn drop(&mut self) {
                cnt(c::CMD_US, self.0.elapsed().as_micros().min(u32::MAX as u128) as u32);
            }
        }
        let _m124 = T(std::time::Instant::now());
        CMDS[Self::cmd_index(&command)].fetch_add(1, Relaxed);
        // Mission 126 (B): anything but state, uploads, draws and clears ends the bound target's GPU session first
        if (self.rtt_clear.is_some() || gxrtt_open()) && !Self::gxrtt_keeps(&command) {
            self.gxrtt_flush();
        }
        use Context3DCommand as C;
        match command {
            C::Clear { red, green, blue, alpha, depth, stencil, mask } => {
                let col = [red, green, blue, alpha].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
                if self.gx {
                    // Mission 118: the back buffer is the GPU's: a clear operation in the frame; a render-to-texture
                    // target is cleared here (its tiles, and its CPU depth / stencil)
                    #[cfg(not(target_os = "rvl-ios"))]
                    if self.rtt.is_some() {
                        self.m125_dump_event(&format!("clear rgba {col:?} mask {mask} depth {depth} stencil {stencil} (before)"));
                    }
                    // Mission 126 (B): a whole opaque clear of a GPU-eligible target starts (or restarts) its GPU session:
                    // deferred until the first draw (the GPU clears the EFB to it), applied by the CPU if none comes
                    if self.rtt.is_some() && mask & 1 != 0 && self.gxrtt_clear_ok(col) {
                        if gxrtt_open() {
                            self.gxrtt_flush();
                        }
                        self.rtt_clear = Some(col);
                        self.cleared = true;
                        return;
                    }
                    if self.rtt.is_some() {
                        self.gxrtt_flush();
                    }
                    if let Some((tex, _face, tg)) = &mut self.rtt {
                        if mask & 1 != 0 {
                            if tex.is_gx() {
                                cpu_clear_tiles(tex, col);
                            } else {
                                for px in tex.data.borrow_mut().chunks_exact_mut(4) {
                                    px.copy_from_slice(&col);
                                }
                            }
                        }
                        if mask & 2 != 0 {
                            tg.depth.fill(depth as f32);
                        }
                        if mask & 4 != 0 {
                            tg.stencil.fill(stencil as u8);
                        }
                    } else {
                        crate::s3dgx::cnt(crate::s3dgx::c::CLEARS, 1);
                        let depth = (mask & 2 != 0 && self.back_depth).then_some(depth as f32);
                        self.gxf.ops.push(crate::s3dgx::Op::Clear { rgba: col, color: mask & 1 != 0, depth });
                    }
                    self.cleared = true;
                    return;
                }
                let _ = self.with_target(|color, _w, _h, d, s, _| {
                    if mask & 1 != 0 {
                        for p in color.chunks_exact_mut(4) {
                            p.copy_from_slice(&col);
                        }
                    }
                    if mask & 2 != 0 {
                        d.fill(depth as f32);
                    }
                    if mask & 4 != 0 {
                        s.fill(stencil as u8);
                    }
                });
                self.cleared = true;
            }
            C::ConfigureBackBuffer { width, height, depth_and_stencil, anti_alias, .. } => {
                let (w, h) = (width.clamp(1, 2048), height.clamp(1, 2048));
                self.back = None; // free the old one first
                if self.gx {
                    // Mission 118: no CPU back buffer (the GPU draws the frame)
                    self.back_size = (w, h);
                } else {
                    self.back = Target::new(w, h, depth_and_stencil);
                }
                self.back_depth = depth_and_stencil;
                note(|i| &mut i.back_buffers, format!("{width}x{height} aa {anti_alias} depth+stencil {depth_and_stencil}"));
            }
            C::SetRenderToTexture { texture, enable_depth_and_stencil, surface_selector, .. } => {
                inv(|i| i.rtt_used = true);
                let any: Rc<dyn Any> = texture;
                if let Ok(t) = any.downcast::<S3dTexture>() {
                    let (w, h) = (t.w, t.h);
                    let keep = matches!(&self.rtt, Some((o, _, tg)) if Rc::ptr_eq(o, &t) && tg.w == w && tg.h == h && !tg.depth.is_empty() == enable_depth_and_stencil);
                    if keep {
                        if let Some(r) = &mut self.rtt {
                            r.1 = surface_selector;
                        }
                    } else {
                        self.release_rtt();
                        let n = (w * h) as usize;
                        // Mission 122 (C3): the target's own kept depth/stencil, reset as a new one would be
                        let kept = if M122_RTTRES.load(Relaxed) && enable_depth_and_stencil {
                            let mut ds = t.ds.borrow_mut();
                            if ds.0.len() == n && ds.1.len() == n {
                                let (mut d, mut st) = std::mem::take(&mut *ds);
                                d.fill(1.0);
                                st.fill(0);
                                crate::s3dgx::cnt(crate::s3dgx::c::M122_DS_REUSE, 1);
                                Some((d, st))
                            } else {
                                *ds = (Vec::new(), Vec::new());
                                None
                            }
                        } else {
                            None
                        };
                        let (depth, stencil) = if let Some(k) = kept {
                            k
                        } else if enable_depth_and_stencil {
                            crate::s3dgx::cnt(crate::s3dgx::c::M122_DS_NEW, 1);
                            (try_vec(n, 1.0f32).unwrap_or_default(), try_vec(n, 0u8).unwrap_or_default())
                        } else {
                            (Vec::new(), Vec::new())
                        };
                        // (a refused depth buffer draws without depth/stencil; counted in ALLOC_REFUSED)
                        let depth_ok = depth.len() == n && stencil.len() == n;
                        let tg = Target { w, h, color: Vec::new(), depth: if depth_ok { depth } else { Vec::new() }, stencil: if depth_ok { stencil } else { Vec::new() } };
                        self.rtt = Some((t, surface_selector.min(5), tg));
                    }
                    #[cfg(not(target_os = "rvl-ios"))]
                    self.m125_dump_event(&format!("bind keep {keep} depth+stencil {enable_depth_and_stencil}"));
                }
            }
            C::SetRenderToBackBuffer => self.release_rtt(),
            C::UploadToIndexBuffer { buffer, start_offset, data } => {
                let any: &mut dyn Any = buffer;
                if let Some(b) = any.downcast_mut::<S3dIndexBuffer>() {
                    let mut d = b.data.borrow_mut();
                    for (k, ch) in data.chunks_exact(2).enumerate() {
                        if let Some(x) = d.get_mut(start_offset + k) {
                            *x = u16::from_le_bytes([ch[0], ch[1]]);
                        }
                    }
                }
            }
            C::UploadToVertexBuffer { buffer, start_vertex, data32_per_vertex, data } => {
                let any: Rc<dyn Any> = buffer;
                if let Ok(b) = any.downcast::<S3dVertexBuffer>() {
                    let mut d = b.data.borrow_mut();
                    let o = start_vertex * data32_per_vertex as usize;
                    for (k, ch) in data.chunks_exact(4).enumerate() {
                        if let Some(x) = d.get_mut(o + k) {
                            *x = u32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]);
                        }
                    }
                }
            }
            C::DrawTriangles { index_buffer, first_index, num_triangles } => {
                let any: &dyn Any = index_buffer;
                if let Some(ib) = any.downcast_ref::<S3dIndexBuffer>() {
                    let idx = ib.data.borrow();
                    let n = if num_triangles < 0 { (idx.len().saturating_sub(first_index)) / 3 } else { num_triangles as usize };
                    let end = (first_index + n * 3).min(idx.len());
                    let mut list = std::mem::take(&mut self.m130.list);
                    list.clear();
                    if let Some(s) = idx.get(first_index..end) {
                        list.extend_from_slice(s);
                    }
                    drop(idx);
                    self.draw(&list);
                    // keep the buffer unless it is large (a huge draw does not pin its index copy)
                    if list.capacity() <= 64 * 1024 {
                        self.m130.list = list;
                    }
                }
            }
            C::SetVertexBufferAt { index, buffer, buffer_offset } => {
                let i = index as usize;
                if i < 8 {
                    self.attrs[i] = buffer.map(|(b, fmt)| {
                        static L: NoteSeen = NoteSeen::new();
                        note_key(&L, fmt as u32, |v| &mut v.formats, || format!("{fmt:?}"));
                        let reuse = M122_S3DSLOTS.load(Relaxed);
                        let slot = self.buffers.iter().position(|x| x.as_ref().is_some_and(|x| Rc::ptr_eq(x, &b))).unwrap_or_else(|| {
                            // Mission 122 (s3dslots): a free slot is reused (M114 appended every new buffer, so the list
                            // grew by one per new vertex buffer for the whole session; Run 3: 15,964 slots after ~1 min,
                            // two slot-sized temporaries per draw)
                            if reuse && let Some(k) = self.buffers.iter().position(|x| x.is_none()) {
                                self.buffers[k] = Some(b);
                                return k;
                            }
                            self.buffers.push(Some(b));
                            self.buffers.len() - 1
                        });
                        Attr { slot, fmt, offset: buffer_offset as usize }
                    });
                    // forget buffers no attribute uses any more
                    let mut used = [usize::MAX; 8]; // Mission 130 (D1): no allocation (8 attribute registers)
                    for (u, a) in used.iter_mut().zip(self.attrs.iter()) {
                        if let Some(a) = a {
                            *u = a.slot;
                        }
                    }
                    for (k, b) in self.buffers.iter_mut().enumerate() {
                        if !used.contains(&k) {
                            *b = None;
                        }
                    }
                    if M122_S3DSLOTS.load(Relaxed) {
                        // Mission 122 (s3dslots): unused slots at the end are dropped (no attribute refers to them)
                        while self.buffers.last().is_some_and(|b| b.is_none()) {
                            self.buffers.pop();
                        }
                        if self.buffers.capacity() > 16 {
                            self.buffers.shrink_to(8);
                        }
                    }
                    M122_SLOTS_MAX.fetch_max(self.buffers.len() as u32, Relaxed);
                }
            }
            C::SetShaders { module } => {
                self.shader = module;
                self.sampler_override = [None; 8];
            }
            C::SetProgramConstants { program_type, first_register, matrix_raw_data_column_major } => {
                let regs = match program_type {
                    ProgramType::Vertex => &mut self.vc,
                    ProgramType::Fragment => &mut self.fc,
                };
                for (k, b) in matrix_raw_data_column_major.iter().enumerate() {
                    let r = first_register as usize + k / 4;
                    if let Some(reg) = regs.get_mut(r) {
                        reg[k % 4] = f32s(b);
                    }
                }
            }
            C::SetCulling { face } => {
                self.culling = face;
                static L: NoteSeen = NoteSeen::new();
                note_key(&L, face as u32, |i| &mut i.culling, || format!("{face:?}"));
            }
            C::CopyBitmapToTexture { source, source_width, source_height, dest, layer } => {
                let any: Rc<dyn Any> = dest;
                if let Ok(t) = any.downcast::<S3dTexture>() {
                    // Mission 119 (G2): RGB rows (3 bytes per texel) from an opaque decoded image, no RGBA copy
                    let (sw, sh) = (source_width as usize, source_height as usize);
                    let bpp = if sw * sh > 0 && source.len() == sw * sh * 3 { 3 } else { 4 };
                    if t.is_gx() {
                        let (tw, th) = (t.w as usize, t.h as usize);
                        // Mission 119 (G3): a whole-texture upload in the format the content allows
                        if layer == 0 && sw >= tw && sh >= th && source.len() >= sw * (th - 1) * bpp + tw * bpp {
                            let _ = t.upload_full(source, bpp, sw);
                            return;
                        }
                        // Mission 118: straight into the GX tiles
                        let _ = t.gx_write(|d| {
                            for y in 0..sh.min(th) {
                                for x in 0..sw.min(tw) {
                                    let o = (y * sw + x) * bpp;
                                    if let Some(px) = source.get(o..o + bpp) {
                                        let a = if bpp == 4 { px[3] } else { 255 };
                                        crate::s3dgx::tiled_put(d, tw as u32, x as u32, y as u32, [px[0], px[1], px[2], a]);
                                    }
                                }
                            }
                        });
                        return;
                    }
                    let mut d = t.data.borrow_mut();
                    let face = (layer as usize).min(t.faces as usize - 1);
                    let (tw, th) = (t.w as usize, t.h as usize);
                    let base = face * tw * th * 4;
                    for y in 0..sh.min(th) {
                        let o = base + y * tw * 4;
                        if bpp == 3 {
                            for x in 0..sw.min(tw) {
                                let s = (y * sw + x) * 3;
                                if let (Some(px), Some(dst)) = (source.get(s..s + 3), d.get_mut(o + x * 4..o + x * 4 + 4)) {
                                    dst.copy_from_slice(&[px[0], px[1], px[2], 255]);
                                }
                            }
                            continue;
                        }
                        // Mission 149 (C): a short (refused, empty) source copies nothing instead of panicking
                        let Some(s) = source.get(y * sw * 4..(y * sw + sw.min(tw)) * 4) else { break };
                        if let Some(dst) = d.get_mut(o..o + s.len()) {
                            dst.copy_from_slice(s);
                        }
                    }
                }
            }
            C::SetTextureAt { sampler, texture, cube } => {
                if let Some(slot) = self.textures.get_mut(sampler as usize) {
                    *slot = texture;
                }
                let _ = cube;
            }
            C::SetColorMask { red, green, blue, alpha } => self.color_mask = [red, green, blue, alpha],
            C::SetDepthTest { depth_mask, pass_compare_mode } => {
                self.depth_mask = depth_mask;
                self.depth_cmp = pass_compare_mode;
                static L: NoteSeen = NoteSeen::new();
                note_key(&L, pass_compare_mode as u32 | (depth_mask as u32) << 8, |i| &mut i.depth, || format!("{pass_compare_mode:?} write {depth_mask}"));
            }
            C::SetBlendFactors { source_factor, destination_factor } => {
                self.blend = (source_factor, destination_factor);
                static L: NoteSeen = NoteSeen::new();
                note_key(&L, source_factor as u32 | (destination_factor as u32) << 8, |i| &mut i.blends, || format!("{source_factor:?}/{destination_factor:?}"));
            }
            C::SetSamplerStateAt { sampler, wrap, filter } => {
                let f = match filter {
                    Context3DTextureFilter::Nearest => 0,
                    _ => 1,
                };
                static L: NoteSeen = NoteSeen::new();
                note_key(&L, wrap as u32 | (filter as u32) << 8, |i| &mut i.samplers, || format!("{wrap:?} {filter:?}"));
                if let Some(s) = self.sampler_override.get_mut(sampler as usize) {
                    *s = Some(SamplerState { wrap: wrap_bits(wrap), filter: f });
                }
            }
            C::SetScissorRectangle { rect } => {
                if rect.is_some() {
                    inv(|i| i.scissor_used = true);
                }
                self.scissor = rect.map(|r| [r.x_min.to_pixels() as i32, r.y_min.to_pixels() as i32, r.x_max.to_pixels() as i32, r.y_max.to_pixels() as i32]);
            }
            C::SetStencilActions { triangle_face, compare_mode, on_both_pass, on_depth_fail, on_depth_pass_stencil_fail } => {
                inv(|i| i.stencil_used = true);
                let s = Stencil { compare: compare_mode, pass: on_both_pass, depth_fail: on_depth_fail, fail: on_depth_pass_stencil_fail };
                match triangle_face {
                    Context3DTriangleFace::Front => self.stencil_front = s,
                    Context3DTriangleFace::Back => self.stencil_back = s,
                    Context3DTriangleFace::FrontAndBack => {
                        self.stencil_front = s;
                        self.stencil_back = s;
                    }
                    Context3DTriangleFace::None => {}
                }
            }
            C::SetStencilReferenceValue { reference_value, read_mask, write_mask } => {
                self.stencil_ref = reference_value as u8;
                self.stencil_read = read_mask as u8;
                self.stencil_write = write_mask as u8;
            }
        }
    }

    fn present(&mut self) {
        cnt(c::PRESENTS, 1);
        self.gxrtt_flush(); // Mission 126 (B)
        rtpack_tick();
        inv(|i| {
            i.max_draws_per_frame = i.max_draws_per_frame.max(i.draws_this_frame);
            i.draws_this_frame = 0;
        });
        if self.gx {
            // Mission 118: the built frame becomes the presented one (the backend draws it with GX)
            let (w, h) = self.back_size;
            if w == 0 {
                return;
            }
            let mut f = std::mem::take(&mut self.gxf);
            f.w = w;
            f.h = h;
            // Mission 130 (D1): the replaced front frame's storage becomes the next frame's when nothing else holds it
            // (the backend keeps a clone until the GPU has finished with it: then try_unwrap fails and new storage is
            // reserved as before)
            let old = self.front.gx.borrow_mut().take();
            match old.and_then(|o| Rc::try_unwrap(o).ok()) {
                Some(mut o) if M130_RECYCLE.load(Relaxed) => {
                    o.w = 0;
                    o.h = 0;
                    o.ops.clear();
                    o.verts.recycle();
                    o.keep.clear();
                    let _ = o.ops.try_reserve_exact(f.ops.len());
                    self.gxf = o;
                    M130_RECYCLED.fetch_add(1, Relaxed);
                }
                _ => {
                    let _ = self.gxf.ops.try_reserve_exact(f.ops.len());
                }
            }
            *self.front.gx.borrow_mut() = Some(Rc::new(f));
            self.front.size.set((w, h));
            self.front.frame_no.set(self.front.frame_no.get() + 1);
            self.presented = true;
            self.cleared = false;
            crate::s3dgx::cnt(crate::s3dgx::c::PRESENTS, 1);
            return;
        }
        let Some(t) = &self.back else { return };
        {
            let mut img = self.front.img.borrow_mut();
            img.clear();
            if img.try_reserve_exact(t.color.len()).is_err() {
                cnt(c::ALLOC_REFUSED, 1);
                return;
            }
            img.extend_from_slice(&t.color);
            for p in img.chunks_exact_mut(4) {
                p[3] = 255;
            }
        }
        self.front.size.set((t.w, t.h));
        self.front.frame_no.set(self.front.frame_no.get() + 1);
        self.presented = true;
        self.cleared = false;
    }
}

impl S3dContext {
    fn new_texture(&mut self, w: u32, h: u32, faces: u32, format: Context3DTextureFormat, rtt: bool) -> Result<Rc<dyn Texture>, Error> {
        cnt(c::TEXTURES, 1);
        let bytes = w as u64 * h as u64 * 4 * faces as u64;
        note(|i| &mut i.textures, format!("{w}x{h}{} {format:?}{}", if faces > 1 { " cube" } else { "" }, if rtt { " render-target" } else { "" }));
        if w == 0 || h == 0 || w > 4096 || h > 4096 || TEX_BYTES.load(Relaxed) as u64 + bytes > TEX_LIMIT.load(Relaxed) as u64 {
            cnt(c::TEX_REFUSED, 1);
            return Err(Error::TooLarge);
        }
        let n = TEX_BYTES.fetch_add(bytes as u32, Relaxed) + bytes as u32;
        TEX_PEAK.fetch_max(n, Relaxed);
        // Mission 119 (G2): a GX texture allocates its GX memory at its first upload or draw (no CPU-sized buffer)
        if M119_TEXMEM.load(Relaxed) && self.gx && faces == 1 && w <= crate::texels::MAX_TEX_DIM && h <= crate::texels::MAX_TEX_DIM {
            return Ok(Rc::new(S3dTexture { w, h, faces, data: RefCell::new(Vec::new()), gx: RefCell::new(None), gx_dirty: Cell::new(true), fmt: Cell::new(0), pending: Cell::new(true), twin: RefCell::new(None), ds: RefCell::new((Vec::new(), Vec::new())), opaque: Cell::new(false), packed: RefCell::new(None), last_use: Cell::new(rtpack_now()), retry: Cell::new(rtpack_now()) }));
        }
        let Some(data) = try_vec(bytes as usize, 0u8) else {
            TEX_BYTES.fetch_sub(bytes as u32, Relaxed);
            cnt(c::TEX_REFUSED, 1);
            return Err(Error::TooLarge);
        };
        // Mission 118: GX path: the texture lives only as GX tiles (no CPU copy)
        if self.gx && faces == 1 && w <= crate::texels::MAX_TEX_DIM && h <= crate::texels::MAX_TEX_DIM {
            drop(data);
            let Some(b) = crate::device::AlignedBuf::new(crate::texels::tiled_size(w, h)) else {
                TEX_BYTES.fetch_sub(bytes as u32, Relaxed);
                cnt(c::TEX_REFUSED, 1);
                return Err(Error::TooLarge);
            };
            return Ok(Rc::new(S3dTexture { w, h, faces, data: RefCell::new(Vec::new()), gx: RefCell::new(Some(Rc::new(b))), gx_dirty: Cell::new(true), fmt: Cell::new(0), pending: Cell::new(false), twin: RefCell::new(None), ds: RefCell::new((Vec::new(), Vec::new())), opaque: Cell::new(false), packed: RefCell::new(None), last_use: Cell::new(rtpack_now()), retry: Cell::new(rtpack_now()) }));
        }
        Ok(Rc::new(S3dTexture { w, h, faces, data: RefCell::new(data), gx: RefCell::new(None), gx_dirty: Cell::new(false), fmt: Cell::new(0), pending: Cell::new(false), twin: RefCell::new(None), ds: RefCell::new((Vec::new(), Vec::new())), opaque: Cell::new(false), packed: RefCell::new(None), last_use: Cell::new(rtpack_now()), retry: Cell::new(rtpack_now()) }))
    }

    /// Vertex shading for the vertices `list` uses (cached by index for this draw), then clip/raster/shade.
    fn draw(&mut self, list: &[u16]) {
        cnt(c::DRAWS, 1);
        let tris = (list.len() / 3) as u32;
        cnt(c::TRIS_IN, tris);
        inv(|i| {
            i.draws_this_frame += 1;
            i.max_tris_per_draw = i.max_tris_per_draw.max(tris);
        });
        if self.rtt.is_some() {
            cnt(c::RTT_DRAWS, 1);
        }
        let Some(sh) = self.shader.clone() else { return };
        let any: Rc<dyn Any> = sh;
        let Ok(sh) = any.downcast::<S3dShader>() else { return };
        let to_tex = self.rtt.is_some() as u32;
        inv(|i| match i.prog_draws.iter().position(|e| e.0 == sh.id) {
            Some(k) => {
                let e = &mut i.prog_draws[k].1;
                e[0] += 1;
                e[1] += tris;
                e[2] += to_tex;
            }
            None => {
                if i.prog_draws.len() < 64 {
                    i.prog_draws.push((sh.id, [1, tris, to_tex]));
                }
            }
        });
        #[cfg(not(target_os = "rvl-ios"))]
        {
            // Mission 118, PC diagnostics: WIIFLASH_M118_SKIP_PROG=<hash> skips a program's draws;
            // WIIFLASH_M118_FCDUMP=N prints the constants and target of the first N draws of long fragment programs.
            if std::env::var("WIIFLASH_M118_SKIP_PROG").is_ok_and(|v| v == format!("{:016x}", sh.id)) {
                return;
            }
            static FCN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let lim: u32 = std::env::var("WIIFLASH_M118_FCDUMP").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
            if (sh.fp.ins.len() > 8 || self.rtt.is_some()) && FCN.fetch_add(1, Relaxed) < lim {
                let tex: Vec<String> = self.textures.iter().map(|t| t.as_ref().map_or("-".into(), |t| format!("{}x{}", t.width(), t.height()))).collect();
                eprintln!("M118 FCDUMP prog {:016x} rtt {:?} back {:?} fc0..8 {:?} vc4 {:?} textures {:?} blend {:?} depth {:?}/{}",
                    sh.id, self.rtt.as_ref().map(|r| (r.0.w, r.0.h)), self.back.as_ref().map(|b| (b.w, b.h)), &self.fc[..8], self.vc[4], tex, self.blend, self.depth_cmp, self.depth_mask);
            }
        }
        #[cfg(not(target_os = "rvl-ios"))]
        let t0 = std::time::Instant::now();
        // attributes: (data, per, fmt, offset)
        let mut bufs = std::mem::take(&mut self.m130.bufs); // Mission 130 (D1)
        bufs.clear();
        bufs.extend(self.buffers.iter().map(|b| b.clone().and_then(|b| { let a: Rc<dyn Any> = b; a.downcast::<S3dVertexBuffer>().ok() })));
        let maxv = list.iter().copied().max().unwrap_or(0) as usize + 1;
        if self.vstamp.len() < maxv {
            let add = maxv - self.vstamp.len();
            if self.vstamp.try_reserve_exact(add).is_err() || self.vout.try_reserve_exact(maxv - self.vout.len()).is_err() {
                cnt(c::ALLOC_REFUSED, 1);
                return;
            }
            self.vstamp.resize(maxv, 0);
            self.vout.resize(maxv, VOut::default());
        }
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            self.vstamp.fill(0);
            self.stamp = 1;
        }
        // Mission 130 (D1): the bound attributes' buffers only (at most 8), in fixed arrays: no per-draw allocation
        let datas: [Option<std::cell::Ref<'_, Vec<u32>>>; 8] = std::array::from_fn(|k| {
            self.attrs[k].as_ref().and_then(|a| bufs.get(a.slot)).and_then(|b| b.as_ref()).map(|b| b.data.borrow())
        });
        let pers: [usize; 8] = std::array::from_fn(|k| {
            self.attrs[k].as_ref().and_then(|a| bufs.get(a.slot)).and_then(|b| b.as_ref()).map_or(0, |b| b.per)
        });
        // Mission 125 (D3): the bound attributes once per draw (register, buffer data, stride, offset, float count; 0 =
        // Bytes4), in register order, as the per-vertex loop used to work them out for every vertex
        let mut plan_buf: [(usize, &[u32], usize, usize, usize); 8] = [(0, &[], 0, 0, 0); 8];
        let mut plan_n = 0usize;
        for (k, (d, per)) in self
            .attrs
            .iter()
            .enumerate()
            .filter_map(|(k, a)| {
                let a = a.as_ref()?;
                let (Some(d), per) = (datas[k].as_ref(), pers[k]) else { return None };
                let n = match a.fmt {
                    Context3DVertexBufferFormat::Float1 => 1,
                    Context3DVertexBufferFormat::Float2 => 2,
                    Context3DVertexBufferFormat::Float3 => 3,
                    Context3DVertexBufferFormat::Float4 => 4,
                    Context3DVertexBufferFormat::Bytes4 => 0,
                };
                Some((k, (&d[..], (per, a.offset, n))))
            })
        {
            plan_buf[plan_n] = (k, d, per.0, per.1, per.2);
            plan_n += 1;
        }
        let plan = &plan_buf[..plan_n];
        // Mission 155 (G2): the varyings anything after this reads (all of them for the rare fragment program that writes one)
        let vary_n = if sh.fp.fx.writes_vary || !M155_VARY.load(Relaxed) { MAX_V } else { sh.vp.varyings.max(sh.fp.varyings).max(sh.fp.fx.nvary_read).min(MAX_V) };
        let mut nverts = 0u32;
        let mut fregs = if WIIFLASH_M123_S3DFAST.load(Relaxed) { self.fregs.take() } else { None };
        // Mission 129 (K4): the attribute registers once per draw: each vertex then writes the same components of the
        // same attributes (plan), the rest keep [0, 0, 0, 1], and programs never write attribute registers
        let vreset = M129_VCOPY.load(Relaxed);
        if vreset && let Some(fr) = fregs.as_deref_mut() {
            *fr.attrs8() = [[0.0, 0.0, 0.0, 1.0]; 8];
        }
        for &ix in list {
            let ix = ix as usize;
            if self.vstamp[ix] == self.stamp {
                continue;
            }
            self.vstamp[ix] = self.stamp;
            nverts += 1;
            // Mission 155 (G2): the general path's own attribute array only where it is used (it was built for every
            // vertex), and a whole attribute is range-checked once
            #[inline(always)]
            fn attributes(va: &mut [V4; 8], plan: &[(usize, &[u32], usize, usize, usize)], ix: usize) {
                for &(k, d, per, offset, n) in plan {
                    let base = ix * per + offset;
                    let va = &mut va[k & 7];
                    if n == 0 {
                        let w = d.get(base).copied().unwrap_or(0).to_le_bytes();
                        *va = [w[0] as f32 / 255.0, w[1] as f32 / 255.0, w[2] as f32 / 255.0, w[3] as f32 / 255.0];
                    } else if let Some(src) = d.get(base..base + n) {
                        for (v, s) in va.iter_mut().zip(src) {
                            *v = f32::from_bits(*s);
                        }
                    } else {
                        for (j, v) in va.iter_mut().enumerate().take(n) {
                            *v = f32::from_bits(d.get(base + j).copied().unwrap_or(0));
                        }
                    }
                }
            }
            // Mission 123 (s3dfast): the attributes go straight into the kept register file
            if let Some(fr) = fregs.as_deref_mut() {
                let va = fr.attrs8();
                if !vreset {
                    *va = [[0.0, 0.0, 0.0, 1.0]; 8];
                }
                attributes(va, plan, ix);
                run_vertex_fast(&sh.vp, fr, &self.vc, &mut self.vout[ix], vary_n);
            } else {
                let mut va = [[0.0f32, 0.0, 0.0, 1.0]; 8];
                attributes(&mut va, plan, ix);
                let mut o = VOut::default();
                run_vertex(&sh.vp, &va, &self.vc, &mut o);
                self.vout[ix] = o;
            }
        }
        let fregs_used = fregs.is_some();
        if fregs.is_some() {
            self.fregs = fregs;
        }
        drop(datas);
        bufs.clear();
        self.m130.bufs = bufs;
        cnt(c::VERTS, nverts);
        if sh.vp.fx.native.is_some() && fregs_used {
            crate::s3djit::RUNS.fetch_add(nverts, Relaxed);
        }
        #[cfg(not(target_os = "rvl-ios"))]
        m127_vprof(&sh.vp.fx, nverts);
        #[cfg(not(target_os = "rvl-ios"))]
        cnt(c::VERTEX_US, t0.elapsed().as_micros() as u32);
        #[cfg(not(target_os = "rvl-ios"))]
        let t1 = std::time::Instant::now();
        let nv = sh.vp.varyings.max(sh.fp.varyings).min(MAX_V);
        if self.gx {
            let vout = std::mem::take(&mut self.vout);
            if self.rtt.is_some() {
                // Mission 126 (B): on the GPU when it can be drawn there exactly; otherwise the session ends and the
                // CPU rasteriser draws (Mission 125)
                if !self.gxrtt_draw(list, &sh, &vout, nv) {
                    self.gxrtt_flush();
                    self.gx_draw_rtt(list, &sh, &vout, nv);
                }
            } else {
                self.gx_draw(list, &sh, &vout, nv);
            }
            self.vout = vout;
            #[cfg(not(target_os = "rvl-ios"))]
            cnt(c::RASTER_US, t1.elapsed().as_micros() as u32);
            return;
        }
        let st = RasterState {
            cull: self.culling,
            front_cw: FRONT_CW.load(Relaxed),
            color_mask: self.color_mask,
            depth_mask: self.depth_mask,
            depth_cmp: self.depth_cmp,
            blend: self.blend,
            scissor: self.scissor,
            sf: self.stencil_front,
            sb: self.stencil_back,
            sref: self.stencil_ref,
            sread: self.stencil_read,
            swrite: self.stencil_write,
            nv,
        };
        let textures: Vec<Option<Rc<S3dTexture>>> = self
            .textures
            .iter()
            .map(|t| t.clone().and_then(|t| { let a: Rc<dyn Any> = t; a.downcast::<S3dTexture>().ok() }))
            .inspect(|t| if let Some(t) = t { t.last_use.set(rtpack_now()) })
            .collect();
        // a texture that is also the render target is read from a copy (sampling the target while drawing it)
        let rtt_tex = self.rtt.as_ref().map(|r| r.0.clone());
        let tex_data: Vec<Option<(Vec<u8>, u32, u32, u32)>> = textures
            .iter()
            .map(|t| t.as_ref().map(|t| {
                let same = rtt_tex.as_ref().is_some_and(|r| Rc::ptr_eq(r, t));
                let d = if same { t.data.borrow().clone() } else { Vec::new() };
                (d, t.w, t.h, t.faces)
            }))
            .collect();
        let tex_refs: Vec<Option<std::cell::Ref<'_, Vec<u8>>>> = textures
            .iter()
            .zip(&tex_data)
            .map(|(t, c)| match (t, c) {
                (Some(t), Some((d, ..))) if d.is_empty() && !rtt_tex.as_ref().is_some_and(|r| Rc::ptr_eq(r, t)) => Some(t.data.borrow()),
                _ => None,
            })
            .collect();
        let samplers: Vec<Option<Sampler<'_>>> = (0..8)
            .map(|k| match (&tex_data[k], &tex_refs[k]) {
                (Some((own, w, h, f)), r) => {
                    let data: &[u8] = match r { Some(r) => r.as_slice(), None => own.as_slice() };
                    Some(Sampler { data, w: *w, h: *h, faces: *f, over: self.sampler_override[k], tiled: None })
                }
                _ => None,
            })
            .collect();
        let vout = &self.vout;
        let fp = &sh.fp;
        let fc = &self.fc;
        // the render target (the texture is not borrowed for sampling: copies above)
        let mut drawn = 0u32;
        if let Some((tex, face, tg)) = &mut self.rtt {
            let (w, h) = (tex.w, tex.h);
            let len = (w * h * 4) as usize;
            let o = (*face as usize) * len;
            let mut data = tex.data.borrow_mut();
            if let Some(col) = data.get_mut(o..o + len) {
                drawn = raster_list(list, vout, &st, fp, fc, &samplers, col, w, h, &mut tg.depth, &mut tg.stencil);
            }
        } else if let Some(t) = &mut self.back {
            drawn = raster_list(list, vout, &st, fp, fc, &samplers, &mut t.color, t.w, t.h, &mut t.depth, &mut t.stencil);
        }
        cnt(c::TRIS_DRAWN, drawn);
        #[cfg(not(target_os = "rvl-ios"))]
        cnt(c::RASTER_US, t1.elapsed().as_micros() as u32);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Mission 118: the GX path
// ---------------------------------------------------------------------------------------------------------------

/// What the GX path can do with a fragment program (see s3dgx.rs).
#[derive(Clone, Copy, Default)]
struct GxProg {
    /// 0 = drawable, else the s3dgx counter that says why not.
    bad: u8,
    /// (sampler, sampler field, Some(varying) when the coordinate is a plain varying's xy)
    tex: Option<(u16, Smp, Option<u16>)>,
    kil: bool,
    /// Mission 155 (G3): the program reads varyings only as its `tex` coordinate (a plain read), so with a fixed texel its
    /// output is the same at every vertex of a draw and only the coordinate differs.
    flat: bool,
    /// The coordinate's varying and swizzle (flat programs with a `tex`).
    coord: Option<(u16, [u8; 4])>,
}
fn gx_analyse(fp: &Program) -> GxProg {
    use crate::s3dgx::c as gc;
    let mut g = GxProg { flat: !fp.fx.writes_vary, ..Default::default() };
    let mut ntex = 0;
    for i in &fp.ins {
        let reads = |s: &Src| s.ty == rt::VARY || (s.indirect && s.ind_ty == rt::VARY);
        if i.op == op::TEX {
            if i.s1.ty == rt::VARY && !i.s1.indirect && (i.s1.reg as usize) < MAX_V {
                g.coord = Some((i.s1.reg, i.s1.swz));
            } else {
                g.flat = false; // a computed coordinate
            }
        } else if reads(&i.s1) || reads(&i.s2) {
            g.flat = false;
        }
        match i.op {
            op::IFE | op::INE | op::IFG | op::IFL | op::ELS | op::EIF | op::DDX | op::DDY => g.bad = gc::NO_FLOW as u8,
            op::KIL => {
                if g.kil {
                    g.bad = gc::NO_FLOW as u8;
                }
                g.kil = true;
            }
            op::TEX => {
                ntex += 1;
                let plain = (i.s1.ty == rt::VARY && !i.s1.indirect && i.s1.swz[0] == 0 && i.s1.swz[1] == 1).then_some(i.s1.reg);
                g.tex = Some((i.smp.reg, i.smp, plain));
                if i.smp.dim != 0 && g.bad == 0 {
                    g.bad = gc::NO_TEX_KIND as u8;
                }
            }
            _ => {}
        }
    }
    if fp.writes_depth {
        g.bad = gc::NO_FLOW as u8;
    }
    if ntex > 1 {
        g.bad = gc::NO_MULTI_TEX as u8;
    }
    g
}

/// Mission 130 (D1): recycle the replaced front frame's storage (switch: SD:/wiiflash/m130-recycle-off.txt) and how
/// many frames were recycled.
pub static M130_RECYCLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static M130_RECYCLED: AtomicU32 = AtomicU32::new(0);

/// Mission 130 (D1): reused per-draw buffers (see S3dContext::m130). Capacity is bounded by the largest draw seen
/// (index list) or fixed (subdivision grid, clip polygons).
#[derive(Default)]
struct M130Scratch {
    list: Vec<u16>,
    bufs: Vec<Option<Rc<S3dVertexBuffer>>>,
    subs: Vec<[CV; 3]>,
    gpts: Vec<CV>,
    gval: Vec<Option<GV>>,
    gcorner: Vec<[(u8, u8); 3]>,
    gmade: Vec<bool>,
    a: Vec<CV>,
    b: Vec<CV>,
    poly: Vec<GV>,
}

/// One evaluated vertex: back-buffer position, depth z/w, 1/w, texture coordinate, out = tex * m + a, kil = k * texA + b.
#[derive(Clone, Copy, Default)]
struct GV {
    x: f32,
    y: f32,
    z: f32,
    iw: f32,
    uv: [f32; 2],
    m: V4,
    a: V4,
    kk: f32,
    kb: f32,
    /// Mission 155 (G3): the vertex colours as bytes (they were converted again for every triangle corner), and whether
    /// one of them was out of range.
    c0: [u8; 4],
    c1: [u8; 4],
    clamped: bool,
}

/// The fragment program with every `tex` returning `texel`: (output, texture coordinate, kil operand).
fn gx_eval(fp: &Program, fc: &[V4], vary: &[V4; MAX_V], texel: V4) -> (V4, V4, f32) {
    let mut r = Regs { attr: &[], cons: fc, temp: [[0.0; 4]; MAX_T], vary: *vary, out: [0.0; 4], depth: None, fixed: Some(texel), uv: [0.0; 4], kil: None };
    exec(fp, &mut r, &[]);
    (r.out, r.uv, r.kil.unwrap_or(0.0))
}

const GX_PROBE: V4 = [0.2, 0.4, 0.6, 0.8];
#[inline]
fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-3 * (1.0 + b.abs())
}

/// Evaluates one vertex. Err = the counter of the reason it cannot be drawn.
fn gx_vertex(fp: &Program, fc: &[V4], fr: Option<&mut FastRegs>, gp: &GxProg, textured: bool, base: &mut Option<GV>, p: V4, v: &[V4; MAX_V], bw: f32, bh: f32) -> Result<GV, usize> {
    use crate::s3dgx::c as gc;
    let iw = 1.0 / p[3];
    let mut g = GV { x: (p[0] * iw * 0.5 + 0.5) * bw, y: (0.5 - p[1] * iw * 0.5) * bh, z: p[2] * iw, iw, ..Default::default() };
    // Mission 155 (G3): the colour terms are the draw's first vertex's (same program, constants and texels)
    if let Some(b) = base.as_ref() {
        (g.m, g.a, g.kk, g.kb) = (b.m, b.a, b.kk, b.kb);
        (g.c0, g.c1, g.clamped) = (b.c0, b.c1, b.clamped);
        if textured && let Some((k, z)) = gp.coord {
            let uv = z.map(|c| v[k as usize][c as usize & 3]);
            if uv.iter().any(|x| x.is_nan()) {
                return Err(gc::NO_NONLINEAR); // as `uv1 != uv0` below
            }
            g.uv = [uv[0], uv[1]];
        }
        if !(g.uv[0].is_finite() && g.uv[1].is_finite() && g.x.is_finite() && g.y.is_finite()) {
            return Err(gc::NO_NONLINEAR);
        }
        return Ok(g);
    }
    // Mission 123 (s3dfast): the kept register file, the varyings copied in once for this vertex
    let mut fr = fr;
    let mut first = true;
    let mut gx_eval = |fp: &Program, fc: &[V4], v: &[V4; MAX_V], texel: V4| match fr.as_deref_mut() {
        Some(r) => {
            let load = first;
            first = false;
            gx_eval_fast(fp, fc, r, v, texel, load)
        }
        None => gx_eval(fp, fc, v, texel),
    };
    let (o0, uv0, k0) = gx_eval(fp, fc, v, [0.0; 4]);
    g.a = o0;
    g.kb = k0;
    if textured {
        let (o1, uv1, k1) = gx_eval(fp, fc, v, [1.0; 4]);
        let (op_, _, kp) = gx_eval(fp, fc, v, GX_PROBE);
        for k in 0..4 {
            g.m[k] = o1[k] - o0[k];
            if !close(op_[k], o0[k] + g.m[k] * GX_PROBE[k]) {
                return Err(gc::NO_NONLINEAR);
            }
        }
        if uv1 != uv0 {
            return Err(gc::NO_NONLINEAR);
        }
        g.uv = [uv0[0], uv0[1]];
        if gp.kil {
            let (_, _, k3) = gx_eval(fp, fc, v, [1.0, 1.0, 1.0, 0.0]);
            g.kk = k1 - k0;
            if !close(k3, k0) || !close(kp, k0 + g.kk * 0.8) {
                return Err(gc::NO_NONLINEAR);
            }
        }
    }
    let fin = |a: &V4| a.iter().all(|x| x.is_finite());
    if !(fin(&g.m) && fin(&g.a) && g.uv[0].is_finite() && g.uv[1].is_finite() && g.kk.is_finite() && g.kb.is_finite() && g.x.is_finite() && g.y.is_finite()) {
        return Err(gc::NO_NONLINEAR);
    }
    let mut cl = false;
    if textured {
        g.c0 = g.m.map(|x| unit_u8(x, &mut cl));
        g.c1 = g.a.map(|x| unit_u8(x, &mut cl));
    } else {
        g.c0 = g.a.map(|x| unit_u8(x, &mut cl));
    }
    g.clamped = cl;
    if gp.flat && M155_FLAT.load(Relaxed) {
        *base = Some(g);
    }
    Ok(g)
}

/// Stage3D blend factors as GX factors; false = approximated (no destination alpha, or a factor GX lacks there).
fn gx_blend((s, d): (Context3DBlendFactor, Context3DBlendFactor)) -> (u8, u8, bool) {
    use crate::s3dgx::bf;
    use Context3DBlendFactor as F;
    let mut ok = true;
    let mut f = |x: F, src: bool| match x {
        F::Zero => bf::ZERO,
        F::One => bf::ONE,
        F::SourceAlpha => bf::SRCALPHA,
        F::OneMinusSourceAlpha => bf::INVSRCALPHA,
        F::DestinationColor if src => bf::CLR,
        F::OneMinusDestinationColor if src => bf::INVCLR,
        F::SourceColor if !src => bf::CLR,
        F::OneMinusSourceColor if !src => bf::INVCLR,
        F::DestinationAlpha => {
            ok = false;
            bf::ONE
        }
        F::OneMinusDestinationAlpha => {
            ok = false;
            bf::ZERO
        }
        _ => {
            ok = false;
            if src { bf::ONE } else { bf::ZERO }
        }
    };
    let (a, b) = (f(s, true), f(d, false));
    (a, b, ok)
}

fn unit_u8(v: f32, clamped: &mut bool) -> u8 {
    if !(-1.0 / 510.0..=1.0 + 1.0 / 510.0).contains(&v) {
        *clamped = true;
    }
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Mission 125 (C6): grid point (i, j) of the barycentric n x n subdivision (the arithmetic `subdivide` used).
#[inline]
fn sub_point(t: &[CV; 3], n: usize, nv: usize, i: usize, j: usize) -> CV {
    let (b1, b2) = (i as f32 / n as f32, j as f32 / n as f32);
    let b0 = 1.0 - b1 - b2;
    let mut o = t[0];
    for k in 0..4 {
        o.p[k] = t[0].p[k] * b0 + t[1].p[k] * b1 + t[2].p[k] * b2;
    }
    for v in 0..nv {
        for k in 0..4 {
            o.v[v][k] = t[0].v[v][k] * b0 + t[1].v[v][k] * b1 + t[2].v[v][k] * b2;
        }
    }
    o
}
/// Mission 125 (C6): the sub-triangles of `subdivide` as grid corners ((i, j) of each corner), in its order.
fn sub_corners(n: usize, out: &mut Vec<[(u8, u8); 3]>) {
    out.clear();
    for i in 0..n {
        for j in 0..n - i {
            out.push([(i as u8, j as u8), (i as u8 + 1, j as u8), (i as u8, j as u8 + 1)]);
            if i + j + 1 < n {
                out.push([(i as u8 + 1, j as u8), (i as u8 + 1, j as u8 + 1), (i as u8, j as u8 + 1)]);
            }
        }
    }
}
/// Mission 125 (C6): a corner that every clip plane of `gx_draw` keeps unchanged (the same comparisons as its
/// `clip_poly` passes and the final w test, so a triangle of three such corners leaves the clipper as it came in).
#[inline]
fn clip_keeps(p: &V4) -> bool {
    p[2] >= 0.0 && p[3] - p[2] >= 0.0 && p[3] - p[0] >= 0.0 && p[3] + p[0] >= 0.0 && p[3] - p[1] >= 0.0 && p[3] + p[1] >= 0.0 && p[3] > 1e-6
}
/// Mission 125 (C6): subdivided GX-path triangles through the shared grid (m125-subgrid-off.txt = Mission 124).
pub static M125_SUBGRID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Barycentric n x n subdivision of a clip-space triangle (exact for every vertex attribute: clip space is linear).
fn subdivide(t: &[CV; 3], n: usize, nv: usize, out: &mut Vec<[CV; 3]>) {
    let at = |i: usize, j: usize| sub_point(t, n, nv, i, j);
    for i in 0..n {
        for j in 0..n - i {
            out.push([at(i, j), at(i + 1, j), at(i, j + 1)]);
            if i + j + 1 < n {
                out.push([at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
    }
}

impl S3dContext {
    /// Mission 118: a draw into the presented frame (GX path).
    fn gx_draw(&mut self, list: &[u16], sh: &S3dShader, vout: &[VOut], nv: usize) {
        let _ = self.gx_build(list, sh, vout, nv, None);
    }

    /// Mission 118 / 126: the GX path's draw preparation. `rtt` None = a draw into the presented frame (added to it;
    /// the Mission 118 approximations are counted and drawn). `rtt` Some((w, h)) = Mission 126 (B, gxrtt): a draw into
    /// a w x h render target on the GPU: only a draw the RGB8 EFB represents as the CPU rasteriser would draw it is
    /// prepared (Ok(Some(parameters, sampled texture)), the vertices left in `self.gout`; Ok(None) = nothing to draw);
    /// Err = the `why` reason it stays on the CPU. Nothing of the frame is touched in that mode.
    fn gx_build(&mut self, list: &[u16], sh: &S3dShader, vout: &[VOut], nv: usize, rtt: Option<(u32, u32)>) -> Result<Option<(crate::s3dgx::P3d, Option<Rc<S3dTexture>>)>, usize> {
        use crate::s3dgx::{self as g, c as gc, P3d, V3d};
        // the frame path's counters (a GPU render-to-texture attempt that stays on the CPU is counted there instead)
        let fcnt = |k: usize| {
            if rtt.is_none() {
                g::cnt(k, 1)
            }
        };
        let gp = sh.gx;
        if gp.bad != 0 {
            fcnt(gp.bad as usize);
            return Err(why::PROGRAM);
        }
        let (bw, bh) = rtt.unwrap_or(self.back_size);
        if bw == 0 || bh == 0 {
            return Ok(None);
        }
        let mut p = P3d::default();
        // the texture (none bound: the CPU path samples transparent black, i.e. out = a)
        let mut tex: Option<Rc<S3dTexture>> = None;
        let mut subdiv = false;
        if let Some((s, smp, plain)) = gp.tex {
            let t = self.textures.get(s as usize).cloned().flatten().and_then(|t| {
                let a: Rc<dyn Any> = t;
                a.downcast::<S3dTexture>().ok()
            });
            if let Some(t) = t {
                // Mission 156: a texture nothing was ever written to is transparent black: one shared tile, no memory
                let zero = t.pending.get() && crate::rtpack::ON.load(Relaxed);
                if !zero && !(if t.pending.get() { t.ensure_rgba8() } else { t.restore() }) {
                    fcnt(gc::NO_TEX_KIND);
                    return Err(why::TEX);
                }
                let buf = t.gx.borrow().as_ref().map(|b| b.as_ptr());
                let Some(buf) = (if zero { Some(crate::rtpack::ZERO.as_ptr()) } else { buf }) else {
                    fcnt(gc::NO_TEX_KIND);
                    return Err(why::TEX);
                };
                #[cfg(not(target_os = "rvl-ios"))]
                m156_texuse(self.rtt.as_ref().filter(|_| rtt.is_some()).map(|r| &r.0), &t);
                let (wrap, filter) = match self.sampler_override.get(s as usize).copied().flatten() {
                    Some(o) => (o.wrap, o.filter),
                    None => (if smp.wrap != 0 { 3 } else { 0 }, if smp.filter != 0 { 1 } else { 0 }),
                };
                if wrap != 0 && !(t.w.is_power_of_two() && t.h.is_power_of_two()) {
                    fcnt(gc::NO_TEX_KIND);
                    return Err(why::TEX);
                }
                p.tex = buf;
                p.tex_fmt = if zero { crate::texfmt::RGBA8 } else { t.fmt.get() };
                p.tex_w = if zero { 4 } else { t.w as u16 };
                p.tex_h = if zero { 4 } else { t.h as u16 };
                if zero {
                    crate::rtpack::count(7, 1);
                }
                p.wrap_s = (wrap & 1 != 0) as u8;
                p.wrap_t = (wrap & 2 != 0) as u8;
                p.linear = filter;
                p.recipe = g::recipe::TEX;
                subdiv = plain.is_none();
                tex = Some(t);
            }
        }
        let textured = tex.is_some();
        // depth, colour mask, blending, unsupported state
        // (a GPU render-to-texture draw has no depth: its target has no depth buffer, gxrtt_draw checks)
        if rtt.is_none() && self.back_depth {
            use Context3DCompareMode as M;
            let f = match self.depth_cmp {
                M::Never => g::zf::NEVER,
                M::Less => g::zf::LESS,
                M::Equal => g::zf::EQUAL,
                M::LessEqual => g::zf::LEQUAL,
                M::Greater => g::zf::GREATER,
                M::NotEqual => g::zf::NEQUAL,
                M::GreaterEqual => g::zf::GEQUAL,
                M::Always => g::zf::ALWAYS,
            };
            if !(f == g::zf::ALWAYS && !self.depth_mask) {
                p.ztest = 1;
                p.zfunc = f;
                p.zwrite = self.depth_mask as u8;
            }
        }
        let cm = self.color_mask;
        let rgb = cm[0] || cm[1] || cm[2];
        if rgb && !(cm[0] && cm[1] && cm[2]) {
            fcnt(gc::AP_CMASK);
            if rtt.is_some() {
                return Err(why::INEXACT);
            }
        }
        p.cmask = rgb as u8;
        let (bs, bd, ok) = gx_blend(self.blend);
        // Mission 126 (B): a GPU render target stays opaque (destination alpha 1 at every texel, see the alpha check
        // below), so gx_blend's destination-alpha factors (ONE, ZERO) are exact there
        let dst_alpha_only = {
            use Context3DBlendFactor as F;
            let da = |f: F| matches!(f, F::DestinationAlpha | F::OneMinusDestinationAlpha);
            let (s0, d0) = self.blend;
            (da(s0) || da(d0)) && gx_blend((if da(s0) { F::One } else { s0 }, if da(d0) { F::Zero } else { d0 })).2
        };
        if !ok && !(rtt.is_some() && dst_alpha_only) {
            fcnt(gc::AP_BLEND);
            if rtt.is_some() {
                return Err(why::INEXACT);
            }
        }
        p.bsrc = bs;
        p.bdst = bd;
        let plain_stencil = |s: &Stencil| matches!(s.compare, Context3DCompareMode::Always) && [s.pass, s.depth_fail, s.fail].iter().all(|a| matches!(a, Context3DStencilAction::Keep));
        if !(plain_stencil(&self.stencil_front) && plain_stencil(&self.stencil_back)) {
            fcnt(gc::AP_STENCIL);
            if rtt.is_some() {
                return Err(why::INEXACT);
            }
        }
        if self.scissor.is_some() {
            fcnt(gc::AP_SCISSOR);
            if rtt.is_some() {
                return Err(why::INEXACT);
            }
        }
        if subdiv {
            fcnt(gc::SUBDIV);
            if rtt.is_some() {
                return Err(why::INEXACT);
            }
        }
        let (fbw, fbh) = (bw as f32, bh as f32);
        let fp = &sh.fp;
        // per-index evaluation cache (whole, unclipped triangles of programs with a plain coordinate)
        let mut cache = std::mem::take(&mut self.gcache);
        let mut gst = std::mem::take(&mut self.gstamp);
        let mut out = std::mem::take(&mut self.gout);
        out.clear();
        if gst.len() < vout.len() {
            let add = vout.len() - gst.len();
            if gst.try_reserve_exact(add).is_err() || cache.try_reserve_exact(vout.len().saturating_sub(cache.len())).is_err() {
                cnt(c::ALLOC_REFUSED, 1);
                self.gcache = cache;
                self.gstamp = gst;
                self.gout = out;
                return Err(why::PROGRAM);
            }
            gst.resize(vout.len(), 0);
            cache.resize(vout.len(), GV::default());
        }
        let stamp = self.stamp;
        let fast = WIIFLASH_M123_S3DFAST.load(Relaxed);
        let (cull, front_cw) = (self.culling, FRONT_CW.load(Relaxed));
        let mut kil_ref: Option<(f32, f32)> = None;
        let mut fail: Option<usize> = None;
        let mut base: Option<GV> = None; // Mission 155 (G3)
        let mut clamped = false;
        let mut subs: Vec<[CV; 3]> = std::mem::take(&mut self.m130.subs); // Mission 130 (D1)
        subs.clear();
        // Mission 125 (C6): the subdivision grid (points, their evaluation, stamps) and the sub-triangle corner list
        let subgrid = subdiv && M125_SUBGRID.load(Relaxed) && g::SUBDIV < 255;
        let clipskip = M125_CLIP.load(Relaxed);
        let triv = crate::s3djit::TRIV.load(Relaxed);
        let gn = g::SUBDIV + 1;
        let mut gpts: Vec<CV> = std::mem::take(&mut self.m130.gpts);
        let mut gval: Vec<Option<GV>> = std::mem::take(&mut self.m130.gval);
        let mut gcorner: Vec<[(u8, u8); 3]> = std::mem::take(&mut self.m130.gcorner);
        gpts.clear();
        gval.clear();
        gcorner.clear();
        if subgrid {
            sub_corners(g::SUBDIV, &mut gcorner);
            let zero = CV { p: [0.0; 4], v: [[0.0; 4]; MAX_V] };
            gpts.resize(gn * gn, zero);
            gval.resize(gn * gn, None);
        }
        let mut gmade: Vec<bool> = std::mem::take(&mut self.m130.gmade);
        gmade.clear();
        gmade.resize(if subgrid { gn * gn } else { 0 }, false);
        let mut a: Vec<CV> = std::mem::take(&mut self.m130.a);
        let mut b: Vec<CV> = std::mem::take(&mut self.m130.b);
        let mut poly: Vec<GV> = std::mem::take(&mut self.m130.poly);
        a.clear();
        b.clear();
        poly.clear();
        a.reserve(9);
        b.reserve(9);
        poly.reserve(9);
        // one triangle (screen space) into `out`
        let mut emit = |t: [&GV; 3], out: &mut Vec<V3d>, kil_ref: &mut Option<(f32, f32)>, fail: &mut Option<usize>, clamped: &mut bool| {
            let area = (t[1].x - t[0].x) * (t[2].y - t[0].y) - (t[2].x - t[0].x) * (t[1].y - t[0].y);
            if area == 0.0 || !area.is_finite() {
                return;
            }
            let ccw = area > 0.0;
            let front = if front_cw { !ccw } else { ccw };
            let culled = match cull {
                Context3DTriangleFace::None => false,
                Context3DTriangleFace::Back => !front,
                Context3DTriangleFace::Front => front,
                Context3DTriangleFace::FrontAndBack => true,
            };
            if culled {
                return;
            }
            if gp.kil {
                for v in t {
                    match *kil_ref {
                        None => *kil_ref = Some((v.kk, v.kb)),
                        Some((k, b)) if close(v.kk, k) && close(v.kb, b) => {}
                        Some(_) => *fail = Some(gc::NO_KIL_VARIES),
                    }
                }
            }
            let qmax = t.iter().map(|v| v.iw).fold(0.0f32, f32::max);
            let qs = if qmax > 0.0 { 1.0 / qmax } else { 1.0 };
            for v in t {
                let q = v.iw * qs;
                *clamped |= v.clamped;
                out.push(V3d { x: v.x, y: v.y, z: g::zv(v.z), s: v.uv[0] * q, t: v.uv[1] * q, q, c0: v.c0, c1: v.c1 });
            }
        };
        for t in list.chunks_exact(3) {
            if fail.is_some() {
                break;
            }
            let cv = |i: u16| CV { p: vout[i as usize].pos, v: vout[i as usize].v };
            // Mission 123: the inside test reads the shaded positions in place (no 3 x 176-byte corner copies per
            // triangle); the corners are copied below only for a triangle that is clipped or subdivided
            let inside = t.iter().all(|&i| {
                let p = vout[i as usize].pos;
                p[3] > 1e-6 && p[2] >= 0.0 && p[2] <= p[3] && p[0].abs() <= p[3] && p[1].abs() <= p[3]
            });
            if inside && !subdiv {
                let mut gv = [GV::default(); 3];
                for k in 0..3 {
                    let ix = t[k] as usize;
                    if gst[ix] != stamp {
                        let fr = if fast { self.fregs.as_deref_mut() } else { None };
                        match gx_vertex(fp, &self.fc, fr, &gp, textured, &mut base, vout[ix].pos, &vout[ix].v, fbw, fbh) {
                            Ok(v) => cache[ix] = v,
                            Err(e) => {
                                fail = Some(e);
                                break;
                            }
                        }
                        gst[ix] = stamp;
                    }
                    gv[k] = cache[ix];
                }
                if fail.is_none() {
                    emit([&gv[0], &gv[1], &gv[2]], &mut out, &mut kil_ref, &mut fail, &mut clamped);
                }
                continue;
            }
            // Mission 125 (C6, m125-clip-off.txt): a whole triangle goes into the clipper straight from the shaded
            // vertices (one copy, not three: corners, sub-triangle list, polygon)
            if clipskip && !subdiv {
                cnt(c::CLIP_DIRECT, 1);
                // Mission 129 (K2): wholly outside the first plane clip_all would cut: it would return nothing
                if triv && clip_rejects([&vout[t[0] as usize].pos, &vout[t[1] as usize].pos, &vout[t[2] as usize].pos]) {
                    crate::s3djit::TRIV_REJECTED.fetch_add(1, Relaxed);
                    continue;
                }
                a.clear();
                a.extend(t.iter().map(|&i| cv(i)));
                clip_all(&mut a, &mut b, nv, true);
                if a.len() < 3 {
                    continue;
                }
                poly.clear();
                for c in &a {
                    let fr = if fast { self.fregs.as_deref_mut() } else { None };
                    match gx_vertex(fp, &self.fc, fr, &gp, textured, &mut base, c.p, &c.v, fbw, fbh) {
                        Ok(v) => poly.push(v),
                        Err(e) => {
                            fail = Some(e);
                            break;
                        }
                    }
                }
                if fail.is_some() {
                    break;
                }
                for k in 1..poly.len() - 1 {
                    emit([&poly[0], &poly[k], &poly[k + 1]], &mut out, &mut kil_ref, &mut fail, &mut clamped);
                }
                continue;
            }
            let tri = [cv(t[0]), cv(t[1]), cv(t[2])];
            if subgrid {
                // Mission 125 (C6): each grid point made once; sub-triangles with all corners inside every clip plane
                // are emitted from the grid evaluations (the clipper would pass them through unchanged); the others
                // go through the clipper as before. Same triangles, same order, same values as the path below.
                gmade.iter_mut().for_each(|m| *m = false);
                gval.iter_mut().for_each(|v| *v = None);
                for cs in &gcorner {
                    for &(i, j) in cs {
                        let ix = i as usize * gn + j as usize;
                        if !gmade[ix] {
                            gpts[ix] = sub_point(&tri, g::SUBDIV, nv, i as usize, j as usize);
                            gmade[ix] = true;
                        }
                    }
                    let ixs = cs.map(|(i, j)| i as usize * gn + j as usize);
                    if ixs.iter().all(|&ix| clip_keeps(&gpts[ix].p)) {
                        cnt(c::SUB_INSIDE, 1);
                        for &ix in &ixs {
                            if gval[ix].is_none() {
                                let fr = if fast { self.fregs.as_deref_mut() } else { None };
                                match gx_vertex(fp, &self.fc, fr, &gp, textured, &mut base, gpts[ix].p, &gpts[ix].v, fbw, fbh) {
                                    Ok(v) => gval[ix] = Some(v),
                                    Err(e) => {
                                        fail = Some(e);
                                        break;
                                    }
                                }
                                cnt(c::SUB_EVALS, 1);
                            } else {
                                cnt(c::SUB_SAVED, 1);
                            }
                        }
                        if fail.is_some() {
                            break;
                        }
                        let (v0, v1, v2) = (gval[ixs[0]].unwrap(), gval[ixs[1]].unwrap(), gval[ixs[2]].unwrap());
                        emit([&v0, &v1, &v2], &mut out, &mut kil_ref, &mut fail, &mut clamped);
                        continue;
                    }
                    cnt(c::SUB_CLIPPED, 1);
                    a.clear();
                    a.extend(ixs.iter().map(|&ix| gpts[ix]));
                    clip_all(&mut a, &mut b, nv, clipskip);
                    if a.len() < 3 {
                        continue;
                    }
                    poly.clear();
                    for c in &a {
                        let fr = if fast { self.fregs.as_deref_mut() } else { None };
                        match gx_vertex(fp, &self.fc, fr, &gp, textured, &mut base, c.p, &c.v, fbw, fbh) {
                            Ok(v) => poly.push(v),
                            Err(e) => {
                                fail = Some(e);
                                break;
                            }
                        }
                    }
                    if fail.is_some() {
                        break;
                    }
                    for k in 1..poly.len() - 1 {
                        emit([&poly[0], &poly[k], &poly[k + 1]], &mut out, &mut kil_ref, &mut fail, &mut clamped);
                    }
                }
                continue;
            }
            subs.clear();
            if subdiv {
                subdivide(&tri, g::SUBDIV, nv, &mut subs);
            } else {
                subs.push(tri);
            }
            for st in &subs {
                a.clear();
                a.extend_from_slice(st);
                clip_all(&mut a, &mut b, nv, clipskip);
                if a.len() < 3 {
                    continue;
                }
                poly.clear();
                for c in &a {
                    let fr = if fast { self.fregs.as_deref_mut() } else { None };
                    match gx_vertex(fp, &self.fc, fr, &gp, textured, &mut base, c.p, &c.v, fbw, fbh) {
                        Ok(v) => poly.push(v),
                        Err(e) => {
                            fail = Some(e);
                            break;
                        }
                    }
                }
                if fail.is_some() {
                    break;
                }
                for k in 1..poly.len() - 1 {
                    emit([&poly[0], &poly[k], &poly[k + 1]], &mut out, &mut kil_ref, &mut fail, &mut clamped);
                }
            }
        }
        self.gcache = cache;
        self.gstamp = gst;
        // Mission 130 (D1): the temporaries back for the next draw
        self.m130.subs = subs;
        self.m130.gpts = gpts;
        self.m130.gval = gval;
        self.m130.gcorner = gcorner;
        self.m130.gmade = gmade;
        self.m130.a = a;
        self.m130.b = b;
        self.m130.poly = poly;
        if let Some(e) = fail {
            fcnt(e);
            self.gout = out;
            return Err(why::PROGRAM);
        }
        if clamped {
            fcnt(gc::AP_CLAMP);
            if rtt.is_some() {
                self.gout = out;
                return Err(why::INEXACT);
            }
        }
        // kil: an 8-bit alpha threshold for the whole draw (exact to the 8-bit texel alpha)
        if let Some((kk, kb)) = kil_ref {
            let keep = |a: u32| kk * (a as f32 / 255.0) + kb >= 0.0;
            if kk > 0.0 && textured {
                match (0..=255u32).find(|&a| keep(a)) {
                    None => out.clear(),
                    Some(0) => {}
                    Some(a) => {
                        p.kil = g::kil::GE;
                        p.kref = a as u8;
                    }
                }
            } else if kk < 0.0 && textured {
                match (0..=255u32).rev().find(|&a| keep(a)) {
                    None => out.clear(),
                    Some(255) => {}
                    Some(a) => {
                        p.kil = g::kil::LE;
                        p.kref = a as u8;
                    }
                }
            } else if kb < 0.0 {
                out.clear();
            }
        }
        if out.is_empty() {
            self.gout = out;
            return Ok(None);
        }
        if rtt.is_some() {
            // Mission 126 (B): exact on the GPU only with the same colours m, a at every vertex (GX interpolates them
            // linearly in screen space, the CPU perspective-correctly: equal when constant) and an opaque result:
            // fragment alpha 1 (texture opaque and m.a = 1, or a.a = 1; colour recipe: a.a = 1) and a blend that keeps
            // the target's alpha 1, unless alpha writes are masked
            let (c0, c1) = (out[0].c0, out[0].c1);
            let same = out.iter().all(|v| v.c0 == c0 && v.c1 == c1);
            let src_opaque = tex.as_ref().is_some_and(|t| t.opaque.get());
            let a1 = if textured { c1[3] == 255 || (src_opaque && c0[3] == 255) } else { c0[3] == 255 };
            use Context3DBlendFactor as B;
            let fa = |f: B| matches!(f, B::One | B::SourceAlpha | B::DestinationAlpha | B::SourceColor | B::DestinationColor) as u32;
            let keeps = !cm[3] || (a1 && fa(self.blend.0) + fa(self.blend.1) >= 1);
            self.gout = out;
            if !same {
                return Err(why::INEXACT);
            }
            if !keeps {
                return Err(why::ALPHA);
            }
            return Ok(Some((p, tex)));
        }
        let f = &mut self.gxf;
        if f.verts.len() + out.len() > g::MAX_FRAME_VERTS {
            g::cnt(gc::NO_LIMIT, 1);
            self.gout = out;
            return Ok(None);
        }
        let ops = &mut f.ops;
        if !f.verts.push(&out, |seg, first, n| ops.try_reserve(1).is_ok() && { ops.push(g::Op::Draw { p, seg, first, n }); true }) {
            g::cnt(gc::NO_LIMIT, 1);
        }
        if let Some(t) = &tex {
            if let Some(buf) = t.gx.borrow().clone() {
                let dirty = t.gx_dirty.replace(false);
                match f.keep.iter_mut().find(|e| Rc::ptr_eq(&e.0, &buf)) {
                    Some(e) => e.1 |= dirty,
                    None => f.keep.push((buf, dirty)),
                }
            }
        }
        g::cnt(gc::DRAWS, 1);
        g::cnt(gc::TRIS, out.len() as u32 / 3);
        g::cnt(gc::VERTS, out.len() as u32);
        cnt(c::TRIS_DRAWN, out.len() as u32 / 3);
        self.gout = out;
        Ok(None)
    }

    /// Mission 126 (B, gxrtt): commands that leave an open GPU render-to-texture session (or a deferred clear) open:
    /// state that only later draws read, and buffer uploads (the GPU never reads vertex or index buffers: the CPU
    /// sends each draw's vertices). Everything else ends the session first (copy into the target, GPU wait).
    fn gxrtt_keeps(c: &Context3DCommand<'_>) -> bool {
        use Context3DCommand as C;
        matches!(
            c,
            C::DrawTriangles { .. }
                | C::Clear { .. }
                | C::SetShaders { .. }
                | C::SetProgramConstants { .. }
                | C::SetVertexBufferAt { .. }
                | C::SetTextureAt { .. }
                | C::SetCulling { .. }
                | C::SetBlendFactors { .. }
                | C::SetDepthTest { .. }
                | C::SetSamplerStateAt { .. }
                | C::SetColorMask { .. }
                | C::SetScissorRectangle { .. }
                | C::SetStencilActions { .. }
                | C::SetStencilReferenceValue { .. }
                | C::UploadToIndexBuffer { .. }
                | C::UploadToVertexBuffer { .. }
        )
    }

    /// Mission 126 (B): a clear of the bound target the GPU session can take (the whole target to an opaque colour):
    /// GPU-eligible target kind and size, no depth/stencil buffer, alpha 1.
    fn gxrtt_clear_ok(&self, col: [u8; 4]) -> bool {
        let Some((tex, _, tg)) = &self.rtt else { return false };
        M126_GXRTT.load(Relaxed) && col[3] == 255 && tg.depth.is_empty() && gxrtt_kind_ok(tex)
    }

    /// Mission 126 (B): one render-to-texture draw on the GPU. false = it stays on the CPU (reason counted): the caller
    /// ends the session (`gxrtt_flush`) and uses the CPU rasteriser.
    fn gxrtt_draw(&mut self, list: &[u16], sh: &S3dShader, vout: &[VOut], nv: usize) -> bool {
        let no = |k: usize| {
            GXRTT_WHY[k].fetch_add(1, Relaxed);
            cnt(c::GXRTT_FALLBACK, 1);
            false
        };
        if !M126_GXRTT.load(Relaxed) {
            return no(why::OFF);
        }
        let Some((tex, _, tg)) = &self.rtt else { return false };
        let target = tex.clone();
        let (w, h) = (tex.w, tex.h);
        if !gxrtt_kind_ok(tex) {
            return no(why::KIND);
        }
        if !tg.depth.is_empty() {
            return no(why::DEPTH);
        }
        if self.rtt_clear.is_none() && !OPEN.with(|o| o.borrow().as_ref().is_some_and(|s| Rc::ptr_eq(&s.target, &target))) {
            return no(why::NOT_CLEARED);
        }
        let feedback = self.textures.iter().flatten().any(|t| {
            let a: Rc<dyn Any> = t.clone();
            a.downcast::<S3dTexture>().is_ok_and(|t| Rc::ptr_eq(&t, &target))
        });
        if feedback {
            return no(why::FEEDBACK);
        }
        let t0 = std::time::Instant::now();
        let (p, src) = match self.gx_build(list, sh, vout, nv, Some((w, h))) {
            Err(k) => return no(k),
            Ok(None) => {
                cnt(c::GXRTT_US, t0.elapsed().as_micros().min(u32::MAX as u128) as u32);
                return true;
            }
            Ok(Some(x)) => x,
        };
        if gxrtt_open() && !OPEN.with(|o| o.borrow().as_ref().is_some_and(|s| Rc::ptr_eq(&s.target, &target))) {
            // another target's session is still open (another context): it ends first
            gxrtt_end_open();
            if self.rtt_clear.is_none() {
                return no(why::NOT_CLEARED);
            }
        }
        if !gxrtt_open() {
            let clear = if M126_GXRTT_REDCLEAR.load(Relaxed) { [255, 0, 0, 255] } else { self.rtt_clear.unwrap_or([0, 0, 0, 255]) };
            #[cfg(target_os = "rvl-ios")]
            unsafe {
                wii_rtt::wgx_s3drtt_set_diag(M126_GXRTT_VERIFY.load(Relaxed) as i32 | (M126_GXRTT_M60CLEAR.load(Relaxed) as i32) << 1)
            };
            let mut gpu = rtt_gpu();
            if !gpu.begin(w, h, clear) {
                return no(why::REFUSED);
            }
            let vref = if M126_GXRTT_VERIFY.load(Relaxed) {
                let mut v = vec![0u8; crate::texels::tiled_size(w, h)];
                for y in 0..h {
                    for x in 0..w {
                        crate::s3dgx::tiled_put(&mut v, w, x, y, clear);
                    }
                }
                Some(v)
            } else {
                None
            };
            OPEN.with(|o| *o.borrow_mut() = Some(GxRtt { target: target.clone(), gpu, keep: Vec::new(), draws: 0, vref, clear }));
            self.rtt_clear = None;
            cnt(c::GXRTT_SESSIONS, 1);
            cnt(c::GXRTT_CLEARS, 1);
        }
        let out = std::mem::take(&mut self.gout);
        OPEN.with(|o| if let Some(s) = o.borrow_mut().as_mut() {
            if let Some(t) = &src {
                if let Some(buf) = t.gx.borrow().clone() {
                    // the CPU's latest texels reach memory before the GPU reads them; the session keeps the tiles (an
                    // upload during the session takes new tiles instead of rewriting these)
                    if t.gx_dirty.get() {
                        s.gpu.flush(&buf);
                    }
                    if !s.keep.iter().any(|k| Rc::ptr_eq(k, &buf)) {
                        s.keep.push(buf);
                    }
                }
            }
            s.gpu.draw(&p, &out);
            s.draws += 1;
        });
        cnt(c::GXRTT_DRAWS, 1);
        cnt(c::GXRTT_TRIS, (out.len() / 3) as u32);
        cnt(c::RTT_TRIS, (list.len() / 3) as u32);
        cnt(c::TRIS_DRAWN, (out.len() / 3) as u32);
        self.gout = out;
        if OPEN.with(|o| o.borrow().as_ref().is_some_and(|s| s.vref.is_some())) {
            self.gxrtt_verify_draw(list, sh, vout, nv);
        }
        cnt(c::GXRTT_US, t0.elapsed().as_micros().min(u32::MAX as u128) as u32);
        true
    }

    /// Mission 126 (B5, verify mode): the same draw by the CPU rasteriser (Mission 125 tiled path) into the session's
    /// reference copy of the target.
    fn gxrtt_verify_draw(&mut self, list: &[u16], sh: &S3dShader, vout: &[VOut], nv: usize) {
        let Some((tex, _, _)) = &self.rtt else { return };
        let (w, h) = (tex.w, tex.h);
        let st = RasterState {
            cull: self.culling,
            front_cw: FRONT_CW.load(Relaxed),
            color_mask: self.color_mask,
            depth_mask: self.depth_mask,
            depth_cmp: self.depth_cmp,
            blend: self.blend,
            scissor: self.scissor,
            sf: self.stencil_front,
            sb: self.stencil_back,
            sref: self.stencil_ref,
            sread: self.stencil_read,
            swrite: self.stencil_write,
            nv,
        };
        let textures: Vec<Option<Rc<S3dTexture>>> = self
            .textures
            .iter()
            .map(|t| t.clone().and_then(|t| { let a: Rc<dyn Any> = t; a.downcast::<S3dTexture>().ok() }))
            .inspect(|t| if let Some(t) = t { t.last_use.set(rtpack_now()) })
            .collect();
        let lin: Vec<Option<(RttSrc, u32, u32, u32)>> = textures
            .iter()
            .map(|t| {
                t.as_ref().map(|t| {
                    let src = match (t.faces == 1 && !t.pending.get(), t.gx.borrow().clone()) {
                        (true, Some(b)) => RttSrc::Tiled(b, t.fmt.get()),
                        _ if t.faces == 1 && t.pending.get() => RttSrc::Lin(Vec::new()),
                        _ => RttSrc::Lin(t.linear()),
                    };
                    (src, t.w, t.h, t.faces)
                })
            })
            .collect();
        let samplers: Vec<Option<Sampler<'_>>> = (0..8)
            .map(|k| {
                lin.get(k).and_then(|l| l.as_ref()).map(|(d, w, h, f)| {
                    let (data, tiled) = match d {
                        RttSrc::Lin(v) => (v.as_slice(), None),
                        RttSrc::Tiled(b, fm) => (b.as_slice(), Some(*fm)),
                    };
                    Sampler { data, w: *w, h: *h, faces: *f, over: self.sampler_override[k], tiled }
                })
            })
            .collect();
        let (mut depth, mut stencil) = (Vec::new(), Vec::new());
        let fc = &self.fc;
        OPEN.with(|o| {
            if let Some(v) = o.borrow_mut().as_mut().and_then(|s| s.vref.as_mut()) {
                raster_list_px(list, vout, &st, &sh.fp, fc, &samplers, v, w, h, &mut depth, &mut stencil, 0, h, true, Px::Tiled, true);
            }
        });
    }

    /// Mission 126 (B): ends the bound target's GPU session (copy into its tiles, GPU wait; verify mode compares the
    /// texels with the CPU rasteriser's), or applies a deferred clear on the CPU. Called before anything that reads or
    /// changes the target otherwise.
    fn gxrtt_flush(&mut self) {
        if gxrtt_open() {
            gxrtt_end_open();
        } else if let Some(col) = self.rtt_clear.take() {
            if let Some((tex, _, _)) = &self.rtt {
                cpu_clear_tiles(tex, col);
                cnt(c::GXRTT_CPU_CLEARS, 1);
            }
        }
    }

    /// Mission 118: a draw into a render-to-texture target on the GX path: the CPU rasteriser, on plain-RGBA copies of
    /// the target and the sampled textures (render-to-texture is rare), then written back as tiles.
    fn gx_draw_rtt(&mut self, list: &[u16], sh: &S3dShader, vout: &[VOut], nv: usize) {
        crate::s3dgx::cnt(crate::s3dgx::c::RTT_CPU, 1);
        #[cfg(not(target_os = "rvl-ios"))]
        self.m125_dump_draw(list, sh, vout);
        let st = RasterState {
            cull: self.culling,
            front_cw: FRONT_CW.load(Relaxed),
            color_mask: self.color_mask,
            depth_mask: self.depth_mask,
            depth_cmp: self.depth_cmp,
            blend: self.blend,
            scissor: self.scissor,
            sf: self.stencil_front,
            sb: self.stencil_back,
            sref: self.stencil_ref,
            sread: self.stencil_read,
            swrite: self.stencil_write,
            nv,
        };
        let textures: Vec<Option<Rc<S3dTexture>>> = self
            .textures
            .iter()
            .map(|t| t.clone().and_then(|t| { let a: Rc<dyn Any> = t; a.downcast::<S3dTexture>().ok() }))
            .inspect(|t| if let Some(t) = t { t.last_use.set(rtpack_now()) })
            .collect();
        let direct = M120_RTT_DIRECT.load(Relaxed);
        let lin: Vec<Option<(RttSrc, u32, u32, u32)>> = textures
            .iter()
            .map(|t| {
                t.as_ref().map(|t| {
                    let src = match (direct && t.faces == 1 && !t.pending.get(), t.gx.borrow().clone()) {
                        (true, Some(b)) => RttSrc::Tiled(b, t.fmt.get()),
                        // a never-uploaded texture is all zero bytes: an empty slice reads as zero too
                        _ if direct && t.faces == 1 && t.pending.get() => RttSrc::Lin(Vec::new()),
                        _ => RttSrc::Lin(t.linear()),
                    };
                    (src, t.w, t.h, t.faces)
                })
            })
            .collect();
        let Some((tex, face, tg)) = &mut self.rtt else { return };
        let (w, h) = (tex.w, tex.h);
        let len = (w * h * 4) as usize;
        let drawn;
        // Mission 120 (A9): a GX target that no sampler reads is drawn in bands of rows (one band's plain copy at a time
        // instead of the whole target's): the same pixels, depth and stencil (see raster_list_band).
        let feedback = textures.iter().flatten().any(|t| std::ptr::eq(Rc::as_ptr(t), Rc::as_ptr(tex)));
        // Mission 125 (C5): straight into the target's tiles (whole target, one pass). The tiles are made writable as
        // for the banded path (copy on write / twin when a presented frame holds them).
        if M125_TILED.load(Relaxed) && tex.is_gx() && direct && !feedback && tex.faces == 1 {
            let t0 = std::time::Instant::now();
            let samplers: Vec<Option<Sampler<'_>>> = (0..8)
                .map(|k| {
                    lin.get(k).and_then(|l| l.as_ref()).map(|(d, w, h, f)| {
                        let (data, tiled) = match d {
                            RttSrc::Lin(v) => (v.as_slice(), None),
                            RttSrc::Tiled(b, fm) => (b.as_slice(), Some(*fm)),
                        };
                        Sampler { data, w: *w, h: *h, faces: *f, over: self.sampler_override[k], tiled }
                    })
                })
                .collect();
            let (fp, fc) = (&sh.fp, &self.fc);
            let (depth, stencil) = (&mut tg.depth, &mut tg.stencil);
            let d = tex.gx_write_rtt(true, |t| {
                if t.len() < crate::texels::tiled_size(w, h) {
                    return 0;
                }
                raster_list_px(list, vout, &st, fp, fc, &samplers, t, w, h, depth, stencil, 0, h, true, Px::Tiled, true)
            });
            cnt(c::RTT_TRIS, (list.len() / 3) as u32);
            cnt(c::RTT_TILED, 1);
            cnt(c::RTT_TILED_US, t0.elapsed().as_micros().min(u32::MAX as u128) as u32);
            cnt(c::TRIS_DRAWN, d.unwrap_or(0));
            return;
        }
        if tex.is_gx() && direct && !feedback && tex.faces == 1 && tex.gx_write_rtt(true, |_| ()).is_some() {
            let rows = ((M120_RTT_BAND_BYTES / (w as usize * 4).max(1)) as u32 / 4 * 4).max(4);
            let samplers: Vec<Option<Sampler<'_>>> = (0..8)
                .map(|k| {
                    lin.get(k).and_then(|l| l.as_ref()).map(|(d, w, h, f)| {
                        let (data, tiled) = match d {
                            RttSrc::Lin(v) => (v.as_slice(), None),
                            RttSrc::Tiled(b, fm) => (b.as_slice(), Some(*fm)),
                        };
                        Sampler { data, w: *w, h: *h, faces: *f, over: self.sampler_override[k], tiled }
                    })
                })
                .collect();
            let keep_band = M122_RTTRES.load(Relaxed);
            let mut band: Vec<u8> = if keep_band { std::mem::take(&mut self.rtt_band) } else { Vec::new() };
            if keep_band {
                // Mission 122: the band's memory is reserved once (fallibly); refused = the draw is skipped (counted)
                let need = (w * rows.min(h) * 4) as usize;
                if band.capacity() < need && band.try_reserve_exact(need - band.len()).is_err() {
                    cnt(c::ALLOC_REFUSED, 1);
                    crate::s3dgx::cnt(crate::s3dgx::c::M122_REFUSED, 1);
                    self.rtt_band = band;
                    return;
                }
            }
            let mut total = 0;
            let mut y = 0;
            while y < h {
                let n = rows.min(h - y);
                let t0 = std::time::Instant::now();
                band.clear();
                band.resize((w * n * 4) as usize, 0);
                let r = [0, y, w, n];
                if let Some(b) = tex.gx.borrow().as_ref() {
                    crate::texels::untile_rgba8_region(b.as_slice(), w, r, &mut band);
                }
                let t1 = std::time::Instant::now();
                let d = raster_list_band(list, vout, &st, &sh.fp, &self.fc, &samplers, &mut band, w, h, &mut tg.depth, &mut tg.stencil, y, y + n, y == 0);
                if y == 0 {
                    total = d;
                    cnt(c::RTT_TRIS, (list.len() / 3) as u32);
                }
                let t2 = std::time::Instant::now();
                let _ = tex.gx_write(|t| crate::texels::tile_rgba8_region(&band, (w * 4) as usize, w, h, r, t));
                // Mission 124 (G2): where a render-to-texture draw's time goes
                cnt(c::RTT_UNTILE_US, (t1 - t0).as_micros() as u32);
                cnt(c::RTT_RASTER_US, (t2 - t1).as_micros() as u32);
                cnt(c::RTT_TILE_US, t2.elapsed().as_micros() as u32);
                cnt(c::RTT_BANDS, 1);
                y += n;
            }
            if keep_band {
                band.clear();
                self.rtt_band = band;
            }
            cnt(c::TRIS_DRAWN, total);
            return;
        }
        let m122 = M122_RTTRES.load(Relaxed);
        if m122 && tex.is_gx() && direct && !feedback && tex.faces == 1 {
            // Mission 122 (C3): no writable tiles (no memory for the copy): the draw is skipped (counted) instead of a
            // full-size plain copy whose write-back would be refused the same way (Mission 121 aborted here)
            return;
        }
        if tex.is_gx() {
            let col = if m122 { tex.linear_try() } else { Some(tex.linear()) };
            let Some(mut col) = col else { return };
            {
                let samplers: Vec<Option<Sampler<'_>>> = (0..8)
                    .map(|k| {
                        lin.get(k).and_then(|l| l.as_ref()).map(|(d, w, h, f)| {
                            let (data, tiled) = match d {
                                RttSrc::Lin(v) => (v.as_slice(), None),
                                RttSrc::Tiled(b, fm) => (b.as_slice(), Some(*fm)),
                            };
                            Sampler { data, w: *w, h: *h, faces: *f, over: self.sampler_override[k], tiled }
                        })
                    })
                    .collect();
                drawn = raster_list(list, vout, &st, &sh.fp, &self.fc, &samplers, &mut col, w, h, &mut tg.depth, &mut tg.stencil);
            }
            // the tile references go before the write-back (gx_write needs the only reference to the target's tiles)
            drop(lin);
            let _ = tex.gx_write_rtt(false, |d| crate::texels::tile_rgba8(&col, w, h, (w * 4) as usize, d));
        } else {
            let samplers: Vec<Option<Sampler<'_>>> = (0..8)
                .map(|k| {
                    lin.get(k).and_then(|l| l.as_ref()).map(|(d, w, h, f)| {
                        let (data, tiled) = match d {
                            RttSrc::Lin(v) => (v.as_slice(), None),
                            RttSrc::Tiled(b, fm) => (b.as_slice(), Some(*fm)),
                        };
                        Sampler { data, w: *w, h: *h, faces: *f, over: self.sampler_override[k], tiled }
                    })
                })
                .collect();
            let o = (*face as usize) * len;
            let mut data = tex.data.borrow_mut();
            drawn = match data.get_mut(o..o + len) {
                Some(col) => raster_list(list, vout, &st, &sh.fp, &self.fc, &samplers, col, w, h, &mut tg.depth, &mut tg.stencil),
                None => 0,
            };
        }
        cnt(c::TRIS_DRAWN, drawn);
    }
}

#[derive(Clone, Copy)]
struct RasterState {
    cull: Context3DTriangleFace,
    front_cw: bool,
    color_mask: [bool; 4],
    depth_mask: bool,
    depth_cmp: Context3DCompareMode,
    blend: (Context3DBlendFactor, Context3DBlendFactor),
    scissor: Option<[i32; 4]>,
    sf: Stencil,
    sb: Stencil,
    sref: u8,
    sread: u8,
    swrite: u8,
    nv: usize,
}

struct Sampler<'a> {
    data: &'a [u8],
    w: u32,
    h: u32,
    faces: u32,
    over: Option<SamplerState>,
    /// Mission 120 (A9): None = `data` is plain RGBA rows; Some(fmt) = GX tiles in crate::texfmt format `fmt` (one
    /// face), read in place with texfmt::texel (the function S3dTexture::linear copies a texture with).
    tiled: Option<u8>,
}

/// Mission 120 (A9): a render-to-texture draw on the GX path samples GX textures straight from their tiles instead of
/// a full-size plain-RGBA copy per texture per draw (same texel bytes). Switch m120-rttdirect-off.txt.
pub static M120_RTT_DIRECT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 120 (A9): bytes of one band of a banded render-to-texture draw (plain RGBA rows).
const M120_RTT_BAND_BYTES: usize = 128 * 1024;

/// Mission 120 (A9): what a render-to-texture draw samples: a plain copy (as before) or the GX tiles themselves.
enum RttSrc {
    Lin(Vec<u8>),
    Tiled(Rc<crate::device::AlignedBuf>, u8),
}

// ---------------------------------------------------------------------------------------------------------------
// Interpreter
// ---------------------------------------------------------------------------------------------------------------

struct Regs<'a> {
    attr: &'a [V4],
    cons: &'a [V4],
    temp: [V4; MAX_T],
    vary: [V4; MAX_V],
    out: V4,
    depth: Option<f32>,
    /// Mission 118 (GX evaluation): Some = every `tex` returns this texel and records its coordinate in `uv`; `kil`
    /// records its operand instead of discarding.
    fixed: Option<V4>,
    uv: V4,
    kil: Option<f32>,
}

#[inline]
fn read(r: &Regs<'_>, s: &Src) -> V4 {
    let base: V4 = match s.ty {
        rt::ATTR => r.attr.get(s.reg as usize).copied().unwrap_or_default(),
        rt::CONST => {
            let i = if s.indirect {
                let ir = read_plain(r, s.ind_ty, s.reg_ind());
                ir[s.ind_sel as usize & 3] as i32 + s.ind_off as i32
            } else {
                s.reg as i32
            };
            if i >= 0 { r.cons.get(i as usize).copied().unwrap_or_default() } else { [0.0; 4] }
        }
        rt::TEMP => r.temp.get(s.reg as usize).copied().unwrap_or_default(),
        rt::VARY => r.vary.get(s.reg as usize).copied().unwrap_or_default(),
        rt::OUT => r.out,
        _ => [0.0; 4],
    };
    [base[s.swz[0] as usize], base[s.swz[1] as usize], base[s.swz[2] as usize], base[s.swz[3] as usize]]
}
impl Src {
    /// For an indirect source, the index register number is in the low 16 bits (`reg`) and the base offset in
    /// `ind_off`: vc[va0.x + off].
    #[inline]
    fn reg_ind(&self) -> u16 {
        self.reg
    }
}
#[inline]
fn read_plain(r: &Regs<'_>, ty: u8, reg: u16) -> V4 {
    match ty {
        rt::ATTR => r.attr.get(reg as usize).copied().unwrap_or_default(),
        rt::TEMP => r.temp.get(reg as usize).copied().unwrap_or_default(),
        rt::CONST => r.cons.get(reg as usize).copied().unwrap_or_default(),
        _ => [0.0; 4],
    }
}
#[inline]
fn write(r: &mut Regs<'_>, d: &Dst, v: V4) {
    let slot: &mut V4 = match d.ty {
        rt::TEMP => match r.temp.get_mut(d.reg as usize) {
            Some(s) => s,
            None => return,
        },
        rt::VARY => match r.vary.get_mut(d.reg as usize) {
            Some(s) => s,
            None => return,
        },
        rt::OUT => &mut r.out,
        rt::DEPTH => {
            r.depth = Some(v[0]);
            return;
        }
        _ => return,
    };
    for k in 0..4 {
        if d.mask >> k & 1 != 0 {
            slot[k] = v[k];
        }
    }
}
fn dp3(a: V4, b: V4) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn dp4(a: V4, b: V4) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
}
fn map(a: V4, f: impl Fn(f32) -> f32) -> V4 {
    [f(a[0]), f(a[1]), f(a[2]), f(a[3])]
}
fn zip(a: V4, b: V4, f: impl Fn(f32, f32) -> f32) -> V4 {
    [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2]), f(a[3], b[3])]
}
/// The matrix rows of m33/m34/m44: the 2nd source names the first row register; rows are consecutive registers.
fn row(r: &Regs<'_>, s: &Src, k: u16) -> V4 {
    let mut s2 = *s;
    if s2.indirect {
        s2.ind_off = s2.ind_off.wrapping_add(k as u8);
    } else {
        s2.reg += k;
    }
    read(r, &s2)
}

/// Runs a program. Returns false if a `kil` discarded the fragment.
fn exec(p: &Program, r: &mut Regs<'_>, samplers: &[Option<Sampler<'_>>]) -> bool {
    // condition stack for ife/ine/ifg/ifl/els/eif (AGAL 2): `active` = every level is taken
    let mut cond: [bool; 16] = [true; 16];
    let mut depth = 0usize;
    let active = |cond: &[bool; 16], depth: usize| cond[..depth].iter().all(|&b| b);
    for i in &p.ins {
        match i.op {
            op::IFE | op::INE | op::IFG | op::IFL => {
                let (a, b) = (read(r, &i.s1)[0], read(r, &i.s2)[0]);
                let t = match i.op {
                    op::IFE => a == b,
                    op::INE => a != b,
                    op::IFG => a >= b,
                    _ => a < b,
                };
                if depth < 16 {
                    cond[depth] = t;
                }
                depth += 1;
                continue;
            }
            op::ELS => {
                if depth > 0 && depth <= 16 {
                    cond[depth - 1] = !cond[depth - 1];
                }
                continue;
            }
            op::EIF => {
                depth = depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        if depth > 0 && !active(&cond, depth.min(16)) {
            continue;
        }
        let a = read(r, &i.s1);
        let v: V4 = match i.op {
            op::MOV => a,
            op::ADD => zip(a, read(r, &i.s2), |x, y| x + y),
            op::SUB => zip(a, read(r, &i.s2), |x, y| x - y),
            op::MUL => zip(a, read(r, &i.s2), |x, y| x * y),
            op::DIV => zip(a, read(r, &i.s2), |x, y| x / y),
            op::RCP => map(a, |x| 1.0 / x),
            op::MIN => zip(a, read(r, &i.s2), f32::min),
            op::MAX => zip(a, read(r, &i.s2), f32::max),
            op::FRC => map(a, |x| x - x.floor()),
            op::SQT => map(a, f32::sqrt),
            op::RSQ => map(a, |x| 1.0 / x.sqrt()),
            op::POW => zip(a, read(r, &i.s2), f32::powf),
            op::LOG => map(a, f32::log2),
            op::EXP => map(a, f32::exp2),
            op::NRM => {
                let l = dp3(a, a).sqrt();
                let k = if l > 0.0 { 1.0 / l } else { 0.0 };
                [a[0] * k, a[1] * k, a[2] * k, 0.0]
            }
            op::SIN => map(a, f32::sin),
            op::COS => map(a, f32::cos),
            op::CRS => {
                let b = read(r, &i.s2);
                [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0], 0.0]
            }
            op::DP3 => [dp3(a, read(r, &i.s2)); 4],
            op::DP4 => [dp4(a, read(r, &i.s2)); 4],
            op::ABS => map(a, f32::abs),
            op::NEG => map(a, |x| -x),
            op::SAT => map(a, |x| x.clamp(0.0, 1.0)),
            op::M33 => [dp3(a, row(r, &i.s2, 0)), dp3(a, row(r, &i.s2, 1)), dp3(a, row(r, &i.s2, 2)), 0.0],
            op::M34 => [dp4(a, row(r, &i.s2, 0)), dp4(a, row(r, &i.s2, 1)), dp4(a, row(r, &i.s2, 2)), 0.0],
            op::M44 => [dp4(a, row(r, &i.s2, 0)), dp4(a, row(r, &i.s2, 1)), dp4(a, row(r, &i.s2, 2)), dp4(a, row(r, &i.s2, 3))],
            op::DDX | op::DDY => [0.0; 4],
            op::KIL => {
                if r.fixed.is_some() {
                    r.kil = Some(a[0]);
                    continue;
                }
                if a[0] < 0.0 {
                    return false;
                }
                continue;
            }
            op::TEX => match r.fixed {
                Some(t) => {
                    r.uv = a;
                    t
                }
                None => sample(samplers.get(i.smp.reg as usize).and_then(|s| s.as_ref()), &i.smp, a),
            },
            op::SGE => zip(a, read(r, &i.s2), |x, y| if x >= y { 1.0 } else { 0.0 }),
            op::SLT => zip(a, read(r, &i.s2), |x, y| if x < y { 1.0 } else { 0.0 }),
            op::SGN => map(a, |x| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 }),
            op::SEQ => zip(a, read(r, &i.s2), |x, y| if x == y { 1.0 } else { 0.0 }),
            op::SNE => zip(a, read(r, &i.s2), |x, y| if x != y { 1.0 } else { 0.0 }),
            _ => {
                cnt(c::UNSUPPORTED_OPS, 1);
                continue;
            }
        };
        write(r, &i.d, v);
    }
    true
}

// ---------------------------------------------------------------------------------------------------------------
// Mission 123 (C1, s3dfast): a pre-decoded AGAL interpreter for the per-vertex work (vertex programs, and the GX
// path's fragment evaluations at each vertex). Same operations in the same order as `exec` (bit-identical results,
// see the m123 tests); the differences are only in how registers are found and initialised:
// - every register an instruction names is decoded once (at parse) into a slot of one flat file (temporaries,
//   varyings, output, attributes, and a slot that always reads zero), so a read is one indexed load + swizzle instead
//   of a match on the register type with bounds checks;
// - the file is kept between runs (S3dContext::fregs); a run zeroes only the temporaries the program names (a temp it
//   never names cannot reach an output), the varyings and the output, instead of building a fresh 700-byte register
//   set per vertex and per fragment evaluation.
// Switch m123-s3dfast-off.txt (= Mission 122's `exec` for every run).
// ---------------------------------------------------------------------------------------------------------------

pub static WIIFLASH_M123_S3DFAST: AtomicBool = AtomicBool::new(true);
/// Mission 124 (G2): fragment programs in the CPU rasteriser on the pre-decoded interpreter (false = `exec`, M123).
pub static WIIFLASH_M124_FRAG_FAST: AtomicBool = AtomicBool::new(true);
/// Mission 124 (G2): fragments shaded by the pre-decoded interpreter (cumulative).
pub static M124_FRAG_FAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

const F_VARY: usize = MAX_T;
const F_OUT: usize = MAX_T + MAX_V;
const F_ATTR: usize = F_OUT + 1;
const F_ZERO: usize = F_ATTR + 8;
pub(crate) const F_LEN: usize = 64;
/// Mission 129: the file slot that always reads zero (for s3djit).
pub(crate) const F_ZERO_SLOT: usize = F_ZERO;
const _: () = assert!(F_ZERO < F_LEN);

/// A decoded source: k 0 = file slot `idx`, 1 = constant `idx`, 2 = constant [index register + off] where the index
/// register is file slot `iidx` (ik 0) or constant `iidx` (ik 1), component `sel`.
#[derive(Clone, Copy, Debug, Default)]
pub struct FSrc {
    pub(crate) k: u8,
    pub(crate) idx: u16,
    pub(crate) swz: [u8; 4],
    ik: u8,
    iidx: u16,
    sel: u8,
    off: u8,
}
/// A decoded destination: k 0 = no write (as `write` for an unknown type or out-of-range register), 1 = file slot,
/// 2 = depth.
#[derive(Clone, Copy, Debug, Default)]
pub struct FDst {
    pub(crate) k: u8,
    pub(crate) idx: u8,
    pub(crate) mask: u8,
}
#[derive(Clone, Copy, Debug)]
pub struct FIns {
    pub(crate) op: u8,
    pub(crate) d: FDst,
    pub(crate) s1: FSrc,
    /// Mission 124 (G2): the sampler of a `tex` (for the rasteriser's fragment runs; ignored with a fixed texel)
    smp: Smp,
    /// The second source, and for m33/m34/m44 the rows 1..3 (`row`).
    pub(crate) s2: [FSrc; 4],
    /// Mission 127 (E1): 0..3 = a mov/add/sub/mul/div with a one-lane write mask and direct sources: exec_fast
    /// computes only that lane (the same float operation on the same two values as the 4-lane form). 4 = no.
    lane: u8,
}
#[derive(Debug, Default)]
pub struct FastProg {
    ins: Vec<FIns>,
    /// Temporaries named anywhere (source, matrix row, index register, destination): 0..ntemp are zeroed per run.
    ntemp: usize,
    /// The program writes a varying (a fragment program normally does not): the varyings are copied in per run.
    writes_vary: bool,
    /// Varyings the program can read (0..nvary_read; matrix rows included): the only ones a fragment evaluation copies in.
    nvary_read: usize,
    /// Mission 125 (D3): the vertex program is `m44 op, va, vc` (+ optionally `mov v, va`) in the plain form (whole
    /// masks, xyzw swizzles, direct constants): run_vertex_fast computes it straight into the output.
    vsimple: Option<VSimple>,
    /// Mission 127 (E2): straight-line vertex program (no if/else, no kil): only the temporaries in `zero_t` (bit = temp) and
    /// the varyings in `zero_v` (bit = varying) are zeroed per run; the others are fully written before any read and,
    /// for varyings, on every run (so the output equals the zero-then-run result). None = zero all (Mission 125).
    zero: Option<(u32, u16)>,
    /// Mission 129 (K1, vjit): the program compiled to PowerPC (opt-in m129-vjit-on.txt; see s3djit.rs).
    native: Option<crate::s3djit::VCode>,
}
/// Mission 125 (D3): `pos` = file slot of the m44 source (an attribute register or the zero slot), `rows` = the four
/// constant registers, `vary` = (varying number, source slot) of the mov.
#[derive(Clone, Copy, Debug)]
struct VSimple {
    pos: u16,
    rows: [u16; 4],
    vary: Option<(u8, u16)>,
}

/// Mission 125 (D3): the plain `m44 op` (+ `mov v`) shape. The sources must be attribute registers or the zero slot
/// (never a temporary, varying or the output, which run_vertex_fast would have zeroed first), so the two instructions
/// cannot see each other's results and their order does not matter.
fn vsimple(ins: &[FIns]) -> Option<VSimple> {
    const ID: [u8; 4] = [0, 1, 2, 3];
    let plain_src = |s: &FSrc| s.k == 0 && s.swz == ID && (F_ATTR..=F_ZERO).contains(&(s.idx as usize));
    let mut pos = None;
    let mut vary = None;
    if ins.is_empty() || ins.len() > 2 {
        return None;
    }
    for i in ins {
        if i.d.k != 1 || i.d.mask != 0xf || !plain_src(&i.s1) {
            return None;
        }
        match i.op {
            op::M44 if i.d.idx as usize == F_OUT && pos.is_none() => {
                if !i.s2.iter().all(|r| r.k == 1 && r.swz == ID) {
                    return None;
                }
                pos = Some((i.s1.idx, i.s2.map(|r| r.idx)));
            }
            op::MOV if (F_VARY..F_VARY + MAX_V).contains(&(i.d.idx as usize)) && vary.is_none() => {
                vary = Some(((i.d.idx as usize - F_VARY) as u8, i.s1.idx));
            }
            _ => return None,
        }
    }
    let (pos, rows) = pos?;
    Some(VSimple { pos, rows, vary })
}

/// Mission 127 (E): PC-only per-vertex-program census (WIIFLASH_M127_VPROF): vertices shaded and draws per program
/// shape (the decoded instructions), to rank the shapes that the general vertex interpreter runs.
#[cfg(not(target_os = "rvl-ios"))]
pub static M127_VPROF: Mutex<Option<std::collections::HashMap<String, (u64, u64, bool)>>> = Mutex::new(None);
#[cfg(not(target_os = "rvl-ios"))]
fn m127_vprof(x: &FastProg, nverts: u32) {
    let mut g = M127_VPROF.lock().unwrap_or_else(|e| e.into_inner());
    let Some(m) = g.as_mut() else { return };
    let key: Vec<String> = x.ins.iter().map(|i| format!("op{} d{}:{}:{:x} s1 {}:{}:{:?} s2 {}:{}:{:?}{}", i.op, i.d.k, i.d.idx, i.d.mask,
        i.s1.k, i.s1.idx, i.s1.swz, i.s2[0].k, i.s2[0].idx, i.s2[0].swz, if i.s2[0].k == 2 || i.s1.k == 2 { " IND" } else { "" })).collect();
    let e = m.entry(key.join(" ; ")).or_insert((0, 0, x.vsimple.is_some()));
    e.0 += nverts as u64;
    e.1 += 1;
}
#[cfg(not(target_os = "rvl-ios"))]
pub fn m127_vprof_report() -> String {
    let g = M127_VPROF.lock().unwrap_or_else(|e| e.into_inner());
    let Some(m) = g.as_ref() else { return String::new() };
    let mut v: Vec<_> = m.iter().collect();
    v.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
    let tot: u64 = v.iter().map(|e| e.1 .0).sum();
    let mut s = format!("m127vprof total vertices {tot}, shapes {}
", v.len());
    for (k, (n, d, simple)) in v.iter().take(20) {
        s += &format!("m127vprof {:6.2}% verts {n} draws {d} plain {simple} | {k}
", *n as f64 * 100.0 / tot.max(1) as f64);
    }
    s
}

/// Mission 125 (D3): the plain vertex shape on/off (m125-vertex-off.txt = the general interpreter, Mission 124).
pub static M125_VERTEX: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Where `read`/`read_plain` find a non-constant register (attr_len: 8 for a vertex program run by `run_vertex`, 0 for
/// a fragment program run by `gx_eval`).
fn fslot(ty: u8, reg: u16, attr_len: usize, plain: bool) -> usize {
    match ty {
        rt::ATTR => if (reg as usize) < attr_len { F_ATTR + reg as usize } else { F_ZERO },
        rt::TEMP => if (reg as usize) < MAX_T { reg as usize } else { F_ZERO },
        // read_plain (index registers) knows only attr/temp/const
        rt::VARY if !plain => if (reg as usize) < MAX_V { F_VARY + reg as usize } else { F_ZERO },
        rt::OUT if !plain => F_OUT,
        _ => F_ZERO,
    }
}
fn fsrc(s: &Src, attr_len: usize) -> FSrc {
    let mut f = FSrc { swz: s.swz, ..Default::default() };
    if s.ty == rt::CONST {
        if s.indirect {
            f.k = 2;
            if s.ind_ty == rt::CONST {
                f.ik = 1;
                f.iidx = s.reg_ind();
            } else {
                f.iidx = fslot(s.ind_ty, s.reg_ind(), attr_len, true) as u16;
            }
            f.sel = s.ind_sel;
            f.off = s.ind_off;
        } else {
            f.k = 1;
            f.idx = s.reg;
        }
    } else {
        f.idx = fslot(s.ty, s.reg, attr_len, false) as u16;
    }
    f
}
fn fdst(d: &Dst) -> FDst {
    let (k, idx) = match d.ty {
        rt::TEMP if (d.reg as usize) < MAX_T => (1, d.reg as usize),
        rt::VARY if (d.reg as usize) < MAX_V => (1, F_VARY + d.reg as usize),
        rt::OUT => (1, F_OUT),
        rt::DEPTH => (2, 0),
        _ => (0, 0),
    };
    FDst { k, idx: idx as u8, mask: d.mask }
}
fn fast_prog(ins: &[Ins], fragment: bool) -> FastProg {
    let attr_len = if fragment { 0 } else { 8 };
    let mut p = FastProg::default();
    let mut temp = |s: &Src, n: &mut usize| {
        if s.ty == rt::TEMP {
            *n = (*n).max(s.reg as usize + 1);
        }
        if s.indirect && s.ind_ty == rt::TEMP {
            *n = (*n).max(s.reg_ind() as usize + 1);
        }
    };
    let mut n = 0usize;
    for i in ins {
        let mut s2 = [fsrc(&i.s2, attr_len); 4];
        for k in 1..4u16 {
            // `row`: consecutive registers (or index offsets) after the second source
            let mut r = i.s2;
            if r.indirect {
                r.ind_off = r.ind_off.wrapping_add(k as u8);
            } else {
                r.reg = r.reg.wrapping_add(k);
            }
            if matches!(i.op, op::M33 | op::M34 | op::M44) {
                temp(&r, &mut n);
            }
            s2[k as usize] = fsrc(&r, attr_len);
        }
        temp(&i.s1, &mut n);
        temp(&i.s2, &mut n);
        let rows = if matches!(i.op, op::M33 | op::M34 | op::M44) { 4 } else { 1 };
        for (s, k) in [(&i.s1, 1u16), (&i.s2, rows)] {
            if s.ty == rt::VARY {
                p.nvary_read = p.nvary_read.max((s.reg as usize).saturating_add(k as usize).min(MAX_V));
            }
        }
        if i.d.ty == rt::TEMP {
            n = n.max(i.d.reg as usize + 1);
        }
        if i.d.ty == rt::VARY && !matches!(i.op, op::KIL | op::IFE | op::INE | op::IFG | op::IFL | op::ELS | op::EIF) {
            p.writes_vary = true;
        }
        let (d, s1) = (fdst(&i.d), fsrc(&i.s1, attr_len));
        let lane = if M127_VLANE.load(Relaxed) && d.k == 1 && d.mask.count_ones() == 1 && s1.k != 2 && s2[0].k != 2
            && matches!(i.op, op::MOV | op::ADD | op::SUB | op::MUL | op::DIV) { d.mask.trailing_zeros() as u8 } else { 4 };
        p.ins.push(FIns { op: i.op, d, s1, s2, smp: i.smp, lane });
    }
    p.ntemp = n.min(MAX_T);
    if !fragment {
        p.vsimple = vsimple(&p.ins);
        if M127_VLANE.load(Relaxed) {
            p.zero = zero_plan(&p.ins);
        }
        // Mission 129 (vjit): only programs on the M127 zeroing plan (straight-line); same register file as exec_fast
        if crate::s3djit::ON.load(Relaxed) && p.zero.is_some() {
            p.native = crate::s3djit::compile(&p.ins, false).filter(|n| vjit_proven(&p, n, false));
            if p.native.is_none() {
                crate::s3djit::UNSUPPORTED.fetch_add(1, Relaxed);
            }
        }
    } else if crate::s3djit::ON.load(Relaxed) && !p.ins.iter().any(|i| matches!(i.op, op::IFE | op::INE | op::IFG | op::IFL | op::ELS | op::EIF)) {
        // Mission 129 (vjit): straight-line fragment programs for gx_eval_fast (the GX path's per-vertex evaluations)
        p.native = crate::s3djit::compile(&p.ins, true).filter(|n| vjit_proven(&p, n, true));
        if p.native.is_none() {
            crate::s3djit::UNSUPPORTED.fetch_add(1, Relaxed);
        }
    }
    p
}

/// Mission 155 (G1): the compiled program is used only after it gave, on THIS console, exactly the interpreter's result
/// (every register of the file, coordinate and kil operand, bit for bit; any two NaNs count as equal) on four register
/// files and constant sets of ordinary values. One difference turns the compiler off for the rest of the session.
fn vjit_proven(p: &FastProg, n: &crate::s3djit::VCode, fragment: bool) -> bool {
    use crate::s3djit as j;
    let mut seed = 0x0155_9e37u32;
    let mut val = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        match seed & 31 {
            0 => 0.0,
            1 => 1.0,
            2 => -1.0,
            _ => (seed as i32 >> 8) as f32 / if seed & 64 == 0 { 8192.0 } else { 8388608.0 },
        }
    };
    let cons_needed = p.ins.iter().flat_map(|i| std::iter::once(&i.s1).chain(&i.s2)).filter(|s| s.k == 1).map(|s| s.idx as usize + 1).max().unwrap_or(0);
    let mut cons: Vec<V4> = Vec::new();
    if cons.try_reserve_exact(j::MAX_CONST).is_err() {
        return false; // no memory for the check: the interpreter
    }
    cons.resize(j::MAX_CONST, [0.0; 4]);
    let (mut a, mut b) = (FastRegs::new(), FastRegs::new());
    for _ in 0..4 {
        for c in cons.iter_mut().take(cons_needed) {
            *c = std::array::from_fn(|_| val());
        }
        for r in a.f.iter_mut() {
            *r = std::array::from_fn(|_| val());
        }
        a.f[F_ZERO] = [0.0; 4];
        b.f = a.f;
        let texel: V4 = std::array::from_fn(|_| val());
        (a.uv, a.kil, a.depth) = ([0.0; 4], None, None);
        exec_fast(p, &mut a, &cons, fragment.then_some(texel), &[]);
        let mut aux = j::Aux::new();
        aux.texel = texel;
        n.run(&mut b.f, &cons, &mut aux);
        let same = |x: &V4, y: &V4| x.iter().zip(y).all(|(x, y)| x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()));
        let ok = a.f.iter().zip(&b.f).all(|(x, y)| same(x, y))
            && (!fragment || (same(&a.uv, &aux.uv) && same(&[a.kil.unwrap_or(0.0); 4], &[if aux.kilset != 0.0 { aux.kil } else { 0.0 }; 4])));
        if !ok {
            j::DIFFERENT.fetch_add(1, Relaxed);
            j::ON.store(false, Relaxed);
            return false;
        }
    }
    j::PROVEN.fetch_add(1, Relaxed);
    true
}

/// Mission 127 (E1/E2): rollback switch m127-s3dlane-off.txt (one-lane ops and the zeroing plan; read before any program).
pub static M127_VLANE: AtomicBool = AtomicBool::new(true);

/// Mission 127 (E2): which temporaries/varyings a straight-line vertex program needs zeroed per run (see FastProg::zero).
/// A register lane read before the program wrote it needs the zero; a varying not fully written needs it (its unwritten
/// lanes go to the output). Lanes read: for component-wise ops the source lanes the written lanes use (swizzled); for
/// every other op all four lanes of every source (and matrix row). Indirect sources: their index register, all lanes.
fn zero_plan(ins: &[FIns]) -> Option<(u32, u16)> {
    let mut written = [0u8; F_LEN];
    let (mut zt, mut zv) = (0u32, 0u16);
    let mut need = |slot: usize, lanes: u8, written: &[u8; F_LEN]| {
        if lanes & !written[slot] != 0 {
            if slot < MAX_T {
                zt |= 1 << slot;
            } else if (F_VARY..F_VARY + MAX_V).contains(&slot) {
                zv |= 1 << (slot - F_VARY);
            }
        }
    };
    for i in ins {
        // conditionals, and kil (it can end the run before later writes), make the writes run-dependent
        if matches!(i.op, op::IFE | op::INE | op::IFG | op::IFL | op::ELS | op::EIF | op::KIL) {
            return None;
        }
        let compwise = matches!(i.op, op::MOV | op::ADD | op::SUB | op::MUL | op::DIV | op::RCP | op::MIN | op::MAX | op::FRC
            | op::SQT | op::RSQ | op::POW | op::LOG | op::EXP | op::SIN | op::COS | op::ABS | op::NEG | op::SAT | op::SGE
            | op::SLT | op::SGN | op::SEQ | op::SNE);
        let rows = if matches!(i.op, op::M33 | op::M34 | op::M44) { 4 } else { 1 };
        let mut srcs: Vec<&FSrc> = vec![&i.s1];
        srcs.extend(i.s2[..rows].iter());
        for s in srcs {
            let lanes = if compwise && i.d.k == 1 {
                (0..4).filter(|l| i.d.mask >> l & 1 != 0).fold(0u8, |m, l| m | 1 << (s.swz[l] & 3))
            } else {
                0xf
            };
            match s.k {
                0 => need(s.idx as usize & (F_LEN - 1), lanes, &written),
                2 if s.ik == 0 => need(s.iidx as usize & (F_LEN - 1), 0xf, &written),
                _ => {}
            }
        }
        // only the opcodes exec_fast writes (an unsupported opcode, kil and the conditionals write nothing)
        let writes = compwise || matches!(i.op, op::NRM | op::CRS | op::DP3 | op::DP4 | op::M33 | op::M34 | op::M44 | op::DDX
            | op::DDY | op::TEX);
        if i.d.k == 1 && writes {
            written[i.d.idx as usize & (F_LEN - 1)] |= i.d.mask & 0xf;
        }
    }
    for v in 0..MAX_V {
        if written[F_VARY + v] != 0xf {
            zv |= 1 << v;
        }
    }
    Some((zt, zv))
}

/// The register file kept between runs (S3dContext::fregs).
pub struct FastRegs {
    f: [V4; F_LEN],
    depth: Option<f32>,
    uv: V4,
    kil: Option<f32>,
}
impl FastRegs {
    pub fn new() -> Box<Self> {
        Box::new(FastRegs { f: [[0.0; 4]; F_LEN], depth: None, uv: [0.0; 4], kil: None })
    }
}

#[inline(always)]
fn fread(f: &[V4; F_LEN], cons: &[V4], s: &FSrc) -> V4 {
    let b: V4 = match s.k {
        0 => f[s.idx as usize & (F_LEN - 1)],
        1 => cons.get(s.idx as usize).copied().unwrap_or_default(),
        _ => {
            let ir = if s.ik == 0 { f[s.iidx as usize & (F_LEN - 1)] } else { cons.get(s.iidx as usize).copied().unwrap_or_default() };
            let i = ir[s.sel as usize & 3] as i32 + s.off as i32;
            if i >= 0 { cons.get(i as usize).copied().unwrap_or_default() } else { [0.0; 4] }
        }
    };
    // Mission 125 (C6): the identity swizzle (xyzw, most sources) returns the register as it is (the same 4 values)
    if u32::from_le_bytes(s.swz) == 0x0302_0100 {
        return b;
    }
    [b[s.swz[0] as usize & 3], b[s.swz[1] as usize & 3], b[s.swz[2] as usize & 3], b[s.swz[3] as usize & 3]]
}

/// Mission 127 (E1): lane `l` of a direct source (k 0/1), as `fread(..)[l]` computes it.
#[inline(always)]
fn fread1(f: &[V4; F_LEN], cons: &[V4], s: &FSrc, l: usize) -> f32 {
    let c = s.swz[l] as usize & 3;
    if s.k == 0 { f[s.idx as usize & (F_LEN - 1)][c] } else { cons.get(s.idx as usize).map_or(0.0, |v| v[c]) }
}

/// `exec` on the decoded program (no samplers: a `tex` returns `fixed`, or transparent black as `sample(None)`).
fn exec_fast(p: &FastProg, r: &mut FastRegs, cons: &[V4], fixed: Option<V4>, samplers: &[Option<Sampler<'_>>]) -> bool {
    let mut cond: [bool; 16] = [true; 16];
    let mut depth = 0usize;
    let active = |cond: &[bool; 16], depth: usize| cond[..depth].iter().all(|&b| b);
    for i in &p.ins {
        match i.op {
            op::IFE | op::INE | op::IFG | op::IFL => {
                let (a, b) = (fread(&r.f, cons, &i.s1)[0], fread(&r.f, cons, &i.s2[0])[0]);
                let t = match i.op {
                    op::IFE => a == b,
                    op::INE => a != b,
                    op::IFG => a >= b,
                    _ => a < b,
                };
                if depth < 16 {
                    cond[depth] = t;
                }
                depth += 1;
                continue;
            }
            op::ELS => {
                if depth > 0 && depth <= 16 {
                    cond[depth - 1] = !cond[depth - 1];
                }
                continue;
            }
            op::EIF => {
                depth = depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        if depth > 0 && !active(&cond, depth.min(16)) {
            continue;
        }
        // Mission 127 (E1): one-lane mov/add/sub/mul/div (FIns::lane)
        if i.lane < 4 {
            let l = i.lane as usize;
            let x = fread1(&r.f, cons, &i.s1, l);
            let v = match i.op {
                op::MOV => x,
                op::ADD => x + fread1(&r.f, cons, &i.s2[0], l),
                op::SUB => x - fread1(&r.f, cons, &i.s2[0], l),
                op::MUL => x * fread1(&r.f, cons, &i.s2[0], l),
                _ => x / fread1(&r.f, cons, &i.s2[0], l),
            };
            r.f[i.d.idx as usize & (F_LEN - 1)][l] = v;
            continue;
        }
        let f = &r.f;
        let a = fread(f, cons, &i.s1);
        let b = || fread(f, cons, &i.s2[0]);
        let v: V4 = match i.op {
            op::MOV => a,
            op::ADD => zip(a, b(), |x, y| x + y),
            op::SUB => zip(a, b(), |x, y| x - y),
            op::MUL => zip(a, b(), |x, y| x * y),
            op::DIV => zip(a, b(), |x, y| x / y),
            op::RCP => map(a, |x| 1.0 / x),
            op::MIN => zip(a, b(), f32::min),
            op::MAX => zip(a, b(), f32::max),
            op::FRC => map(a, |x| x - x.floor()),
            op::SQT => map(a, f32::sqrt),
            op::RSQ => map(a, |x| 1.0 / x.sqrt()),
            op::POW => zip(a, b(), f32::powf),
            op::LOG => map(a, f32::log2),
            op::EXP => map(a, f32::exp2),
            op::NRM => {
                let l = dp3(a, a).sqrt();
                let k = if l > 0.0 { 1.0 / l } else { 0.0 };
                [a[0] * k, a[1] * k, a[2] * k, 0.0]
            }
            op::SIN => map(a, f32::sin),
            op::COS => map(a, f32::cos),
            op::CRS => {
                let b = b();
                [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0], 0.0]
            }
            op::DP3 => [dp3(a, b()); 4],
            op::DP4 => [dp4(a, b()); 4],
            op::ABS => map(a, f32::abs),
            op::NEG => map(a, |x| -x),
            op::SAT => map(a, |x| x.clamp(0.0, 1.0)),
            op::M33 => {
                let rw = |k: usize| fread(f, cons, &i.s2[k]);
                [dp3(a, rw(0)), dp3(a, rw(1)), dp3(a, rw(2)), 0.0]
            }
            op::M34 => {
                let rw = |k: usize| fread(f, cons, &i.s2[k]);
                [dp4(a, rw(0)), dp4(a, rw(1)), dp4(a, rw(2)), 0.0]
            }
            op::M44 => {
                let rw = |k: usize| fread(f, cons, &i.s2[k]);
                [dp4(a, rw(0)), dp4(a, rw(1)), dp4(a, rw(2)), dp4(a, rw(3))]
            }
            op::DDX | op::DDY => [0.0; 4],
            op::KIL => {
                if fixed.is_some() {
                    r.kil = Some(a[0]);
                    continue;
                }
                if a[0] < 0.0 {
                    return false;
                }
                continue;
            }
            op::TEX => match fixed {
                Some(t) => {
                    r.uv = a;
                    t
                }
                // Mission 124 (G2): as `exec` (no samplers = sample(None) = zero, the Mission 123 result)
                None => sample(samplers.get(i.smp.reg as usize).and_then(|s| s.as_ref()), &i.smp, a),
            },
            op::SGE => zip(a, b(), |x, y| if x >= y { 1.0 } else { 0.0 }),
            op::SLT => zip(a, b(), |x, y| if x < y { 1.0 } else { 0.0 }),
            op::SGN => map(a, |x| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 }),
            op::SEQ => zip(a, b(), |x, y| if x == y { 1.0 } else { 0.0 }),
            op::SNE => zip(a, b(), |x, y| if x != y { 1.0 } else { 0.0 }),
            _ => {
                cnt(c::UNSUPPORTED_OPS, 1);
                continue;
            }
        };
        match i.d.k {
            1 => {
                let s = &mut r.f[i.d.idx as usize & (F_LEN - 1)];
                if i.d.mask == 0xf {
                    *s = v;
                } else {
                    for k in 0..4 {
                        if i.d.mask >> k & 1 != 0 {
                            s[k] = v[k];
                        }
                    }
                }
            }
            2 => r.depth = Some(v[0]),
            _ => {}
        }
    }
    true
}

/// `run_vertex` on the kept register file. The caller has written the 8 attributes into `attrs_mut` (as `va`).
/// `nv` = how many varyings of `o` are written (Mission 155 G2: the draw's own count; a VOut is 176 bytes, and writing
/// all 10 varyings for programs with one or two cost five cache lines per vertex). The others are never read.
fn run_vertex_fast(p: &Program, r: &mut FastRegs, vc: &[V4], o: &mut VOut, nv: usize) {
    let nv = nv.min(MAX_V);
    let x = &p.fx;
    // Mission 125 (D3): the same operations as exec_fast's m44 and mov (fread of a plain source = the register; a
    // missing constant = zero), written straight to the output; the other varyings stay zero as after the general run
    if let Some(s) = x.vsimple.filter(|_| M125_VERTEX.load(Relaxed)) {
        let a = r.f[s.pos as usize & (F_LEN - 1)];
        let rw = |k: usize| vc.get(s.rows[k] as usize).copied().unwrap_or_default();
        o.pos = [dp4(a, rw(0)), dp4(a, rw(1)), dp4(a, rw(2)), dp4(a, rw(3))];
        for v in &mut o.v[..nv] {
            *v = [0.0; 4];
        }
        if let Some((k, src)) = s.vary {
            o.v[k as usize] = r.f[src as usize & (F_LEN - 1)];
        }
        cnt(c::VSIMPLE, 1);
        return;
    }
    if let Some((zt, zv)) = x.zero {
        // Mission 127 (E2): only the registers the program can read (or output) before writing them
        for (k, t) in r.f[..x.ntemp].iter_mut().enumerate() {
            if zt >> k & 1 != 0 {
                *t = [0.0; 4];
            }
        }
        for (k, t) in r.f[F_VARY..F_VARY + MAX_V].iter_mut().enumerate() {
            if zv >> k & 1 != 0 {
                *t = [0.0; 4];
            }
        }
    } else {
        for t in &mut r.f[..x.ntemp] {
            *t = [0.0; 4];
        }
        for t in &mut r.f[F_VARY..F_VARY + MAX_V] {
            *t = [0.0; 4];
        }
    }
    r.f[F_OUT] = [0.0, 0.0, 0.0, 1.0];
    r.depth = None;
    r.uv = [0.0; 4];
    r.kil = None;
    if let Some(n) = x.native.as_ref().filter(|_| vc.len() >= crate::s3djit::MAX_CONST) {
        // Mission 129 (vjit): the same operations as exec_fast on the same file (bit-identical; see s3djit.rs)
        let mut aux = crate::s3djit::Aux::new();
        n.run(&mut r.f, vc, &mut aux);
    } else {
        exec_fast(x, r, vc, None, &[]);
    }
    o.pos = r.f[F_OUT];
    if M129_VCOPY.load(Relaxed) {
        // Mission 129 (K4): the same 10 registers stored one by one (copy_from_slice became a call to newlib's
        // word-loop memcpy for these 160 bytes, once per vertex)
        for i in 0..nv {
            // SAFETY: a valid, aligned element of `o.v` (volatile only to keep LLVM from merging it into memcpy)
            unsafe { std::ptr::write_volatile(&mut o.v[i], r.f[F_VARY + i]) };
        }
    } else {
        o.v[..nv].copy_from_slice(&r.f[F_VARY..F_VARY + nv]);
    }
}
/// Mission 155 (G2, m155-vary-off.txt): only the varyings a draw reads are stored per vertex.
pub static M155_VARY: AtomicBool = AtomicBool::new(true);
/// Mission 155 (G3, m155-flat-off.txt): see GxProg::flat.
pub static M155_FLAT: AtomicBool = AtomicBool::new(true);
/// Mission 129 (K4): per-vertex copies without memcpy calls, attribute registers reset once per draw (switch
/// m129-vcopy-off.txt).
pub static M129_VCOPY: AtomicBool = AtomicBool::new(true);
impl FastRegs {
    /// The 8 attribute registers (`va` of run_vertex).
    fn attrs_mut(&mut self) -> &mut [V4] {
        &mut self.f[F_ATTR..F_ATTR + 8]
    }
    fn attrs8(&mut self) -> &mut [V4; 8] {
        (&mut self.f[F_ATTR..F_ATTR + 8]).try_into().unwrap()
    }
}

/// `gx_eval` on the kept register file. `load` = copy the varyings in (the first evaluation at a vertex, or every one
/// if the program writes a varying).
fn gx_eval_fast(fp: &Program, fc: &[V4], r: &mut FastRegs, vary: &[V4; MAX_V], texel: V4, load: bool) -> (V4, V4, f32) {
    let x = &fp.fx;
    if x.writes_vary {
        r.f[F_VARY..F_VARY + MAX_V].copy_from_slice(vary);
    } else if load {
        let n = x.nvary_read;
        r.f[F_VARY..F_VARY + n].copy_from_slice(&vary[..n]);
    }
    for t in &mut r.f[..x.ntemp] {
        *t = [0.0; 4];
    }
    r.f[F_OUT] = [0.0; 4];
    r.depth = None;
    r.uv = [0.0; 4];
    r.kil = None;
    if let Some(n) = x.native.as_ref().filter(|_| fc.len() >= crate::s3djit::MAX_CONST) {
        // Mission 129 (vjit): the same operations as exec_fast with this fixed texel (see s3djit.rs)
        let mut aux = crate::s3djit::Aux::new();
        aux.texel = texel;
        n.run(&mut r.f, fc, &mut aux);
        r.uv = aux.uv;
        if aux.kilset != 0.0 {
            r.kil = Some(aux.kil);
        }
    } else {
        exec_fast(x, r, fc, Some(texel), &[]);
    }
    (r.f[F_OUT], r.uv, r.kil.unwrap_or(0.0))
}

fn run_vertex(p: &Program, va: &[V4; 8], vc: &[V4], o: &mut VOut) {
    let mut r = Regs { attr: va, cons: vc, temp: [[0.0; 4]; MAX_T], vary: [[0.0; 4]; MAX_V], out: [0.0, 0.0, 0.0, 1.0], depth: None, fixed: None, uv: [0.0; 4], kil: None };
    exec(p, &mut r, &[]);
    o.pos = r.out;
    o.v = r.vary;
}

/// Mission 125 (C5/C6): `b as f32 / 255.0` for every byte, computed by the compiler with the same IEEE single-precision
/// division as at run time (bit-identical values; test m125_u8f_is_division), without a division per channel.
pub(crate) const U8F: [f32; 256] = {
    let mut t = [0.0f32; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = i as f32 / 255.0;
        i += 1;
    }
    t
};
#[inline(always)]
fn u8f4(p: [u8; 4]) -> V4 {
    [U8F[p[0] as usize], U8F[p[1] as usize], U8F[p[2] as usize], U8F[p[3] as usize]]
}
/// Mission 125 (C5): render-to-texture draws on the GX path are rasterised straight into the target's GX tiles (same
/// triangles, same arithmetic, same bytes as the banded untile / rasterise / re-tile of Mission 120), and clears of a
/// tiled target fill the tiles with the colour pattern. Switch m125-tiledraster-off.txt (= Mission 124).
pub static M125_TILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 125 (C5): where a pixel's colour bytes live in the target: plain RGBA rows (starting at row `y_lo`) or GX
/// RGBA8 tiles (AR pairs then GB pairs per 4 x 4 block of 64 bytes).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Px {
    Lin,
    Tiled,
}

fn texel(s: &Sampler<'_>, face: u32, x: i32, y: i32, wrap: u8) -> V4 {
    let (w, h) = (s.w as i32, s.h as i32);
    let x = if wrap & 1 != 0 { x.rem_euclid(w) } else { x.clamp(0, w - 1) };
    let y = if wrap & 2 != 0 { y.rem_euclid(h) } else { y.clamp(0, h - 1) };
    if let Some(fmt) = s.tiled {
        // Mission 120 (A9): GX tiles read in place (one face; a texture too small for its size reads as zero, as a
        // short plain copy would)
        if s.data.len() < crate::texfmt::size(fmt, s.w, s.h) {
            return [0.0; 4];
        }
        return u8f4(crate::texfmt::texel(fmt, s.data, s.w, x as u32, y as u32));
    }
    let o = ((face as usize * s.h as usize + y as usize) * s.w as usize + x as usize) * 4;
    match s.data.get(o..o + 4) {
        Some(p) => u8f4([p[0], p[1], p[2], p[3]]),
        None => [0.0; 4],
    }
}

/// Mission 125 (C6): `x.floor() as i32` without the floorf library call (the PowerPC 750 has no rounding instruction):
/// truncate, then one step down for negative non-integers. Same value for every f32 (NaN -> 0, saturating at the i32
/// range like `as`); test m125_floor_equals_libm.
#[inline(always)]
fn floor_i32(x: f32) -> i32 {
    let t = x as i32;
    if (t as f32) > x { t.saturating_sub(1) } else { t }
}
/// Mission 125 (C6): `x.floor()` (as f32) without the library call: exact below 2^23 (integers above that are their
/// own floor), the sign of a zero kept, NaN/infinities unchanged.
#[inline(always)]
fn floor_f32(x: f32) -> f32 {
    if x.abs() < 8388608.0 {
        let f = floor_i32(x) as f32;
        if f == 0.0 && x == 0.0 { x } else { f }
    } else {
        x
    }
}

fn sample(s: Option<&Sampler<'_>>, smp: &Smp, uv: V4) -> V4 {
    let Some(s) = s else { return [0.0, 0.0, 0.0, 0.0] };
    if s.w == 0 || s.h == 0 {
        return [0.0; 4];
    }
    let (wrap, filter) = match s.over {
        Some(o) => (o.wrap, o.filter),
        None => (if smp.wrap != 0 { 3 } else { 0 }, if smp.filter != 0 { 1 } else { 0 }),
    };
    let (face, u, v) = if s.faces == 6 {
        // cube: major axis of the direction
        let (x, y, z) = (uv[0], uv[1], uv[2]);
        let (ax, ay, az) = (x.abs(), y.abs(), z.abs());
        let (f, sc, tc, m) = if ax >= ay && ax >= az {
            if x > 0.0 { (0, -z, -y, ax) } else { (1, z, -y, ax) }
        } else if ay >= az {
            if y > 0.0 { (2, x, z, ay) } else { (3, x, -z, ay) }
        } else if z > 0.0 {
            (4, x, -y, az)
        } else {
            (5, -x, -y, az)
        };
        let m = if m > 0.0 { m } else { 1.0 };
        (f, (sc / m + 1.0) * 0.5, (tc / m + 1.0) * 0.5)
    } else {
        (0, uv[0], uv[1])
    };
    let (fx, fy) = (u * s.w as f32, v * s.h as f32);
    if filter == 0 {
        return texel(s, face, floor_i32(fx), floor_i32(fy), wrap);
    }
    let (gx, gy) = (fx - 0.5, fy - 0.5);
    let (x0, y0) = (floor_f32(gx), floor_f32(gy));
    let (ax, ay) = (gx - x0, gy - y0);
    let (x0, y0) = (x0 as i32, y0 as i32);
    let t00 = texel(s, face, x0, y0, wrap);
    let t10 = texel(s, face, x0 + 1, y0, wrap);
    let t01 = texel(s, face, x0, y0 + 1, wrap);
    let t11 = texel(s, face, x0 + 1, y0 + 1, wrap);
    let mut o = [0.0; 4];
    for k in 0..4 {
        let top = t00[k] + (t10[k] - t00[k]) * ax;
        let bot = t01[k] + (t11[k] - t01[k]) * ax;
        o[k] = top + (bot - top) * ay;
    }
    o
}

// ---------------------------------------------------------------------------------------------------------------
// Clipping and rasterisation
// ---------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct CV {
    p: V4,
    v: [V4; MAX_V],
}
fn lerp_cv(a: &CV, b: &CV, t: f32, nv: usize) -> CV {
    let mut o = *a;
    for k in 0..4 {
        o.p[k] = a.p[k] + (b.p[k] - a.p[k]) * t;
    }
    for j in 0..nv {
        for k in 0..4 {
            o.v[j][k] = a.v[j][k] + (b.v[j][k] - a.v[j][k]) * t;
        }
    }
    o
}
/// Mission 125 (C6): skip clip passes that would return the polygon unchanged (m125-clip-off.txt = Mission 124).
pub static M125_CLIP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// The GX path's clipper: the six clip-space planes in order, then the w > 1e-6 test; result in `a`. With `skip`
/// (Mission 125), a plane every vertex of the polygon is inside (the same `>= 0.0` comparison `clip_poly` makes) is
/// passed over: `clip_poly` would copy the polygon unchanged. The six passes alternate `a` and `b` as Mission 124 did.
fn clip_all(a: &mut Vec<CV>, b: &mut Vec<CV>, nv: usize, skip: bool) {
    let planes: [fn(&V4) -> f32; 6] = [|p| p[2], |p| p[3] - p[2], |p| p[3] - p[0], |p| p[3] + p[0], |p| p[3] - p[1], |p| p[3] + p[1]];
    for d in planes {
        if skip && a.iter().all(|c| d(&c.p) >= 0.0) {
            cnt(c::CLIP_SKIPPED, 1);
            continue;
        }
        clip_poly(a, b, d, nv);
        std::mem::swap(a, b);
    }
    a.retain(|c| c.p[3] > 1e-6);
}

/// Mission 129 (K2): true when `clip_all(.., skip = true)` of this triangle certainly returns fewer than 3 corners
/// (nothing drawn): going through clip_all's planes in its order, every plane before plane k has all three corners
/// inside (d >= 0: clip_all skips it and the polygon is still the original triangle) and plane k has all three outside
/// (d < 0: Sutherland-Hodgman keeps no corner and makes no crossing, so the polygon becomes empty). Any other case
/// (a real cut first, NaN) returns false and the caller clips as before. Same plane functions, same order.
fn clip_rejects(t: [&V4; 3]) -> bool {
    let planes: [fn(&V4) -> f32; 6] = [|p| p[2], |p| p[3] - p[2], |p| p[3] - p[0], |p| p[3] + p[0], |p| p[3] - p[1], |p| p[3] + p[1]];
    for d in planes {
        let (d0, d1, d2) = (d(t[0]), d(t[1]), d(t[2]));
        if d0 >= 0.0 && d1 >= 0.0 && d2 >= 0.0 {
            continue;
        }
        return d0 < 0.0 && d1 < 0.0 && d2 < 0.0;
    }
    false
}

/// Sutherland-Hodgman against one clip-space plane (distance d(p) >= 0 inside).
fn clip_poly(inp: &[CV], out: &mut Vec<CV>, d: impl Fn(&V4) -> f32, nv: usize) {
    out.clear();
    for i in 0..inp.len() {
        let (a, b) = (&inp[i], &inp[(i + 1) % inp.len()]);
        let (da, db) = (d(&a.p), d(&b.p));
        if da >= 0.0 {
            out.push(*a);
        }
        if (da >= 0.0) != (db >= 0.0) {
            out.push(lerp_cv(a, b, da / (da - db), nv));
        }
    }
}

const GUARD: f32 = 4.0;

#[allow(clippy::too_many_arguments)]
fn raster_list(
    list: &[u16], vout: &[VOut], st: &RasterState, fp: &Program, fc: &[V4], samplers: &[Option<Sampler<'_>>],
    color: &mut [u8], w: u32, h: u32, depth: &mut [f32], stencil: &mut [u8],
) -> u32 {
    raster_list_band(list, vout, st, fp, fc, samplers, color, w, h, depth, stencil, 0, h, true)
}

/// Mission 120 (A9): raster_list for the target rows [y_lo, y_hi) only; `color` holds just those rows (depth and
/// stencil stay whole-target). Every pixel gets the same triangles in the same order with the same exact integer edge
/// values as in one whole-target pass, so running all bands gives the same bytes. `first`: count clipped triangles
/// (diagnostics) in this band only.
#[allow(clippy::too_many_arguments)]
fn raster_list_band(
    list: &[u16], vout: &[VOut], st: &RasterState, fp: &Program, fc: &[V4], samplers: &[Option<Sampler<'_>>],
    color: &mut [u8], w: u32, h: u32, depth: &mut [f32], stencil: &mut [u8], y_lo: u32, y_hi: u32, first: bool,
) -> u32 {
    raster_list_px(list, vout, st, fp, fc, samplers, color, w, h, depth, stencil, y_lo, y_hi, first, Px::Lin, M125_TILED.load(Relaxed))
}

/// Mission 125 (C5): raster_list_band with the colour bytes in layout `px` (Px::Tiled: `color` = the whole target's
/// GX RGBA8 tiles, y_lo = 0).
#[allow(clippy::too_many_arguments)]
fn raster_list_px(
    list: &[u16], vout: &[VOut], st: &RasterState, fp: &Program, fc: &[V4], samplers: &[Option<Sampler<'_>>],
    color: &mut [u8], w: u32, h: u32, depth: &mut [f32], stencil: &mut [u8], y_lo: u32, y_hi: u32, first: bool, px: Px,
    opt: bool,
) -> u32 {
    let mut drawn = 0;
    let mut a: Vec<CV> = Vec::with_capacity(9);
    let mut b: Vec<CV> = Vec::with_capacity(9);
    for t in list.chunks_exact(3) {
        let cv = |i: u16| { let o = &vout[i as usize]; CV { p: o.pos, v: o.v } };
        a.clear();
        a.extend([cv(t[0]), cv(t[1]), cv(t[2])]);
        let all_in = a.iter().all(|c| {
            let p = c.p;
            p[3] > 1e-6 && p[2] >= 0.0 && p[2] <= p[3] && p[0].abs() <= GUARD * p[3] && p[1].abs() <= GUARD * p[3]
        });
        if !all_in {
            if first {
                cnt(c::CLIPPED, 1);
            }
            let nv = st.nv;
            clip_poly(&a, &mut b, |p| p[2], nv);
            clip_poly(&b, &mut a, |p| p[3] - p[2], nv);
            clip_poly(&a, &mut b, |p| GUARD * p[3] - p[0], nv);
            clip_poly(&b, &mut a, |p| GUARD * p[3] + p[0], nv);
            clip_poly(&a, &mut b, |p| GUARD * p[3] - p[1], nv);
            clip_poly(&b, &mut a, |p| GUARD * p[3] + p[1], nv);
            a.retain(|c| c.p[3] > 1e-6);
        }
        if a.len() < 3 {
            continue;
        }
        for k in 1..a.len() - 1 {
            if raster_tri([&a[0], &a[k], &a[k + 1]], st, fp, fc, samplers, color, w, h, depth, stencil, y_lo, y_hi, px, opt) {
                drawn += 1;
            }
        }
    }
    drawn
}

fn cmp(mode: Context3DCompareMode, a: f32, b: f32) -> bool {
    use Context3DCompareMode as M;
    match mode {
        M::Never => false,
        M::Less => a < b,
        M::Equal => a == b,
        M::LessEqual => a <= b,
        M::Greater => a > b,
        M::NotEqual => a != b,
        M::GreaterEqual => a >= b,
        M::Always => true,
    }
}
fn stencil_op(a: Context3DStencilAction, v: u8, r: u8) -> u8 {
    use Context3DStencilAction as S;
    match a {
        S::Keep => v,
        S::Zero => 0,
        S::Set => r,
        S::IncrementSaturate => v.saturating_add(1),
        S::DecrementSaturate => v.saturating_sub(1),
        S::IncrementWrap => v.wrapping_add(1),
        S::DecrementWrap => v.wrapping_sub(1),
        S::Invert => !v,
    }
}
fn factor(f: Context3DBlendFactor, s: V4, d: V4) -> V4 {
    use Context3DBlendFactor as B;
    match f {
        B::Zero => [0.0; 4],
        B::One => [1.0; 4],
        B::SourceColor => s,
        B::OneMinusSourceColor => map(s, |x| 1.0 - x),
        B::SourceAlpha => [s[3]; 4],
        B::OneMinusSourceAlpha => [1.0 - s[3]; 4],
        B::DestinationColor => d,
        B::OneMinusDestinationColor => map(d, |x| 1.0 - x),
        B::DestinationAlpha => [d[3]; 4],
        B::OneMinusDestinationAlpha => [1.0 - d[3]; 4],
    }
}

/// One clipped triangle (clip-space vertices). Returns true if it was not culled.
#[allow(clippy::too_many_arguments)]
fn raster_tri(
    t: [&CV; 3], st: &RasterState, fp: &Program, fc: &[V4], samplers: &[Option<Sampler<'_>>], color: &mut [u8], w: u32,
    h: u32, depth: &mut [f32], stencil: &mut [u8], y_lo: u32, y_hi: u32, px_layout: Px, opt: bool,
) -> bool {
    // screen space (y down), 4 sub-pixel bits; |x|, |y| <= GUARD * size after clipping, so i32 holds them
    let mut sx = [0i32; 3];
    let mut sy = [0i32; 3];
    let mut z = [0f32; 3];
    let mut iw = [0f32; 3];
    for k in 0..3 {
        let p = t[k].p;
        let r = 1.0 / p[3];
        let x = (p[0] * r * 0.5 + 0.5) * w as f32 * 16.0;
        let y = (0.5 - p[1] * r * 0.5) * h as f32 * 16.0;
        // round half away from zero without roundf (a call on the PPC)
        sx[k] = (x + if x >= 0.0 { 0.5 } else { -0.5 }) as i32;
        sy[k] = (y + if y >= 0.0 { 0.5 } else { -0.5 }) as i32;
        z[k] = p[2] * r;
        iw[k] = r;
    }
    let (sx, sy) = (sx.map(|v| v as i64), sy.map(|v| v as i64));
    let area = (sx[1] - sx[0]) * (sy[2] - sy[0]) - (sx[2] - sx[0]) * (sy[1] - sy[0]);
    if area == 0 {
        return false;
    }
    // area > 0 = counter-clockwise in clip space (y up)
    let ccw = area > 0;
    let front = if st.front_cw { !ccw } else { ccw };
    let culled = match st.cull {
        Context3DTriangleFace::None => false,
        Context3DTriangleFace::Back => !front,
        Context3DTriangleFace::Front => front,
        Context3DTriangleFace::FrontAndBack => true,
    };
    if culled {
        cnt(c::CULLED, 1);
        return false;
    }
    // order so that area > 0
    let (i0, i1, i2) = if area > 0 { (0, 1, 2) } else { (0, 2, 1) };
    let (x0, y0, x1, y1, x2, y2) = (sx[i0], sy[i0], sx[i1], sy[i1], sx[i2], sy[i2]);
    let area = area.abs();
    let st_face = if front { st.sf } else { st.sb };
    // bounding box in pixels, clipped to the target and the scissor
    let (mut bx0, mut by0) = ((x0.min(x1).min(x2) >> 4) as i32, (y0.min(y1).min(y2) >> 4) as i32);
    let (mut bx1, mut by1) = (((x0.max(x1).max(x2) + 15) >> 4) as i32, ((y0.max(y1).max(y2) + 15) >> 4) as i32);
    bx0 = bx0.max(0);
    by0 = by0.max(0);
    bx1 = bx1.min(w as i32);
    by1 = by1.min(h as i32);
    // Mission 120 (A9): only the rows of this band (whole target: 0..h)
    by0 = by0.max(y_lo as i32);
    by1 = by1.min(y_hi as i32);
    if let Some(s) = st.scissor {
        bx0 = bx0.max(s[0]);
        by0 = by0.max(s[1]);
        bx1 = bx1.min(s[2]);
        by1 = by1.min(s[3]);
    }
    if bx0 >= bx1 || by0 >= by1 {
        return true;
    }
    // Edge a->b at pixel centre (cx, cy) = 16 * px + 8: e = (bx - ax) * (cy - ay) - (by - ay) * (cx - ax). A pixel is
    // inside when every e > 0, or e == 0 on a top-left edge (each pixel of a shared edge drawn once). Per row the
    // covered pixels are one span: for each edge, e(px) = e(bx0) + (px - bx0) * step with step = -(by - ay) * 16,
    // so the span is found with one division per edge and row (exact integer arithmetic).
    struct Edge {
        e_row: i64,
        step_x: i64,
        step_y: i64,
        min: i64,
    }
    let mk = |ax: i64, ay: i64, bx: i64, by: i64| {
        let (dx, dy) = (bx - ax, by - ay);
        let tl = dy > 0 || (dy == 0 && dx < 0);
        let (cx, cy) = (bx0 as i64 * 16 + 8, by0 as i64 * 16 + 8);
        Edge { e_row: dx * (cy - ay) - dy * (cx - ax), step_x: -dy * 16, step_y: dx * 16, min: if tl { 0 } else { 1 } }
    };
    // vertex k's weight comes from the edge opposite it: b0 <- e12, b1 <- e20, b2 <- e01
    let mut edges = [mk(x1, y1, x2, y2), mk(x2, y2, x0, y0), mk(x0, y0, x1, y1)];
    // i64 -> f32 from two exact i32 halves (no __floatdisf call on the PPC; the same rounding on both)
    let f = |e: i64| ((e >> 16) as i32 as f32) * 65536.0 + ((e & 0xffff) as i32 as f32);
    let inv_area = 1.0 / f(area);
    let nv = st.nv;
    let (c0, c1, c2) = (t[i0], t[i1], t[i2]);
    let (z0, z1, z2) = (z[i0], z[i1], z[i2]);
    let (w0, w1, w2) = (iw[i0], iw[i1], iw[i2]);
    let has_depth = !depth.is_empty();
    let late_depth = fp.writes_depth;
    let nv_used = if fp.fast != 0 { nv.min(1) } else { nv };
    // Mission 124 (G2): fragment programs on the pre-decoded interpreter (render-to-texture on the GX path, and the CPU
    // path). Same state rules as `exec` with this triangle's `regs`: temporaries and varyings start at zero for the
    // triangle and carry over between its pixels; the output starts at (0, 0, 0, 1) and the depth at none per pixel.
    // A program that writes varyings keeps `exec`. Switch m124-s3d-off.txt.
    let fast_fp = WIIFLASH_M124_FRAG_FAST.load(Relaxed) && fp.fast == 0 && !fp.fx.writes_vary && nv_used <= MAX_V;
    let mut fr = if fast_fp { Some(FastRegs { f: [[0.0; 4]; F_LEN], depth: None, uv: [0.0; 4], kil: None }) } else { None };
    let mut regs = Regs { attr: &[], cons: fc, temp: [[0.0; 4]; MAX_T], vary: [[0.0; 4]; MAX_V], out: [0.0; 4], depth: None, fixed: None, uv: [0.0; 4], kil: None };
    let mut frags = 0u32;
    let (sf, df) = st.blend;
    let plain_blend = matches!(sf, Context3DBlendFactor::One) && matches!(df, Context3DBlendFactor::Zero);
    let span = (bx1 - bx0) as i64;
    let tile_bw = (w.next_multiple_of(4) / 4) as usize;
    // Mission 125 (C6, `opt`): exact shortcuts. `tex oc0, v0, fs0` from a 2D (or unbound) sampler reads only v0.xy, so
    // only those two components are interpolated. Blending (SourceAlpha or One, OneMinusSourceAlpha) of a source with
    // alpha exactly 1 gives the source (src*1 + d*0); (SourceAlpha, OneMinusSourceAlpha) with alpha exactly 0 gives the
    // destination unchanged (0 + d*1, and every destination byte converts back to itself: m125_u8f_is_division).
    let ncomp = if opt && fp.fast == 2 && !samplers.first().and_then(|s| s.as_ref()).is_some_and(|s| s.faces == 6) { 2 } else { 4 };
    let a_over = opt && matches!(df, Context3DBlendFactor::OneMinusSourceAlpha) && matches!(sf, Context3DBlendFactor::SourceAlpha | Context3DBlendFactor::One);
    let a_keep = a_over && matches!(sf, Context3DBlendFactor::SourceAlpha);
    for py in by0..by1 {
        // span [k0, k1) of pixel offsets from bx0 where all three edges pass: e_row + k * step_x >= min
        let (mut k0, mut k1) = (0i64, span);
        for e in &edges {
            let need = e.min - e.e_row; // k * step_x >= need
            if e.step_x == 0 {
                if need > 0 {
                    k1 = 0;
                }
            } else if e.step_x > 0 {
                if need > 0 {
                    // k >= ceil(need / step)
                    k0 = k0.max((need + e.step_x - 1) / e.step_x);
                }
            } else if need > 0 {
                k1 = 0;
            } else {
                // k * s <= -need with s = -step > 0: k <= floor(-need / s)
                k1 = k1.min((-need) / (-e.step_x) + 1);
            }
        }
        let (k0, k1) = (k0.min(span) as i32, k1.min(span) as i32);
        if k0 < k1 {
            let row = (py as usize) * w as usize;
            let ef = [f(edges[0].e_row), f(edges[1].e_row), f(edges[2].e_row)];
            let sfx = [f(edges[0].step_x), f(edges[1].step_x), f(edges[2].step_x)];
            for k in k0..k1 {
                let px = bx0 + k;
                let kf = k as f32;
                let (b0, b1, b2) = ((ef[0] + kf * sfx[0]) * inv_area, (ef[1] + kf * sfx[1]) * inv_area, (ef[2] + kf * sfx[2]) * inv_area);
                let pix = row + px as usize;
                let zf = b0 * z0 + b1 * z1 + b2 * z2;
                if has_depth {
                    let sv = stencil[pix];
                    let (rv, mv) = (st.sref & st.sread, sv & st.sread);
                    if !cmp(st_face.compare, rv as f32, mv as f32) {
                        let n = stencil_op(st_face.fail, sv, st.sref);
                        stencil[pix] = (sv & !st.swrite) | (n & st.swrite);
                        continue;
                    }
                    if !late_depth && !cmp(st.depth_cmp, zf, depth[pix]) {
                        let n = stencil_op(st_face.depth_fail, sv, st.sref);
                        stencil[pix] = (sv & !st.swrite) | (n & st.swrite);
                        continue;
                    }
                }
                // perspective-correct varyings
                let (q0, q1, q2) = (b0 * w0, b1 * w1, b2 * w2);
                let qs = 1.0 / (q0 + q1 + q2);
                if let Some(fr) = fr.as_mut() {
                    for j in 0..nv_used {
                        let s = &mut fr.f[F_VARY + j];
                        for c in 0..4 {
                            s[c] = (q0 * c0.v[j][c] + q1 * c1.v[j][c] + q2 * c2.v[j][c]) * qs;
                        }
                    }
                    frags += 1;
                    fr.f[F_OUT] = [0.0, 0.0, 0.0, 1.0];
                    fr.depth = None;
                    if !exec_fast(&fp.fx, fr, fc, None, samplers) {
                        cnt(c::KILLED, 1);
                        continue;
                    }
                    regs.out = fr.f[F_OUT];
                    regs.depth = fr.depth;
                    M124_FRAG_FAST.fetch_add(1, Relaxed);
                } else {
                for j in 0..nv_used {
                    for c in 0..ncomp {
                        regs.vary[j][c] = (q0 * c0.v[j][c] + q1 * c1.v[j][c] + q2 * c2.v[j][c]) * qs;
                    }
                }
                frags += 1;
                match fp.fast {
                    1 => regs.out = regs.vary[0],
                    2 => regs.out = sample(samplers.first().and_then(|s| s.as_ref()), &fp.ins[0].smp, regs.vary[0]),
                    _ => {
                        regs.out = [0.0, 0.0, 0.0, 1.0];
                        regs.depth = None;
                        if !exec(fp, &mut regs, samplers) {
                            cnt(c::KILLED, 1);
                            continue;
                        }
                    }
                }
                }
                let zw = if late_depth { regs.depth.unwrap_or(zf) } else { zf };
                if has_depth {
                    let sv = stencil[pix];
                    if late_depth && !cmp(st.depth_cmp, zw, depth[pix]) {
                        let n = stencil_op(st_face.depth_fail, sv, st.sref);
                        stencil[pix] = (sv & !st.swrite) | (n & st.swrite);
                        continue;
                    }
                    let n = stencil_op(st_face.pass, sv, st.sref);
                    stencil[pix] = (sv & !st.swrite) | (n & st.swrite);
                    if st.depth_mask {
                        depth[pix] = zw;
                    }
                }
                let src = map(regs.out, |x| x.clamp(0.0, 1.0));
                // Mission 125 (C5): the byte of each channel (R, G, B, A) in the target's layout
                let ix: [usize; 4] = if px_layout == Px::Tiled {
                    let (ux, uy) = (px as usize, py as usize);
                    let block = ((uy / 4) * tile_bw + ux / 4) * 64;
                    let i = ((uy % 4) * 4 + ux % 4) * 2;
                    [block + i + 1, block + 32 + i, block + 32 + i + 1, block + i]
                } else {
                    let o = (pix - y_lo as usize * w as usize) * 4;
                    [o, o + 1, o + 2, o + 3]
                };
                let out = if plain_blend || (a_over && src[3] == 1.0) {
                    src
                } else if a_keep && src[3] == 0.0 {
                    continue;
                } else {
                    let d = u8f4([color[ix[0]], color[ix[1]], color[ix[2]], color[ix[3]]]);
                    let (fs, fd) = (factor(sf, src, d), factor(df, src, d));
                    [0, 1, 2, 3].map(|c| (src[c] * fs[c] + d[c] * fd[c]).clamp(0.0, 1.0))
                };
                for c in 0..4 {
                    if st.color_mask[c] {
                        color[ix[c]] = (out[c] * 255.0 + 0.5) as u8;
                    }
                }
            }
        }
        for e in &mut edges {
            e.e_row += e.step_y;
        }
    }
    cnt(c::FRAGS, frags);
    true
}

// ---------------------------------------------------------------------------------------------------------------
// PC dumps and the report
// ---------------------------------------------------------------------------------------------------------------

/// Mission 125 (C1, PC only): WIIFLASH_M125_RTTDUMP=N prints the first N render-to-texture events (bind, clear, draw)
/// with the full draw state: program, vertices, samplers, source/target texture formats and alpha statistics.
#[cfg(not(target_os = "rvl-ios"))]
fn m125_dump_on() -> bool {
    static LEFT: AtomicU32 = AtomicU32::new(u32::MAX);
    if LEFT.load(Relaxed) == u32::MAX {
        let n: u32 = std::env::var("WIIFLASH_M125_RTTDUMP").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        LEFT.store(n, Relaxed);
    }
    LEFT.fetch_update(Relaxed, Relaxed, |v| if v > 0 && v != u32::MAX { Some(v - 1) } else { None }).is_ok()
}
/// Mission 156 (PC only): WIIFLASH_M156_TEXUSE=<first>-<last present>:<folder> lists each sampled texture and the target it
/// is drawn to (0 = the frame), and saves every sampled texture's texels once per 100 presents.
#[cfg(not(target_os = "rvl-ios"))]
fn m156_texuse(target: Option<&Rc<S3dTexture>>, t: &Rc<S3dTexture>) {
    static W: std::sync::OnceLock<Option<(u32, u32, String)>> = std::sync::OnceLock::new();
    let Some((a, b, dir)) = W.get_or_init(|| {
        let v = std::env::var("WIIFLASH_M156_TEXUSE").ok()?;
        let (r, d) = v.split_once(':')?;
        let (a, b) = r.split_once('-')?;
        Some((a.parse().ok()?, b.parse().ok()?, d.to_string()))
    }) else { return };
    let n = crate::s3dgx::C[crate::s3dgx::c::PRESENTS].load(Relaxed);
    if !(*a..=*b).contains(&n) {
        return;
    }
    let p = Rc::as_ptr(t);
    println!("texuse {n} to {:p} from {p:p} {}x{} fmt {} opaque {}", target.map(|t| Rc::as_ptr(t)).unwrap_or(std::ptr::null()), t.w, t.h, t.fmt.get(), t.opaque.get());
    let f = format!("{dir}/{p:p}-{}-{}x{}.rgba", n / 100 * 100, t.w, t.h);
    if !std::path::Path::new(&f).exists() {
        let _ = std::fs::write(f, t.linear());
    }
}
#[cfg(not(target_os = "rvl-ios"))]
fn m125_tex_stats(t: &S3dTexture) -> String {
    let f = t.fmt.get();
    let mut s = format!("{:p} {}x{}x{} gx {} pending {} fmt {}", t as *const _, t.w, t.h, t.faces, t.is_gx(), t.pending.get(), crate::texfmt::NAMES.get(f as usize).copied().unwrap_or("?"));
    if t.pending.get() {
        return s;
    }
    let lin = t.linear();
    let (mut amin, mut amax, mut a0, mut a255, mut premul_bad) = (255u8, 0u8, 0u32, 0u32, 0u32);
    let mut h: u64 = 0xcbf29ce484222325;
    for p in lin.chunks_exact(4) {
        amin = amin.min(p[3]);
        amax = amax.max(p[3]);
        a0 += (p[3] == 0) as u32;
        a255 += (p[3] == 255) as u32;
        premul_bad += (p[0] > p[3] || p[1] > p[3] || p[2] > p[3]) as u32;
        for b in p {
            h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
        }
    }
    s += &format!(" alpha min {amin} max {amax} zero {a0} full {a255} of {} | rgb>a {premul_bad} | hash {h:016x}", lin.len() / 4);
    s
}
#[cfg(not(target_os = "rvl-ios"))]
impl S3dContext {
    fn m125_dump_event(&self, what: &str) {
        if !m125_dump_on() {
            return;
        }
        let t = self.rtt.as_ref().map(|r| m125_tex_stats(&r.0)).unwrap_or_else(|| "back buffer".into());
        eprintln!("M125 RTTEV {what} target [{t}]");
    }
    fn m125_dump_draw(&self, list: &[u16], sh: &S3dShader, vout: &[VOut]) {
        if !m125_dump_on() {
            return;
        }
        let mut s = format!("M125 RTTEV draw prog {:016x} tris {} blend {:?} depth {:?}/{} cull {:?} mask {:?} scissor {:?} stencil cmp {:?} pass {:?} ref {} rw {}/{}\n",
            sh.id, list.len() / 3, self.blend, self.depth_cmp, self.depth_mask, self.culling, self.color_mask, self.scissor,
            self.stencil_front.compare, self.stencil_front.pass, self.stencil_ref, self.stencil_read, self.stencil_write);
        if let Some((t, face, tg)) = &self.rtt {
            s += &format!("  target face {face} ds {} [{}]\n", !tg.depth.is_empty(), m125_tex_stats(t));
        }
        for (k, t) in self.textures.iter().enumerate() {
            let Some(t) = t.clone() else { continue };
            let a: Rc<dyn Any> = t;
            if let Ok(t) = a.downcast::<S3dTexture>() {
                let ov = self.sampler_override[k].map(|o| (o.wrap, o.filter));
                s += &format!("  sampler {k} override(wrap,filter) {ov:?} [{}]\n", m125_tex_stats(&t));
            }
        }
        s += &format!("  vertex program fast {}:\n{}", sh.vp.fast, disassemble(&sh.vp));
        s += &format!("  fragment program fast {}:\n{}", sh.fp.fast, disassemble(&sh.fp));
        let mut seen: Vec<u16> = Vec::new();
        for &i in list {
            if seen.contains(&i) || seen.len() >= 12 {
                continue;
            }
            seen.push(i);
            if let Some(v) = vout.get(i as usize) {
                s += &format!("  v{i}: pos {:?} v0 {:?} v1 {:?}\n", v.pos, v.v[0], v.v[1]);
            }
        }
        s += &format!("  indices {:?}\n", &list[..list.len().min(24)]);
        eprint!("{s}");
    }
}

static DUMPED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
fn dump_program(v: &[u8], f: &[u8]) {
    let Some(dir) = AGAL_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
    let mut h: u64 = 0xcbf29ce484222325;
    for b in v.iter().chain(f.iter()) {
        h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
    }
    {
        let mut d = DUMPED.lock().unwrap_or_else(|e| e.into_inner());
        if d.contains(&h) {
            return;
        }
        d.push(h);
    }
    let _ = std::fs::create_dir_all(&dir);
    let base = format!("{dir}/prog_{h:016x}");
    let _ = std::fs::write(format!("{base}.vertex.agal"), v);
    let _ = std::fs::write(format!("{base}.fragment.agal"), f);
    let mut txt = String::new();
    for (name, b) in [("vertex", v), ("fragment", f)] {
        match parse(b) {
            Ok(p) => txt += &disassemble(&p),
            Err(e) => txt += &format!("; {name}: {e}\n"),
        }
        txt.push('\n');
    }
    let _ = std::fs::write(format!("{base}.txt"), txt);
}

/// One line for Measure Gameplay / Record Performance and the PC harness (whole run).
pub fn line() -> String {
    let g = |i: usize| c::C[i].load(Relaxed);
    let cmds: Vec<String> = CMDS.iter().zip(CMD_NAMES).filter(|(n, _)| n.load(Relaxed) != 0).map(|(n, s)| format!("{s} {}", n.load(Relaxed))).collect();
    format!(
        "Stage3D ({}): contexts {} | presents {} | draws {} (to textures {}) | triangles {} in, {} drawn, {} culled, {} clipped | vertices shaded {} | fragments {} (killed {}) | programs {} (refused {}) | textures {} (refused {}, live {} KiB, peak {} KiB) | unsupported ops {} | refused allocations {} | CPU (PC) vertex {} ms, raster+shade {} ms | commands: {}",
        if ON.load(Relaxed) { "CPU AGAL, M114" } else { "OFF, m114-stage3d-off" },
        g(c::CONTEXTS), g(c::PRESENTS), g(c::DRAWS), g(c::RTT_DRAWS), g(c::TRIS_IN), g(c::TRIS_DRAWN), g(c::CULLED), g(c::CLIPPED),
        g(c::VERTS), g(c::FRAGS), g(c::KILLED), g(c::PROGRAMS), g(c::PROGRAM_ERRORS), g(c::TEXTURES), g(c::TEX_REFUSED),
        TEX_BYTES.load(Relaxed) >> 10, TEX_PEAK.load(Relaxed) >> 10, g(c::UNSUPPORTED_OPS), g(c::ALLOC_REFUSED), g(c::VERTEX_US) / 1000, g(c::RASTER_US) / 1000,
        if cmds.is_empty() { "none".to_string() } else { cmds.join(", ") }
    )
}

/// Mission 124 (C4/C5): free the inventory strings and lists and the dump table at the end of a game session. They are
/// small heap blocks made during play (program/texture/state descriptions), and after an in-process return to the game
/// list they were the in-use blocks splitting the freed MEM2 heap into pieces of about 1 MB (Dolphin, Run 3 -> list).
/// Returns the number of strings released. Counters (c::C) stay: they are plain statics.
pub fn end_session() -> usize {
    let inv = INV.lock().unwrap_or_else(|e| e.into_inner()).take();
    NOTE_EPOCH.fetch_add(1, Relaxed);
    let n = inv.as_ref().map_or(0, |i| {
        i.textures.len() + i.programs.len() + i.blends.len() + i.depth.len() + i.culling.len() + i.samplers.len() + i.formats.len() + i.back_buffers.len()
    });
    drop(inv);
    std::mem::take(&mut *DUMPED.lock().unwrap_or_else(|e| e.into_inner()));
    n
}

/// Mission 124 (G2): render-to-texture breakdown (GX path, banded) for the M124 line.
/// Mission 125 (C5/C8): the render-to-texture line for the M125 diagnostics (tiled draws and fills).
pub fn m125_rtt_line() -> String {
    let g = |i: usize| c::C[i].load(Relaxed);
    format!("render-to-texture: draws {} (straight into tiles {}, {:.1} ms; banded {}, untile {:.1} / raster {:.1} / re-tile {:.1} ms), render-target clears by pattern fill {}, render-target clear time {:.1} ms, fragments {}, triangles {} | subdivision grid: sub-triangles inside {} / clipped {}, vertex evaluations {} (saved {}) | clipper: whole triangles direct {}, passes skipped {} | plain m44 vertices {}",
        g(c::RTT_DRAWS), g(c::RTT_TILED), g(c::RTT_TILED_US) as f64 / 1000.0, g(c::RTT_BANDS), g(c::RTT_UNTILE_US) as f64 / 1000.0,
        g(c::RTT_RASTER_US) as f64 / 1000.0, g(c::RTT_TILE_US) as f64 / 1000.0,
        g(c::RTT_CLEAR_FILL), g(c::RTT_CLEAR_US) as f64 / 1000.0, g(c::FRAGS), g(c::RTT_TRIS),
        g(c::SUB_INSIDE), g(c::SUB_CLIPPED), g(c::SUB_EVALS), g(c::SUB_SAVED), g(c::CLIP_DIRECT), g(c::CLIP_SKIPPED), g(c::VSIMPLE))
}

/// Mission 126 (B): the GPU render-to-texture line (whole run).
pub fn m126_rtt_line() -> String {
    let g = |i: usize| c::C[i].load(Relaxed);
    let why: Vec<String> = GXRTT_WHY.iter().zip(GXRTT_WHY_NAMES).filter(|(n, _)| n.load(Relaxed) != 0).map(|(n, k)| format!("{k} {}", n.load(Relaxed))).collect();
    let d = gxrtt_device_counts();
    let mut l = format!(
        "GPU render-to-texture ({}): sessions {}, draws {} ({} triangles), CPU preparation {:.1} ms, copies + GPU waits {:.1} ms; clears on the GPU {} / deferred clears done by the CPU {}; render-target twins freed by in-place copies {}; draws left on the CPU {} ({}) | device: sessions {}, refused {}, copies {}, refused copies {}",
        if M126_GXRTT.load(Relaxed) { "on" } else { "off" },
        g(c::GXRTT_SESSIONS), g(c::GXRTT_DRAWS), g(c::GXRTT_TRIS), g(c::GXRTT_US) as f64 / 1000.0, g(c::GXRTT_END_US) as f64 / 1000.0,
        g(c::GXRTT_CLEARS), g(c::GXRTT_CPU_CLEARS), g(c::GXRTT_TWIN_FREED), g(c::GXRTT_FALLBACK), if why.is_empty() { "none".to_string() } else { why.join(", ") },
        d[0], d[1], d[2], d[3]
    );
    if M126_GXRTT_VERIFY.load(Relaxed) || g(c::GXRTT_VERIFY_TEXELS) != 0 {
        l += &format!(" | verify (CPU rasteriser copy): texels compared {}, differing {}, largest channel difference {}", g(c::GXRTT_VERIFY_TEXELS), g(c::GXRTT_VERIFY_DIFF), g(c::GXRTT_VERIFY_MAXD));
        let v = |i: usize| GXRTT_VDIAG[i].load(Relaxed);
        let pk = gxrtt_device_peek();
        l += &format!(" | EFB read before the last copy (RGBA) {:08x} {:08x} {:08x} {:08x}, its clear (RGBA) {:08x}{}, EFB right after the clear {:08x} {:08x}{}", pk[0], pk[1], pk[2], pk[3], pk[4], if M126_GXRTT_REDCLEAR.load(Relaxed) { " (red-clear diagnostic ON)" } else { "" }, pk[5], pk[6], if pk[7] != 0 { " (M60-style clear diagnostic ON)" } else { "" });
        l += &format!(" | copy left unwritten {}, GPU texels = clear colour {}, CPU texels = clear colour {}, first difference: texel {} of a {}x{} target, GPU {:08x} CPU {:08x} (RGBA)", v(0), v(1), v(2), v(3), v(6) & 0xffff, v(6) >> 16, v(4), v(5));
    }
    l
}

pub fn m124_rtt_line() -> String {
    let g = |i: usize| c::C[i].load(Relaxed);
    format!("render-to-texture (GX path, banded): draws {}, triangles {}, bands {}, untile {:.1} ms, rasterise {:.1} ms, re-tile {:.1} ms, fragments {}",
        g(c::RTT_DRAWS), g(c::RTT_TRIS), g(c::RTT_BANDS), g(c::RTT_UNTILE_US) as f64 / 1000.0, g(c::RTT_RASTER_US) as f64 / 1000.0,
        g(c::RTT_TILE_US) as f64 / 1000.0, g(c::FRAGS))
}

/// The inventory (multi-line, PC report).
pub fn inventory() -> String {
    let mut s = String::new();
    inv(|i| {
        let ops: Vec<String> = i.opcodes.iter().enumerate().filter(|(_, n)| **n != 0).map(|(k, n)| format!("{} {n}", op::NAMES.get(k).copied().unwrap_or("?"))).collect();
        s += &format!("s3d inventory: back buffers: {}\n", i.back_buffers.join("; "));
        s += &format!("s3d inventory: textures ({}): {}\n", i.textures.len(), i.textures.join("; "));
        s += &format!("s3d inventory: programs ({}): {}\n", i.programs.len(), i.programs.join("; "));
        s += &format!("s3d inventory: opcodes (static, over all programs): {}\n", ops.join(", "));
        s += &format!("s3d inventory: blend factors: {}\n", i.blends.join(", "));
        s += &format!("s3d inventory: depth tests: {} | culling: {} | samplers: {} | vertex formats: {}\n", i.depth.join(", "), i.culling.join(", "), i.samplers.join(", "), i.formats.join(", "));
        s += &format!("s3d inventory: max draws per frame {}, max triangles per draw {}, stencil {}, scissor {}, render-to-texture {}\n",
            i.max_draws_per_frame, i.max_tris_per_draw, i.stencil_used, i.scissor_used, i.rtt_used);
        let pd: Vec<String> = i.prog_draws.iter().map(|(h, n)| format!("{h:016x} draws {} tris {} to-texture {}", n[0], n[1], n[2])).collect();
        s += &format!("s3d inventory: draws per program: {}\n", pd.join("; "));
    });
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(op: u32, d: (u16, u8, u8), s1: u64, s2: u64) -> Vec<u8> {
        let mut v = op.to_le_bytes().to_vec();
        v.extend((d.0 as u32 | (d.1 as u32) << 16 | (d.2 as u32) << 24).to_le_bytes());
        v.extend(s1.to_le_bytes());
        v.extend(s2.to_le_bytes());
        v
    }
    fn src(reg: u16, ty: u8, swz: u8) -> u64 {
        reg as u64 | (swz as u64) << 24 | (ty as u64) << 32
    }
    const XYZW: u8 = 0b11_10_01_00;

    /// Mission 119 (G2/G3, G8): textures on the GX path: no memory before the first upload, the format from the content,
    /// RGB rows, a partial upload into a compressed texture (expanded back to RGBA8 first), and what a draw samples.
    #[test]
    fn m1552_rows_give_the_same_texture() {
        struct R { px: Vec<u8>, w: u32, h: u32 }
        impl ruffle_render::bitmap::WiiflashRows for R {
            fn width(&self) -> u32 { self.w }
            fn height(&self) -> u32 { self.h }
            fn next_rows(&mut self, _: &mut [u8]) -> Result<(), ()> { Err(()) }
            fn wiiflash_rows_at(&self, x: u32, y: u32, w: u32, out: &mut [u8]) -> Option<Result<(), ()>> {
                for (k, c) in out.chunks_exact_mut(w as usize * 4).enumerate() {
                    let o = ((y as usize + k) * self.w as usize + x as usize) * 4;
                    c.copy_from_slice(&self.px[o..o + w as usize * 4]);
                }
                Some(Ok(()))
            }
        }
        for (w, h) in [(256u32, 128u32), (128, 256), (64, 32), (4, 4), (2, 2)] {
            for kind in 0..4u32 {
                let px: Vec<u8> = (0..w * h).flat_map(|i| {
                    let v = (i.wrapping_mul(2654435761) >> 13) as u8;
                    match kind {
                        0 => [v, v, v, v ^ 0x55],
                        1 => [v, v >> 1, i as u8, 255],
                        2 => if v & 1 == 0 { [0; 4] } else { [v, i as u8, 7, 255] },
                        _ => [v, i as u8, 7, v],
                    }
                }).collect();
                let fmt = crate::texfmt::choose(&px, 4, w as usize, w, h);
                let mut a = vec![0u8; crate::texfmt::size(fmt, w, h)];
                crate::texfmt::encode(fmt, &px, 4, w as usize, w, h, &mut a);
                let r = R { px, w, h };
                let get = |x: usize, y: usize| { let mut p = [0u8; 4]; ruffle_render::bitmap::WiiflashRows::wiiflash_rows_at(&r, x as u32, y as u32, 1, &mut p); p };
                let f2 = crate::texfmt::choose_by(get, w, h);
                let mut b = vec![0u8; crate::texfmt::size(f2, w, h)];
                crate::texfmt::encode_by(f2, get, w, h, &mut b);
                assert!(fmt == f2 && a == b, "{w}x{h} kind {kind}");
            }
        }
    }
    #[test]
    fn m119_texture_formats_on_the_gx_path() {
        use ruffle_render::backend::Context3D;
        let mut ctx = S3dContext::new(Context3DProfile::Baseline);
        ctx.gx = true;
        let tex = |ctx: &mut S3dContext, w, h| ctx.new_texture(w, h, 1, Context3DTextureFormat::Bgra, false).unwrap();
        let as_s3d = |t: &Rc<dyn Texture>| -> Rc<S3dTexture> { let a: Rc<dyn Any> = t.clone(); a.downcast::<S3dTexture>().unwrap() };
        let up = |ctx: &mut S3dContext, src: &[u8], w, h, t: &Rc<dyn Texture>| {
            ctx.process_command(Context3DCommand::CopyBitmapToTexture { source: src, source_width: w, source_height: h, dest: t.clone(), layer: 0 })
        };
        // never uploaded: no GX memory, samples transparent black
        let t = tex(&mut ctx, 256, 256);
        let s = as_s3d(&t);
        assert!(s.pending.get() && s.gx.borrow().is_none());
        assert!(s.linear().iter().all(|&b| b == 0));
        // opaque colour -> CMPR (1/8 of RGBA8), close to the source
        let img: Vec<u8> = (0..256 * 256).flat_map(|i| [(i % 256) as u8, (i / 256) as u8, if (i / 16) % 2 == 0 { 200 } else { 40 }, 255]).collect();
        up(&mut ctx, &img, 256, 256, &t);
        assert_eq!(s.fmt.get(), crate::texfmt::CMPR);
        assert_eq!(s.gx.borrow().as_ref().unwrap().len(), 256 * 256 / 2);
        let lin = s.linear();
        let worst = lin.iter().zip(&img).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
        assert!(worst <= 40, "CMPR worst {worst}");
        // the same picture as RGB rows: the same texture bytes
        let rgb: Vec<u8> = img.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let t2 = tex(&mut ctx, 256, 256);
        up(&mut ctx, &rgb, 256, 256, &t2);
        assert_eq!(as_s3d(&t2).gx.borrow().as_ref().unwrap().as_slice(), s.gx.borrow().as_ref().unwrap().as_slice());
        // a partial upload: expanded to RGBA8, the new texels exact, the rest as before
        let before = crate::texfmt::EXPANDED.load(Relaxed);
        let small: Vec<u8> = (0..64 * 64).flat_map(|i| [9, (i % 251) as u8, 77, 128]).collect();
        up(&mut ctx, &small, 64, 64, &t);
        assert_eq!(s.fmt.get(), crate::texfmt::RGBA8);
        assert!(crate::texfmt::EXPANDED.load(Relaxed) > before);
        let lin2 = s.linear();
        for y in 0..256usize {
            for x in 0..256usize {
                let o = (y * 256 + x) * 4;
                if x < 64 && y < 64 {
                    assert_eq!(lin2[o..o + 4], small[(y * 64 + x) * 4..][..4]);
                } else {
                    assert_eq!(lin2[o..o + 4], lin[o..o + 4]);
                }
            }
        }
        // grey with alpha -> IA8, exact
        let grey: Vec<u8> = (0..128 * 128).flat_map(|i| { let v = (i * 7 % 256) as u8; [v, v, v, (i % 256) as u8] }).collect();
        let t3 = tex(&mut ctx, 128, 128);
        up(&mut ctx, &grey, 128, 128, &t3);
        assert_eq!(as_s3d(&t3).fmt.get(), crate::texfmt::IA8);
        assert_eq!(as_s3d(&t3).linear(), grey);
        // a render-to-texture clear of a compressed texture writes RGBA8 tiles
        let t4 = tex(&mut ctx, 256, 256);
        up(&mut ctx, &img, 256, 256, &t4);
        assert!(as_s3d(&t4).gx_write(|_| ()).is_some());
        assert_eq!(as_s3d(&t4).fmt.get(), crate::texfmt::RGBA8);
    }

    /// Mission 120 (A9): a sampler reading GX tiles in place returns the same texel as one reading the plain copy
    /// (S3dTexture::linear), for every format, odd sizes, wrap and clamp, and a never-uploaded texture.
    #[test]
    fn m120_rtt_tiled_samples_equal_plain_copy() {
        use ruffle_render::backend::Context3D;
        let mut ctx = S3dContext::new(Context3DProfile::Baseline);
        ctx.gx = true;
        let as_s3d = |t: &Rc<dyn Texture>| -> Rc<S3dTexture> { let a: Rc<dyn Any> = t.clone(); a.downcast::<S3dTexture>().unwrap() };
        let mut seen = [false; 4];
        let imgs: Vec<(u32, u32, Box<dyn Fn(u32, u32) -> [u8; 4]>)> = vec![
            (256, 256, Box::new(|x, y| [x as u8, y as u8, if (x / 16) % 2 == 0 { 200 } else { 40 }, 255])),
            (128, 128, Box::new(|x, y| { let v = (x * 7 + y * 3) as u8; [v, v, v, (x + y) as u8] })),
            (13, 7, Box::new(|x, y| [(x * 19) as u8, (y * 37) as u8, (x * y) as u8, (x * 11 + y) as u8])),
            (64, 32, Box::new(|x, y| [if x % 2 == 0 { 255 } else { 0 }, (y * 8) as u8, 99, if (x + y) % 3 == 0 { 0 } else { 255 }])),
            (40, 24, Box::new(|_, _| [0, 0, 0, 0])),
        ];
        for (i, (w, h, f)) in imgs.iter().enumerate() {
            let t = ctx.new_texture(*w, *h, 1, Context3DTextureFormat::Bgra, false).unwrap();
            if i != 4 {
                let src: Vec<u8> = (0..*h).flat_map(|y| (0..*w).flat_map(move |x| f(x, y))).collect();
                ctx.process_command(Context3DCommand::CopyBitmapToTexture { source: &src, source_width: *w, source_height: *h, dest: t.clone(), layer: 0 });
            }
            let s = as_s3d(&t);
            let lin = s.linear();
            let plain = Sampler { data: &lin, w: *w, h: *h, faces: 1, over: None, tiled: None };
            let gx = s.gx.borrow().clone();
            let empty: Vec<u8> = Vec::new();
            let (data, tiled) = match &gx {
                Some(b) if !s.pending.get() => { seen[s.fmt.get() as usize] = true; (b.as_slice(), Some(s.fmt.get())) }
                _ => (empty.as_slice(), None),
            };
            let direct = Sampler { data, w: *w, h: *h, faces: 1, over: None, tiled };
            for y in -3..*h as i32 + 3 {
                for x in -3..*w as i32 + 3 {
                    for wrap in 0..4u8 {
                        assert_eq!(texel(&direct, 0, x, y, wrap), texel(&plain, 0, x, y, wrap), "img {i} at {x},{y} wrap {wrap}");
                    }
                }
            }
        }
        assert!(seen[crate::texfmt::CMPR as usize] && seen[crate::texfmt::IA8 as usize], "{seen:?}");
    }

    #[test]
    fn parses_and_runs_m44_and_mul() {
        // vertex: m44 op, va0, vc0 ; mov v0, va1
        let mut v = vec![0xa0, 1, 0, 0, 0, 0xa1, 0];
        v.extend(tok(op::M44 as u32, (0, 0xf, rt::OUT), src(0, rt::ATTR, XYZW), src(0, rt::CONST, XYZW)));
        v.extend(tok(op::MOV as u32, (0, 0xf, rt::VARY), src(1, rt::ATTR, XYZW), 0));
        let p = parse(&v).unwrap();
        assert!(!p.fragment);
        assert_eq!(p.varyings, 1);
        let mut vc = vec![[0.0; 4]; 8];
        vc[0] = [2.0, 0.0, 0.0, 1.0];
        vc[1] = [0.0, 3.0, 0.0, 0.0];
        vc[2] = [0.0, 0.0, 1.0, 0.0];
        vc[3] = [0.0, 0.0, 0.0, 1.0];
        let mut va = [[0.0; 4]; 8];
        va[0] = [1.0, 1.0, 0.5, 1.0];
        va[1] = [0.25, 0.5, 0.75, 1.0];
        let mut o = VOut::default();
        run_vertex(&p, &va, &vc, &mut o);
        assert_eq!(o.pos, [3.0, 3.0, 0.5, 1.0]);
        assert_eq!(o.v[0], [0.25, 0.5, 0.75, 1.0]);
        assert!(disassemble(&p).contains("m44 op0, va0, vc0"));
    }

    #[test]
    fn swizzle_mask_and_kil() {
        // fragment: mov ft0.xy, fc0.yx ; kil ft0.x ; mov oc, ft0
        let mut f = vec![0xa0, 1, 0, 0, 0, 0xa1, 1];
        f.extend(tok(op::MOV as u32, (0, 0b0011, rt::TEMP), src(0, rt::CONST, 0b00_00_00_01), 0));
        f.extend(tok(op::KIL as u32, (0, 0, 0), src(0, rt::TEMP, 0), 0));
        f.extend(tok(op::MOV as u32, (0, 0xf, rt::OUT), src(0, rt::TEMP, XYZW), 0));
        let p = parse(&f).unwrap();
        let fc = vec![[5.0, 7.0, 0.0, 0.0]];
        let mut r = Regs { attr: &[], cons: &fc, temp: [[0.0; 4]; MAX_T], vary: [[0.0; 4]; MAX_V], out: [0.0; 4], depth: None, fixed: None, uv: [0.0; 4], kil: None };
        assert!(exec(&p, &mut r, &[]));
        assert_eq!(r.out, [7.0, 5.0, 0.0, 0.0]);
        let fc = vec![[5.0, -1.0, 0.0, 0.0]];
        let mut r = Regs { attr: &[], cons: &fc, temp: [[0.0; 4]; MAX_T], vary: [[0.0; 4]; MAX_V], out: [0.0; 4], depth: None, fixed: None, uv: [0.0; 4], kil: None };
        assert!(!exec(&p, &mut r, &[]));
    }

    /// Mission 120 (A9): drawing a target in bands of rows gives the same colour, depth and stencil bytes as one
    /// whole-target pass (overlapping triangles, partly off-target, additive blending, depth test + write, stencil
    /// increment), for band heights 4, 8 and 12 and an odd target height.
    #[test]
    fn m120_banded_raster_equals_whole_target() {
        let keep = Stencil { compare: Context3DCompareMode::Always, pass: Context3DStencilAction::IncrementSaturate, depth_fail: Context3DStencilAction::Keep, fail: Context3DStencilAction::Keep };
        let st = RasterState {
            cull: Context3DTriangleFace::None, front_cw: false, color_mask: [true; 4], depth_mask: true,
            depth_cmp: Context3DCompareMode::LessEqual, blend: (Context3DBlendFactor::One, Context3DBlendFactor::One),
            scissor: None, sf: keep, sb: keep, sref: 0, sread: 255, swrite: 255, nv: 0,
        };
        let mut f = vec![0xa0, 1, 0, 0, 0, 0xa1, 1];
        f.extend(tok(op::MOV as u32, (0, 0xf, rt::OUT), src(0, rt::CONST, XYZW), 0));
        let fp = parse(&f).unwrap();
        let fc = vec![[0.07, 0.11, 0.05, 0.09]];
        let mut seed = 12345u32;
        let mut rnd = || { seed = seed.wrapping_mul(1103515245).wrapping_add(12345); ((seed >> 8) & 0xffff) as f32 / 65535.0 };
        let mut vo = vec![VOut::default(); 60];
        for v in vo.iter_mut() {
            v.pos = [rnd() * 2.6 - 1.3, rnd() * 2.6 - 1.3, rnd(), 1.0];
        }
        let list: Vec<u16> = (0..60u16).collect();
        let (w, h) = (37u32, 29u32);
        let n = (w * h) as usize;
        let (mut col, mut dep, mut stn) = (vec![0u8; n * 4], vec![1.0f32; n], vec![0u8; n]);
        let whole = raster_list(&list, &vo, &st, &fp, &fc, &[], &mut col, w, h, &mut dep, &mut stn);
        assert!(col.iter().any(|&b| b != 0));
        for rows in [4u32, 8, 12] {
            let (mut col2, mut dep2, mut stn2) = (vec![0u8; n * 4], vec![1.0f32; n], vec![0u8; n]);
            let mut y = 0;
            let mut first_drawn = 0;
            while y < h {
                let k = rows.min(h - y);
                let mut band = col2[(y * w * 4) as usize..((y + k) * w * 4) as usize].to_vec();
                let d = raster_list_band(&list, &vo, &st, &fp, &fc, &[], &mut band, w, h, &mut dep2, &mut stn2, y, y + k, y == 0);
                if y == 0 {
                    first_drawn = d;
                }
                col2[(y * w * 4) as usize..((y + k) * w * 4) as usize].copy_from_slice(&band);
                y += k;
            }
            assert_eq!(first_drawn, whole);
            assert_eq!(col2, col, "colour, band {rows}");
            assert_eq!(dep2, dep, "depth, band {rows}");
            assert_eq!(stn2, stn, "stencil, band {rows}");
        }
    }

    #[test]
    fn shared_edges_cover_each_pixel_once() {
        // two triangles of a quad covering the whole 8x8 target with additive blending: every pixel exactly once
        let st = RasterState {
            cull: Context3DTriangleFace::None, front_cw: false, color_mask: [true; 4], depth_mask: false,
            depth_cmp: Context3DCompareMode::Always, blend: (Context3DBlendFactor::One, Context3DBlendFactor::One),
            scissor: None, sf: Stencil { compare: Context3DCompareMode::Always, pass: Context3DStencilAction::Keep, depth_fail: Context3DStencilAction::Keep, fail: Context3DStencilAction::Keep },
            sb: Stencil { compare: Context3DCompareMode::Always, pass: Context3DStencilAction::Keep, depth_fail: Context3DStencilAction::Keep, fail: Context3DStencilAction::Keep },
            sref: 0, sread: 255, swrite: 255, nv: 0,
        };
        let mut f = vec![0xa0, 1, 0, 0, 0, 0xa1, 1];
        f.extend(tok(op::MOV as u32, (0, 0xf, rt::OUT), src(0, rt::CONST, XYZW), 0));
        let fp = parse(&f).unwrap();
        let fc = vec![[0.1, 0.1, 0.1, 0.1]];
        let mut vo = vec![VOut::default(); 4];
        for (k, (x, y)) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().enumerate() {
            vo[k].pos = [*x, *y, 0.5, 1.0];
        }
        let mut col = vec![0u8; 8 * 8 * 4];
        let n = raster_list(&[0, 1, 2, 0, 2, 3], &vo, &st, &fp, &fc, &[], &mut col, 8, 8, &mut [], &mut []);
        assert_eq!(n, 2);
        assert!(col.chunks(4).all(|p| p[0] == 26), "{:?}", &col[..16]);
        // the diagonal of a 7x7 quad crosses pixel centres: still exactly once
        let mut col = vec![0u8; 8 * 8 * 4];
        for (k, (x, y)) in [(-1.0, -1.0), (0.75, -1.0), (0.75, 0.75), (-1.0, 0.75)].iter().enumerate() {
            vo[k].pos = [*x, *y, 0.5, 1.0];
        }
        raster_list(&[0, 1, 2, 0, 2, 3], &vo, &st, &fp, &fc, &[], &mut col, 8, 8, &mut [], &mut []);
        assert!(col.chunks(4).all(|p| p[0] == 0 || p[0] == 26));
    }

    #[test]
    fn row_spans_match_the_per_pixel_edge_test() {
        // pseudo-random triangles: the pixels written equal the brute-force top-left-rule coverage
        let st = RasterState {
            cull: Context3DTriangleFace::None, front_cw: false, color_mask: [true; 4], depth_mask: false,
            depth_cmp: Context3DCompareMode::Always, blend: (Context3DBlendFactor::One, Context3DBlendFactor::One),
            scissor: None, sf: Stencil { compare: Context3DCompareMode::Always, pass: Context3DStencilAction::Keep, depth_fail: Context3DStencilAction::Keep, fail: Context3DStencilAction::Keep },
            sb: Stencil { compare: Context3DCompareMode::Always, pass: Context3DStencilAction::Keep, depth_fail: Context3DStencilAction::Keep, fail: Context3DStencilAction::Keep },
            sref: 0, sread: 255, swrite: 255, nv: 0,
        };
        let mut f = vec![0xa0, 1, 0, 0, 0, 0xa1, 1];
        f.extend(tok(op::MOV as u32, (0, 0xf, rt::OUT), src(0, rt::CONST, XYZW), 0));
        let fp = parse(&f).unwrap();
        let fc = vec![[1.0 / 255.0; 4]];
        let mut seed = 12345u32;
        let mut rnd = || { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 8) as f32 / 16777216.0 * 2.6 - 1.3 };
        let (w, h) = (37u32, 29u32);
        for _ in 0..300 {
            let mut vo = vec![VOut::default(); 3];
            for v in vo.iter_mut() { v.pos = [rnd(), rnd(), 0.5, 1.0]; }
            let mut col = vec![0u8; (w * h * 4) as usize];
            raster_list(&[0, 1, 2], &vo, &st, &fp, &fc, &[], &mut col, w, h, &mut [], &mut []);
            // reference
            let q = |p: V4| { let x = (p[0] * 0.5 + 0.5) * w as f32 * 16.0; let y = (0.5 - p[1] * 0.5) * h as f32 * 16.0;
                ((x + if x >= 0.0 { 0.5 } else { -0.5 }) as i32 as i64, (y + if y >= 0.0 { 0.5 } else { -0.5 }) as i32 as i64) };
            let mut p = [q(vo[0].pos), q(vo[1].pos), q(vo[2].pos)];
            let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
            if area < 0 { p.swap(1, 2); }
            for py in 0..h as i64 { for px in 0..w as i64 {
                let (cx, cy) = (px * 16 + 8, py * 16 + 8);
                let inside = area != 0 && (0..3).all(|k| { let (a, b) = (p[k], p[(k + 1) % 3]);
                    let e = (b.0 - a.0) * (cy - a.1) - (b.1 - a.1) * (cx - a.0);
                    let tl = (b.1 - a.1) > 0 || ((b.1 - a.1) == 0 && (b.0 - a.0) < 0);
                    e > 0 || (e == 0 && tl) });
                let got = col[((py * w as i64 + px) * 4) as usize];
                assert_eq!(got, inside as u8, "pixel {px},{py} of {:?}", p);
            }}
        }
    }

    #[test]
    fn near_plane_clipping_keeps_the_visible_part() {
        let st = RasterState {
            cull: Context3DTriangleFace::None, front_cw: false, color_mask: [true; 4], depth_mask: false,
            depth_cmp: Context3DCompareMode::Always, blend: (Context3DBlendFactor::One, Context3DBlendFactor::Zero),
            scissor: None, sf: Stencil { compare: Context3DCompareMode::Always, pass: Context3DStencilAction::Keep, depth_fail: Context3DStencilAction::Keep, fail: Context3DStencilAction::Keep },
            sb: Stencil { compare: Context3DCompareMode::Always, pass: Context3DStencilAction::Keep, depth_fail: Context3DStencilAction::Keep, fail: Context3DStencilAction::Keep },
            sref: 0, sread: 255, swrite: 255, nv: 0,
        };
        let mut f = vec![0xa0, 1, 0, 0, 0, 0xa1, 1];
        f.extend(tok(op::MOV as u32, (0, 0xf, rt::OUT), src(0, rt::CONST, XYZW), 0));
        let fp = parse(&f).unwrap();
        let fc = vec![[1.0, 1.0, 1.0, 1.0]];
        let mut vo = vec![VOut::default(); 3];
        vo[0].pos = [-1.0, -1.0, 0.5, 1.0];
        vo[1].pos = [1.0, -1.0, 0.5, 1.0];
        vo[2].pos = [0.0, 1.0, -1.0, 0.5]; // behind the near plane
        let mut col = vec![0u8; 16 * 16 * 4];
        let n = raster_list(&[0, 1, 2], &vo, &st, &fp, &fc, &[], &mut col, 16, 16, &mut [], &mut []);
        assert!(n >= 1);
        assert!(col.chunks(4).any(|p| p[0] == 255));
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Mission 123 (C1) tests: the pre-decoded interpreter equals `exec` bit for bit
// ---------------------------------------------------------------------------------------------------------------
#[cfg(test)]
mod m123_tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn n(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32
        }
        fn f(&mut self) -> f32 {
            let k = self.n();
            match k % 20 {
                0 => 0.0,
                1 => -0.0,
                2 => f32::NAN,
                3 => f32::INFINITY,
                4 => -f32::INFINITY,
                5 => 1.0e30,
                6 => -1.0e-30,
                7..=11 => (self.n() % 12) as f32,
                12..=13 => -((self.n() % 5) as f32),
                _ => (self.n() % 20001) as f32 / 1000.0 - 10.0,
            }
        }
    }
    const OPS: [u8; 46] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x12,
        0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f, 0x20, 0x21, 0x22, 0x27, 0x28, 0x29,
        0x2a, 0x2b, 0x2c, 0x2d, 0x17, 0x18, 0x00, 0x03,
    ];
    fn token(g: &mut Rng, fragment: bool) -> Vec<u8> {
        let op = OPS[g.n() as usize % OPS.len()] as u32;
        let small = |g: &mut Rng| -> u32 { if g.n() % 8 == 0 { g.n() % 40 } else { g.n() % 6 } };
        // destination: mostly temp/out (and varyings for vertex programs), sometimes odd types
        let dty = match g.n() % 10 {
            0..=4 => rt::TEMP as u32,
            5..=6 => rt::OUT as u32,
            7 if !fragment => rt::VARY as u32,
            7 => rt::DEPTH as u32,
            8 => g.n() % 8,
            _ => rt::TEMP as u32,
        };
        let mut dreg = small(g);
        if dty == rt::VARY as u32 {
            dreg %= MAX_V as u32;
        }
        let dmask = if g.n() % 3 == 0 { g.n() % 16 } else { 15 };
        let d = dreg | dmask << 16 | dty << 24;
        let src = |g: &mut Rng| -> u64 {
            let ty = match g.n() % 12 {
                0..=2 => rt::TEMP,
                3..=5 => rt::CONST,
                6..=7 => if fragment { rt::VARY } else { rt::ATTR },
                8 => rt::OUT,
                9 => rt::VARY,
                10 => rt::ATTR,
                _ => (g.n() % 8) as u8,
            } as u64;
            let mut reg = small(g) as u64;
            if ty == rt::VARY as u64 && fragment {
                reg %= MAX_V as u64;
            }
            let swz = if g.n() % 3 == 0 { g.n() % 256 } else { 0b11_10_01_00 } as u64;
            let mut v = reg | swz << 24 | ty << 32;
            if ty == rt::CONST as u64 && g.n() % 4 == 0 {
                let ind_ty = [rt::ATTR, rt::TEMP, rt::CONST, rt::VARY][g.n() as usize % 4] as u64;
                v |= ((g.n() % 8) as u64) << 16 | ind_ty << 40 | ((g.n() % 4) as u64) << 48 | 1u64 << 63;
            }
            v
        };
        let s1 = src(g);
        let s2 = if op == op::TEX as u32 { (g.n() % 8) as u64 } else { src(g) };
        let mut t = op.to_le_bytes().to_vec();
        t.extend(d.to_le_bytes());
        t.extend(s1.to_le_bytes());
        t.extend(s2.to_le_bytes());
        t
    }
    fn program(g: &mut Rng, fragment: bool) -> Option<Program> {
        let mut b = vec![0xa0, 2, 0, 0, 0, 0xa1, fragment as u8];
        for _ in 0..1 + g.n() % 14 {
            b.extend(token(g, fragment));
        }
        parse(&b).ok()
    }
    fn bits(v: &[V4]) -> Vec<u32> {
        // every NaN as one value: which NaN payload/sign an operation with two NaN operands returns depends on the
        // operand order the compiler picks (x86 and PowerPC differ too); nothing downstream tells NaNs apart
        v.iter().flat_map(|x| x.iter().map(|f| if f.is_nan() { 0x7fc0_0000 } else { f.to_bits() })).collect()
    }

    /// Random programs (every opcode, odd register types, out-of-range registers, masks, swizzles, indirect
    /// constants, conditionals, kil, tex, matrix rows), random inputs: run_vertex_fast == run_vertex and
    /// gx_eval_fast == gx_eval (output, coordinate, kil operand), bit for bit, with ONE kept register file across
    /// every run (stale state from an earlier program would show).
    #[test]
    fn m123_fast_interpreter_equals_exec() {
        let mut g = Rng(0x9e37_79b9_7f4a_7c15);
        let mut fr = FastRegs::new();
        let (mut nv, mut nf, mut skipped) = (0u32, 0u32, 0u32);
        for round in 0..60_000u32 {
            let fragment = round % 2 == 1;
            let Some(p) = program(&mut g, fragment) else {
                skipped += 1;
                continue;
            };
            let ncons = if g.n() % 4 == 0 { 3 + g.n() as usize % 6 } else { 32 };
            let cons: Vec<V4> = (0..ncons).map(|_| [g.f(), g.f(), g.f(), g.f()]).collect();
            if !fragment {
                let mut va = [[0.0f32, 0.0, 0.0, 1.0]; 8];
                for a in va.iter_mut().take(g.n() as usize % 9) {
                    *a = [g.f(), g.f(), g.f(), g.f()];
                }
                let mut want = VOut::default();
                run_vertex(&p, &va, &cons, &mut want);
                let mut got = VOut::default();
                fr.attrs_mut().copy_from_slice(&va);
                run_vertex_fast(&p, &mut fr, &cons, &mut got, MAX_V);
                assert_eq!(bits(&[want.pos]), bits(&[got.pos]), "round {round}: position\n{}", disassemble(&p));
                assert_eq!(bits(&want.v), bits(&got.v), "round {round}: varyings\n{}", disassemble(&p));
                nv += 1;
            } else {
                let mut vary = [[0.0f32; 4]; MAX_V];
                for v in vary.iter_mut() {
                    *v = [g.f(), g.f(), g.f(), g.f()];
                }
                for (k, texel) in [[0.0f32; 4], [1.0; 4], GX_PROBE, [1.0, 1.0, 1.0, 0.0]].into_iter().enumerate() {
                    let want = gx_eval(&p, &cons, &vary, texel);
                    let got = gx_eval_fast(&p, &cons, &mut fr, &vary, texel, k == 0);
                    assert_eq!(bits(&[want.0, want.1]), bits(&[got.0, got.1]), "round {round} eval {k}\n{}", disassemble(&p));
                    assert_eq!(bits(&[[want.2; 4]]), bits(&[[got.2; 4]]), "round {round} eval {k}: kil\n{}", disassemble(&p));
                }
                nf += 1;
            }
        }
        eprintln!("m123 fast interpreter: {nv} vertex programs, {nf} fragment programs equal ({skipped} rejected by parse)");
        assert!(nv > 20_000 && nf > 20_000);
    }

    /// Mission 127 (E1/E2): random vertex programs with GARBAGE in every register (temps, varyings, output) before
    /// each run: the one-lane ops and the zeroing plan give run_vertex's result bit for bit; switch off = same.
    #[test]
    fn m127_lane_ops_and_zero_plan_equal_exec() {
        let mut g = Rng(0x0127_e1e2_5eed_0001);
        let mut fr = FastRegs::new();
        let (mut n, mut lanes, mut planned, mut skipped_zero) = (0u32, 0u32, 0u32, 0u32);
        for round in 0..60_000u32 {
            M127_VLANE.store(round % 7 != 0, Relaxed);
            let Some(p) = program(&mut g, false) else { continue };
            lanes += p.fx.ins.iter().filter(|i| i.lane < 4).count() as u32;
            if let Some((zt, zv)) = p.fx.zero {
                planned += 1;
                skipped_zero += (p.fx.ntemp as u32 - (zt & ((1u64 << p.fx.ntemp) - 1) as u32).count_ones()) + (MAX_V as u32 - zv.count_ones());
            }
            let ncons = if g.n() % 4 == 0 { 3 + g.n() as usize % 6 } else { 32 };
            let cons: Vec<V4> = (0..ncons).map(|_| [g.f(), g.f(), g.f(), g.f()]).collect();
            let mut va = [[0.0f32, 0.0, 0.0, 1.0]; 8];
            for a in va.iter_mut().take(g.n() as usize % 9) {
                *a = [g.f(), g.f(), g.f(), g.f()];
            }
            let mut want = VOut::default();
            run_vertex(&p, &va, &cons, &mut want);
            fr.f.iter_mut().for_each(|x| *x = [g.f(), g.f(), g.f(), g.f()]);
            fr.f[F_ZERO] = [0.0; 4]; // the zero slot is never written (fdst has no destination for it)
            fr.attrs_mut().copy_from_slice(&va);
            let mut got = VOut { pos: [9.0; 4], v: [[7.0; 4]; MAX_V] };
            run_vertex_fast(&p, &mut fr, &cons, &mut got, MAX_V);
            assert_eq!(bits(&[want.pos]), bits(&[got.pos]), "round {round}: position
{}", disassemble(&p));
            assert_eq!(bits(&want.v), bits(&got.v), "round {round}: varyings
{}", disassemble(&p));
            n += 1;
        }
        M127_VLANE.store(true, Relaxed);
        eprintln!("m127 lane/zero: {n} programs equal; {lanes} one-lane ops; {planned} zero plans skipping {skipped_zero} registers");
        assert!(n > 20_000 && lanes > 1_000 && planned > 1_000 && skipped_zero > 1_000);
    }

    /// Mission 129 (K2): clip_rejects never rejects a triangle clip_all would keep.
    #[test]
    fn m129_clip_rejects_matches_clip_all() {
        // random triangles (biased to the planes, with NaN/inf sometimes): when clip_rejects says yes, clip_all must
        // return fewer than 3 corners
        let mut seed = 0x1234_5678u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let (mut yes, mut n) = (0u32, 0u32);
        for _ in 0..400_000 {
            let mut f = || -> f32 {
                let r = rnd();
                match r % 23 {
                    0 => f32::NAN,
                    1 => f32::INFINITY,
                    2 => 0.0,
                    3 => -0.0,
                    _ => ((r >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 6.0,
                }
            };
            let mk = |f: &mut dyn FnMut() -> f32| CV { p: [f(), f(), f(), f()], v: [[0.25; 4]; MAX_V] };
            let tri = [mk(&mut f), mk(&mut f), mk(&mut f)];
            let r = clip_rejects([&tri[0].p, &tri[1].p, &tri[2].p]);
            let mut a: Vec<CV> = tri.to_vec();
            let mut b: Vec<CV> = Vec::new();
            clip_all(&mut a, &mut b, 1, true);
            if r {
                yes += 1;
                assert!(a.len() < 3, "clip_rejects said reject but clip_all kept {} corners: {:?}", a.len(), tri.iter().map(|c| c.p).collect::<Vec<_>>());
            }
            n += 1;
        }
        eprintln!("m129 clip_rejects: {yes} of {n} rejected, all confirmed by clip_all");
        assert!(yes > 10_000);
    }

    /// Mission 129 (K1, vjit): random straight-line vertex programs biased to the compiled subset (all masks,
    /// swizzles, register types, constants in and beyond the file, some indirect sources = not compiled), GARBAGE in
    /// every register before each run: the generated PowerPC (PC: s3djit::emulate) gives run_vertex's result bit for
    /// bit, and the same as exec_fast with the compiler off.
    #[test]
    fn m129_vjit_equals_exec() {
        const SUB: [u8; 13] = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x15, 0x14, 0x12, 0x13, 0x17, 0x19, 0x18];
        let mut g = Rng(0x0129_7c0d_e5ee_d001);
        let mut fr = FastRegs::new();
        let (mut n, mut compiled, mut ops) = (0u32, 0u32, 0u32);
        for round in 0..60_000u32 {
            crate::s3djit::ON.store(round % 9 != 0, Relaxed);
            let mut b = vec![0xa0, 2, 0, 0, 0, 0xa1, 0];
            for _ in 0..1 + g.n() % 14 {
                let mut t = token(&mut g, false);
                t[..4].copy_from_slice(&(SUB[g.n() as usize % SUB.len()] as u32).to_le_bytes());
                // sometimes a constant beyond the 256-register file (reads zero)
                if g.n() % 10 == 0 && t[12] == rt::CONST {
                    t[8] = 0x2c;
                    t[9] = 0x01;
                }
                b.extend(t);
            }
            let Ok(p) = parse(&b) else { continue };
            if p.fx.native.is_some() {
                compiled += 1;
                ops += p.fx.ins.len() as u32;
            }
            let mut cons: Vec<V4> = (0..32).map(|_| [g.f(), g.f(), g.f(), g.f()]).collect();
            cons.resize(MAX_VC, [0.0; 4]);
            let mut va = [[0.0f32, 0.0, 0.0, 1.0]; 8];
            for a in va.iter_mut().take(g.n() as usize % 9) {
                *a = [g.f(), g.f(), g.f(), g.f()];
            }
            let mut want = VOut::default();
            run_vertex(&p, &va, &cons, &mut want);
            fr.f.iter_mut().for_each(|x| *x = [g.f(), g.f(), g.f(), g.f()]);
            fr.f[F_ZERO] = [0.0; 4];
            fr.attrs_mut().copy_from_slice(&va);
            let mut got = VOut { pos: [9.0; 4], v: [[7.0; 4]; MAX_V] };
            run_vertex_fast(&p, &mut fr, &cons, &mut got, MAX_V);
            assert_eq!(bits(&[want.pos]), bits(&[got.pos]), "round {round}: position
{}", disassemble(&p));
            assert_eq!(bits(&want.v), bits(&got.v), "round {round}: varyings
{}", disassemble(&p));
            n += 1;
        }
        crate::s3djit::ON.store(false, Relaxed);
        eprintln!("m129 vjit: {n} programs equal, {compiled} compiled ({ops} instructions)");
        assert!(n > 30_000 && compiled > 10_000);
    }

    /// Mission 129 (K1, vjit): random straight-line FRAGMENT programs of the compiled subset plus tex and kil:
    /// gx_eval_fast with the generated code == gx_eval (output, coordinate, kil operand) for four fixed texels.
    #[test]
    fn m129_vjit_fragment_equals_exec() {
        const SUB: [u8; 15] = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x15, 0x14, 0x12, 0x13, 0x17, 0x19, 0x18, 0x28, 0x27];
        let mut g = Rng(0x0129_f7a6_5eed_0002);
        let mut fr = FastRegs::new();
        let (mut n, mut compiled) = (0u32, 0u32);
        for round in 0..40_000u32 {
            crate::s3djit::ON.store(round % 9 != 0, Relaxed);
            let mut b = vec![0xa0, 2, 0, 0, 0, 0xa1, 1];
            for _ in 0..1 + g.n() % 10 {
                let mut t = token(&mut g, true);
                let op = SUB[g.n() as usize % SUB.len()] as u32;
                t[..4].copy_from_slice(&op.to_le_bytes());
                if op == op::TEX as u32 {
                    t[16..24].copy_from_slice(&((g.n() % 8) as u64).to_le_bytes());
                }
                b.extend(t);
            }
            let Ok(p) = parse(&b) else { continue };
            compiled += p.fx.native.is_some() as u32;
            let mut cons: Vec<V4> = (0..32).map(|_| [g.f(), g.f(), g.f(), g.f()]).collect();
            cons.resize(MAX_FC, [0.0; 4]);
            let mut vary = [[0.0f32; 4]; MAX_V];
            for v in vary.iter_mut() {
                *v = [g.f(), g.f(), g.f(), g.f()];
            }
            for (k, texel) in [[0.0f32; 4], [1.0; 4], GX_PROBE, [1.0, 1.0, 1.0, 0.0]].into_iter().enumerate() {
                let want = gx_eval(&p, &cons, &vary, texel);
                let got = gx_eval_fast(&p, &cons, &mut fr, &vary, texel, k == 0);
                assert_eq!(bits(&[want.0, want.1]), bits(&[got.0, got.1]), "round {round} eval {k}
{}", disassemble(&p));
                assert_eq!(bits(&[[want.2; 4]]), bits(&[[got.2; 4]]), "round {round} eval {k}: kil
{}", disassemble(&p));
            }
            n += 1;
        }
        crate::s3djit::ON.store(false, Relaxed);
        eprintln!("m129 vjit fragment: {n} programs equal, {compiled} compiled");
        assert!(n > 20_000 && compiled > 8_000);
    }

    /// Mission 125 (D3): random plain m44 (+ mov) vertex programs (both orders, any attribute/zero sources, constants
    /// in and out of range, odd values): the plain path == run_vertex == the general fast path, bit for bit, with one
    /// kept register file.
    #[test]
    fn m125_plain_vertex_equals_exec() {
        fn tok(op: u32, d: (u16, u8, u8), s1: u64, s2: u64) -> Vec<u8> {
            let mut v = op.to_le_bytes().to_vec();
            v.extend((d.0 as u32 | (d.1 as u32) << 16 | (d.2 as u32) << 24).to_le_bytes());
            v.extend(s1.to_le_bytes());
            v.extend(s2.to_le_bytes());
            v
        }
        fn src(reg: u16, ty: u8, swz: u8) -> u64 {
            reg as u64 | (swz as u64) << 24 | (ty as u64) << 32
        }
        const XYZW: u8 = 0b11_10_01_00;
        let mut g = Rng(0x7125_0d3d_0000_0001);
        let mut fr = FastRegs::new();
        let mut n = 0;
        for round in 0..20_000u32 {
            let va_reg = (g.n() % 8) as u16;
            let vb_reg = (g.n() % 8) as u16;
            let vc_reg = (g.n() % 40) as u16;
            let vy = (g.n() % 8) as u16;
            let m44 = tok(op::M44 as u32, (0, 0xf, rt::OUT), src(va_reg, rt::ATTR, XYZW), src(vc_reg, rt::CONST, XYZW));
            let mv = tok(op::MOV as u32, (vy, 0xf, rt::VARY), src(vb_reg, rt::ATTR, XYZW), 0);
            let mut code = vec![0xa0, 1, 0, 0, 0, 0xa1, 0];
            match round % 3 {
                0 => { code.extend(&m44); code.extend(&mv); }
                1 => { code.extend(&mv); code.extend(&m44); }
                _ => code.extend(&m44),
            }
            let p = parse(&code).unwrap();
            assert!(p.fx.vsimple.is_some(), "round {round}");
            let ncons = if round % 5 == 0 { 2 + g.n() as usize % 4 } else { 40 };
            let cons: Vec<V4> = (0..ncons).map(|_| [g.f(), g.f(), g.f(), g.f()]).collect();
            let mut va = [[0.0f32, 0.0, 0.0, 1.0]; 8];
            for a in va.iter_mut().take(g.n() as usize % 9) {
                *a = [g.f(), g.f(), g.f(), g.f()];
            }
            let mut want = VOut::default();
            run_vertex(&p, &va, &cons, &mut want);
            for on in [true, false] {
                M125_VERTEX.store(on, Relaxed);
                // stale register state from another program must not show
                fr.f.iter_mut().for_each(|x| *x = [g.f(), g.f(), g.f(), g.f()]);
                fr.attrs_mut().copy_from_slice(&va);
                let mut got = VOut { pos: [9.0; 4], v: [[7.0; 4]; MAX_V] };
                run_vertex_fast(&p, &mut fr, &cons, &mut got, MAX_V);
                assert_eq!(bits(&[want.pos]), bits(&[got.pos]), "round {round} on {on}
{}", disassemble(&p));
                assert_eq!(bits(&want.v), bits(&got.v), "round {round} on {on}
{}", disassemble(&p));
            }
            n += 1;
        }
        M125_VERTEX.store(true, Relaxed);
        assert_eq!(n, 20_000);
    }

    /// Mission 155 (G3): random fragment programs that read varyings only as a coordinate: the vertices made from the
    /// draw's first one equal the fully evaluated ones bit for bit (NaN coordinates included).
    #[test]
    fn m155_flat_programs_same_vertices() {
        let mut g = Rng(0x155_f1a7_0bad_cafe);
        let (mut flat, mut tex, mut errs) = (0u32, 0u32, 0u32);
        let bits = |v: &GV| {
            let mut b = vec![v.x, v.y, v.z, v.iw, v.uv[0], v.uv[1], v.kk, v.kb];
            b.extend(v.m);
            b.extend(v.a);
            b.extend([u32::from_be_bytes(v.c0) as f32, u32::from_be_bytes(v.c1) as f32, v.clamped as u32 as f32]);
            b.iter().map(|x| x.to_bits()).collect::<Vec<u32>>()
        };
        for round in 0..60_000u32 {
            let Some(fp) = program(&mut g, true) else { continue };
            let gp = gx_analyse(&fp);
            if gp.bad != 0 || !gp.flat {
                continue;
            }
            let cons: Vec<V4> = (0..crate::s3djit::MAX_CONST).map(|_| [g.f(), g.f(), g.f(), g.f()]).collect();
            let textured = gp.tex.is_some() && round % 5 != 0;
            let mut fr = FastRegs::new();
            let (mut base, mut any) = (None, false);
            for k in 0..6 {
                let mut v = [[0.0f32; 4]; MAX_V];
                for x in v.iter_mut().flatten() {
                    *x = g.f();
                }
                if k == 4 {
                    v[g.n() as usize % MAX_V][g.n() as usize % 4] = f32::NAN;
                }
                let p = [g.f(), g.f(), g.f(), 1.0 + (g.n() % 9) as f32];
                let want = gx_vertex(&fp, &cons, Some(&mut fr), &gp, textured, &mut None, p, &v, 640.0, 480.0);
                let got = gx_vertex(&fp, &cons, Some(&mut fr), &gp, textured, &mut base, p, &v, 640.0, 480.0);
                match (&want, &got) {
                    (Ok(a), Ok(b)) => { any = true; assert_eq!(bits(a), bits(b), "round {round} vertex {k}\n{}", disassemble(&fp)) }
                    (Err(a), Err(b)) => { errs += 1; assert_eq!(a, b, "round {round} vertex {k}") }
                    _ => panic!("round {round} vertex {k}: {} / {}\n{}", want.is_ok(), got.is_ok(), disassemble(&fp)),
                }
            }
            flat += any as u32;
            tex += (any && textured) as u32;
        }
        eprintln!("m155 flat: {flat} programs ({tex} textured), {errs} refused vertices");
        assert!(flat > 200 && tex > 20);
    }

    /// Mission 124 (G2): random fragment programs (every opcode, tex with two real textures and unbound samplers, kil,
    /// conditionals, depth writes, temporaries read before written) rasterised over random triangles with the
    /// pre-decoded interpreter on and off: colour, depth and stencil identical byte for byte.
    #[test]
    fn m124_raster_fast_fragments_equal_exec() {
        let mut g = Rng(0x51ed_270b_a5a5_1234);
        let tex: Vec<Vec<u8>> = (0..2).map(|_| (0..8 * 8 * 4).map(|_| (g.n() & 0xff) as u8).collect()).collect();
        let keep = Stencil { compare: Context3DCompareMode::Always, pass: Context3DStencilAction::IncrementSaturate, depth_fail: Context3DStencilAction::Keep, fail: Context3DStencilAction::Keep };
        let (mut progs, mut fast_frags) = (0u32, 0u32);
        for round in 0..3000u32 {
            let Some(fp) = program(&mut g, true) else { continue };
            if fp.fast != 0 || fp.fx.writes_vary {
                continue;
            }
            let samplers: Vec<Option<Sampler<'_>>> = (0..8)
                .map(|k| if k < 2 { Some(Sampler { data: &tex[k], w: 8, h: 8, faces: 1, over: if round % 3 == 0 { Some(SamplerState { wrap: 3, filter: 1 }) } else { None }, tiled: None }) } else { None })
                .collect();
            let cons: Vec<V4> = (0..28).map(|_| [g.f(), g.f(), g.f(), g.f()]).collect();
            let nv = 1 + g.n() as usize % MAX_V;
            let blend = if round % 2 == 0 { (Context3DBlendFactor::One, Context3DBlendFactor::Zero) } else { (Context3DBlendFactor::SourceAlpha, Context3DBlendFactor::OneMinusSourceAlpha) };
            let st = RasterState {
                cull: Context3DTriangleFace::None, front_cw: false, color_mask: [true; 4], depth_mask: true,
                depth_cmp: Context3DCompareMode::LessEqual, blend, scissor: None, sf: keep, sb: keep, sref: 0, sread: 255, swrite: 255, nv,
            };
            let mut vo = vec![VOut::default(); 9];
            for v in vo.iter_mut() {
                let r = |g: &mut Rng| (g.n() % 2001) as f32 / 1000.0 - 1.0;
                v.pos = [r(&mut g) * 1.2, r(&mut g) * 1.2, (r(&mut g) + 1.0) * 0.5, 1.0 + (g.n() % 3) as f32 * 0.5];
                for j in 0..MAX_V {
                    v.v[j] = [r(&mut g) * 2.0, r(&mut g) * 2.0, r(&mut g), r(&mut g)];
                }
            }
            let list: Vec<u16> = (0..9u16).collect();
            let (w, h) = (13u32, 11u32);
            let n = (w * h) as usize;
            let mut run = |on: bool| {
                WIIFLASH_M124_FRAG_FAST.store(on, Relaxed);
                let (mut col, mut dep, mut stn) = (vec![7u8; n * 4], vec![1.0f32; n], vec![0u8; n]);
                let k0 = M124_FRAG_FAST.load(Relaxed);
                raster_list(&list, &vo, &st, &fp, &cons, &samplers, &mut col, w, h, &mut dep, &mut stn);
                (col, dep.iter().map(|d| if d.is_nan() { 0x7fc0_0000 } else { d.to_bits() }).collect::<Vec<u32>>(), stn, M124_FRAG_FAST.load(Relaxed).wrapping_sub(k0))
            };
            let a = run(false);
            let b = run(true);
            WIIFLASH_M124_FRAG_FAST.store(true, Relaxed);
            assert_eq!(a.0, b.0, "round {round}: colour
{}", disassemble(&fp));
            assert_eq!(a.1, b.1, "round {round}: depth
{}", disassemble(&fp));
            assert_eq!(a.2, b.2, "round {round}: stencil
{}", disassemble(&fp));
            progs += 1;
            fast_frags += b.3;
        }
        eprintln!("m124 raster fast fragments: {progs} programs, {fast_frags} fragments on the fast interpreter");
        assert!(progs > 1000 && fast_frags > 10_000);
    }

    /// Mission 125 (C5/C7): rasterising straight into GX RGBA8 tiles gives the same bytes as rasterising plain rows and
    /// tiling them: random targets (sides not multiples of 4 too; tile padding must stay untouched), random triangles
    /// (perspective w, some behind the eye = clipped), `tex oc0, v0, fs0` with nearest/linear, clamp/repeat, plain and
    /// GX-tiled (RGBA8, IA8, CMPR, RGB5A3) sources, plus random programs; every blend factor pair, colour masks,
    /// depth/stencil on and off, scissor, culling. Colour (tiles), depth and stencil identical byte for byte.
    #[test]
    fn m125_tiled_raster_equals_linear() {
        use Context3DBlendFactor as B;
        let factors = [B::Zero, B::One, B::SourceColor, B::OneMinusSourceColor, B::SourceAlpha, B::OneMinusSourceAlpha,
            B::DestinationColor, B::OneMinusDestinationColor, B::DestinationAlpha, B::OneMinusDestinationAlpha];
        let cmps = [Context3DCompareMode::Always, Context3DCompareMode::Less, Context3DCompareMode::LessEqual, Context3DCompareMode::Greater, Context3DCompareMode::NotEqual];
        let ops = [Context3DStencilAction::Keep, Context3DStencilAction::IncrementSaturate, Context3DStencilAction::Invert, Context3DStencilAction::Set];
        let mut g = Rng(0x0125_c5c5_dead_beef);
        // sources: 24 x 20 texels, plain and in each GX format
        let (sw, sh) = (24u32, 20u32);
        let mut srcs: Vec<(Vec<u8>, Option<u8>)> = Vec::new();
        for kind in 0..6 {
            let img: Vec<u8> = (0..sw * sh).flat_map(|i| {
                let v = (g.n() & 0xff) as u8;
                match kind {
                    1 | 2 => [v, v, v, if kind == 1 { 255 } else { (g.n() & 0xff) as u8 }],
                    _ => [v, (g.n() & 0xff) as u8, (i * 7) as u8, if kind == 3 { 255 } else { (g.n() & 0xff) as u8 }],
                }
            }).collect();
            let fmt = match kind { 0 => None, 1 | 2 => Some(crate::texfmt::IA8), 3 => Some(crate::texfmt::CMPR), 4 => Some(crate::texfmt::RGB5A3), _ => Some(crate::texfmt::RGBA8) };
            match fmt {
                None => srcs.push((img, None)),
                Some(f) => {
                    let mut out = vec![0u8; crate::texfmt::size(f, sw, sh)];
                    crate::texfmt::encode(f, &img, 4, sw as usize, sw, sh, &mut out);
                    srcs.push((out, Some(f)));
                }
            }
        }
        let (mut rounds, mut frags) = (0u32, 0u32);
        for round in 0..2500u32 {
            let fp = if round % 3 != 2 {
                // tex oc0, v0, fs0 <2d, wrap, filter>
                let flags = ((g.n() % 2) as u64) << 48 | ((g.n() % 2) as u64) << 56;
                let mut b = vec![0xa0, 1, 0, 0, 0, 0xa1, 1];
                b.extend((op::TEX as u32).to_le_bytes());
                b.extend((0u32 | 0xf << 16 | (rt::OUT as u32) << 24).to_le_bytes());
                b.extend((0u64 | 0b11_10_01_00 << 24 | (rt::VARY as u64) << 32).to_le_bytes());
                b.extend(flags.to_le_bytes());
                parse(&b).unwrap()
            } else {
                match program(&mut g, true) {
                    Some(p) => p,
                    None => continue,
                }
            };
            let si = g.n() as usize % srcs.len();
            let over = if g.n() % 3 == 0 { Some(SamplerState { wrap: (g.n() % 4) as u8, filter: (g.n() % 2) as u8 }) } else { None };
            let samplers: Vec<Option<Sampler<'_>>> = (0..8)
                .map(|k| if k == 0 { Some(Sampler { data: &srcs[si].0, w: sw, h: sh, faces: 1, over, tiled: srcs[si].1 }) } else { None })
                .collect();
            let cons: Vec<V4> = (0..28).map(|_| [g.f(), g.f(), g.f(), g.f()]).collect();
            let ds = g.n() % 2 == 0;
            let sten = Stencil { compare: cmps[g.n() as usize % cmps.len()], pass: ops[g.n() as usize % ops.len()], depth_fail: ops[g.n() as usize % ops.len()], fail: ops[g.n() as usize % ops.len()] };
            let st = RasterState {
                cull: [Context3DTriangleFace::None, Context3DTriangleFace::Back, Context3DTriangleFace::Front][g.n() as usize % 3],
                front_cw: g.n() % 2 == 0,
                color_mask: [g.n() % 5 != 0, g.n() % 5 != 0, g.n() % 5 != 0, g.n() % 5 != 0],
                depth_mask: g.n() % 2 == 0,
                depth_cmp: cmps[g.n() as usize % cmps.len()],
                blend: (factors[g.n() as usize % 10], factors[g.n() as usize % 10]),
                scissor: if g.n() % 4 == 0 { Some([(g.n() % 8) as i32, (g.n() % 8) as i32, 6 + (g.n() % 14) as i32, 5 + (g.n() % 12) as i32]) } else { None },
                sf: sten, sb: sten, sref: (g.n() & 0xff) as u8, sread: 0xff, swrite: (g.n() & 0xff) as u8,
                nv: 1 + g.n() as usize % MAX_V,
            };
            let mut vo = vec![VOut::default(); 6];
            for v in vo.iter_mut() {
                let r = |g: &mut Rng| (g.n() % 2001) as f32 / 1000.0 - 1.0;
                let wv = if g.n() % 6 == 0 { -0.5 - r(&mut g).abs() } else { 0.4 + (g.n() % 5) as f32 * 0.4 };
                v.pos = [r(&mut g) * 1.3 * wv.abs(), r(&mut g) * 1.3 * wv.abs(), (r(&mut g) + 1.0) * 0.5 * wv, wv];
                for j in 0..MAX_V {
                    v.v[j] = [r(&mut g) * 1.5, r(&mut g) * 1.5, r(&mut g), r(&mut g)];
                }
            }
            let list: Vec<u16> = vec![0, 1, 2, 3, 4, 5, 1, 3, 5];
            let (w, h) = [(13u32, 11u32), (16, 8), (20, 12), (8, 17), (4, 4)][g.n() as usize % 5];
            let n = (w * h) as usize;
            let col0: Vec<u8> = (0..n * 4).map(|_| (g.n() & 0xff) as u8).collect();
            let mut tiles0: Vec<u8> = (0..crate::texels::tiled_size(w, h)).map(|_| (g.n() & 0xff) as u8).collect();
            crate::texels::tile_rgba8_region(&col0, (w * 4) as usize, w, h, [0, 0, w, h], &mut tiles0);
            let dep0: Vec<f32> = if ds { (0..n).map(|_| (g.n() % 1000) as f32 / 999.0).collect() } else { Vec::new() };
            let stn0: Vec<u8> = if ds { (0..n).map(|_| (g.n() & 3) as u8).collect() } else { Vec::new() };
            // plain rows, then tiled into the starting tiles
            let (mut col, mut dep, mut stn) = (col0.clone(), dep0.clone(), stn0.clone());
            let f0 = c::C[c::FRAGS].load(Relaxed);
            // reference: plain rows WITHOUT the Mission 125 shortcuts (= Mission 124 arithmetic)
            let a = raster_list_px(&list, &vo, &st, &fp, &cons, &samplers, &mut col, w, h, &mut dep, &mut stn, 0, h, true, Px::Lin, false);
            frags = frags.wrapping_add(c::C[c::FRAGS].load(Relaxed).wrapping_sub(f0));
            let mut want = tiles0.clone();
            crate::texels::tile_rgba8_region(&col, (w * 4) as usize, w, h, [0, 0, w, h], &mut want);
            // straight into the tiles
            let (mut got, mut dep2, mut stn2) = (tiles0.clone(), dep0.clone(), stn0.clone());
            let b = raster_list_px(&list, &vo, &st, &fp, &cons, &samplers, &mut got, w, h, &mut dep2, &mut stn2, 0, h, true, Px::Tiled, true);
            assert_eq!(a, b, "round {round}: triangles");
            assert_eq!(got, want, "round {round}: tiles {w}x{h}\n{}", disassemble(&fp));
            assert_eq!(dep.iter().map(|d| d.to_bits()).collect::<Vec<_>>(), dep2.iter().map(|d| d.to_bits()).collect::<Vec<_>>(), "round {round}: depth");
            assert_eq!(stn, stn2, "round {round}: stencil");
            rounds += 1;
        }
        eprintln!("m125 tiled raster: {rounds} rounds equal, ~{frags} fragments");
        assert!(rounds > 2000);
    }

    /// Mission 125 (C6): the integer floors equal libm's floor for every kind of f32 (random bits included).
    #[test]
    fn m125_floor_equals_libm() {
        let mut g = Rng(0x0f10_0125_0000_0001);
        let mut vals: Vec<f32> = vec![0.0, -0.0, 0.5, -0.5, 1.0, -1.0, 0.999_999_94, -0.999_999_94, 1.5, -1.5, 2147483520.0, -2147483648.0,
            2147483648.0, -2147483904.0, 8388607.5, -8388607.5, 8388608.0, -8388608.0, 1e30, -1e30, f32::INFINITY, f32::NEG_INFINITY,
            f32::NAN, -f32::NAN, f32::MIN_POSITIVE, -f32::MIN_POSITIVE, 1e-45, -1e-45, 511.99997, 512.0, -0.000_001];
        for _ in 0..2_000_000 {
            vals.push(f32::from_bits(g.n() << 16 ^ g.n()));
            vals.push((g.n() % 2_000_001) as f32 / 1000.0 - 1000.0);
        }
        for x in vals {
            assert_eq!(floor_i32(x), x.floor() as i32, "{x:?} {:08x}", x.to_bits());
            let (a, b) = (floor_f32(x), x.floor());
            assert!(a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()), "{x:?} {a:?} {b:?}");
        }
    }

    /// Mission 125 (C5): the byte -> float table is the division, bit for bit.
    #[test]
    fn m125_u8f_is_division() {
        for b in 0..=255u8 {
            let d = std::hint::black_box(b) as f32 / std::hint::black_box(255.0f32);
            assert_eq!(U8F[b as usize].to_bits(), d.to_bits(), "{b}");
            // and the float -> byte rounding of the rasteriser gives the byte back
            assert_eq!((U8F[b as usize] * 255.0 + 0.5) as u8, b);
        }
    }

    /// Mission 125 (C5): a render-target clear by pattern fill writes the same tile bytes as a per-texel clear, through
    /// the context (pending target, then a drawn-on one), with the fill on and off.
    #[test]
    fn m125_rtt_clear_fill_equals_per_texel() {
        use ruffle_render::backend::Context3D;
        let as_s3d = |t: &Rc<dyn Texture>| -> Rc<S3dTexture> { let a: Rc<dyn Any> = t.clone(); a.downcast::<S3dTexture>().unwrap() };
        let mut res: Vec<Vec<u8>> = Vec::new();
        for on in [false, true] {
            M125_TILED.store(on, Relaxed);
            let mut ctx = S3dContext::new(Context3DProfile::Baseline);
            ctx.gx = true;
            let t = ctx.new_texture(32, 16, 1, Context3DTextureFormat::Bgra, true).unwrap();
            let mut all = Vec::new();
            for (k, rgba) in [[0.0f32, 0.0, 0.0, 1.0], [0.25, 0.5, 0.75, 0.125], [1.0, 0.0, 1.0, 0.0]].into_iter().enumerate() {
                ctx.process_command(Context3DCommand::SetRenderToTexture { texture: t.clone(), enable_depth_and_stencil: k == 1, anti_alias: 0, surface_selector: 0 });
                ctx.process_command(Context3DCommand::Clear { red: rgba[0] as f64, green: rgba[1] as f64, blue: rgba[2] as f64, alpha: rgba[3] as f64, depth: 1.0, stencil: 0, mask: 0xffff_ffff });
                // (Mission 126: an opaque clear of a target without depth is deferred until the target is unbound)
                ctx.process_command(Context3DCommand::SetRenderToBackBuffer);
                let s = as_s3d(&t);
                all.extend_from_slice(s.gx.borrow().as_ref().unwrap().as_slice());
            }
            res.push(all);
        }
        M125_TILED.store(true, Relaxed);
        assert_eq!(res[0], res[1]);
    }

    /// Mission 125 (C6): subdivided GX-path draws (a texture coordinate computed in the fragment program) build the
    /// same GX vertex list with the subdivision grid on and off (fast interpreter on and off), for random triangles
    /// that are inside, crossing the near plane, behind the eye or crossing the sides.
    #[test]
    fn m125_subgrid_same_vertices_on_and_off() {
        use ruffle_render::backend::Context3D;
        let tk = |op: u8, d: (u16, u8, u8), s1: u64, s2: u64| {
            let mut v = (op as u32).to_le_bytes().to_vec();
            v.extend((d.0 as u32 | (d.1 as u32) << 16 | (d.2 as u32) << 24).to_le_bytes());
            v.extend(s1.to_le_bytes());
            v.extend(s2.to_le_bytes());
            v
        };
        let s = |reg: u64, ty: u8| reg | 0b11_10_01_00u64 << 24 | (ty as u64) << 32;
        // vertex: m44 op, va0, vc0 ; mov v0, va1 ; fragment: mul ft1, v0, fc1 ; tex ft0, ft1, fs0 ; mul oc, ft0, fc0
        let mut vp = vec![0xa0, 1, 0, 0, 0, 0xa1, 0];
        vp.extend(tk(op::M44, (0, 0xf, rt::OUT), s(0, rt::ATTR), s(0, rt::CONST)));
        vp.extend(tk(op::MOV, (0, 0xf, rt::VARY), s(1, rt::ATTR), 0));
        // computed texture coordinate (subdivided draws) and the plain coordinate (whole triangles, clipped)
        let mut fp = vec![0xa0, 1, 0, 0, 0, 0xa1, 1];
        fp.extend(tk(op::MUL, (1, 0xf, rt::TEMP), s(0, rt::VARY), s(1, rt::CONST)));
        fp.extend(tk(op::TEX, (0, 0xf, rt::TEMP), s(1, rt::TEMP), 0));
        fp.extend(tk(op::MUL, (0, 0xf, rt::OUT), s(0, rt::TEMP), s(0, rt::CONST)));
        let mut fp_plain = vec![0xa0, 1, 0, 0, 0, 0xa1, 1];
        fp_plain.extend(tk(op::TEX, (0, 0xf, rt::TEMP), s(0, rt::VARY), 0));
        fp_plain.extend(tk(op::MUL, (0, 0xf, rt::OUT), s(0, rt::TEMP), s(0, rt::CONST)));
        let mut g = Rng(0x5ab9_0125_0000_0003);
        let mut total = 0usize;
        for round in 0..300 {
            let verts: Vec<[f32; 5]> = (0..9)
                .map(|_| {
                    let r = |g: &mut Rng, lo: f32, hi: f32| lo + (g.n() % 10_000) as f32 / 10_000.0 * (hi - lo);
                    [r(&mut g, -1.6, 1.6), r(&mut g, -1.6, 1.6), r(&mut g, -0.6, 1.4), r(&mut g, 0.0, 1.0), r(&mut g, 0.0, 1.0)]
                })
                .collect();
            let wz = (g.n() % 3) as f32 * 0.4; // perspective: w = z * wz + 1 - ... (some w <= 0 when wz > 0)
            let fpr = if round % 2 == 0 { &fp } else { &fp_plain };
            let run = |grid: bool, clip: bool, fast: bool| -> Vec<u32> {
                M125_SUBGRID.store(grid, Relaxed);
                M125_CLIP.store(clip, Relaxed);
                WIIFLASH_M123_S3DFAST.store(fast, Relaxed);
                let mut ctx = S3dContext::new(Context3DProfile::Baseline);
                ctx.gx = true;
                ctx.back_size = (64, 48);
                let t = ctx.new_texture(16, 16, 1, Context3DTextureFormat::Bgra, true).unwrap();
                ctx.process_command(Context3DCommand::SetRenderToTexture { texture: t.clone(), enable_depth_and_stencil: false, anti_alias: 0, surface_selector: 0 });
                ctx.process_command(Context3DCommand::Clear { red: 0.25, green: 0.5, blue: 0.75, alpha: 1.0, depth: 1.0, stencil: 0, mask: 0xffff_ffff });
                ctx.process_command(Context3DCommand::SetRenderToBackBuffer);
                ctx.textures[0] = Some(t);
                let (vpp, fpp) = (parse(&vp).unwrap(), parse(fpr).unwrap());
                let gx = gx_analyse(&fpp);
                ctx.shader = Some(Rc::new(S3dShader { vp: vpp, fp: fpp, gx, id: 2 }));
                let data: Vec<u32> = verts.iter().flatten().map(|f| f.to_bits()).collect();
                let vb: Rc<dyn VertexBuffer> = Rc::new(S3dVertexBuffer { data: RefCell::new(data), per: 5 });
                ctx.buffers = vec![Some(vb)];
                ctx.attrs[0] = Some(Attr { slot: 0, fmt: Context3DVertexBufferFormat::Float3, offset: 0 });
                ctx.attrs[1] = Some(Attr { slot: 0, fmt: Context3DVertexBufferFormat::Float2, offset: 3 });
                // rows of the m44: x, y, z, w = 1 - wz * z (w <= 0 for some vertices when wz > 0)
                let m: [f32; 16] = [0.9, 0.1, 0.0, 0.0, -0.1, 0.8, 0.0, 0.0, 0.0, 0.0, 1.0, 0.1, 0.0, 0.0, -wz, 1.0];
                for k in 0..4 {
                    ctx.vc[k] = [m[k * 4], m[k * 4 + 1], m[k * 4 + 2], m[k * 4 + 3]];
                }
                ctx.fc[0] = [0.5, 0.75, 1.0, 1.0];
                ctx.fc[1] = [1.5, 0.5, 1.0, 1.0];
                ctx.draw(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 4, 8]);
                ctx.gout.iter().flat_map(|v| [v.x, v.y, v.z, v.s, v.t, v.q].map(f32::to_bits).into_iter().chain(v.c0.iter().chain(&v.c1).map(|&c| c as u32))).collect()
            };
            for fast in [false, true] {
                let off = run(false, false, fast);
                for (grid, clip) in [(true, false), (false, true), (true, true)] {
                    assert_eq!(run(grid, clip, fast), off, "round {round} fast {fast} grid {grid} clip {clip}");
                }
                total += off.len();
            }
        }
        M125_SUBGRID.store(true, Relaxed);
        M125_CLIP.store(true, Relaxed);
        assert!(c::C[c::CLIP_DIRECT].load(Relaxed) > 0 && c::C[c::CLIP_SKIPPED].load(Relaxed) > 0);
        WIIFLASH_M123_S3DFAST.store(true, Relaxed);
        assert!(total > 150 * 14 * 64, "{total}"); // subdivision happened (many vertices per draw)
        assert!(c::C[c::SUB_INSIDE].load(Relaxed) > 0 && c::C[c::SUB_CLIPPED].load(Relaxed) > 0 && c::C[c::SUB_SAVED].load(Relaxed) > 0);
    }

    /// A whole GX-path draw (vertex shading + per-vertex fragment evaluation + clipping of a partly outside
    /// triangle) builds the same GX vertex list with the fast interpreter on and off.
    #[test]
    fn m123_gx_draw_same_vertices_fast_on_and_off() {
        // vertex: m44 op, va0, vc0 ; mov v0, va1 ; fragment: tex ft0, v0, fs0 ; mul oc, ft0, fc0
        let tk = |op: u8, d: (u16, u8, u8), s1: u64, s2: u64| {
            let mut v = (op as u32).to_le_bytes().to_vec();
            v.extend((d.0 as u32 | (d.1 as u32) << 16 | (d.2 as u32) << 24).to_le_bytes());
            v.extend(s1.to_le_bytes());
            v.extend(s2.to_le_bytes());
            v
        };
        let s = |reg: u64, ty: u8| reg | 0b11_10_01_00u64 << 24 | (ty as u64) << 32;
        let mut vp = vec![0xa0, 1, 0, 0, 0, 0xa1, 0];
        vp.extend(tk(op::M44, (0, 0xf, rt::OUT), s(0, rt::ATTR), s(0, rt::CONST)));
        vp.extend(tk(op::MOV, (0, 0xf, rt::VARY), s(1, rt::ATTR), 0));
        let mut fp = vec![0xa0, 1, 0, 0, 0, 0xa1, 1];
        fp.extend(tk(op::TEX, (0, 0xf, rt::TEMP), s(0, rt::VARY), 0));
        fp.extend(tk(op::MUL, (0, 0xf, rt::OUT), s(0, rt::TEMP), s(0, rt::CONST)));
        let run = |fast: bool| -> Vec<u32> {
            WIIFLASH_M123_S3DFAST.store(fast, Relaxed);
            let mut ctx = S3dContext::new(Context3DProfile::Baseline);
            ctx.gx = true;
            ctx.back_size = (64, 64);
            let (vpp, fpp) = (parse(&vp).unwrap(), parse(&fp).unwrap());
            let gx = gx_analyse(&fpp);
            ctx.shader = Some(Rc::new(S3dShader { vp: vpp, fp: fpp, gx, id: 1 }));
            // 5 vertices (x, y, z, u, v): one triangle inside, two reaching outside (clipped)
            let verts: [[f32; 5]; 5] = [[-0.5, -0.5, 0.5, 0.0, 0.0], [0.5, -0.5, 0.5, 1.0, 0.0], [0.0, 0.5, 0.5, 0.5, 1.0], [1.7, 0.2, 0.5, 0.2, 0.9], [-0.2, 1.4, 0.3, 0.7, 0.1]];
            let data: Vec<u32> = verts.iter().flatten().map(|f| f.to_bits()).collect();
            let vb: Rc<dyn VertexBuffer> = Rc::new(S3dVertexBuffer { data: RefCell::new(data), per: 5 });
            ctx.buffers = vec![Some(vb)];
            ctx.attrs[0] = Some(Attr { slot: 0, fmt: Context3DVertexBufferFormat::Float3, offset: 0 });
            ctx.attrs[1] = Some(Attr { slot: 0, fmt: Context3DVertexBufferFormat::Float2, offset: 3 });
            let m: [f32; 16] = [1.0, 0.1, 0.0, 0.0, -0.1, 0.9, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.05, 0.0, 0.0, 1.0];
            for k in 0..4 {
                ctx.vc[k] = [m[k * 4], m[k * 4 + 1], m[k * 4 + 2], m[k * 4 + 3]];
            }
            ctx.fc[0] = [0.5, 0.75, 1.0, 1.0];
            ctx.draw(&[0, 1, 2, 1, 3, 2, 2, 4, 0]);
            ctx.gout.iter().flat_map(|v| [v.x, v.y, v.z, v.s, v.t, v.q].map(f32::to_bits).into_iter().chain(v.c0.iter().chain(&v.c1).map(|&c| c as u32))).collect()
        };
        let off = run(false);
        let on = run(true);
        WIIFLASH_M123_S3DFAST.store(true, Relaxed);
        assert!(off.len() >= 9 * 14, "{}", off.len());
        assert_eq!(on, off);
    }
}

#[cfg(test)]
mod m126_tests {
    use super::*;
    use ruffle_render::backend::Context3D;

    fn tk(op: u8, d: (u16, u8, u8), s1: u64, s2: u64) -> Vec<u8> {
        let mut v = (op as u32).to_le_bytes().to_vec();
        v.extend((d.0 as u32 | (d.1 as u32) << 16 | (d.2 as u32) << 24).to_le_bytes());
        v.extend(s1.to_le_bytes());
        v.extend(s2.to_le_bytes());
        v
    }
    fn sr(reg: u64, ty: u8) -> u64 {
        reg | 0b11_10_01_00u64 << 24 | (ty as u64) << 32
    }
    fn as_s3d(t: &Rc<dyn Texture>) -> Rc<S3dTexture> {
        let a: Rc<dyn Any> = t.clone();
        a.downcast::<S3dTexture>().unwrap()
    }
    /// the M126 switches are process-wide: these tests run one at a time
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    /// end the open GPU session between the two draws (as the backend does before a frame)
    static MID_END: AtomicBool = AtomicBool::new(false);

    /// Run 3's render-to-texture pattern (target cleared opaque, an opaque texture drawn with tex * fc0, alpha blend):
    /// returns the target's tiles after unbinding, and whether the GPU path took the draws.
    fn run3_like(gpu: bool, verify: bool, fc0: [f32; 4], src_alpha: u8, blend: (Context3DBlendFactor, Context3DBlendFactor), feedback: bool, clear: bool) -> (Vec<u8>, u32) {
        M126_GXRTT.store(gpu, Relaxed);
        M126_GXRTT_VERIFY.store(verify, Relaxed);
        let mut ctx = S3dContext::new(Context3DProfile::Baseline);
        ctx.gx = true;
        ctx.back_size = (64, 64);
        let mut vp = vec![0xa0, 1, 0, 0, 0, 0xa1, 0];
        vp.extend(tk(op::M44, (0, 0xf, rt::OUT), sr(0, rt::ATTR), sr(0, rt::CONST)));
        vp.extend(tk(op::MOV, (0, 0xf, rt::VARY), sr(1, rt::ATTR), 0));
        let mut fp = vec![0xa0, 1, 0, 0, 0, 0xa1, 1];
        fp.extend(tk(op::TEX, (0, 0xf, rt::TEMP), sr(0, rt::VARY), 0));
        fp.extend(tk(op::MUL, (0, 0xf, rt::OUT), sr(0, rt::TEMP), sr(0, rt::CONST)));
        let (vpp, fpp) = (parse(&vp).unwrap(), parse(&fp).unwrap());
        let gx = gx_analyse(&fpp);
        ctx.shader = Some(Rc::new(S3dShader { vp: vpp, fp: fpp, gx, id: 7 }));
        let target = ctx.new_texture(32, 16, 1, Context3DTextureFormat::Bgra, true).unwrap();
        let src = ctx.new_texture(16, 8, 1, Context3DTextureFormat::Bgra, false).unwrap();
        let px: Vec<u8> = (0..16 * 8).flat_map(|i: u32| [(i * 37 % 256) as u8, (i * 11 % 256) as u8, (255 - i * 5 % 256) as u8, src_alpha]).collect();
        ctx.process_command(Context3DCommand::CopyBitmapToTexture { source: &px, source_width: 16, source_height: 8, dest: src.clone(), layer: 0 });
        ctx.process_command(Context3DCommand::SetRenderToTexture { texture: target.clone(), enable_depth_and_stencil: false, anti_alias: 0, surface_selector: 0 });
        if clear {
            ctx.process_command(Context3DCommand::Clear { red: 0.0, green: 0.0, blue: 0.0, alpha: 1.0, depth: 1.0, stencil: 0, mask: 0xffff_ffff });
        }
        ctx.textures[0] = Some(if feedback { target.clone() } else { src.clone() });
        ctx.blend = blend;
        // two quads: the whole target (texels 1:1 at 2x) and a small rotated one on top
        let verts: [[f32; 5]; 8] = [
            [-1.0, -1.0, 0.5, 0.0, 1.0], [1.0, -1.0, 0.5, 1.0, 1.0], [1.0, 1.0, 0.5, 1.0, 0.0], [-1.0, 1.0, 0.5, 0.0, 0.0],
            [-0.3, -0.6, 0.4, 0.1, 0.9], [0.5, -0.2, 0.4, 0.9, 0.8], [0.2, 0.7, 0.4, 0.8, 0.1], [-0.6, 0.3, 0.4, 0.2, 0.2],
        ];
        let data: Vec<u32> = verts.iter().flatten().map(|f| f.to_bits()).collect();
        let vb: Rc<dyn VertexBuffer> = Rc::new(S3dVertexBuffer { data: RefCell::new(data), per: 5 });
        ctx.buffers = vec![Some(vb)];
        ctx.attrs[0] = Some(Attr { slot: 0, fmt: Context3DVertexBufferFormat::Float3, offset: 0 });
        ctx.attrs[1] = Some(Attr { slot: 0, fmt: Context3DVertexBufferFormat::Float2, offset: 3 });
        let m: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        for k in 0..4 {
            ctx.vc[k] = [m[k * 4], m[k * 4 + 1], m[k * 4 + 2], m[k * 4 + 3]];
        }
        ctx.fc[0] = fc0;
        let d0 = c::C[c::GXRTT_DRAWS].load(Relaxed);
        ctx.draw(&[0, 1, 2, 0, 2, 3]);
        if MID_END.load(Relaxed) {
            gxrtt_end_open();
        }
        ctx.draw(&[4, 5, 6, 4, 6, 7]);
        let took = c::C[c::GXRTT_DRAWS].load(Relaxed) - d0;
        ctx.process_command(Context3DCommand::SetRenderToBackBuffer);
        let t = as_s3d(&target);
        let tiles = t.gx.borrow().as_ref().map(|b| b.as_slice().to_vec()).unwrap_or_default();
        (tiles, took)
    }

    fn texels(t: &[u8]) -> Vec<[u8; 4]> {
        t.chunks_exact(64).flat_map(|b| (0..16).map(move |i| [b[2 * i + 1], b[32 + 2 * i], b[33 + 2 * i], b[2 * i]])).collect()
    }

    /// Mission 126 (B): the eligible Run 3 pattern goes to the GPU (PC model), the result is opaque and matches the CPU
    /// rasteriser (counted differences reported; the model and the rasteriser may round sampling differently at texel
    /// edges), verify mode measures the same; ineligible draws stay on the CPU and give the CPU result exactly.
    /// Mission 156 (rtpack): an idle target is packed and comes back exactly; its picture can be read while packed; the
    /// block of the longest unused one is offered, never one used in this frame.
    #[test]
    fn m156_idle_target_packed_and_restored() {
        let mut ctx = S3dContext::new(Context3DProfile::Baseline);
        ctx.gx = true;
        let new = |c: &mut S3dContext| c.new_texture(256, 256, 1, Context3DTextureFormat::Bgra, true).unwrap();
        let paint = |t: &Rc<S3dTexture>, k: u8| {
            assert!(t.gx_gpu_target(|d| for (i, b) in d.iter_mut().enumerate() { *b = if i % 97 == 0 { k } else { 255 } }).is_some());
            rtpack_register(t);
        };
        let (a, b) = (as_s3d(&new(&mut ctx)), as_s3d(&new(&mut ctx)));
        paint(&a, 7);
        paint(&b, 9);
        let n = crate::texels::tiled_size(256, 256);
        let now = rtpack_now();
        a.last_use.set(now.wrapping_sub(3000));
        b.last_use.set(now.wrapping_sub(2000));
        assert!(Rc::ptr_eq(&rtpack_victim(n, 1000, false).unwrap(), &a));
        let held = a.gx.borrow().clone();
        assert!(Rc::ptr_eq(&rtpack_victim(n, 1000, false).unwrap(), &b), "a presented frame holds a");
        assert!(Rc::ptr_eq(&rtpack_victim(n, 1000, true).unwrap(), &a));
        drop(held);
        let (tiles, lin) = (a.gx.borrow().as_ref().unwrap().as_slice().to_vec(), a.linear());
        assert_eq!(rtpack_take(&a).unwrap().len(), n);
        assert!(a.gx.borrow().is_none() && a.is_gx() && !a.pending.get());
        assert_eq!(a.linear(), lin);
        assert!(a.restore());
        assert_eq!(a.gx.borrow().as_ref().unwrap().as_slice(), tiles);
        // packed, then drawn into: the new picture, no old texels
        rtpack_take(&a).unwrap();
        paint(&a, 9);
        assert!(a.packed.borrow().is_none());
        assert_eq!(a.linear(), b.linear());
        a.last_use.set(rtpack_now());
        assert!(!rtpack_victim(n, 1000, true).is_some_and(|v| Rc::ptr_eq(&v, &a)));
    }
    #[test]
    fn m126_gxrtt_eligible_and_fallbacks() {
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use Context3DBlendFactor as B;
        let alpha = (B::SourceAlpha, B::OneMinusSourceAlpha);
        let (cpu, n0) = run3_like(false, false, [1.0; 4], 255, alpha, false, true);
        assert_eq!(n0, 0);
        let (gpu, n1) = run3_like(true, false, [1.0; 4], 255, alpha, false, true);
        assert_eq!(n1, 2, "both draws on the GPU");
        assert_eq!(cpu.len(), gpu.len());
        let (a, b) = (texels(&cpu), texels(&gpu));
        assert!(b.iter().all(|p| p[3] == 255));
        let diff = a.iter().zip(&b).filter(|(x, y)| x != y).count();
        let maxd = a.iter().zip(&b).flat_map(|(x, y)| (0..4).map(move |k| (x[k] as i32 - y[k] as i32).abs())).max().unwrap();
        eprintln!("M126 gxrtt PC model vs CPU rasteriser: {diff} of {} texels differ, largest channel difference {maxd}", a.len());
        assert!(diff * 20 <= a.len(), "{diff} of {} texels differ", a.len());
        // verify mode: same result, counts the comparison
        let v0 = c::C[c::GXRTT_VERIFY_TEXELS].load(Relaxed);
        let (gv, nv) = run3_like(true, true, [1.0; 4], 255, alpha, false, true);
        assert_eq!((gv, nv), (gpu.clone(), 2));
        assert!(c::C[c::GXRTT_VERIFY_TEXELS].load(Relaxed) - v0 >= 512);
        // stays on the CPU (and equals the CPU result): translucent source, fc0.a < 1, a destination-alpha blend,
        // sampling its own target, no clear first
        for (k, (fc0, sa, bl, fb, cl)) in [
            ([1.0; 4], 128u8, alpha, false, true),
            ([1.0, 1.0, 1.0, 0.5], 255, alpha, false, true),
            ([1.0; 4], 255, alpha, true, true),
            ([1.0; 4], 255, alpha, false, false),
        ]
        .into_iter()
        .enumerate()
        {
            let (c_, _) = run3_like(false, false, fc0, sa, bl, fb, cl);
            let w0: Vec<u32> = GXRTT_WHY.iter().map(|a| a.load(Relaxed)).collect();
            let (g_, n) = run3_like(true, false, fc0, sa, bl, fb, cl);
            let w1: Vec<u32> = GXRTT_WHY.iter().zip(&w0).map(|(a, b)| a.load(Relaxed) - b).collect();
            eprintln!("M126 gxrtt case {k}: reasons {w1:?}");
            assert_eq!(n, 0, "case {k} must stay on the CPU");
            assert_eq!(c_, g_, "case {k}");
        }
        M126_GXRTT_VERIFY.store(false, Relaxed);
        M126_GXRTT.store(true, Relaxed);
        // a destination-alpha blend on an opaque target is exact on the GPU (dst alpha 1)
        let (cd, _) = run3_like(false, false, [1.0; 4], 255, (B::DestinationAlpha, B::Zero), false, true);
        let (gd, nd) = run3_like(true, false, [1.0; 4], 255, (B::DestinationAlpha, B::Zero), false, true);
        assert_eq!(nd, 2);
        let dd = texels(&cd).iter().zip(&texels(&gd)).filter(|(x, y)| x != y).count();
        assert!(dd * 20 <= 512, "{dd}");
        M126_GXRTT.store(true, Relaxed);
        assert!(GXRTT_WHY[why::ALPHA].load(Relaxed) > 0, "{:?}", GXRTT_WHY.iter().map(|a| a.load(Relaxed)).collect::<Vec<_>>());
        assert!(GXRTT_WHY[why::FEEDBACK].load(Relaxed) > 0 && GXRTT_WHY[why::NOT_CLEARED].load(Relaxed) > 0);
    }

    /// Mission 126 (B): a session ended from outside (a frame) between two draws: the first draw's texels are copied, the
    /// second draw falls back to the CPU rasteriser (target not cleared again), the result matches the CPU path.
    #[test]
    fn m126_session_ended_by_a_frame() {
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use Context3DBlendFactor as B;
        let alpha = (B::SourceAlpha, B::OneMinusSourceAlpha);
        let (cpu, _) = run3_like(false, false, [1.0; 4], 255, alpha, false, true);
        MID_END.store(true, Relaxed);
        let w0 = GXRTT_WHY[why::NOT_CLEARED].load(Relaxed);
        let (gpu, n) = run3_like(true, false, [1.0; 4], 255, alpha, false, true);
        MID_END.store(false, Relaxed);
        assert_eq!(n, 1, "first draw on the GPU, second on the CPU");
        assert!(GXRTT_WHY[why::NOT_CLEARED].load(Relaxed) > w0);
        assert!(!gxrtt_open());
        let diff = texels(&cpu).iter().zip(&texels(&gpu)).filter(|(x, y)| x != y).count();
        assert!(diff * 20 <= 512, "{diff}");
    }

    /// Mission 126 (B): a deferred clear with no draw after it is applied by the CPU (same tiles as with the GPU path off).
    #[test]
    fn m126_deferred_clear_applied_on_unbind() {
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let run = |on: bool| {
            M126_GXRTT.store(on, Relaxed);
            let mut ctx = S3dContext::new(Context3DProfile::Baseline);
            ctx.gx = true;
            let t = ctx.new_texture(16, 8, 1, Context3DTextureFormat::Bgra, true).unwrap();
            ctx.process_command(Context3DCommand::SetRenderToTexture { texture: t.clone(), enable_depth_and_stencil: false, anti_alias: 0, surface_selector: 0 });
            ctx.process_command(Context3DCommand::Clear { red: 0.25, green: 0.5, blue: 0.75, alpha: 1.0, depth: 1.0, stencil: 0, mask: 0xffff_ffff });
            ctx.process_command(Context3DCommand::SetRenderToBackBuffer);
            let s = as_s3d(&t);
            let v = s.gx.borrow().as_ref().unwrap().as_slice().to_vec();
            (v, s.opaque.get())
        };
        let a = run(false);
        let b = run(true);
        M126_GXRTT.store(true, Relaxed);
        assert_eq!(a, b);
        assert!(b.1);
    }
}
