//! WiiFlash Mission 128 (E1): PowerPC (Broadway / 750CL subset) instruction encoder and a small interpreter of the
//! same subset.
//!
//! The encoder produces the 32-bit instruction words the AVM2 JIT (`avm2::wiiflash_m128_jit`) emits. On the Wii the
//! words run natively after `wiiflash_m128_codesync` (data-cache store + instruction-cache invalidate, host.c). On the
//! PC the interpreter (`Cpu`) runs the very same words, so the PC harness and unit tests exercise the generated code
//! against real workloads (differential testing: JIT on vs off). The interpreter uses HOST byte order for memory (the
//! data it touches is the harness's own frame memory); everything else (registers, condition register, branch
//! encodings, IEEE double arithmetic) follows the PowerPC definition. Only instructions listed in `Ins` exist; any
//! other word stops the interpreter with an error (never silently mis-executes).

/// General-purpose register numbers used by name in the JIT.
pub const R0: u32 = 0;
pub const SP: u32 = 1;

// ---------------------------------------------------------------------------------------------------------------
// Encoder
// ---------------------------------------------------------------------------------------------------------------

#[inline]
fn d(op: u32, rt: u32, ra: u32, imm: i32) -> u32 {
    (op << 26) | (rt << 21) | (ra << 16) | (imm as u32 & 0xffff)
}
#[inline]
fn x(rt: u32, ra: u32, rb: u32, xo: u32) -> u32 {
    (31 << 26) | (rt << 21) | (ra << 16) | (rb << 11) | (xo << 1)
}
#[inline]
fn a63(frt: u32, fra: u32, frb: u32, frc: u32, xo: u32) -> u32 {
    (63 << 26) | (frt << 21) | (fra << 16) | (frb << 11) | (frc << 6) | (xo << 1)
}

