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
    pub const N: usize = 21;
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
fn inv<R>(f: impl FnOnce(&mut Inventory) -> R) -> R {
    let mut g = INV.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Default::default))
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
    Ok(Program { fragment, version, ins, varyings, fast, writes_depth })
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
}
impl S3dTexture {
    /// Mission 118: runs `f` on the writable tiles (a copy when a frame still holds the current ones). None = no tiles
    /// or no memory for the copy (counted).
    fn gx_write<R>(&self, f: impl FnOnce(&mut [u8]) -> R) -> Option<R> {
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
        Rc::get_mut(rc).map(|b| f(b.as_mut_slice()))
    }
    /// Face 0..faces as plain RGBA rows (a copy for GX textures).
    fn linear(&self) -> Vec<u8> {
        if let Some(b) = self.gx.borrow().as_ref() {
            let mut out = vec![0u8; (self.w * self.h * 4) as usize];
            crate::texels::untile_rgba8(b.as_slice(), self.w, self.h, &mut out);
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

    fn process_command(&mut self, command: Context3DCommand<'_>) {
        CMDS[Self::cmd_index(&command)].fetch_add(1, Relaxed);
        use Context3DCommand as C;
        match command {
            C::Clear { red, green, blue, alpha, depth, stencil, mask } => {
                let col = [red, green, blue, alpha].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
                if self.gx {
                    // Mission 118: the back buffer is the GPU's: a clear operation in the frame; a render-to-texture
                    // target is cleared here (its tiles, and its CPU depth / stencil)
                    if let Some((tex, _face, tg)) = &mut self.rtt {
                        if mask & 1 != 0 {
                            if tex.gx.borrow().is_some() {
                                let tw = tex.w;
                                let th = tex.h;
                                let _ = tex.gx_write(|d| {
                                    for y in 0..th {
                                        for x in 0..tw {
                                            crate::s3dgx::tiled_put(d, tw, x, y, col);
                                        }
                                    }
                                });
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
                        self.rtt = None;
                        let n = (w * h) as usize;
                        let (depth, stencil) = if enable_depth_and_stencil {
                            (try_vec(n, 1.0f32).unwrap_or_default(), try_vec(n, 0u8).unwrap_or_default())
                        } else {
                            (Vec::new(), Vec::new())
                        };
                        // (a refused depth buffer draws without depth/stencil; counted in ALLOC_REFUSED)
                        let depth_ok = depth.len() == n && stencil.len() == n;
                        let tg = Target { w, h, color: Vec::new(), depth: if depth_ok { depth } else { Vec::new() }, stencil: if depth_ok { stencil } else { Vec::new() } };
                        self.rtt = Some((t, surface_selector.min(5), tg));
                    }
                }
            }
            C::SetRenderToBackBuffer => self.rtt = None,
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
                    let list: Vec<u16> = idx.get(first_index..end).map(|s| s.to_vec()).unwrap_or_default();
                    drop(idx);
                    self.draw(&list);
                }
            }
            C::SetVertexBufferAt { index, buffer, buffer_offset } => {
                let i = index as usize;
                if i < 8 {
                    self.attrs[i] = buffer.map(|(b, fmt)| {
                        note(|v| &mut v.formats, format!("{fmt:?}"));
                        let slot = self.buffers.iter().position(|x| x.as_ref().is_some_and(|x| Rc::ptr_eq(x, &b))).unwrap_or_else(|| {
                            self.buffers.push(Some(b));
                            self.buffers.len() - 1
                        });
                        Attr { slot, fmt, offset: buffer_offset as usize }
                    });
                    // forget buffers no attribute uses any more
                    let used: Vec<usize> = self.attrs.iter().flatten().map(|a| a.slot).collect();
                    for (k, b) in self.buffers.iter_mut().enumerate() {
                        if !used.contains(&k) {
                            *b = None;
                        }
                    }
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
                note(|i| &mut i.culling, format!("{face:?}"));
            }
            C::CopyBitmapToTexture { source, source_width, source_height, dest, layer } => {
                let any: Rc<dyn Any> = dest;
                if let Ok(t) = any.downcast::<S3dTexture>() {
                    if t.gx.borrow().is_some() {
                        // Mission 118: straight into the GX tiles
                        let (tw, th) = (t.w as usize, t.h as usize);
                        let (sw, sh) = (source_width as usize, source_height as usize);
                        let _ = t.gx_write(|d| {
                            for y in 0..sh.min(th) {
                                for x in 0..sw.min(tw) {
                                    let o = (y * sw + x) * 4;
                                    if let Some(px) = source.get(o..o + 4) {
                                        crate::s3dgx::tiled_put(d, tw as u32, x as u32, y as u32, [px[0], px[1], px[2], px[3]]);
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
                    let (sw, sh) = (source_width as usize, source_height as usize);
                    for y in 0..sh.min(th) {
                        let s = &source[y * sw * 4..(y * sw + sw.min(tw)) * 4];
                        let o = base + y * tw * 4;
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
                note(|i| &mut i.depth, format!("{pass_compare_mode:?} write {depth_mask}"));
            }
            C::SetBlendFactors { source_factor, destination_factor } => {
                self.blend = (source_factor, destination_factor);
                note(|i| &mut i.blends, format!("{source_factor:?}/{destination_factor:?}"));
            }
            C::SetSamplerStateAt { sampler, wrap, filter } => {
                let f = match filter {
                    Context3DTextureFilter::Nearest => 0,
                    _ => 1,
                };
                note(|i| &mut i.samplers, format!("{wrap:?} {filter:?}"));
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
            let _ = self.gxf.verts.try_reserve_exact(f.verts.len());
            let _ = self.gxf.ops.try_reserve_exact(f.ops.len());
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
            return Ok(Rc::new(S3dTexture { w, h, faces, data: RefCell::new(Vec::new()), gx: RefCell::new(Some(Rc::new(b))), gx_dirty: Cell::new(true) }));
        }
        Ok(Rc::new(S3dTexture { w, h, faces, data: RefCell::new(data), gx: RefCell::new(None), gx_dirty: Cell::new(false) }))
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
        let bufs: Vec<Option<Rc<S3dVertexBuffer>>> = self
            .buffers
            .iter()
            .map(|b| b.clone().and_then(|b| { let a: Rc<dyn Any> = b; a.downcast::<S3dVertexBuffer>().ok() }))
            .collect();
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
        let datas: Vec<Option<std::cell::Ref<'_, Vec<u32>>>> = bufs.iter().map(|b| b.as_ref().map(|b| b.data.borrow())).collect();
        let pers: Vec<usize> = bufs.iter().map(|b| b.as_ref().map_or(0, |b| b.per)).collect();
        let mut nverts = 0u32;
        for &ix in list {
            let ix = ix as usize;
            if self.vstamp[ix] == self.stamp {
                continue;
            }
            self.vstamp[ix] = self.stamp;
            nverts += 1;
            let mut va = [[0.0f32, 0.0, 0.0, 1.0]; 8];
            for (k, a) in self.attrs.iter().enumerate() {
                let Some(a) = a else { continue };
                let (Some(Some(d)), per) = (datas.get(a.slot), pers[a.slot]) else { continue };
                let base = ix * per + a.offset;
                let n = match a.fmt {
                    Context3DVertexBufferFormat::Float1 => 1,
                    Context3DVertexBufferFormat::Float2 => 2,
                    Context3DVertexBufferFormat::Float3 => 3,
                    Context3DVertexBufferFormat::Float4 => 4,
                    Context3DVertexBufferFormat::Bytes4 => 0,
                };
                if n == 0 {
                    let w = d.get(base).copied().unwrap_or(0).to_le_bytes();
                    va[k] = [w[0] as f32 / 255.0, w[1] as f32 / 255.0, w[2] as f32 / 255.0, w[3] as f32 / 255.0];
                } else {
                    for j in 0..n {
                        va[k][j] = f32::from_bits(d.get(base + j).copied().unwrap_or(0));
                    }
                }
            }
            let mut o = VOut::default();
            run_vertex(&sh.vp, &va, &self.vc, &mut o);
            self.vout[ix] = o;
        }
        drop(datas);
        cnt(c::VERTS, nverts);
        #[cfg(not(target_os = "rvl-ios"))]
        cnt(c::VERTEX_US, t0.elapsed().as_micros() as u32);
        #[cfg(not(target_os = "rvl-ios"))]
        let t1 = std::time::Instant::now();
        let nv = sh.vp.varyings.max(sh.fp.varyings).min(MAX_V);
        if self.gx {
            let vout = std::mem::take(&mut self.vout);
            if self.rtt.is_some() {
                self.gx_draw_rtt(list, &sh, &vout, nv);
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
                    Some(Sampler { data, w: *w, h: *h, faces: *f, over: self.sampler_override[k] })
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
}
fn gx_analyse(fp: &Program) -> GxProg {
    use crate::s3dgx::c as gc;
    let mut g = GxProg::default();
    let mut ntex = 0;
    for i in &fp.ins {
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
fn gx_vertex(fp: &Program, fc: &[V4], gp: &GxProg, textured: bool, p: V4, v: &[V4; MAX_V], bw: f32, bh: f32) -> Result<GV, usize> {
    use crate::s3dgx::c as gc;
    let iw = 1.0 / p[3];
    let mut g = GV { x: (p[0] * iw * 0.5 + 0.5) * bw, y: (0.5 - p[1] * iw * 0.5) * bh, z: p[2] * iw, iw, ..Default::default() };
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

/// Barycentric n x n subdivision of a clip-space triangle (exact for every vertex attribute: clip space is linear).
fn subdivide(t: &[CV; 3], n: usize, nv: usize, out: &mut Vec<[CV; 3]>) {
    let at = |i: usize, j: usize| {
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
    };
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
        use crate::s3dgx::{self as g, c as gc, P3d, V3d};
        let gp = sh.gx;
        if gp.bad != 0 {
            g::cnt(gp.bad as usize, 1);
            return;
        }
        let (bw, bh) = self.back_size;
        if bw == 0 || bh == 0 {
            return;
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
                let Some(buf) = t.gx.borrow().clone() else {
                    g::cnt(gc::NO_TEX_KIND, 1);
                    return;
                };
                let (wrap, filter) = match self.sampler_override.get(s as usize).copied().flatten() {
                    Some(o) => (o.wrap, o.filter),
                    None => (if smp.wrap != 0 { 3 } else { 0 }, if smp.filter != 0 { 1 } else { 0 }),
                };
                if wrap != 0 && !(t.w.is_power_of_two() && t.h.is_power_of_two()) {
                    g::cnt(gc::NO_TEX_KIND, 1);
                    return;
                }
                p.tex = buf.as_ptr();
                p.tex_w = t.w as u16;
                p.tex_h = t.h as u16;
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
        if self.back_depth {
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
            g::cnt(gc::AP_CMASK, 1);
        }
        p.cmask = rgb as u8;
        let (bs, bd, ok) = gx_blend(self.blend);
        if !ok {
            g::cnt(gc::AP_BLEND, 1);
        }
        p.bsrc = bs;
        p.bdst = bd;
        let plain_stencil = |s: &Stencil| matches!(s.compare, Context3DCompareMode::Always) && [s.pass, s.depth_fail, s.fail].iter().all(|a| matches!(a, Context3DStencilAction::Keep));
        if !(plain_stencil(&self.stencil_front) && plain_stencil(&self.stencil_back)) {
            g::cnt(gc::AP_STENCIL, 1);
        }
        if self.scissor.is_some() {
            g::cnt(gc::AP_SCISSOR, 1);
        }
        if subdiv {
            g::cnt(gc::SUBDIV, 1);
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
                return;
            }
            gst.resize(vout.len(), 0);
            cache.resize(vout.len(), GV::default());
        }
        let stamp = self.stamp;
        let (cull, front_cw) = (self.culling, FRONT_CW.load(Relaxed));
        let mut kil_ref: Option<(f32, f32)> = None;
        let mut fail: Option<usize> = None;
        let mut clamped = false;
        let mut subs: Vec<[CV; 3]> = Vec::new();
        let mut a: Vec<CV> = Vec::with_capacity(9);
        let mut b: Vec<CV> = Vec::with_capacity(9);
        let mut poly: Vec<GV> = Vec::with_capacity(9);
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
                let (c0, c1) = if textured {
                    (v.m.map(|x| unit_u8(x, clamped)), v.a.map(|x| unit_u8(x, clamped)))
                } else {
                    (v.a.map(|x| unit_u8(x, clamped)), [0; 4])
                };
                out.push(V3d { x: v.x, y: v.y, z: g::zv(v.z), s: v.uv[0] * q, t: v.uv[1] * q, q, c0, c1 });
            }
        };
        for t in list.chunks_exact(3) {
            if fail.is_some() {
                break;
            }
            let cv = |i: u16| CV { p: vout[i as usize].pos, v: vout[i as usize].v };
            let tri = [cv(t[0]), cv(t[1]), cv(t[2])];
            let inside = tri.iter().all(|c| {
                let p = c.p;
                p[3] > 1e-6 && p[2] >= 0.0 && p[2] <= p[3] && p[0].abs() <= p[3] && p[1].abs() <= p[3]
            });
            if inside && !subdiv {
                let mut gv = [GV::default(); 3];
                for k in 0..3 {
                    let ix = t[k] as usize;
                    if gst[ix] != stamp {
                        match gx_vertex(fp, &self.fc, &gp, textured, tri[k].p, &tri[k].v, fbw, fbh) {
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
            subs.clear();
            if subdiv {
                subdivide(&tri, g::SUBDIV, nv, &mut subs);
            } else {
                subs.push(tri);
            }
            for st in &subs {
                a.clear();
                a.extend_from_slice(st);
                clip_poly(&a, &mut b, |p| p[2], nv);
                clip_poly(&b, &mut a, |p| p[3] - p[2], nv);
                clip_poly(&a, &mut b, |p| p[3] - p[0], nv);
                clip_poly(&b, &mut a, |p| p[3] + p[0], nv);
                clip_poly(&a, &mut b, |p| p[3] - p[1], nv);
                clip_poly(&b, &mut a, |p| p[3] + p[1], nv);
                a.retain(|c| c.p[3] > 1e-6);
                if a.len() < 3 {
                    continue;
                }
                poly.clear();
                for c in &a {
                    match gx_vertex(fp, &self.fc, &gp, textured, c.p, &c.v, fbw, fbh) {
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
        if let Some(e) = fail {
            g::cnt(e, 1);
            self.gout = out;
            return;
        }
        if clamped {
            g::cnt(gc::AP_CLAMP, 1);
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
            return;
        }
        let f = &mut self.gxf;
        if f.verts.len() + out.len() > g::MAX_FRAME_VERTS || f.verts.try_reserve(out.len()).is_err() || f.ops.try_reserve(1).is_err() {
            g::cnt(gc::NO_LIMIT, 1);
            self.gout = out;
            return;
        }
        let first = f.verts.len() as u32;
        f.verts.extend_from_slice(&out);
        f.ops.push(g::Op::Draw { p, first, n: out.len() as u32 });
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
    }

    /// Mission 118: a draw into a render-to-texture target on the GX path: the CPU rasteriser, on plain-RGBA copies of
    /// the target and the sampled textures (render-to-texture is rare), then written back as tiles.
    fn gx_draw_rtt(&mut self, list: &[u16], sh: &S3dShader, vout: &[VOut], nv: usize) {
        crate::s3dgx::cnt(crate::s3dgx::c::RTT_CPU, 1);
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
            .collect();
        let lin: Vec<Option<(Vec<u8>, u32, u32, u32)>> = textures.iter().map(|t| t.as_ref().map(|t| (t.linear(), t.w, t.h, t.faces))).collect();
        let samplers: Vec<Option<Sampler<'_>>> = (0..8)
            .map(|k| lin.get(k).and_then(|l| l.as_ref()).map(|(d, w, h, f)| Sampler { data: d.as_slice(), w: *w, h: *h, faces: *f, over: self.sampler_override[k] }))
            .collect();
        let Some((tex, face, tg)) = &mut self.rtt else { return };
        let (w, h) = (tex.w, tex.h);
        let len = (w * h * 4) as usize;
        let drawn;
        if tex.gx.borrow().is_some() {
            let mut col = tex.linear();
            drawn = raster_list(list, vout, &st, &sh.fp, &self.fc, &samplers, &mut col, w, h, &mut tg.depth, &mut tg.stencil);
            let _ = tex.gx_write(|d| crate::texels::tile_rgba8(&col, w, h, (w * 4) as usize, d));
        } else {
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

fn run_vertex(p: &Program, va: &[V4; 8], vc: &[V4], o: &mut VOut) {
    let mut r = Regs { attr: va, cons: vc, temp: [[0.0; 4]; MAX_T], vary: [[0.0; 4]; MAX_V], out: [0.0, 0.0, 0.0, 1.0], depth: None, fixed: None, uv: [0.0; 4], kil: None };
    exec(p, &mut r, &[]);
    o.pos = r.out;
    o.v = r.vary;
}

fn texel(s: &Sampler<'_>, face: u32, x: i32, y: i32, wrap: u8) -> V4 {
    let (w, h) = (s.w as i32, s.h as i32);
    let x = if wrap & 1 != 0 { x.rem_euclid(w) } else { x.clamp(0, w - 1) };
    let y = if wrap & 2 != 0 { y.rem_euclid(h) } else { y.clamp(0, h - 1) };
    let o = ((face as usize * s.h as usize + y as usize) * s.w as usize + x as usize) * 4;
    match s.data.get(o..o + 4) {
        Some(p) => [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0],
        None => [0.0; 4],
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
        return texel(s, face, fx.floor() as i32, fy.floor() as i32, wrap);
    }
    let (gx, gy) = (fx - 0.5, fy - 0.5);
    let (x0, y0) = (gx.floor(), gy.floor());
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
            cnt(c::CLIPPED, 1);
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
            if raster_tri([&a[0], &a[k], &a[k + 1]], st, fp, fc, samplers, color, w, h, depth, stencil) {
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
    h: u32, depth: &mut [f32], stencil: &mut [u8],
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
    let mut regs = Regs { attr: &[], cons: fc, temp: [[0.0; 4]; MAX_T], vary: [[0.0; 4]; MAX_V], out: [0.0; 4], depth: None, fixed: None, uv: [0.0; 4], kil: None };
    let mut frags = 0u32;
    let (sf, df) = st.blend;
    let plain_blend = matches!(sf, Context3DBlendFactor::One) && matches!(df, Context3DBlendFactor::Zero);
    let span = (bx1 - bx0) as i64;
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
                for j in 0..nv_used {
                    for c in 0..4 {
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
                let o = pix * 4;
                let dst_px = &mut color[o..o + 4];
                let out = if plain_blend {
                    src
                } else {
                    let d = [dst_px[0] as f32 / 255.0, dst_px[1] as f32 / 255.0, dst_px[2] as f32 / 255.0, dst_px[3] as f32 / 255.0];
                    let (fs, fd) = (factor(sf, src, d), factor(df, src, d));
                    [0, 1, 2, 3].map(|c| (src[c] * fs[c] + d[c] * fd[c]).clamp(0.0, 1.0))
                };
                for c in 0..4 {
                    if st.color_mask[c] {
                        dst_px[c] = (out[c] * 255.0 + 0.5) as u8;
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
