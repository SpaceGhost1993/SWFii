//! WiiFlash Mission 145 (B): native PowerPC execution of hot predecoded AVM1 streams (prototype, guarded).
//!
//! Input: a Mission 143 stream (`avm1::wiiflash_m143::Stream`: one `Op` per action, fused heads, Push items) that has
//! run `HOT` times. Output: one PowerPC function per stream, entered at op 0 by the stream executor
//! (`activation/wiiflash_m143_exec.rs`). Every op becomes code at its own label:
//! * INLINE (no call): Push of numbers/booleans/undefined/null and of registers and constant-pool entries whose value is
//!   not an object (tag <= String), Pop, PushDuplicate, StoreRegister (+Pop), Jump, If / Not+If on Bool/Number/
//!   Undefined/Null, Not, Add2/Subtract/Multiply/Divide/Less2/Greater/Equals2/Increment/Decrement on two Numbers and
//!   the fused Push+number-operator head - each guarded by the same type tests the M70/M71 fast paths make; a failed
//!   guard takes the op's generic path (below) BEFORE anything was changed.
//! * GENERIC: every other op (and every failed guard) calls one helper with the op index; the helper runs the SAME
//!   executor arm the interpreter runs (`Activation::wiiflash_m145_step`) and returns the next op index (or "done" with
//!   the block's result). The code continues at the returned op when it is one of the op's static successors,
//!   otherwise it returns that index to the executor, which continues in the interpreter.
//! Exactness: the interpreter stays the reference. The 2000-action timeout counter is advanced per op exactly as the
//! executor's loop head does; an op that would reach the boundary is not started natively (the code returns its index
//! and the interpreter makes the check). Values live only in interpreter memory (the AVM1 stack, register cells) at
//! every helper call: no GC-visible value is held in a CPU register across a call (gc-arena never collects during an
//! action run in any case). Numbers are computed with the same IEEE double operations (fadd/fsub/fmul/fdiv) the
//! compiled Rust fast paths use on Broadway.
//!
//! Stack protocol: while native code runs, the stack's length lives in the context (`Ctx.len`); before each helper
//! call it is written back and the helper sets the Vec's length, runs the op, and reports the (possibly reallocated)
//! base, length and capacity. Inline pushes check the capacity first and take the generic path when it is short.
//!
//! Guards at entry (`Native::entry_ok`): value layout probed once (`probe`), the M70/M71/M143-fuse/M144-equals
//! switches as compiled, the activation's local register count and the player-version register rule as compiled.
//!
//! Code memory: one arena of `BUDGET` bytes (default 96 KiB, allocated at the first compile, fallible); when full or
//! under hard memory pressure (M94 release) the arena is dropped as a whole when no native code is running (the
//! generation changes; streams compile again when hot; each stream at most `MAX_COMPILES` times). Cold streams are
//! never compiled. Switch: m145-native-off.txt (PC env WIIFLASH_M145_NATIVE_OFF), statistics in exports.
//!
//! On the PC the same words run in `wiiflash_ppc::Cpu` (the M128 interpreter) with the stack and constant pool mapped
//! through staging windows: PC regression runs are differential tests of this code generator.
use crate::wiiflash_ppc as P;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Off by default (opt-in m145-native-on.txt): no gain measured (Dolphin SM63, 2 on/off pairs).
pub static ON: AtomicBool = AtomicBool::new(false);
pub static BUDGET: AtomicU32 = AtomicU32::new(256 * 1024);
/// Stream runs before compiling.
pub static HOT: AtomicU32 = AtomicU32::new(48);
pub const MAX_OPS: usize = 2048;
pub const MAX_COMPILES: u8 = 3;
/// Minimum ops a stream must have to be compiled (tiny blocks: entry overhead dominates).
pub const MIN_OPS: usize = 4;
/// Exit code: the block's result is in the helper frame.
pub const DONE: u32 = 0xFFFF_FFFF;
/// Helper argument flag: the call comes from a failed inline guard (statistics).
pub const SLOW: u32 = 0x8000_0000;
/// Helper argument flag: the timeout tick before op (low bits): the executor's 2000-action check (returns the op or DONE).
pub const TICK: u32 = 0x4000_0000;

// --- statistics (player thread only)
pub struct Stat(Cell<u32>);
// SAFETY: single-threaded use (the player thread).
unsafe impl Sync for Stat {}
impl Stat {
    #[inline(always)]
    pub fn add(&self, n: u32) {
        self.0.set(self.0.get().wrapping_add(n));
    }
    pub fn get(&self) -> u32 {
        self.0.get()
    }
    pub fn set(&self, v: u32) {
        self.0.set(v)
    }
}
macro_rules! stats {
    ($($n:ident),*) => { $(pub static $n: Stat = Stat(Cell::new(0));)* };
}
stats!(TICKS, CONSIDERED, COMPILED, REJ_SMALL, REJ_BIG, REJ_BUDGET, REJ_LAYOUT, REJ_BRANCH, REJ_RATIO, REJ_NEVER, ENTRIES, ENTRY_GUARD,
    GENERIC_CALLS, GUARD_FAILS, EXIT_TIMEOUT, EXIT_OTHER, DONE_EXITS, COMPILE_US, CODE_BYTES, FLUSHES, INLINE_OPS, GENERIC_OPS,
    DEFERRED_FLUSH, PC_INSNS_LO, PC_INSNS_HI, NATIVE_OPS_STATIC);

/// Per op kind: guard failures / generic calls (statistics; the kind of the op the helper ran).
pub static FAIL_K: [Stat; 256] = [const { Stat(Cell::new(0)) }; 256];
pub static GEN_K: [Stat; 256] = [const { Stat(Cell::new(0)) }; 256];
fn top_kinds(a: &[Stat; 256]) -> String {
    let mut v: Vec<(u32, usize)> = a.iter().enumerate().map(|(k, s)| (s.get(), k)).filter(|x| x.0 > 0).collect();
    v.sort_unstable_by(|x, y| y.cmp(x));
    v.iter().take(8).map(|(n, k)| format!("{k:02x}:{n}")).collect::<Vec<_>>().join(" ")
}

pub fn line() -> String {
    format!(
        "native avm1 {}: considered {} compiled {} (inline ops {} generic ops {}) rejected small {} big {} budget {} layout {} branch {} ratio {} never {} | entries {} (guard refused {}) generic calls {} guard fails {} timeout ticks {} exits {} done {} | code {} KiB of {} KiB, flushes {} (deferred {}), compile {} ms{}",
        if ON.load(Relaxed) { "on" } else { "off" },
        CONSIDERED.get(), COMPILED.get(), INLINE_OPS.get(), GENERIC_OPS.get(), REJ_SMALL.get(), REJ_BIG.get(), REJ_BUDGET.get(),
        REJ_LAYOUT.get(), REJ_BRANCH.get(), REJ_RATIO.get(), REJ_NEVER.get(), ENTRIES.get(), ENTRY_GUARD.get(), GENERIC_CALLS.get(), GUARD_FAILS.get(),
        TICKS.get(), EXIT_OTHER.get(), DONE_EXITS.get(), CODE_BYTES.get() / 1024, BUDGET.load(Relaxed) / 1024, FLUSHES.get(),
        DEFERRED_FLUSH.get(), COMPILE_US.get() / 1000,
        if cfg!(target_os = "rvl-ios") { String::new() } else {
            format!(" | PC interpreter instructions {}", ((PC_INSNS_HI.get() as u64) << 32) | PC_INSNS_LO.get() as u64)
        }) + &format!(" | guard fails by op {} | generic by op {}", top_kinds(&FAIL_K), top_kinds(&GEN_K))
}