pub fn addi(rt: u32, ra: u32, imm: i32) -> u32 { d(14, rt, ra, imm) }
pub fn li(rt: u32, imm: i32) -> u32 { d(14, rt, 0, imm) }
pub fn addis(rt: u32, ra: u32, imm: i32) -> u32 { d(15, rt, ra, imm) }
pub fn lis(rt: u32, imm: i32) -> u32 { d(15, rt, 0, imm) }
pub fn ori(ra: u32, rs: u32, imm: u32) -> u32 { d(24, rs, ra, imm as i32) }
pub fn xoris(ra: u32, rs: u32, imm: u32) -> u32 { d(27, rs, ra, imm as i32) }
pub fn lwz(rt: u32, off: i32, ra: u32) -> u32 { d(32, rt, ra, off) }
pub fn lbz(rt: u32, off: i32, ra: u32) -> u32 { d(34, rt, ra, off) }
/// Mission 130 (H1)
pub fn lhz(rt: u32, off: i32, ra: u32) -> u32 { d(40, rt, ra, off) }
/// Mission 130 (H1b): rlwinm ra,rs,sh,mb,me (rotate left, AND with the mask of bits mb..me, mb <= me).
pub fn rlwinm(ra: u32, rs: u32, sh: u32, mb: u32, me: u32) -> u32 { (21 << 26) | (rs << 21) | (ra << 16) | (sh << 11) | (mb << 6) | (me << 1) }
pub fn stw(rs: u32, off: i32, ra: u32) -> u32 { d(36, rs, ra, off) }
pub fn stwu(rs: u32, off: i32, ra: u32) -> u32 { d(37, rs, ra, off) }
pub fn stb(rs: u32, off: i32, ra: u32) -> u32 { d(38, rs, ra, off) }
pub fn lfd(frt: u32, off: i32, ra: u32) -> u32 { d(50, frt, ra, off) }
pub fn stfd(frs: u32, off: i32, ra: u32) -> u32 { d(54, frs, ra, off) }
pub fn cmpwi(crf: u32, ra: u32, imm: i32) -> u32 { (11 << 26) | (crf << 23) | (ra << 16) | (imm as u32 & 0xffff) }
pub fn cmplwi(crf: u32, ra: u32, imm: u32) -> u32 { (10 << 26) | (crf << 23) | (ra << 16) | (imm & 0xffff) }
pub fn cmpw(crf: u32, ra: u32, rb: u32) -> u32 { x(crf << 2, ra, rb, 0) }
pub fn cmplw(crf: u32, ra: u32, rb: u32) -> u32 { x(crf << 2, ra, rb, 32) }
pub fn add(rt: u32, ra: u32, rb: u32) -> u32 { x(rt, ra, rb, 266) }
/// rt = rb - ra
pub fn subf(rt: u32, ra: u32, rb: u32) -> u32 { x(rt, ra, rb, 40) }
pub fn mullw(rt: u32, ra: u32, rb: u32) -> u32 { x(rt, ra, rb, 235) }
/// `addo.`-free overflow detection is done by the JIT with xor/and; this is plain add with OE=0.
pub fn xor(ra: u32, rs: u32, rb: u32) -> u32 { x(rs, ra, rb, 316) }
pub fn and(ra: u32, rs: u32, rb: u32) -> u32 { x(rs, ra, rb, 28) }
pub fn or(ra: u32, rs: u32, rb: u32) -> u32 { x(rs, ra, rb, 444) }
pub fn mr(ra: u32, rs: u32) -> u32 { or(ra, rs, rs) }
fn spr(rt: u32, n: u32, xo: u32) -> u32 { (31 << 26) | (rt << 21) | ((n & 31) << 16) | ((n >> 5) << 11) | (xo << 1) }
pub fn mflr(rt: u32) -> u32 { spr(rt, 8, 339) }
pub fn mtlr(rs: u32) -> u32 { spr(rs, 8, 467) }
pub fn mtctr(rs: u32) -> u32 { spr(rs, 9, 467) }
pub const BLR: u32 = 0x4E80_0020;
pub const BCTRL: u32 = 0x4E80_0421;
/// Mission 131 (E1d): bctr (tail call through CTR; Wii-only code, the PC interpreter never runs it).
pub const BCTR: u32 = 0x4E80_0420;
/// Unconditional relative branch; `rel` in bytes from this instruction (±32 MiB).
pub fn b(rel: i32) -> u32 { (18 << 26) | (rel as u32 & 0x03ff_fffc) }
/// Conditional relative branch (±32 KiB). `bo`: BO_T branch if CR bit set, BO_F if clear. `bi` = crf*4 + bit.
pub fn bc(bo: u32, bi: u32, rel: i32) -> u32 { (16 << 26) | (bo << 21) | (bi << 16) | (rel as u32 & 0xfffc) }
pub const BO_T: u32 = 12;
pub const BO_F: u32 = 4;
pub const LT: u32 = 0;
pub const GT: u32 = 1;
pub const EQ: u32 = 2;
/// The fourth CR bit: SO for integer compares, FU (unordered: a NaN) for fcmpu.
pub const UN: u32 = 3;
pub fn fadd(t: u32, a: u32, b: u32) -> u32 { a63(t, a, b, 0, 21) }
pub fn fsub(t: u32, a: u32, b: u32) -> u32 { a63(t, a, b, 0, 20) }
pub fn fmul(t: u32, a: u32, c: u32) -> u32 { a63(t, a, 0, c, 25) }
pub fn fdiv(t: u32, a: u32, b: u32) -> u32 { a63(t, a, b, 0, 18) }
pub fn fcmpu(crf: u32, a: u32, b: u32) -> u32 { (63 << 26) | (crf << 23) | (a << 16) | (b << 11) }

