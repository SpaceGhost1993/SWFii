//! Mission 129 (K1, vjit): AGAL programs compiled to PowerPC. Since Mission 155 (G1) ON by default: every compiled program
//! is first run against the interpreter on this console and used only if all results are the same bits (s3d::vjit_proven).
//! Off: SD:/wiiflash/m155-shader-off.txt (Developer Settings); PC: WIIFLASH_M155_SHADER_OFF.
//!
//! Why: the whole-route Dolphin profile of M128 (JIT on) puts `s3d::exec_fast` at 11.2 % of all samples, almost all of
//! it the per-vertex run of two vertex programs (m44 + a one-lane fog chain, 98.5 % of 19 M vertices). The decoded
//! interpreter spends ~100 instructions per AGAL instruction on operand lookup (register kind, bounds, swizzle) that
//! is fixed for the whole program.
//!
//! What: a straight-line vertex program (no if/else/kil/tex, no indirect constants) whose opcodes are all in the
//! subset below is translated once, when the program is uploaded, into a leaf PowerPC function
//! `f(file: *mut f32 /* r3 */, consts: *const f32 /* r4 */, one: *const f32 /* r5 */)` that does exactly what
//! `exec_fast` does on the same register file (`FastRegs::f`): every lane is the same single-precision operation on
//! the same operands in the same order (fmuls/fadds/fsubs/fdivs = what rustc emits for the f32 code), all source
//! lanes of an instruction are read before its destination is written, masked lanes are left as they are, and a
//! constant beyond the constant file reads zero (the file's zero slot). So the results are bit-identical; the
//! differential tests below run the generated code (PC: in `emulate`, an interpreter of exactly the emitted
//! instruction forms) against `exec_fast` on random programs and registers.
//!
//! Subset: mov add sub mul div rcp neg abs dp3 dp4 m33 m34 m44 (+ tex/kil of the fixed-texel fragment evaluation). Uses f0..f13 (volatile) and r3..r5 only; no stack
//! frame, no calls. Code: per program, owned by the program (freed with it); total bounded by `MAX_TOTAL`.
use crate::s3d::{FIns, F_LEN, F_ZERO_SLOT};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(false);
/// Mission 155 (G1): on unless m155-shader-off.txt (src/m155.rs; read before src/m129.rs sets ON).
pub static DEFAULT: AtomicBool = AtomicBool::new(false);
/// Mission 155 (G1): compiled programs that passed the check on this machine / that differed (then all are off).
pub static PROVEN: AtomicU32 = AtomicU32::new(0);
pub static DIFFERENT: AtomicU32 = AtomicU32::new(0);
/// Programs compiled / not compiled (unsupported shape) / refused (budget), code bytes, native vertex runs.
pub static COMPILED: AtomicU32 = AtomicU32::new(0);
pub static UNSUPPORTED: AtomicU32 = AtomicU32::new(0);
pub static OVER_BUDGET: AtomicU32 = AtomicU32::new(0);
pub static CODE_BYTES: AtomicU32 = AtomicU32::new(0);
pub static RUNS: AtomicU32 = AtomicU32::new(0);
/// Mission 129 (K2, default on, m129-trivreject-off.txt): the GX path's clipper rejects a triangle without copying its
/// corners when it lies wholly outside the first clip plane it would cut (see s3d.rs `clip_rejects`); count of them.
pub static TRIV: AtomicBool = AtomicBool::new(true);
pub static TRIV_REJECTED: AtomicU32 = AtomicU32::new(0);
/// Upper bound on live generated code (all programs).
pub const MAX_TOTAL: u32 = 256 * 1024;