/// The run context shared with generated code. Guest-visible part: 12 words (addresses are 32-bit guest addresses:
/// real pointers on the Wii, window addresses in the PC interpreter). `frame`/`call` are host-only.
#[repr(C)]
pub struct Ctx {
    pub base: u32,
    pub len: u32,
    pub cap: u32,
    pub cnt: u32,
    pub pool: u32,
    pub pool_len: u32,
    pub lregs: u32,
    pub gregs: u32,
    pub lits: u32,
    pub helper: u32,
    pub spare: [u32; 2],
    /// Host: the executor's frame (`activation` glue).
    pub frame: *mut (),
    /// Host: runs op `pc` through the executor (returns next op or DONE) and refreshes the guest fields.
    pub call: unsafe fn(*mut Ctx, u32) -> u32,
}
pub const CTX_GUEST: u32 = 48;
const O_BASE: i32 = 0;
const O_LEN: i32 = 4;
const O_CAP: i32 = 8;
const O_CNT: i32 = 12;
const O_POOL: i32 = 16;
const O_PLEN: i32 = 20;
const O_LREGS: i32 = 24;
const O_GREGS: i32 = 28;
const O_LITS: i32 = 32;
const O_HELPER: i32 = 36;

// ---------------------------------------------------------------------------------------------------------------
// Value layout (probed once; the code generator assumes it)
// ---------------------------------------------------------------------------------------------------------------
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub t_undef: u8,
    pub t_null: u8,
    pub t_bool: u8,
    pub t_num: u8,
    pub t_str: u8,
    /// 5 when the MovieClip-reference tag was seen to be 6 (then 5 = Object, the only kind that needs stack_push's
    /// conversion); 0xff = not known yet (every non-scalar takes the generic path)
    pub t_obj: u8,
    pub bool_off: i32,
    pub num_off: i32,
}
/// 0 = not probed, 1 = ok, 2 = unusable; the layout.
static LAYOUT_STATE: Stat = Stat(Cell::new(0));
struct LayoutCell(Cell<Option<Layout>>);
// SAFETY: single-threaded use.
unsafe impl Sync for LayoutCell {}
static LAYOUT: LayoutCell = LayoutCell(Cell::new(None));

/// Learns the tag byte (offset 0) of each scalar kind, the Bool payload byte and the Number payload offset from real
/// values, plus the String tag from a string value (`s`). Every assumption the generator makes is checked here.
pub fn probe(undef: &[u8; 16], null: &[u8; 16], t: &[u8; 16], f: &[u8; 16], num: &[u8; 16], num_val: f64, s: Option<&[u8; 16]>) -> Option<Layout> {
    let tag = |b: &[u8; 16]| b[0];
    let (tu, tn, tb, tf, tnum) = (tag(undef), tag(null), tag(t), tag(f), tag(num));
    if tb != tf || [tu, tn, tb, tnum].iter().collect::<std::collections::BTreeSet<_>>().len() != 4 {
        return None;
    }
    // bool payload: the one byte that differs between true and false (1 / 0)
    let diff: Vec<usize> = (1..16).filter(|&i| t[i] != f[i]).collect();
    if diff.len() != 1 || t[diff[0]] != 1 || f[diff[0]] != 0 {
        return None;
    }
    let nb = num_val.to_ne_bytes();
    let num_off = (1..=8).find(|&o| num[o..o + 8] == nb)?;
    if num_off % 8 != 0 {
        return None;
    }
    let ts = tag(s?);
    // the generator's "tag <= t_str = a scalar or a string" test needs the kinds numbered 0..=4 in this order
    let l = Layout { t_undef: tu, t_null: tn, t_bool: tb, t_num: tnum, t_str: ts, t_obj: 0xff, bool_off: diff[0] as i32, num_off: num_off as i32 };
    if (l.t_undef, l.t_null, l.t_bool, l.t_num, l.t_str) != (0, 1, 2, 3, 4) {
        return None;
    }
    Some(l)
}

pub fn layout() -> Option<Layout> {
    LAYOUT.0.get()
}
pub fn layout_state() -> u32 {
    LAYOUT_STATE.get()
}
pub fn set_layout(l: Option<Layout>) {
    LAYOUT.0.set(l);
    LAYOUT_STATE.set(if l.is_some() { 1 } else { 2 });
}

// ---------------------------------------------------------------------------------------------------------------
// Compiled code
// ---------------------------------------------------------------------------------------------------------------
/// What a stream's native code was compiled for (checked at every entry).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assume {
    pub local_regs: u16,
    pub player_le10: bool,
    pub m70: bool,
    pub m71: bool,
    pub fuse: bool,
    pub eq: bool,
    pub swf_v: u8,
}

pub struct Code {
    pub assume: Assume,
    pub code_gen: u32,
    /// Words: literal pool (f64 pairs) first, then code from `entry`.
    #[cfg(not(target_os = "rvl-ios"))]
    pub words: Vec<u32>,
    #[cfg(target_os = "rvl-ios")]
    pub at: usize,
    pub lit_words: usize,
    pub entry: usize,
}

/// Per-stream native state (a field of `Stream`).
#[derive(Default)]
pub struct Slot {
    pub runs: Cell<u32>,
    pub compiles: Cell<u8>,
    /// true = never compile (rejected for a lasting reason).
    pub never: Cell<bool>,
    pub code: std::cell::RefCell<Option<Code>>,
    /// generation in which the code budget refused this stream (no new attempt before a flush)
    pub budget_gen: Cell<u32>,
}

// --- arena (Wii) / generation (both)
static GEN: Stat = Stat(Cell::new(1));
static ACTIVE: Stat = Stat(Cell::new(0));
static PENDING_FLUSH: Stat = Stat(Cell::new(0));
pub fn generation() -> u32 {
    GEN.get()
}
pub fn active() -> u32 {
    ACTIVE.get()
}
pub fn enter_active() {
    ACTIVE.add(1);
}
pub fn leave_active() {
    ACTIVE.set(ACTIVE.get() - 1);
}

#[cfg(target_os = "rvl-ios")]
mod arena {
    use super::*;
    pub struct A {
        pub ptr: Cell<*mut u32>,
        pub words: Cell<usize>,
        pub used: Cell<usize>,
    }
    // SAFETY: single-threaded use.
    unsafe impl Sync for A {}
    pub static ARENA: A = A { ptr: Cell::new(std::ptr::null_mut()), words: Cell::new(0), used: Cell::new(0) };
    unsafe extern "C" {
        pub fn wiiflash_m128_codesync(p: *mut u8, len: u32);
    }
    pub fn alloc(n: usize) -> Option<usize> {
        if ARENA.ptr.get().is_null() {
            let words = (BUDGET.load(Relaxed) as usize / 4).max(1024);
            let l = std::alloc::Layout::from_size_align(words * 4, 32).ok()?;
            // SAFETY: plain allocation, freed by `free`
            let p = unsafe { std::alloc::alloc(l) } as *mut u32;
            if p.is_null() {
                return None;
            }
            ARENA.ptr.set(p);
            ARENA.words.set(words);
            ARENA.used.set(0);
        }
        let at = (ARENA.used.get() + 7) & !7; // 32-byte aligned starts
        if at + n > ARENA.words.get() {
            return None;
        }
        ARENA.used.set(at + n);
        Some(at)
    }
    pub fn free() {
        let p = ARENA.ptr.replace(std::ptr::null_mut());
        if !p.is_null() {
            let l = std::alloc::Layout::from_size_align(ARENA.words.get() * 4, 32).unwrap();
            // SAFETY: allocated by `alloc` with this layout
            unsafe { std::alloc::dealloc(p as *mut u8, l) };
        }
        ARENA.used.set(0);
    }
}