/// Patches the displacement of a `bc` (or `b`) at `at` to branch to `target` (word indexes).
pub fn patch_branch(code: &mut [u32], at: usize, target: usize) -> bool {
    let rel = (target as i64 - at as i64) * 4;
    let w = code[at];
    match w >> 26 {
        16 if (-32768..32768).contains(&rel) => {
            code[at] = (w & !0xfffc) | (rel as u32 & 0xfffc);
            true
        }
        18 if (-(1 << 25)..(1 << 25)).contains(&rel) => {
            code[at] = (w & !0x03ff_fffc) | (rel as u32 & 0x03ff_fffc);
            true
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Interpreter (PC testing and the PC harness's JIT mode)
// ---------------------------------------------------------------------------------------------------------------

/// A host memory window mapped at guest address `base` (32-bit) for the interpreter.
pub struct Window {
    pub base: u32,
    pub host: *mut u8,
    pub len: u32,
}

pub struct Cpu<'h> {
    pub r: [u32; 32],
    pub f: [f64; 32],
    /// Condition register fields 0..7, each 4 bits (LT, GT, EQ, SO/FU) in PowerPC bit order (bit 0 = LT = 8).
    pub cr: [u8; 8],
    pub lr: u32,
    pub ctr: u32,
    pub windows: Vec<Window>,
    /// Called for `bctrl` to an address in [HELPER_BASE, HELPER_BASE + 4096): (cpu, helper index).
    pub helper: &'h mut dyn FnMut(&mut [u32; 32], usize),
    /// Executed instruction count of the last run.
    pub executed: u64,
}

/// Guest addresses of helper functions in the interpreter (`HELPER_BASE + 4 * index`).
pub const HELPER_BASE: u32 = 0xF000_0000;
/// Link-register value of the outermost call: `blr` to it ends `run`.
const RETURN: u32 = 0xFFFF_FFF0;
/// Guest address the code itself is mapped at in the interpreter.
pub const CODE_BASE: u32 = 0x0100_0000;

impl<'h> Cpu<'h> {
    pub fn new(helper: &'h mut dyn FnMut(&mut [u32; 32], usize)) -> Self {
        Self { r: [0; 32], f: [0.0; 32], cr: [0; 8], lr: 0, ctr: 0, windows: Vec::new(), helper, executed: 0 }
    }

    fn host(&self, a: u32, n: u32) -> Result<*mut u8, String> {
        for w in &self.windows {
            if a >= w.base && a.wrapping_sub(w.base).checked_add(n).is_some_and(|e| e <= w.len) {
                // SAFETY: inside a window the caller mapped (host memory valid for `len` bytes during `run`).
                return Ok(unsafe { w.host.add((a - w.base) as usize) });
            }
        }
        Err(format!("unmapped guest access {a:#010x} ({n} bytes)"))
    }
    fn ld<const N: usize>(&self, a: u32) -> Result<[u8; N], String> {
        let p = self.host(a, N as u32)?;
        let mut b = [0u8; N];
        // SAFETY: `host` checked the range.
        unsafe { std::ptr::copy_nonoverlapping(p, b.as_mut_ptr(), N) };
        Ok(b)
    }
    fn st<const N: usize>(&mut self, a: u32, b: [u8; N]) -> Result<(), String> {
        let p = self.host(a, N as u32)?;
        // SAFETY: `host` checked the range.
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), p, N) };
        Ok(())
    }
    fn set_cr_int(&mut self, crf: usize, lt: bool, gt: bool) {
        self.cr[crf] = if lt { 8 } else if gt { 4 } else { 2 };
    }
    fn cr_bit(&self, bi: u32) -> bool {
        (self.cr[(bi >> 2) as usize] >> (3 - (bi & 3))) & 1 != 0
    }

    /// Runs `code` (mapped at CODE_BASE) from word `entry` as a function call; returns when it returns (`blr` to the
    /// outermost link address). `limit` bounds the executed instructions.
    pub fn run(&mut self, code: &[u32], entry: usize, limit: u64) -> Result<(), String> {
        let mut pc = CODE_BASE + 4 * entry as u32;
        self.lr = RETURN;
        self.executed = 0;
        loop {
            if self.executed >= limit {
                return Err("instruction limit".into());
            }
            self.executed += 1;
            let i = pc.wrapping_sub(CODE_BASE) / 4;
            let w = *code.get(i as usize).ok_or_else(|| format!("pc {pc:#x} outside code"))?;
            let op = w >> 26;
            let rt = ((w >> 21) & 31) as usize;
            let ra = ((w >> 16) & 31) as usize;
            let rb = ((w >> 11) & 31) as usize;
            let simm = (w & 0xffff) as u16 as i16 as i32;
            let uimm = w & 0xffff;
            let ea = |s: &Self| if ra == 0 { simm as u32 } else { s.r[ra].wrapping_add(simm as u32) };
            let mut next = pc.wrapping_add(4);
            match op {
                14 => self.r[rt] = if ra == 0 { simm as u32 } else { self.r[ra].wrapping_add(simm as u32) },
                15 => self.r[rt] = (if ra == 0 { 0 } else { self.r[ra] }).wrapping_add((simm as u32) << 16),
                24 => self.r[ra] = self.r[rt] | uimm,
                27 => self.r[ra] = self.r[rt] ^ (uimm << 16),
                32 => self.r[rt] = u32::from_ne_bytes(self.ld::<4>(ea(self))?),
                34 => self.r[rt] = self.ld::<1>(ea(self))?[0] as u32,
                40 => self.r[rt] = u16::from_ne_bytes(self.ld::<2>(ea(self))?) as u32,
                21 => {
                    // rlwinm (Rc = 0 only; mb <= me)
                    let (sh, mb, me) = (rb as u32, (w >> 6) & 31, (w >> 1) & 31);
                    if w & 1 != 0 || mb > me {
                        return Err(format!("unsupported rlwinm {w:#010x}"));
                    }
                    self.r[ra] = self.r[rt].rotate_left(sh) & ((u32::MAX >> mb) & (u32::MAX << (31 - me)));
                }
                36 => { let a = ea(self); self.st::<4>(a, self.r[rt].to_ne_bytes())?; }
                37 => { let a = ea(self); self.st::<4>(a, self.r[rt].to_ne_bytes())?; self.r[ra] = a; }
                38 => { let a = ea(self); self.st::<1>(a, [self.r[rt] as u8])?; }
                50 => self.f[rt] = f64::from_ne_bytes(self.ld::<8>(ea(self))?),
                54 => { let a = ea(self); self.st::<8>(a, self.f[rt].to_ne_bytes())?; }
                11 => { let (a, b) = (self.r[ra] as i32, simm); self.set_cr_int(rt >> 2, a < b, a > b); }
                10 => { let (a, b) = (self.r[ra], uimm); self.set_cr_int(rt >> 2, a < b, a > b); }
                18 => {
                    let li = ((w & 0x03ff_fffc) << 6) as i32 >> 6;
                    if w & 1 != 0 { self.lr = next; }
                    next = if w & 2 != 0 { li as u32 } else { pc.wrapping_add(li as u32) };
                }
                16 => {
                    let bo = rt as u32;
                    let bi = ra as u32;
                    let bd = (w & 0xfffc) as u16 as i16 as i32;
                    if bo != BO_T && bo != BO_F || w & 3 != 0 {
                        return Err(format!("unsupported bc {w:#010x}"));
                    }
                    if self.cr_bit(bi) == (bo == BO_T) {
                        next = pc.wrapping_add(bd as u32);
                    }
                }
                19 if w == BLR => {
                    if self.lr == RETURN {
                        return Ok(());
                    }
                    next = self.lr;
                }
                19 if w == BCTRL => {
                    let t = self.ctr;
                    if (HELPER_BASE..HELPER_BASE + 4096).contains(&t) {
                        (self.helper)(&mut self.r, ((t - HELPER_BASE) / 4) as usize);
                        // Volatile registers r0, r4..r12 and CR fields 0, 1, 5, 6, 7 are undefined after a call: poison
                        // them so generated code that wrongly relies on them fails the tests.
                        for v in [0usize, 4, 5, 6, 7, 8, 9, 10, 11, 12] {
                            self.r[v] = 0xDEAD_0000 | v as u32;
                        }
                        for c in [0usize, 1, 5, 6, 7] {
                            self.cr[c] = 0;
                        }
                    } else {
                        return Err(format!("bctrl to non-helper {t:#x}"));
                    }
                }
                31 => {
                    let xo = (w >> 1) & 0x3ff;
                    match xo {
                        266 => self.r[rt] = self.r[ra].wrapping_add(self.r[rb]),
                        40 => self.r[rt] = self.r[rb].wrapping_sub(self.r[ra]),
                        235 => self.r[rt] = (self.r[ra] as i32).wrapping_mul(self.r[rb] as i32) as u32,
                        316 => self.r[ra] = self.r[rt] ^ self.r[rb],
                        28 => self.r[ra] = self.r[rt] & self.r[rb],
                        444 => self.r[ra] = self.r[rt] | self.r[rb],
                        0 => { let (a, b) = (self.r[ra] as i32, self.r[rb] as i32); self.set_cr_int(rt >> 2, a < b, a > b); }
                        32 => { let (a, b) = (self.r[ra], self.r[rb]); self.set_cr_int(rt >> 2, a < b, a > b); }
                        339 | 467 => {
                            let n = ((w >> 16) & 31) | (((w >> 11) & 31) << 5);
                            match (xo, n) {
                                (339, 8) => self.r[rt] = self.lr,
                                (467, 8) => self.lr = self.r[rt],
                                (467, 9) => self.ctr = self.r[rt],
                                _ => return Err(format!("unsupported spr op {w:#010x}")),
                            }
                        }
                        _ => return Err(format!("unsupported op31 {w:#010x}")),
                    }
                    if w & 1 != 0 {
                        return Err(format!("record form not supported {w:#010x}"));
                    }
                }
                63 => {
                    let xo5 = (w >> 1) & 31;
                    let frc = ((w >> 6) & 31) as usize;
                    match xo5 {
                        21 => self.f[rt] = self.f[ra] + self.f[rb],
                        20 => self.f[rt] = self.f[ra] - self.f[rb],
                        25 => self.f[rt] = self.f[ra] * self.f[frc],
                        18 => self.f[rt] = self.f[ra] / self.f[rb],
                        0 if (w >> 1) & 0x3ff == 0 => {
                            let (a, b) = (self.f[ra], self.f[rb]);
                            self.cr[rt >> 2] = if a.is_nan() || b.is_nan() { 1 } else if a < b { 8 } else if a > b { 4 } else { 2 };
                        }
                        _ => return Err(format!("unsupported op63 {w:#010x}")),
                    }
                }
                _ => return Err(format!("unsupported instruction {w:#010x}")),
            }
            pc = next;
        }
    }
}