pub fn line() -> String {
    format!(
        "vjit {}: programs {} (checked equal {}, different {}, not eligible {}, over budget {}), code {} bytes, vertices {} | trivreject {}: triangles {}",
        if ON.load(Relaxed) { "ON" } else { "off" },
        COMPILED.load(Relaxed),
        PROVEN.load(Relaxed),
        DIFFERENT.load(Relaxed),
        UNSUPPORTED.load(Relaxed),
        OVER_BUDGET.load(Relaxed),
        CODE_BYTES.load(Relaxed),
        RUNS.load(Relaxed),
        if TRIV.load(Relaxed) { "on" } else { "off" },
        TRIV_REJECTED.load(Relaxed)
    )
}

/// S3dContext::vc / fc length (MAX_VC, MAX_FC): the generated code may read any constant below it (callers check).
pub const MAX_CONST: usize = 256;
/// The third argument (r5): constants and the fixed-texel interface of a fragment evaluation (`gx_eval_fast`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Aux {
    pub one: [f32; 4],
    /// `tex` returns this (fixed texel)
    pub texel: [f32; 4],
    /// the last `tex` coordinate (FastRegs::uv)
    pub uv: [f32; 4],
    /// `kil` operand (lane 0 of its source) and 1.0 when a kil ran (FastRegs::kil = Some)
    pub kil: f32,
    pub kilset: f32,
    pub pad: [f32; 2],
}
impl Aux {
    pub fn new() -> Self {
        Aux { one: [1.0; 4], texel: [0.0; 4], uv: [0.0; 4], kil: 0.0, kilset: 0.0, pad: [0.0; 2] }
    }
}
const AUX_TEXEL: i32 = 16;
const AUX_UV: i32 = 32;
const AUX_KIL: i32 = 48;
const AUX_KILSET: i32 = 52;

mod op {
    pub use crate::s3d::op::*;
}

// --- PowerPC encodings (the only forms emitted) ---
const R_FILE: u32 = 3;
const R_CONS: u32 = 4;
const R_ONE: u32 = 5;
fn d_form(opc: u32, rt: u32, ra: u32, d: i32) -> u32 {
    (opc << 26) | (rt << 21) | (ra << 16) | (d as u32 & 0xffff)
}
fn lfs(ft: u32, d: i32, ra: u32) -> u32 {
    d_form(48, ft, ra, d)
}
fn stfs(fs: u32, d: i32, ra: u32) -> u32 {
    d_form(52, fs, ra, d)
}
/// opcode 59 A-form: fdivs 18, fsubs 20, fadds 21, fmuls 25 (frc field)
fn a59(xo: u32, t: u32, a: u32, b: u32, c: u32) -> u32 {
    (59 << 26) | (t << 21) | (a << 16) | (b << 11) | (c << 6) | (xo << 1)
}
fn fadds(t: u32, a: u32, b: u32) -> u32 {
    a59(21, t, a, b, 0)
}
fn fsubs(t: u32, a: u32, b: u32) -> u32 {
    a59(20, t, a, b, 0)
}
fn fmuls(t: u32, a: u32, c: u32) -> u32 {
    a59(25, t, a, 0, c)
}
fn fdivs(t: u32, a: u32, b: u32) -> u32 {
    a59(18, t, a, b, 0)
}
/// opcode 63 X-form: fneg 40, fmr 72, fabs 264
fn x63(xo: u32, t: u32, b: u32) -> u32 {
    (63 << 26) | (t << 21) | (b << 11) | (xo << 1)
}
fn fneg(t: u32, b: u32) -> u32 {
    x63(40, t, b)
}
fn fabs(t: u32, b: u32) -> u32 {
    x63(264, t, b)
}
const BLR: u32 = 0x4e80_0020;

/// Generated code of one program.
pub struct VCode {
    words: Vec<u32>,
}
impl Drop for VCode {
    fn drop(&mut self) {
        CODE_BYTES.fetch_sub(self.words.len() as u32 * 4, Relaxed);
    }
}
impl std::fmt::Debug for VCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VCode({} words)", self.words.len())
    }
}