/// Drops all native code (generation change). Deferred while native code runs.
pub fn flush() {
    if ACTIVE.get() != 0 {
        PENDING_FLUSH.set(1);
        DEFERRED_FLUSH.add(1);
        return;
    }
    PENDING_FLUSH.set(0);
    REFUSED_GEN.set(0);
    GEN.add(1);
    FLUSHES.add(1);
    CODE_BYTES.set(0);
    #[cfg(target_os = "rvl-ios")]
    arena::free();
}
/// A flush asked for while code ran: done at the next entry with nothing running.
pub fn flush_pending() {
    if PENDING_FLUSH.get() != 0 && ACTIVE.get() == 0 {
        flush();
    }
}
/// Budget refusals in this generation; after `REFUSALS_FLUSH` of them the working set has changed (a new scene): the
/// code of the old one goes, so the new hot streams can be compiled (bounded: each stream compiles MAX_COMPILES times).
pub const REFUSALS_FLUSH: u32 = 64;
static REFUSED_GEN: Stat = Stat(Cell::new(0));
pub fn budget_refused() {
    REFUSED_GEN.add(1);
    if REFUSED_GEN.get() >= REFUSALS_FLUSH {
        REFUSED_GEN.set(0);
        flush();
    }
}

/// Hard memory pressure (M94 controller via wiiflash_m143::release) and session ends: all native code goes.
pub fn release() {
    flush();
}

// ---------------------------------------------------------------------------------------------------------------
// Code generator
// ---------------------------------------------------------------------------------------------------------------
use crate::avm1::wiiflash_m143::{self as m, Item, Op};

const RCTX: u32 = 31;
const RBASE: u32 = 30;
const RLEN: u32 = 29;
const RCAP: u32 = 28;
const RCNT: u32 = 27;
const RPOOL: u32 = 26;
const RPLEN: u32 = 25;
const RLREG: u32 = 24;
const RLITS: u32 = 23;
const RLR: u32 = 22;
const RGREG: u32 = 21;
const FRAME: i32 = 64;

#[derive(Clone, Copy)]
enum Fx {
    /// branch to the start of op i
    Op(usize),
    /// branch to the generic path of op i
    Slow(usize),
    /// branch to the timeout exit of op i
    Tmo(usize),
    /// the start of op i's body (after its count)
    Body(usize),
    /// the shared generic-call stub
    Stub,
    /// the stub with the SLOW flag (guard failure)
    SlowStub,
    /// the timeout tick stub
    TickStub,
    /// the shared Equals2 subroutine
    Eqx,
    /// the shared truth subroutine / its not-a-scalar exit
    Truth,
    TruthBad,
    /// the epilogue (r3 already holds the exit code)
    Epi,
}

struct Gen<'a> {
    w: Vec<u32>,
    fix: Vec<(usize, Fx)>,
    op_at: Vec<usize>,
    slow_at: Vec<usize>,
    tmo_at: Vec<usize>,
    body_at: Vec<usize>,
    stub_at: usize,
    slow_stub_at: usize,
    tick_stub_at: usize,
    truth_at: usize,
    truth_bad_at: usize,
    truth_used: bool,
    eqx_at: usize,
    eqx_used: bool,
    epi_at: usize,
    lay: Layout,
    a: Assume,
    ops: &'a [Op],
    items: &'a [Item],
    lits: Vec<f64>,
}

/// Register reference of an AVM1 register id under the compile-time assumptions.
enum Reg {
    Local(i32),
    Global(i32),
    Undef,
}

impl<'a> Gen<'a> {
    fn e(&mut self, w: u32) {
        self.w.push(w);
    }
    fn br(&mut self, w: u32, to: Fx) {
        self.fix.push((self.w.len(), to));
        self.w.push(w);
    }
    fn lit(&mut self, v: f64) -> i32 {
        if let Some(i) = self.lits.iter().position(|x| x.to_bits() == v.to_bits()) {
            return (i * 8) as i32;
        }
        self.lits.push(v);
        ((self.lits.len() - 1) * 8) as i32
    }
    fn reg(&self, id: u8) -> Reg {
        let id = id as i32;
        if (id as u16) < self.a.local_regs {
            Reg::Local(id * 16)
        } else if self.a.local_regs > 0 && self.a.player_le10 {
            Reg::Undef
        } else if id < 4 {
            Reg::Global(id * 16)
        } else {
            Reg::Undef
        }
    }
    /// r3 = &stack[len] (the next free slot)
    fn top_addr(&mut self) {
        self.e(P::rlwinm(3, RLEN, 4, 0, 27));
        self.e(P::add(3, RBASE, 3));
    }
    /// timeout test of op i (exits before the op when the next count would reach 2000), then the count
    fn count(&mut self, i: usize) {
        self.e(P::cmplwi(0, RCNT, 1999));
        self.br(P::bc(P::BO_F, P::LT, 0), Fx::Tmo(i));
        self.e(P::addi(RCNT, RCNT, 1));
    }
    /// branch to `to` when the tag byte in r5 is not `t`
    fn tag_ne(&mut self, t: u8, to: Fx) {
        self.e(P::cmplwi(0, 5, t as u32));
        self.br(P::bc(P::BO_F, P::EQ, 0), to);
    }