/// Mission 128: unit checks (pub so the experiment crate's tests can run them: ruffle_core's own test build does
/// not compile because of unrelated AVM1 test code). Each panics on failure.
#[allow(dead_code)]
pub mod checks {
    use super::*;

    pub fn m128_ppc_encodings() {
        // Reference words (PowerPC manuals / binutils).
        assert_eq!(li(3, 5), 0x3860_0005);
        assert_eq!(stwu(SP, -16, SP), 0x9421_FFF0);
        assert_eq!(mflr(0), 0x7C08_02A6);
        assert_eq!(mtlr(0), 0x7C08_03A6);
        assert_eq!(mtctr(12), 0x7D89_03A6);
        assert_eq!(lwz(3, 8, 4), 0x8064_0008);
        assert_eq!(stw(31, 12, 1), 0x93E1_000C);
        assert_eq!(add(3, 3, 4), 0x7C63_2214);
        assert_eq!(subf(3, 4, 3), 0x7C64_1850);
        assert_eq!(cmpw(0, 3, 4), 0x7C03_2000);
        assert_eq!(cmpwi(7, 3, 10000), 0x2F83_2710);
        assert_eq!(cmplwi(0, 3, 4), 0x2803_0004);
        assert_eq!(mr(31, 3), 0x7C7F_1B78);
        assert_eq!(lbz(3, 0, 4), 0x8864_0000);
        assert_eq!(fadd(1, 1, 2), 0xFC21_102A);
        assert_eq!(fmul(1, 1, 2), 0xFC21_00B2);
        assert_eq!(fcmpu(0, 1, 2), 0xFC01_1000);
        assert_eq!(b(8), 0x4800_0008);
        assert_eq!(bc(BO_T, EQ, 12), 0x4182_000C);
        assert_eq!(bc(BO_F, 7 * 4 + LT, -8), 0x409C_FFF8);
        assert_eq!(lis(12, -4096), 0x3D80_F000);
        assert_eq!(ori(12, 12, 0x1234), 0x618C_1234);
    }