/// Where a source lane lives: (base register, byte offset).
fn src_lane(s: &crate::s3d::FSrc, lane: usize) -> Option<(u32, i32)> {
    let c = (s.swz[lane] & 3) as i32;
    match s.k {
        0 => Some((R_FILE, ((s.idx as usize & (F_LEN - 1)) as i32 * 4 + c) * 4)),
        1 => {
            if (s.idx as usize) < MAX_CONST {
                Some((R_CONS, (s.idx as i32 * 4 + c) * 4))
            } else {
                // exec_fast: a constant beyond the file reads [0; 4]
                Some((R_FILE, (F_ZERO_SLOT as i32 * 4 + c) * 4))
            }
        }
        _ => None,
    }
}

/// Translate a vertex program (`fragment` false) or a fragment program for the fixed-texel evaluation of the GX path
/// (`fragment` true: `tex` returns Aux::texel and records its coordinate, `kil` records its operand, as exec_fast with
/// `fixed`), or None when it is outside the subset (conditionals, indirect constants, depth output, other opcodes).
pub fn compile(ins: &[FIns], fragment: bool) -> Option<VCode> {
    let mut w: Vec<u32> = Vec::new();
    w.try_reserve_exact(ins.len() * 24 + 1).ok()?; // Mission 155.1 (D1): no room = the program stays interpreted
    for i in ins {
        let ld = |w: &mut Vec<u32>, f: u32, s: &crate::s3d::FSrc, lane: usize| -> Option<()> {
            let (r, d) = src_lane(s, lane)?;
            w.push(lfs(f, d, r));
            Some(())
        };
        // destination: k 1 = file slot (masked lanes), k 0 = no write (the op still has no side effect), k 2 (depth)
        // does not occur in a vertex program we accept
        if i.d.k == 2 {
            return None;
        }
        let mask = if i.d.k == 1 { i.d.mask & 0xf } else { 0 };
        // results: lane l in f(l) (0..3); scratch f4..f13
        let mut lanes_done = [false; 4];
        match i.op {
            op::MOV | op::ADD | op::SUB | op::MUL | op::DIV | op::RCP | op::NEG | op::ABS => {
                if i.s1.k == 2 || i.s2[0].k == 2 {
                    return None;
                }
                for l in 0..4 {
                    if mask >> l & 1 == 0 {
                        continue;
                    }
                    let t = l as u32;
                    ld(&mut w, 4, &i.s1, l)?;
                    match i.op {
                        op::MOV => w.push(fadd_move(t, 4)),
                        op::NEG => w.push(fneg(t, 4)),
                        op::ABS => w.push(fabs(t, 4)),
                        op::RCP => {
                            w.push(lfs(5, 0, R_ONE)); // Aux::one
                            w.push(fdivs(t, 5, 4));
                        }
                        _ => {
                            ld(&mut w, 5, &i.s2[0], l)?;
                            w.push(match i.op {
                                op::ADD => fadds(t, 4, 5),
                                op::SUB => fsubs(t, 4, 5),
                                op::MUL => fmuls(t, 4, 5),
                                _ => fdivs(t, 4, 5),
                            });
                        }
                    }
                    lanes_done[l] = true;
                }
            }
            op::DP3 | op::DP4 => {
                if i.s1.k == 2 || i.s2[0].k == 2 {
                    return None;
                }
                if mask != 0 {
                    let n = if i.op == op::DP3 { 3 } else { 4 };
                    dot(&mut w, 0, &i.s1, &i.s2[0], n)?;
                    for l in 0..4 {
                        if mask >> l & 1 != 0 {
                            if l != 0 {
                                w.push(fadd_move(l as u32, 0));
                            }
                            lanes_done[l] = true;
                        }
                    }
                }
            }
            op::TEX if fragment => {
                if i.s1.k == 2 {
                    return None;
                }
                // FastRegs::uv = the whole swizzled source; result = the fixed texel (masked write below)
                for l in 0..4 {
                    ld(&mut w, 4 + l as u32, &i.s1, l)?;
                }
                for l in 0..4 {
                    w.push(stfs(4 + l as u32, AUX_UV + l as i32 * 4, R_ONE));
                }
                for l in 0..4 {
                    if mask >> l & 1 != 0 {
                        w.push(lfs(l as u32, AUX_TEXEL + l as i32 * 4, R_ONE));
                        lanes_done[l] = true;
                    }
                }
            }
            op::KIL if fragment => {
                if i.s1.k == 2 {
                    return None;
                }
                // exec_fast with a fixed texel: kil = Some(a.x), nothing written
                ld(&mut w, 4, &i.s1, 0)?;
                w.push(stfs(4, AUX_KIL, R_ONE));
                w.push(lfs(5, 0, R_ONE));
                w.push(stfs(5, AUX_KILSET, R_ONE));
                continue;
            }
            op::M33 | op::M34 | op::M44 => {
                if i.s1.k == 2 || i.s2.iter().any(|s| s.k == 2) {
                    return None;
                }
                let (rows, n) = match i.op {
                    op::M33 => (3, 3),
                    op::M34 => (3, 4),
                    _ => (4, 4),
                };
                // Mission 155 (G1): the vector is loaded once (f4..f7) and the rows advance together (row l sums in f(l),
                // its next factor in f(8+l)), so no result is used right after it was started. Every row still does
                // a.x*r.x + a.y*r.y + .. in dp3/dp4's order with the same single-precision operations.
                for k in 0..n {
                    ld(&mut w, 4 + k as u32, &i.s1, k)?;
                }
                let on = |l: usize| mask >> l & 1 != 0;
                for k in 0..n {
                    for l in (0..rows).filter(|&l| on(l)) {
                        ld(&mut w, 8 + l as u32, &i.s2[l], k)?;
                    }
                    for l in (0..rows).filter(|&l| on(l)) {
                        let (t, r) = (l as u32, 8 + l as u32);
                        w.push(fmuls(if k == 0 { t } else { r }, 4 + k as u32, r));
                    }
                    for l in (0..rows).filter(|&l| k > 0 && on(l)) {
                        w.push(fadds(l as u32, l as u32, 8 + l as u32));
                    }
                }
                for l in (0..4).filter(|&l| on(l)) {
                    if l >= rows {
                        // m33/m34: lane 3 = 0.0
                        w.push(lfs(l as u32, (F_ZERO_SLOT as i32 * 4) * 4, R_FILE));
                    }
                    lanes_done[l] = true;
                }
            }
            _ => return None,
        }
        // all sources were read above (into f0..f3 / scratch) before any store: write the masked lanes
        if i.d.k == 1 {
            let base = (i.d.idx as usize & (F_LEN - 1)) as i32 * 16;
            for l in 0..4 {
                if lanes_done[l] {
                    w.push(stfs(l as u32, base + l as i32 * 4, R_FILE));
                }
            }
        }
    }
    w.push(BLR);
    let bytes = w.len() as u32 * 4;
    if CODE_BYTES.load(Relaxed) + bytes > MAX_TOTAL {
        OVER_BUDGET.fetch_add(1, Relaxed);
        return None;
    }
    CODE_BYTES.fetch_add(bytes, Relaxed);
    #[cfg(target_os = "rvl-ios")]
    unsafe {
        wiiflash_m128_codesync(w.as_mut_ptr() as *mut u8, bytes);
    }
    COMPILED.fetch_add(1, Relaxed);
    Some(VCode { words: w })
}