    /// Leaf subroutine: abstract equality of b (r3 - 32) and a (r3 - 16) -> r6 = 0/1, or 2 = not decided here (the
    /// generic path runs action_equals_2). Exactly Value::abstract_eq for: two numbers (NaN == NaN true, as the M144 H5
    /// path); and for SWF > 5 (no valueOf of primitives): undefined/null pairs (true), two booleans, a boolean and a
    /// number (the boolean as 0/1), and every other pair of undefined/null/boolean/number/clip reference (false;
    /// those reach the final `_ => false` arm or compare a number with undefined/null/clip). Strings, objects and two
    /// clip references (path comparison) return 2. Uses r5, r6, r7, f0, f1, f13, cr0, cr1.
    fn emit_eqx(&mut self) {
        let l = self.lay;
        let (tu, tn, tb, tnum) = (l.t_undef as u32, l.t_null as u32, l.t_bool as u32, l.t_num as u32);
        let _ = (tu, tn);
        let mut to_ret: Vec<usize> = Vec::new(); // branches to "return r6" (r6 already set)
        let here = |g: &Self| g.w.len();
        self.e(P::lbz(5, -16, 3));
        self.e(P::lbz(7, -32, 3));
        self.e(P::li(6, 2));
        // kinds handled: 0..=3 and (verified) 6; strings and objects: 2
        for rr in [5u32, 7] {
            if l.t_obj == 5 {
                self.e(P::cmplwi(0, rr, 4));
                to_ret.push(here(self));
                self.e(P::bc(P::BO_T, P::EQ, 0));
                self.e(P::cmplwi(0, rr, 5));
                to_ret.push(here(self));
                self.e(P::bc(P::BO_T, P::EQ, 0));
            } else {
                self.e(P::cmplwi(0, rr, tnum));
                to_ret.push(here(self));
                self.e(P::bc(P::BO_T, P::GT, 0));
            }
        }
        // both numbers
        self.e(P::cmplwi(0, 5, tnum));
        let a_not_num = here(self);
        self.e(P::bc(P::BO_F, P::EQ, 0));
        self.e(P::cmplwi(0, 7, tnum));
        let a_num_b_other = here(self);
        self.e(P::bc(P::BO_F, P::EQ, 0));
        self.e(P::lfd(0, -32 + l.num_off, 3));
        self.e(P::lfd(1, -16 + l.num_off, 3));
        self.e(P::li(6, 1));
        self.e(P::fcmpu(1, 0, 1));
        to_ret.push(here(self));
        self.e(P::bc(P::BO_T, 4 + P::EQ, 0));
        self.e(P::li(6, 0));
        to_ret.push(here(self));
        self.e(P::bc(P::BO_F, 4 + P::UN, 0));
        self.e(P::fcmpu(1, 0, 0));
        to_ret.push(here(self));
        self.e(P::bc(P::BO_F, 4 + P::UN, 0));
        self.e(P::fcmpu(1, 1, 1));
        to_ret.push(here(self));
        self.e(P::bc(P::BO_F, 4 + P::UN, 0));
        self.e(P::li(6, 1));
        to_ret.push(here(self));
        self.e(P::b(0));
        if self.a.swf_v <= 5 {
            // SWF 5 converts through valueOf first: only numbers here
            let w = here(self);
            P::patch_branch(&mut self.w, a_not_num, w);
            P::patch_branch(&mut self.w, a_num_b_other, w);
            self.e(P::li(6, 2));
            self.e(P::BLR);
            let ret = here(self);
            for at in to_ret {
                P::patch_branch(&mut self.w, at, ret);
            }
            self.e(P::BLR);
            return;
        }
        let one = self.lit(1.0);
        let zero = self.lit(0.0);
        // number (f1 or f0 loaded below) vs boolean at offset `boff`: equal to 0/1
        let mut num_bool = |g: &mut Self, num_off: i32, bool_slot: i32, tag_reg: u32| {
            // tag_reg holds the other's tag: boolean -> compare; else false
            g.e(P::li(6, 0));
            g.e(P::cmplwi(0, tag_reg, tb));
            let not_bool = g.w.len();
            g.e(P::bc(P::BO_F, P::EQ, 0));
            g.e(P::lfd(0, num_off + l.num_off, 3));
            g.e(P::lbz(7, bool_slot + l.bool_off, 3));
            g.e(P::lfd(1, zero, RLITS));
            g.e(P::cmplwi(0, 7, 0));
            let is0 = g.w.len();
            g.e(P::bc(P::BO_T, P::EQ, 0));
            g.e(P::lfd(1, one, RLITS));
            let w = g.w.len();
            P::patch_branch(&mut g.w, is0, w);
            g.e(P::fcmpu(1, 0, 1));
            let ne = g.w.len();
            g.e(P::bc(P::BO_F, 4 + P::EQ, 0));
            g.e(P::li(6, 1));
            let w2 = g.w.len();
            P::patch_branch(&mut g.w, ne, w2);
            P::patch_branch(&mut g.w, not_bool, w2);
            g.e(P::BLR);
        };
        // a number, b not: b boolean -> compare, else false
        let w = here(self);
        P::patch_branch(&mut self.w, a_num_b_other, w);
        num_bool(self, -16, -32, 7);
        // a not a number
        let w = here(self);
        P::patch_branch(&mut self.w, a_not_num, w);
        self.e(P::cmplwi(0, 7, tnum));
        let b_not_num = here(self);
        self.e(P::bc(P::BO_F, P::EQ, 0));
        // b number, a not: a boolean -> compare (a's tag in r5), else false
        num_bool(self, -32, -16, 5);
        let w = here(self);
        P::patch_branch(&mut self.w, b_not_num, w);
        // neither is a number: both undefined/null -> true; two booleans -> bytes equal; two clips -> 2; else false
        self.e(P::cmplwi(0, 5, tn));
        let a_hi = here(self);
        self.e(P::bc(P::BO_T, P::GT, 0));
        self.e(P::cmplwi(0, 7, tn));
        self.e(P::li(6, 1));
        to_ret.push(here(self));
        self.e(P::bc(P::BO_F, P::GT, 0)); // both <= null: true
        self.e(P::li(6, 0));
        to_ret.push(here(self));
        self.e(P::b(0));
        let w = here(self);
        P::patch_branch(&mut self.w, a_hi, w);
        // a is boolean or clip
        self.e(P::cmplw(0, 5, 7));
        self.e(P::li(6, 0));
        to_ret.push(here(self));
        self.e(P::bc(P::BO_F, P::EQ, 0)); // different kinds: false
        self.e(P::cmplwi(0, 5, tb));
        self.e(P::li(6, 2));
        to_ret.push(here(self));
        self.e(P::bc(P::BO_F, P::EQ, 0)); // two clip references: 2
        self.e(P::lbz(5, -16 + l.bool_off, 3));
        self.e(P::lbz(7, -32 + l.bool_off, 3));
        self.e(P::cmplw(0, 5, 7));
        self.e(P::li(6, 1));
        to_ret.push(here(self));
        self.e(P::bc(P::BO_T, P::EQ, 0));
        self.e(P::li(6, 0));
        let ret = here(self);
        for at in to_ret {
            P::patch_branch(&mut self.w, at, ret);
        }
        self.e(P::BLR);
    }

    /// Calls the stream's shared truth subroutine (value at r3 - 16; result r6 = 0/1) and takes op i's generic path
    /// for other kinds (r6 = 2).
    fn truth_call(&mut self, i: usize) {
        self.truth_used = true;
        self.br(P::b(0) | 1, Fx::Truth);
        self.e(P::cmplwi(0, 6, 2));
        self.br(P::bc(P::BO_T, P::EQ, 0), Fx::Slow(i));
    }

    /// The truth value (as_bool) of the value at r3+off for Bool/Number/Undefined/Null into r6 (0/1); other kinds
    /// branch to `to`. Uses r5, r6, f0, f13 (f13 = 0.0 literal).
    fn truth(&mut self, off: i32, to: Fx) {
        let l = self.lay;
        let z = self.lit(0.0);
        self.e(P::lbz(5, off, 3));
        self.e(P::cmplwi(0, 5, l.t_num as u32));
        self.br(P::bc(P::BO_T, P::GT, 0), to);
        // tag <= 1 (undefined, null): false
        self.e(P::li(6, 0));
        self.e(P::cmplwi(0, 5, l.t_null as u32));
        let done1 = self.w.len();
        self.e(P::bc(P::BO_F, P::GT, 0)); // -> done
        self.e(P::cmplwi(0, 5, l.t_bool as u32));
        let not_bool = self.w.len();
        self.e(P::bc(P::BO_F, P::EQ, 0)); // -> number
        self.e(P::lbz(6, off + l.bool_off, 3));
        let done2 = self.w.len();
        self.e(P::b(0));
        // number: !NaN && != 0
        let num = self.w.len();
        self.e(P::lfd(0, off + l.num_off, 3));
        self.e(P::lfd(13, z, RLITS));
        self.e(P::fcmpu(1, 0, 13));
        self.e(P::li(6, 0));
        let done3 = self.w.len();
        self.e(P::bc(P::BO_T, 4 + P::EQ, 0));
        let done4 = self.w.len();
        self.e(P::bc(P::BO_T, 4 + P::UN, 0));
        self.e(P::li(6, 1));
        let done = self.w.len();
        P::patch_branch(&mut self.w, done1, done);
        P::patch_branch(&mut self.w, not_bool, num);
        P::patch_branch(&mut self.w, done2, done);
        P::patch_branch(&mut self.w, done3, done);
        P::patch_branch(&mut self.w, done4, done);
    }

    /// Copies the 16 bytes at (src + soff) to (dst + doff).
    fn copy16(&mut self, src: u32, soff: i32, dst: u32, doff: i32) {
        self.e(P::lfd(0, soff, src));
        self.e(P::lfd(1, soff + 8, src));
        self.e(P::stfd(0, doff, dst));
        self.e(P::stfd(1, doff + 8, dst));
    }