    pub fn m128_ppc_interpreter_loop_and_helper() {
        // sum = 0; for i in 0..n { sum += i * 3 via helper } ; memory: [n, sum] at guest 0x2000.
        let mut mem = [7u32, 0u32];
        let mut calls = 0;
        let mut h = |r: &mut [u32; 32], i: usize| {
            assert_eq!(i, 1);
            calls += 1;
            r[3] = r[3].wrapping_mul(3);
        };
        let code = vec![
            stwu(SP, -32, SP),
            mflr(0),
            stw(0, 36, SP),
            stw(31, 28, SP),
            stw(30, 24, SP),
            mr(31, 3),             // r31 = mem
            li(30, 0),             // r30 = i
            // loop (word 7):
            lwz(4, 0, 31),
            cmpw(0, 30, 4),
            bc(BO_F, LT, 4 * 9),   // i >= n -> exit (word 18)
            mr(3, 30),
            lis(12, (HELPER_BASE >> 16) as i32 as i16 as i32),
            ori(12, 12, 4),
            mtctr(12),
            BCTRL,
            lwz(4, 4, 31),
            add(4, 4, 3),
            stw(4, 4, 31),
            // word 18 would be here if no increment; adjust: increment then branch back
            addi(30, 30, 1),
            b(-4 * 12),            // back to word 7
            // exit (word 20):
            lwz(31, 28, SP),
            lwz(30, 24, SP),
            lwz(0, 36, SP),
            mtlr(0),
            addi(SP, SP, 32),
            BLR,
        ];
        // Fix the exit branch: from word 9 to word 20.
        let mut code = code;
        assert!(patch_branch(&mut code, 9, 20));
        let mut stack = [0u8; 256];
        let mut cpu = Cpu::new(&mut h);
        cpu.windows.push(Window { base: 0x2000, host: mem.as_mut_ptr() as *mut u8, len: 8 });
        cpu.windows.push(Window { base: 0x8000, host: stack.as_mut_ptr(), len: 256 });
        cpu.r[1] = 0x8000 + 200;
        cpu.r[3] = 0x2000;
        cpu.run(&code, 0, 10_000).unwrap();
        assert_eq!(mem[1], (0..7).map(|i| i * 3).sum::<u32>());
        assert_eq!(calls, 7);
        // Unsupported words are errors, never silently executed.
        let mut h2 = |_: &mut [u32; 32], _: usize| {};
        let mut cpu = Cpu::new(&mut h2);
        assert!(cpu.run(&[0x7C00_0000 | (999 << 1)], 0, 10).is_err());
    }
}