/// fmr (a register copy: the same bits, as exec_fast's plain copy of an f32)
fn fadd_move(t: u32, b: u32) -> u32 {
    x63(72, t, b)
}

/// t = a.x*b.x + a.y*b.y + a.z*b.z (+ a.w*b.w), left to right as `dp3`/`dp4`. Uses f6..f9 as scratch.
fn dot(w: &mut Vec<u32>, t: u32, a: &crate::s3d::FSrc, b: &crate::s3d::FSrc, n: usize) -> Option<()> {
    for k in 0..n {
        let (ra, da) = src_lane(a, k)?;
        let (rb, db) = src_lane(b, k)?;
        w.push(lfs(6, da, ra));
        w.push(lfs(7, db, rb));
        if k == 0 {
            w.push(fmuls(8, 6, 7));
        } else {
            w.push(fmuls(9, 6, 7));
            w.push(fadds(8, 8, 9));
        }
    }
    w.push(fadd_move(t, 8));
    Some(())
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wiiflash_m128_codesync(p: *mut u8, len: u32);
}

impl VCode {
    /// Run the program on the register file `file` (FastRegs::f) with the constants `cons` (S3dContext::vc).
    #[inline]
    pub fn run(&self, file: &mut [[f32; 4]; F_LEN], cons: &[[f32; 4]], aux: &mut Aux) {
        debug_assert!(cons.len() >= MAX_CONST);
        #[cfg(target_os = "rvl-ios")]
        // SAFETY: the words are a leaf function made executable by wiiflash_m128_codesync at compile time; it only
        // reads file/cons/ONE within the offsets checked at compile time (file slot < F_LEN, constant < MAX_CONST =
        // cons.len()) and writes file slots < F_LEN.
        unsafe {
            let f: unsafe extern "C" fn(*mut f32, *const f32, *mut Aux) = std::mem::transmute(self.words.as_ptr());
            f(file.as_mut_ptr() as *mut f32, cons.as_ptr() as *const f32, aux as *mut Aux);
        }
        #[cfg(not(target_os = "rvl-ios"))]
        emulate(&self.words, file, cons, aux);
    }
}