    /// Inline Push of `its`; None = cannot be inlined at all (a string literal): generic op.
    fn push(&mut self, i: usize, its: &[Item]) -> bool {
        if its.iter().any(|it| matches!(it, Item::Str(..)) || matches!(it, Item::Const(c) if *c >= 2040)) {
            return false;
        }
        let l = self.lay;
        // capacity for all values first (nothing pushed when short)
        self.e(P::addi(0, RLEN, its.len() as i32));
        self.e(P::cmplw(0, 0, RCAP));
        self.br(P::bc(P::BO_T, P::GT, 0), Fx::Slow(i));
        // guard pass: every register/constant value must be a scalar or a string (objects take stack_push's path)
        for it in its {
            match *it {
                Item::Reg(r) => match self.reg(r) {
                    Reg::Local(o) => {
                        self.e(P::lbz(5, o, RLREG));
                        self.push_guard(i);
                    }
                    Reg::Global(o) => {
                        self.e(P::lbz(5, o, RGREG));
                        self.push_guard(i);
                    }
                    Reg::Undef => {}
                },
                Item::Const(c) => {
                    self.e(P::cmplwi(0, RPLEN, c as u32));
                    self.br(P::bc(P::BO_F, P::GT, 0), Fx::Slow(i)); // pool_len <= c: out of range -> generic (warns)
                    self.e(P::lbz(5, c as i32 * 16, RPOOL));
                    self.push_guard(i);
                }
                _ => {}
            }
        }
        self.top_addr();
        for (j, it) in its.iter().enumerate() {
            let o = j as i32 * 16;
            match *it {
                Item::Num(v) => {
                    let lo = self.lit(v);
                    self.e(P::li(0, l.t_num as i32));
                    self.e(P::stb(0, o, 3));
                    self.e(P::lfd(0, lo, RLITS));
                    self.e(P::stfd(0, o + l.num_off, 3));
                }
                Item::Bool(b) => {
                    self.e(P::li(0, l.t_bool as i32));
                    self.e(P::stb(0, o, 3));
                    self.e(P::li(0, b as i32));
                    self.e(P::stb(0, o + l.bool_off, 3));
                }
                Item::Undef => {
                    self.e(P::li(0, l.t_undef as i32));
                    self.e(P::stb(0, o, 3));
                }
                Item::Null => {
                    self.e(P::li(0, l.t_null as i32));
                    self.e(P::stb(0, o, 3));
                }
                Item::Reg(r) => match self.reg(r) {
                    Reg::Local(ro) => self.copy16(RLREG, ro, 3, o),
                    Reg::Global(ro) => self.copy16(RGREG, ro, 3, o),
                    Reg::Undef => {
                        self.e(P::li(0, l.t_undef as i32));
                        self.e(P::stb(0, o, 3));
                    }
                },
                Item::Const(c) => self.copy16(RPOOL, c as i32 * 16, 3, o),
                Item::Str(..) => unreachable!(),
            }
        }
        self.e(P::addi(RLEN, RLEN, its.len() as i32));
        true
    }

    /// Tag in r5: an Object (stack_push converts display objects) takes op i's generic path; scalars, strings and
    /// (when its tag was verified) MovieClip references are copied.
    fn push_guard(&mut self, i: usize) {
        let l = self.lay;
        if l.t_obj == 5 {
            self.e(P::cmplwi(0, 5, 5));
            self.br(P::bc(P::BO_T, P::EQ, 0), Fx::Slow(i));
        } else {
            self.e(P::cmplwi(0, 5, l.t_str as u32));
            self.br(P::bc(P::BO_T, P::GT, 0), Fx::Slow(i));
        }
    }

    /// r3 = &stack[len] and branch to slow(i) when len < k.
    fn need(&mut self, i: usize, k: u32) {
        self.e(P::cmplwi(0, RLEN, k));
        self.br(P::bc(P::BO_T, P::LT, 0), Fx::Slow(i));
        self.top_addr();
    }

    /// Two Numbers b (below) and a (top) -> f0 = b, f1 = a; else slow(i).
    fn num2(&mut self, i: usize) {
        let l = self.lay;
        self.need(i, 2);
        self.e(P::lbz(5, -16, 3));
        self.tag_ne(l.t_num, Fx::Slow(i));
        self.e(P::lbz(5, -32, 3));
        self.tag_ne(l.t_num, Fx::Slow(i));
        self.e(P::lfd(1, -16 + l.num_off, 3));
        self.e(P::lfd(0, -32 + l.num_off, 3));
    }

    /// Writes the result of a binary Number operator into the slot below the top (r3 - 32) and pops one.
    /// kind: 0x0b sub, 0x0c mul, 0x0d div, 0x47 add (f0 = b op a), 0x48 less (b < a), 0x67 greater (a < b),
    /// 0x49 equals. Requires f0 = b, f1 = a, r3 = &stack[len]. `dst` = slot offset from r3.
    fn binop_tail(&mut self, kind: u8, dst: i32, pop: bool) {
        let l = self.lay;
        match kind {
            0x0b | 0x0c | 0x0d | 0x47 => {
                self.e(match kind {
                    0x0b => P::fsub(0, 0, 1),
                    0x0c => P::fmul(0, 0, 1),
                    0x0d => P::fdiv(0, 0, 1),
                    _ => P::fadd(0, 0, 1),
                });
                self.e(P::li(0, l.t_num as i32));
                self.e(P::stb(0, dst, 3));
                self.e(P::stfd(0, dst + l.num_off, 3));
            }
            0x48 | 0x67 => {
                // lt(x, y): unordered -> undefined, else Bool(x < y)
                if kind == 0x48 {
                    self.e(P::fcmpu(1, 0, 1));
                } else {
                    self.e(P::fcmpu(1, 1, 0));
                }
                self.e(P::li(0, l.t_undef as i32));
                let un = self.w.len();
                self.e(P::bc(P::BO_T, 4 + P::UN, 0));
                self.e(P::li(0, 1));
                let lt = self.w.len();
                self.e(P::bc(P::BO_T, 4 + P::LT, 0));
                self.e(P::li(0, 0));
                let w = self.w.len();
                P::patch_branch(&mut self.w, lt, w);
                self.e(P::stb(0, dst + l.bool_off, 3));
                self.e(P::li(0, l.t_bool as i32));
                let w2 = self.w.len();
                P::patch_branch(&mut self.w, un, w2);
                self.e(P::stb(0, dst, 3));
            }
            0x49 => {
                // a == b || (a is NaN && b is NaN)
                self.e(P::li(0, 1));
                self.e(P::fcmpu(1, 0, 1));
                let eq = self.w.len();
                self.e(P::bc(P::BO_T, 4 + P::EQ, 0));
                self.e(P::li(0, 0));
                let ne = self.w.len();
                self.e(P::bc(P::BO_F, 4 + P::UN, 0)); // ordered and not equal: false
                self.e(P::fcmpu(5, 0, 0));
                let bnum = self.w.len();
                self.e(P::bc(P::BO_F, 20 + P::UN, 0)); // b is a number: false
                self.e(P::fcmpu(5, 1, 1));
                let anum = self.w.len();
                self.e(P::bc(P::BO_F, 20 + P::UN, 0)); // a is a number: false
                self.e(P::li(0, 1));
                let w = self.w.len();
                for at in [eq, ne, bnum, anum] {
                    P::patch_branch(&mut self.w, at, w);
                }
                self.e(P::stb(0, dst + l.bool_off, 3));
                self.e(P::li(0, l.t_bool as i32));
                self.e(P::stb(0, dst, 3));
            }
            _ => unreachable!(),
        }
        if pop {
            self.e(P::addi(RLEN, RLEN, -1));
        }
    }

    /// Stores the value at r3+off into register `r` (16-byte copy; out-of-range ids: nothing, as set_current_register).
    fn store_reg(&mut self, r: u8, off: i32) {
        // set_current_register: the local cell when the id is in the local set, else global register id (< 4), else
        // nothing (no player-version rule on writes)
        let id = r as i32;
        if (r as u16) < self.a.local_regs {
            self.copy16(3, off, RLREG, id * 16);
        } else if id < 4 {
            self.copy16(3, off, RGREG, id * 16);
        }
    }