/// PC: execute the emitted instruction forms exactly (single-precision results; lfs/stfs move f32 bits unchanged).
#[cfg(not(target_os = "rvl-ios"))]
pub fn emulate(words: &[u32], file: &mut [[f32; 4]; F_LEN], cons: &[[f32; 4]], aux: &mut Aux) {
    let mut f = [0f32; 32];
    let aux_slot = |aux: &mut Aux, i: usize| -> *mut f32 {
        assert!(i < 16);
        // SAFETY: Aux is repr(C), 16 f32 fields in order
        unsafe { (aux as *mut Aux as *mut f32).add(i) }
    };
    for &x in words {
        let opc = x >> 26;
        let t = (x >> 21) & 31;
        let a = (x >> 16) & 31;
        let b = (x >> 11) & 31;
        let c = (x >> 6) & 31;
        let d = (x & 0xffff) as u16 as i16 as i32;
        match opc {
            48 => {
                let i = (d / 4) as usize;
                f[t as usize] = match a {
                    R_FILE => file[i / 4][i % 4],
                    R_CONS => cons[i / 4][i % 4],
                    // SAFETY: see aux_slot
                    R_ONE => unsafe { *aux_slot(aux, i) },
                    _ => panic!("vjit: base r{a}"),
                };
            }
            52 => {
                let i = (d / 4) as usize;
                match a {
                    R_FILE => file[i / 4][i % 4] = f[t as usize],
                    // SAFETY: see aux_slot
                    R_ONE => unsafe { *aux_slot(aux, i) = f[t as usize] },
                    _ => panic!("vjit: store base r{a}"),
                }
            }
            59 => {
                let (fa, fb, fc) = (f[a as usize], f[b as usize], f[c as usize]);
                f[t as usize] = match (x >> 1) & 31 {
                    18 => fa / fb,
                    20 => fa - fb,
                    21 => fa + fb,
                    25 => fa * fc,
                    o => panic!("vjit: 59/{o}"),
                };
            }
            63 => {
                let fb = f[b as usize];
                f[t as usize] = match (x >> 1) & 1023 {
                    40 => -fb,
                    72 => fb,
                    264 => fb.abs(),
                    o => panic!("vjit: 63/{o}"),
                };
            }
            19 if x == BLR => return,
            _ => panic!("vjit: word {x:08x}"),
        }
    }
}