    /// Emits op i's inline code; false = generic only.
    fn inline(&mut self, i: usize) -> bool {
        let op = self.ops[i];
        let l = self.lay;
        let n = self.ops.len();
        match op.k {
            m::K_PUSH => {
                let its = &self.items[op.x as usize..op.x as usize + op.b as usize];
                let its: Vec<Item> = its.to_vec();
                self.push(i, &its)
            }
            m::K_JUMP => {
                self.br(P::b(0), Fx::Op(op.x as usize));
                true
            }
            m::K_IF if self.a.m71 => {
                self.need(i, 1);
                self.truth_call(i);
                self.e(P::addi(RLEN, RLEN, -1));
                self.e(P::cmplwi(0, 6, 0));
                self.br(P::bc(P::BO_F, P::EQ, 0), Fx::Op(op.x as usize));
                true
            }
            m::K_NOT_IF if self.a.fuse => {
                // fused: needs count + 1 < 2000 (else the generic path runs Not alone)
                self.e(P::cmplwi(0, RCNT, 1999));
                self.br(P::bc(P::BO_F, P::LT, 0), Fx::Slow(i));
                self.need(i, 1);
                self.truth_call(i);
                self.e(P::addi(RLEN, RLEN, -1));
                self.e(P::addi(RCNT, RCNT, 1));
                self.e(P::cmplwi(0, 6, 0));
                self.br(P::bc(P::BO_T, P::EQ, 0), Fx::Op(op.x as usize));
                self.br(P::b(0), Fx::Op(i + 2));
                true
            }
            0x12 if self.a.m70 => {
                // Not on Bool/Number/Undefined/Null
                self.need(i, 1);
                self.truth_call(i);
                self.e(P::li(0, 1));
                self.e(P::subf(6, 6, 0)); // r6 = 1 - truth
                self.e(P::stb(6, -16 + l.bool_off, 3));
                self.e(P::li(0, l.t_bool as i32));
                self.e(P::stb(0, -16, 3));
                true
            }
            0x17 if self.a.m70 => {
                self.e(P::cmplwi(0, RLEN, 0));
                self.br(P::bc(P::BO_T, P::EQ, 0), Fx::Slow(i));
                self.e(P::addi(RLEN, RLEN, -1));
                true
            }
            0x4c if self.a.m70 => {
                self.e(P::cmplwi(0, RLEN, 0));
                self.br(P::bc(P::BO_T, P::EQ, 0), Fx::Slow(i));
                self.e(P::cmplw(0, RLEN, RCAP));
                self.br(P::bc(P::BO_F, P::LT, 0), Fx::Slow(i));
                self.top_addr();
                self.copy16(3, -16, 3, 0);
                self.e(P::addi(RLEN, RLEN, 1));
                true
            }
            0x49 if self.a.m70 && self.a.eq => {
                // Equals2 through the stream's shared exact subroutine (numbers, and for SWF > 5 undefined/null/
                // booleans/clip references in every pair abstract_eq decides without user code)
                let l = self.lay;
                self.need(i, 2);
                self.eqx_used = true;
                self.br(P::b(0) | 1, Fx::Eqx);
                self.e(P::cmplwi(0, 6, 2));
                self.br(P::bc(P::BO_T, P::EQ, 0), Fx::Slow(i));
                self.e(P::stb(6, -32 + l.bool_off, 3));
                self.e(P::li(0, l.t_bool as i32));
                self.e(P::stb(0, -32, 3));
                self.e(P::addi(RLEN, RLEN, -1));
                true
            }
            0x0b | 0x0c | 0x0d | 0x47 | 0x48 | 0x67 if self.a.m70 => {
                self.num2(i);
                if op.k == 0x0d && self.a.swf_v < 5 {
                    let z = self.lit(0.0);
                    self.e(P::lfd(13, z, RLITS));
                    self.e(P::fcmpu(1, 1, 13));
                    self.br(P::bc(P::BO_T, 4 + P::EQ, 0), Fx::Slow(i));
                }
                self.binop_tail(op.k, -32, true);
                true
            }
            0x50 | 0x51 if self.a.m70 => {
                self.need(i, 1);
                self.e(P::lbz(5, -16, 3));
                self.tag_ne(l.t_num, Fx::Slow(i));
                let one = self.lit(1.0);
                self.e(P::lfd(0, -16 + l.num_off, 3));
                self.e(P::lfd(1, one, RLITS));
                self.e(if op.k == 0x50 { P::fadd(0, 0, 1) } else { P::fsub(0, 0, 1) });
                self.e(P::stfd(0, -16 + l.num_off, 3));
                true
            }
            m::K_STOREREG if self.a.m71 => {
                self.e(P::cmplwi(0, RLEN, 0));
                self.br(P::bc(P::BO_T, P::EQ, 0), Fx::Slow(i));
                self.top_addr();
                self.store_reg(op.a, -16);
                true
            }
            m::K_STOREREG_POP if self.a.fuse => {
                self.e(P::cmplwi(0, RCNT, 1999));
                self.br(P::bc(P::BO_F, P::LT, 0), Fx::Slow(i));
                self.e(P::cmplwi(0, RLEN, 0));
                self.br(P::bc(P::BO_T, P::EQ, 0), Fx::Slow(i));
                self.top_addr();
                self.store_reg(op.a, -16);
                self.e(P::addi(RLEN, RLEN, -1));
                self.e(P::addi(RCNT, RCNT, 1));
                self.br(P::b(0), Fx::Op(i + 2));
                true
            }
            m::K_PUSH_ARITH if self.a.fuse && self.a.m70 && (op.a != 0x49 || self.a.eq) => {
                self.e(P::cmplwi(0, RCNT, 1999));
                self.br(P::bc(P::BO_F, P::LT, 0), Fx::Slow(i));
                // a = the pushed number (literal or a Number register), b = the top
                match self.items[op.x as usize] {
                    Item::Num(v) => {
                        let lo = self.lit(v);
                        self.e(P::lfd(1, lo, RLITS));
                    }
                    Item::Reg(r) => match self.reg(r) {
                        Reg::Local(ro) => {
                            self.e(P::lbz(5, ro, RLREG));
                            self.tag_ne(l.t_num, Fx::Slow(i));
                            self.e(P::lfd(1, ro + l.num_off, RLREG));
                        }
                        Reg::Global(ro) => {
                            self.e(P::lbz(5, ro, RGREG));
                            self.tag_ne(l.t_num, Fx::Slow(i));
                            self.e(P::lfd(1, ro + l.num_off, RGREG));
                        }
                        Reg::Undef => return false,
                    },
                    _ => return false,
                }
                self.need(i, 1);
                self.e(P::lbz(5, -16, 3));
                self.tag_ne(l.t_num, Fx::Slow(i));
                self.e(P::lfd(0, -16 + l.num_off, 3));
                if op.a == 0x0d && self.a.swf_v < 5 {
                    let z = self.lit(0.0);
                    self.e(P::lfd(13, z, RLITS));
                    self.e(P::fcmpu(1, 1, 13));
                    self.br(P::bc(P::BO_T, 4 + P::EQ, 0), Fx::Slow(i));
                }
                self.binop_tail(op.a, -16, false);
                self.e(P::addi(RCNT, RCNT, 1));
                self.br(P::b(0), Fx::Op(i + 2));
                true
            }
            _ => {
                let _ = n;
                false
            }
        }
    }

    /// Static successors of op i's generic path (the executor arm's possible next indexes).
    fn successors(&self, i: usize) -> Vec<usize> {
        let op = self.ops[i];
        let mut v = vec![i + 1];
        match op.k {
            m::K_JUMP => v = vec![op.x as usize],
            m::K_IF | m::K_NOT_IF => {
                v.push(op.x as usize);
                if op.k == m::K_NOT_IF {
                    v.push(i + 2);
                }
            }
            m::K_PUSH_GM | m::K_PUSH_GM2 | m::K_STOREREG_POP | m::K_PUSH_ARITH => v.push(i + 2),
            m::K_PUSH_GV => {
                v.push(i + 2);
                v.push(i + 4);
            }
            _ => {}
        }
        v.retain(|&s| s <= self.ops.len());
        v
    }

    /// The generic path of op i: helper call, then continue at a static successor or return the index.
    fn generic(&mut self, i: usize, slow: bool) {
        self.e(P::li(4, i as i32));
        self.br(P::b(0) | 1, if slow { Fx::SlowStub } else { Fx::Stub });
        let succ = self.successors(i);
        for &s in &succ {
            self.e(P::cmplwi(0, 3, s as u32));
            self.br(P::bc(P::BO_T, P::EQ, 0), Fx::Op(s));
        }
        self.br(P::b(0), Fx::Epi);
    }
}

/// addis rt, ra, v (ra != 0)
fn addis(rt: u32, ra: u32, v: i32) -> u32 {
    (15 << 26) | (rt << 21) | (ra << 16) | (v as u32 & 0xffff)
}

/// Compiles stream ops into words (literal pool first). Err = rejection reason.
pub fn compile(ops: &[Op], items: &[Item], lay: Layout, a: Assume) -> Result<(Vec<u32>, usize, usize, u32, u32), &'static str> {
    let n = ops.len();
    if n < MIN_OPS {
        return Err("small");
    }
    if n > MAX_OPS {
        return Err("big");
    }
    let mut g = Gen { w: Vec::new(), fix: Vec::new(), op_at: vec![0; n + 1], slow_at: vec![0; n], tmo_at: vec![0; n], body_at: vec![0; n], stub_at: 0, slow_stub_at: 0, tick_stub_at: 0, truth_at: 0, truth_bad_at: 0, truth_used: false, eqx_at: 0, eqx_used: false, epi_at: 0, lay, a, ops, items, lits: vec![0.0, 1.0] };
    // prologue: frame, save r21..r31 and LR, load the context
    g.e(P::stwu(P::SP, -FRAME, P::SP));
    g.e(P::mflr(0));
    g.e(P::stw(0, FRAME + 4, P::SP));
    for (k, r) in (21..=31).enumerate() {
        g.e(P::stw(r, 8 + 4 * k as i32, P::SP));
    }
    g.e(P::mr(RCTX, 3));
    for (r, o) in [(RBASE, O_BASE), (RLEN, O_LEN), (RCAP, O_CAP), (RCNT, O_CNT), (RPOOL, O_POOL), (RPLEN, O_PLEN), (RLREG, O_LREGS), (RGREG, O_GREGS), (RLITS, O_LITS)] {
        g.e(P::lwz(r, o, RCTX));
    }
    let mut inl = 0u32;
    let mut inlined = vec![false; n];
    let mut gen_ops = 0u32;
    for i in 0..n {
        g.op_at[i] = g.w.len();
        let mark = (g.w.len(), g.fix.len(), g.lits.len());
        g.count(i);
        g.body_at[i] = g.w.len();
        if g.inline(i) {
            inl += 1;
            inlined[i] = true;
        } else {
            // a generic op is counted by the helper (the executor loop's count and 2000-action check, then the arm)
            g.w.truncate(mark.0);
            g.fix.truncate(mark.1);
            g.lits.truncate(mark.2);
            gen_ops += 1;
            g.generic(i, false);
        }
    }
    // profitability: generic ops run the interpreter's own arm plus a call; only streams with enough inline ops gain
    if (inl as usize) * 3 < n {
        return Err("ratio");
    }
    // end of block: the executor's loop makes the end-of-code count/test and returns Implicit
    g.op_at[n] = g.w.len();
    g.e(P::li(3, n as i32));
    g.br(P::b(0), Fx::Epi);
    // cold: generic paths of inlined ops (guard failures), timeout ticks
    for i in 0..n {
        if inlined[i] {
            g.slow_at[i] = g.w.len();
            g.generic(i, true);
            // timeout tick: the helper makes the executor's check (counter reset, point, time limit); the tick stub
            // goes to the epilogue on DONE, else returns here
            g.tmo_at[i] = g.w.len();
            g.e(P::li(4, i as i32));
            g.br(P::b(0) | 1, Fx::TickStub);
            g.br(P::b(0), Fx::Body(i));
        }
    }
    // flag entries of the stubs: r4 += SLOW / TICK
    g.slow_stub_at = g.w.len();
    g.e(addis(4, 4, (SLOW >> 16) as i32));
    g.br(P::b(0), Fx::Stub);
    g.tick_stub_at = g.w.len();
    g.e(addis(4, 4, (TICK >> 16) as i32));
    g.e(P::mflr(RLR));
    g.e(P::stw(RLEN, O_LEN, RCTX));
    g.e(P::stw(RCNT, O_CNT, RCTX));
    g.e(P::mr(3, RCTX));
    g.e(P::lwz(0, O_HELPER, RCTX));
    g.e(P::mtctr(0));
    g.e(P::BCTRL);
    for (r, o) in [(RBASE, O_BASE), (RLEN, O_LEN), (RCAP, O_CAP), (RCNT, O_CNT), (RPOOL, O_POOL), (RPLEN, O_PLEN)] {
        g.e(P::lwz(r, o, RCTX));
    }
    g.e(P::cmpwi(0, 3, -1));
    g.br(P::bc(P::BO_T, P::EQ, 0), Fx::Epi);
    g.e(P::mtlr(RLR));
    g.e(P::BLR);
    // shared generic-call stub: write back len/count, call the helper (r3 = ctx, r4 = op | flags), reload
    g.stub_at = g.w.len();
    g.e(P::mflr(RLR));
    g.e(P::stw(RLEN, O_LEN, RCTX));
    g.e(P::stw(RCNT, O_CNT, RCTX));
    g.e(P::mr(3, RCTX));
    g.e(P::lwz(0, O_HELPER, RCTX));
    g.e(P::mtctr(0));
    g.e(P::BCTRL);
    for (r, o) in [(RBASE, O_BASE), (RLEN, O_LEN), (RCAP, O_CAP), (RCNT, O_CNT), (RPOOL, O_POOL), (RPLEN, O_PLEN)] {
        g.e(P::lwz(r, o, RCTX));
    }
    g.e(P::mtlr(RLR));
    g.e(P::BLR);
    // shared leaf subroutine: truth value of the top (blr; r6 = 0/1, 2 = not Bool/Number/Undefined/Null)
    if g.truth_used {
        g.truth_at = g.w.len();
        g.truth(-16, Fx::TruthBad);
        g.e(P::BLR);
        g.truth_bad_at = g.w.len();
        g.e(P::li(6, 2));
        g.e(P::BLR);
    }
    if g.eqx_used {
        g.eqx_at = g.w.len();
        g.emit_eqx();
    }
    // epilogue: r3 = exit code; write back len/count
    g.epi_at = g.w.len();
    g.e(P::stw(RLEN, O_LEN, RCTX));
    g.e(P::stw(RCNT, O_CNT, RCTX));
    for (k, r) in (21..=31).enumerate() {
        g.e(P::lwz(r, 8 + 4 * k as i32, P::SP));
    }
    g.e(P::lwz(0, FRAME + 4, P::SP));
    g.e(P::mtlr(0));
    g.e(P::addi(P::SP, P::SP, FRAME));
    g.e(P::BLR);
    // fix branches
    let fix = std::mem::take(&mut g.fix);
    for (at, to) in fix {
        let t = match to {
            Fx::Op(i) => g.op_at[i.min(n)],
            Fx::Slow(i) => g.slow_at[i],
            Fx::Tmo(i) => g.tmo_at[i],
            Fx::Body(i) => g.body_at[i],
            Fx::Stub => g.stub_at,
            Fx::SlowStub => g.slow_stub_at,
            Fx::TickStub => g.tick_stub_at,
            Fx::Truth => g.truth_at,
            Fx::Eqx => g.eqx_at,
            Fx::TruthBad => g.truth_bad_at,
            Fx::Epi => g.epi_at,
        };
        if !P::patch_branch(&mut g.w, at, t) {
            return Err("branch");
        }
    }
    // literal pool first (8-byte aligned words), then code
    let mut out = Vec::with_capacity(g.lits.len() * 2 + g.w.len());
    for v in &g.lits {
        let b = v.to_ne_bytes();
        out.push(u32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
        out.push(u32::from_ne_bytes([b[4], b[5], b[6], b[7]]));
    }
    let lit_words = out.len();
    out.extend_from_slice(&g.w);
    Ok((out, lit_words, lit_words, inl, gen_ops))
}

/// Records a rejection.
pub fn reject(why: &str) {
    match why {
        "small" => REJ_SMALL.add(1),
        "big" => REJ_BIG.add(1),
        "budget" => REJ_BUDGET.add(1),
        "layout" => REJ_LAYOUT.add(1),
        "branch" => REJ_BRANCH.add(1),
        "ratio" => REJ_RATIO.add(1),
        _ => REJ_NEVER.add(1),
    }
}

/// Places compiled words: Wii = into the arena (code sync), PC = kept as a Vec. None = no room (budget).
pub fn place(words: Vec<u32>, lit_words: usize, entry: usize, a: Assume) -> Option<Code> {
    #[cfg(target_os = "rvl-ios")]
    {
        let at = arena::alloc(words.len())?;
        let p = arena::ARENA.ptr.get();
        // SAFETY: `at + len` is inside the arena (alloc checked); nothing runs this range yet
        unsafe {
            std::ptr::copy_nonoverlapping(words.as_ptr(), p.add(at), words.len());
            arena::wiiflash_m128_codesync(p.add(at) as *mut u8, ((words.len() * 4 + 31) & !31) as u32);
        }
        CODE_BYTES.add((words.len() * 4) as u32);
        Some(Code { assume: a, code_gen: GEN.get(), at, lit_words, entry })
    }
    #[cfg(not(target_os = "rvl-ios"))]
    {
        let used = CODE_BYTES.get() as usize;
        if used + words.len() * 4 > BUDGET.load(Relaxed) as usize {
            return None;
        }
        CODE_BYTES.add((words.len() * 4) as u32);
        Some(Code { assume: a, code_gen: GEN.get(), words, lit_words, entry })
    }
}

/// Runs compiled code with `ctx` (guest fields filled by the caller). Returns the exit code (op index or DONE).
#[cfg(target_os = "rvl-ios")]
pub fn run(code: &Code, ctx: &mut Ctx) -> u32 {
    let p = arena::ARENA.ptr.get();
    // SAFETY: the code was generated for this stream and placed in the live arena (same generation, checked by the
    // caller); it reads/writes only the context, the stack below its capacity, the register cells and the pool.
    unsafe {
        ctx.lits = p.add(code.at) as u32;
        let f: unsafe extern "C" fn(*mut Ctx) -> u32 = std::mem::transmute(p.add(code.at + code.entry));
        f(ctx)
    }
}

/// The helper the generated code calls (Wii: through Ctx.helper).
pub extern "C" fn helper(ctx: *mut Ctx, pc: u32) -> u32 {
    if pc & TICK != 0 {
        TICKS.add(1);
    } else if pc & SLOW != 0 {
        GUARD_FAILS.add(1);
        GENERIC_CALLS.add(1);
    } else {
        GENERIC_CALLS.add(1);
    }
    // SAFETY: ctx is the running context (set up by the activation glue); `call` matches its frame
    unsafe { ((*ctx).call)(ctx, pc) }
}

#[cfg(not(target_os = "rvl-ios"))]
pub mod pc {
    //! PC: the generated words run in the M128 PowerPC interpreter. Windows: context, stack staging, pool staging,
    //! local and global register cells, literal pool (part of the code words).
    use super::*;
    pub const W_CTX: u32 = 0x1000_0000;
    pub const W_STACK: u32 = 0x2000_0000;
    pub const W_POOL: u32 = 0x3000_0000;
    pub const W_LREG: u32 = 0x4000_0000;
    pub const W_GREG: u32 = 0x5000_0000;
    pub const W_LITS: u32 = 0x6000_0000;
    pub const W_SP: u32 = 0x7000_0000;
    pub const STAGE: usize = 4096;

    /// Host-side buffers the helper glue copies through (stack and pool staging).
    pub struct Stage {
        pub stack: Vec<[u8; 16]>,
        pub pool: Vec<[u8; 16]>,
    }

    /// Runs `code` with windows over the given host memory. `helper` is called with (pc) and must refresh the stage
    /// and ctx fields itself. Returns the exit code.
    pub fn run(code: &Code, ctx: *mut Ctx, stage: *mut Stage, lregs: (*mut u8, usize), gregs: *mut u8, helper: &mut dyn FnMut(u32) -> u32) -> u32 {
        let mut h = |r: &mut [u32; 32], i: usize| {
            assert_eq!(i, 0, "unknown helper");
            assert_eq!(r[3], W_CTX);
            let pc = r[4];
            r[3] = helper(pc);
        };
        let mut sp = [0u8; 512];
        let words = &code.words;
        // SAFETY: the stage outlives the run (owned by the caller)
        let st = unsafe { &mut *stage };
        let mut cpu = P::Cpu::new(&mut h);
        cpu.windows.push(P::Window { base: W_CTX, host: ctx as *mut u8, len: CTX_GUEST });
        cpu.windows.push(P::Window { base: W_STACK, host: st.stack.as_mut_ptr() as *mut u8, len: (st.stack.len() * 16) as u32 });
        cpu.windows.push(P::Window { base: W_POOL, host: st.pool.as_mut_ptr() as *mut u8, len: (st.pool.len() * 16) as u32 });
        if lregs.1 > 0 {
            cpu.windows.push(P::Window { base: W_LREG, host: lregs.0, len: (lregs.1 * 16) as u32 });
        }
        cpu.windows.push(P::Window { base: W_GREG, host: gregs, len: 64 });
        cpu.windows.push(P::Window { base: W_LITS, host: words.as_ptr() as *mut u8, len: (code.lit_words * 4) as u32 });
        cpu.windows.push(P::Window { base: W_SP, host: sp.as_mut_ptr(), len: 512 });
        cpu.r[1] = W_SP + 496;
        cpu.r[3] = W_CTX;
        // SAFETY: the caller's context (alive for the run)
        unsafe {
            (*ctx).lits = W_LITS;
            (*ctx).helper = P::HELPER_BASE;
        }
        if let Err(e) = cpu.run(words, code.entry, 1 << 34) {
            panic!("M145 native AVM1: generated code failed in the PowerPC interpreter: {e}");
        }
        let x = cpu.executed;
        let lo = PC_INSNS_LO.get() as u64 + (x & 0xffff_ffff);
        PC_INSNS_LO.set(lo as u32);
        PC_INSNS_HI.add(((x >> 32) + (lo >> 32)) as u32);
        cpu.r[3]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m145_probe_rejects_odd_layouts() {
        let mut u = [0u8; 16];
        let mut nl = [0u8; 16];
        nl[0] = 1;
        let mut t = [0u8; 16];
        t[0] = 2;
        t[1] = 1;
        let mut f = [0u8; 16];
        f[0] = 2;
        let mut num = [0u8; 16];
        num[0] = 3;
        num[8..].copy_from_slice(&1.5f64.to_ne_bytes());
        let mut s = [0u8; 16];
        s[0] = 4;
        assert!(probe(&u, &nl, &t, &f, &num, 1.5, Some(&s)).is_some());
        u[0] = 7;
        assert!(probe(&u, &nl, &t, &f, &num, 1.5, Some(&s)).is_none());
    }
}
