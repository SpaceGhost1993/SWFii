//! WiiFlash Mission 128 (E): selective AVM2 -> PowerPC translator ("JIT"), experimental, OFF by default
//! (opt-in: empty SD:/wiiflash/m128-jit-on.txt; PC: WIIFLASH_M128_JIT=1).
//!
//! What is translated: a REGION = the ops reachable from a hot loop header (the target of a backward branch taken
//! `HOT` times in `Activation::m128_fast_run`) through the op subset below, in one method. Unsupported ops, and
//! supported ops whose operands the generated code does not handle, are side exits: the region returns (ip, stack
//! pointer) and the interpreter continues there. Every exit happens BEFORE the op it stops at has done anything (or
//! exactly where the fast run's own partial fused ops stop), so the interpreter then executes that op normally (same
//! results, same errors at the same ip).
//!
//! Generated code keeps every AVM2 value in the frame's own memory (the cells the interpreter uses), so a side exit
//! needs no state reconstruction and the GC sees exactly what it sees in the interpreter (no value lives only in a
//! register across a call; the only call is `m128_jit_get_slot`, which neither allocates nor runs user code). What it
//! removes: dispatch, the operand-stack pointer (static depth at every op, verified bytecode), bounds checks the
//! verifier already guarantees, and the timeout counter's memory traffic (kept in r29, written back at exit; a branch
//! that would reach the 10000-action boundary is a side exit, so the interpreter's timeout_check runs it).
//!
//! Op subset: GetLocal SetLocal StoreLocal Kill PushInt PushUint PushDouble PushTrue PushFalse PushNull PushUndefined
//! Pop Dup Swap Not GetSlot IncLocalI DecLocalI AddI SubtractI IncrementI DecrementI CoerceA Nop Jump IfTrue IfFalse
//! PopJump M125LocalSlot M125LocalLocal M125SetLocalGetLocal M125SlotSlot M125IfLocalTrue/False M125IfPopTrue/False
//! M127CmpIf (Integer pairs and Number pairs; StrictEquals and mixed pairs exit) M127NullIf.
//! Truth tests (Not, IfTrue, ...) are done inline for Bool, Integer, Null, Undefined; other values exit.
//!
//! Value layout: probed at run time (`probe`) and verified against the live frame at every compile (`verify`): if the
//! compiler's layout of `Value` is not what the code generator assumes, nothing is compiled (stat `layout_fail`).
//!
//! Code cache: one arena of `BUDGET` bytes (default 128 KiB, allocated at the first compile, 32-byte aligned), regions
//! appended; when full the whole cache is flushed with no region running (M129: deferred while one runs; the first 64
//! flushes free, then at most one per 500,000 region calls). Regions are keyed by the method's parsed-code address +
//! entry ip in a 2048-entry 2-way table (compiled entries are never replaced), and checked against the op at the entry
//! ip and the entry stack pointer before every call. Code is never freed while a game runs (SWFii restarts between big games).
//!
//! The PC harness runs the generated PowerPC words with `wiiflash_ppc::Cpu` (count mode: also counts AVM2 ops executed
//! in regions), so PC regression runs with the JIT on are differential tests of the same code generator.
use crate::avm2::op::Op;
use crate::avm2::Value;
use crate::avm2::object::TObject;
use crate::wiiflash_ppc as P;
use std::cell::{Cell, UnsafeCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static JIT: AtomicBool = AtomicBool::new(false);
pub static BUDGET: AtomicU32 = AtomicU32::new(512 * 1024); // M131: 512 KiB (Dolphin, 16-byte slots: Run 3 window 25.6 -> 24.4 M, whole route 31.8 M without OOM, peak heap 57.0 MB). M129: 192 KiB (w10 Dolphin: Run 3 route 32.6 vs 34.7 M cycles at 128 KiB; full route without OOM). 256 KiB + 4096 entries ran Run 3 out of MEM2 (OOM at loop 3020)
pub static HOT: AtomicU32 = AtomicU32::new(512); // M129: 512 (64 before; fewer cold regions compiled)
/// Mission 129: counting entries' hits halved at every flush (m128-jit-on.txt "decay=0" turns it off).
pub static M129_DECAY: AtomicBool = AtomicBool::new(true);
/// Stats: regions compiled / rejected, code bytes, region calls, AVM2 ops executed inside regions (PC count mode
/// only), compile time (µs), layout failures, cache-full refusals, self-test result (0 not run, 1 pass, 2 fail).
pub static COMPILED: AtomicU32 = AtomicU32::new(0);
pub static REJECTED: AtomicU32 = AtomicU32::new(0);
pub static CODE_BYTES: AtomicU32 = AtomicU32::new(0);
pub static CALLS: AtomicU32 = AtomicU32::new(0);
pub static OPS_IN_JIT: AtomicU32 = AtomicU32::new(0);
pub static COMPILE_US: AtomicU32 = AtomicU32::new(0);
pub static LAYOUT_FAIL: AtomicU32 = AtomicU32::new(0);
pub static FULL: AtomicU32 = AtomicU32::new(0);
pub static SELFTEST: AtomicU32 = AtomicU32::new(0);
pub static LAST_REJECT: AtomicU32 = AtomicU32::new(0);

/// Region size limit (ops). Mission 129: 512 (method regions span whole methods).
const MAX_OPS: usize = 512;

// ---------------------------------------------------------------------------------------------------------------
// Mission 129 (C1/C2): generic op calls inside regions, and regions at hot method entries
// ---------------------------------------------------------------------------------------------------------------
/// C2 (m128-jit-on.txt "calls=0" turns it off): an op the generator does not translate, with a known stack effect
/// (`generic_effect`), is executed INSIDE the region through `m129_jit_op` (the interpreter's own code for the op,
/// `Activation::m129_exec_op`) instead of ending the region. Errors and an unexpected stack depth leave the region
/// right after the op (the interpreter then handles the error at that op, exactly as its own dispatch would).
pub static M129_CALLS: AtomicBool = AtomicBool::new(true);
/// Mission 129 (C5): fast paths (helper `m129_jit_fast`, generic call only when it declines) for the most frequent
/// generic ops of the Run 3 route: CoerceI, GetScriptGlobals, Divide, Modulo, Negate, SetSlotCoerceI.
pub static M129_FAST: AtomicBool = AtomicBool::new(true);
#[cfg(not(target_os = "rvl-ios"))]
thread_local! {
    /// Mission 129: compile M128 regions only (no generic op calls, no fast/compare helpers) on this thread: the M128
    /// region tests run helper-free code without touching the global switches other tests read.
    pub static M128_ONLY: Cell<bool> = const { Cell::new(false) };
}
#[cfg(not(target_os = "rvl-ios"))]
fn m128_only() -> bool {
    M128_ONLY.with(|c| c.get())
}
#[cfg(target_os = "rvl-ios")]
fn m128_only() -> bool {
    false
}
/// Sets `M128_ONLY` for this thread (the Wii has no such override: nothing).
fn set_m128_only(on: bool) {
    #[cfg(not(target_os = "rvl-ios"))]
    M128_ONLY.with(|c| c.set(on));
    #[cfg(target_os = "rvl-ios")]
    let _ = on;
}
fn calls_on() -> bool {
    M129_CALLS.load(Relaxed) && !m128_only()
}
fn fast_on() -> bool {
    M129_FAST.load(Relaxed) && !m128_only()
}
/// C1 ("methods=0" turns it off): a region also starts at the entry of a method called HOT times (whole method,
/// up to MAX_OPS ops), not only at hot loop heads.
pub static M129_METHODS: AtomicBool = AtomicBool::new(true);
/// Mission 131 (F2, m131-numinline-off.txt turns it off): Add/Subtract/Multiply of two Numbers and Add/Subtract of
/// two Integers (no overflow) inline; other operands call m128_jit_binop as before.
pub static M131_NUMINLINE: AtomicBool = AtomicBool::new(true);
/// Mission 131 (F2): binop sites compiled inline (statistics).
pub static M131_NUMINLINE_SITES: AtomicU32 = AtomicU32::new(0);
/// Statistics (player thread only; plain counters, no atomic read-modify-write on the hot path).
pub struct Stat(Cell<u32>);
// SAFETY: single-threaded use (see `Global`).
unsafe impl Sync for Stat {}
impl Stat {
    #[inline(always)]
    pub fn add(&self, n: u32) {
        self.0.set(self.0.get().wrapping_add(n));
    }
    pub fn get(&self) -> u32 {
        self.0.get()
    }
}
/// generic op calls made by regions / of them that left the region (error or stack-depth check) / method-entry
/// regions compiled / compiles refused while a region was running (no flush then)
pub static GEN_CALLS: Stat = Stat(Cell::new(0));
pub static GEN_EXITS: Stat = Stat(Cell::new(0));
pub static METHOD_REGIONS: Stat = Stat(Cell::new(0));
pub static BUSY_REFUSED: Stat = Stat(Cell::new(0));
/// Regions currently running (nested through generic op calls that run user code).
static ACTIVE: Stat = Stat(Cell::new(0));
/// A full cache could not be flushed because a region was running: flush at the next region entry from the
/// interpreter with no region running (no compiles until then); deferred flushes done.
static PENDING_FLUSH: Stat = Stat(Cell::new(0));
pub static DEFERRED_FLUSHES: Stat = Stat(Cell::new(0));
/// New hot candidates not tracked because both slots of their set hold compiled regions.
pub static SET_FULL: Stat = Stat(Cell::new(0));
/// Region lookups (every `enter`): the flush rate limit's clock.
static LOOKUPS: Stat = Stat(Cell::new(0));
/// m129_jit_fast results.
pub static FAST_DONE: Stat = Stat(Cell::new(0));
pub static FAST_DECLINED: Stat = Stat(Cell::new(0));

/// The interpreter state a region's generic op calls need (built by `Activation::m128_fast_run` on its stack).
#[repr(C)]
pub struct OpCtx {
    /// the Activation (erased type), its method's ops (pointer, length)
    pub act: *mut (),
    pub ops: *const (),
    pub nops: usize,
    /// where the running region keeps the timeout counter (set by `enter` before each run)
    pub tc: *mut u32,
    /// `Option<Error<'gc>>` of the fast run (erased): an op's error
    pub err: *mut (),
    /// (ip, sp) to continue at after a generic-op exit
    pub exit: (usize, usize),
    /// Activation::m129_tramp
    pub tramp: unsafe fn(&mut OpCtx, usize, usize, usize) -> u32,
    /// Mission 156 (G1): the cells are a frame of m155_lean.rs, not the Activation's operand stack
    pub lean: bool,
}
struct CtxSlot(Cell<*mut OpCtx>);
// SAFETY: single-threaded use (see `Global`).
unsafe impl Sync for CtxSlot {}
static CTX: CtxSlot = CtxSlot(Cell::new(std::ptr::null_mut()));

/// Native helper called by generated code for a generic op: runs op `ip` with stack pointer `sp`; 1 = done and the
/// stack pointer is `want`; 0 = leave the region (OpCtx::exit says where; an error is in OpCtx::err).
pub extern "C" fn m129_jit_op(ip: u32, sp: u32, want: u32) -> u32 {
    let c = CTX.0.get();
    if c.is_null() {
        return 0;
    }
    GEN_CALLS.add(1);
    // SAFETY: CTX is set by `enter` for the region that is running (this call comes from it) to the OpCtx of the fast
    // run that entered it; that OpCtx lives on the fast run's stack frame for the whole region run.
    let r = unsafe { ((*c).tramp)(&mut *c, ip as usize, sp as usize, want as usize) };
    if r == 0 {
        GEN_EXITS.add(1);
    }
    r
}

/// Mission 129: comparison of cells k, k+1 for the operand types the inline code does not take: the result
/// M127CmpIf / LessThan.. compute for them (num_cmp for mixed Integer/Number, then op_equals' abstract equality for
/// pure values (eq_pure) and op_strict_equals (strict_eq, always pure)); 2 = not decided here (the region exits).
pub extern "C" fn m129_jit_cmp(cell: *mut u8, cmp: u32) -> u32 {
    // SAFETY: two consecutive frame cells (see m128_jit_get_index).
    let (ac, bc) = unsafe { (&*(cell as *const Cell<Value<'static>>), &*(cell.add(16) as *const Cell<Value<'static>>)) };
    let (a, b) = (ac.get(), bc.get());
    if let Some(t) = crate::wiiflash_m128::num_cmp(cmp as u8, a, b) {
        return t as u32;
    }
    match cmp {
        0 => eq_pure(a, b).map_or(2, |t| t as u32),
        1 => a.strict_eq(&b) as u32,
        _ => 2,
    }
}

const FAST_COERCE_I: u32 = 0;
/// Mission 129 (C5): `m129_jit_fast` kind and argument for a generic op (the helper works on the first popped cell).
fn fast_kind(op: &Op<'_>, ip: usize) -> Option<(u32, u32)> {
    let small = |x: usize| (x < (1 << 27)).then_some(x as u32);
    Some(match op {
        Op::CoerceI => (FAST_COERCE_I, 0),
        Op::Divide => (1, 0),
        Op::Modulo => (2, 0),
        Op::Negate => (3, 0),
        Op::GetScriptGlobals { .. } => (4, small(ip)?),
        Op::SetSlotCoerceI { index } => (5, small(*index)?),
        // Mission 156 (G1): calls without the interpreter's layers (Activation::m156_call)
        Op::CallMethod { .. } | Op::CallNative { .. } if CALLS_ON.load(Relaxed) => (FAST_CALL, 0),
        Op::M155GlobalSlot { .. } if CALLS_ON.load(Relaxed) => (4, small(ip)?),
        Op::BitAnd if CALLS_ON.load(Relaxed) => (FAST_BITS, 0),
        Op::BitOr if CALLS_ON.load(Relaxed) => (FAST_BITS, 1),
        Op::BitXor if CALLS_ON.load(Relaxed) => (FAST_BITS, 2),
        Op::NegateI if CALLS_ON.load(Relaxed) => (FAST_BITS, 3),
        _ => return None,
    })
}
const FAST_CALL: u32 = 6;
/// Bit operations and NegateI: Integer operands inline, the others in the helper.
const FAST_BITS: u32 = 7;
pub static CALLS_ON: AtomicBool = AtomicBool::new(true);
/// Calls made there / passed on to the interpreter's own op.
pub static CALLS_DONE: [Stat; 2] = [const { Stat(Cell::new(0)) }; 2];

/// Native helper for the fast paths (see `fast_kind`): `cell` = the first cell the op pops (or pushes, for
/// GetScriptGlobals), `arg` = kind | x << 4. Each path is the op's own computation for the operand types it accepts
/// (identical results). `m129_fast`: 1 = done, 0 = declined (nothing changed); then the generic op runs.
pub extern "C" fn m129_jit_fast(cell: *mut u8, arg: u32, ip: u32, sp: u32, want: u32) -> u32 {
    if arg & 15 == FAST_CALL {
        let c = CTX.0.get();
        if !c.is_null() {
            // SAFETY: as in m129_jit_op; `cell` = the receiver's cell, the arguments follow it
            match unsafe { crate::avm2::activation::m156_call(&mut *c, cell as *mut Value<'static>, ip as usize, sp as usize) } {
                Some(done) => {
                    CALLS_DONE[0].add(1);
                    return done as u32;
                }
                None => CALLS_DONE[1].add(1),
            }
        }
        return m129_jit_op(ip, sp, want);
    }
    if m129_fast(cell, arg) != 0 {
        FAST_DONE.add(1);
        return 1;
    }
    FAST_DECLINED.add(1);
    // declined (nothing changed): the generic op, as m129_jit_op (1 = done, 0 = left the region)
    m129_jit_op(ip, sp, want)
}
#[inline(always)]
fn m129_fast(cell: *mut u8, arg: u32) -> u32 {
    use crate::ecma_conversions::f64_to_wrapping_i32;
    use Value as V;
    let (kind, x) = (arg & 15, (arg >> 4) as usize);
    // SAFETY: frame cells computed by generated code from the frame base (two cells for kinds 1, 2 and 5).
    let c0 = unsafe { &*(cell as *const Cell<Value<'static>>) };
    let c1 = || unsafe { &*(cell.add(16) as *const Cell<Value<'static>>) };
    let num = |v: Value<'static>| match v {
        V::Integer(i) => Some(i as f64),
        V::Number(n) => Some(n),
        _ => None,
    };
    // coerce_to_i32 for the types that need no activation
    let int = |v: Value<'static>| match v {
        V::Integer(i) => Some(i),
        V::Number(n) => Some(f64_to_wrapping_i32(n)),
        V::Bool(b) => Some(b as i32),
        V::Undefined | V::Null => Some(0),
        _ => None,
    };
    match kind {
        FAST_COERCE_I => match int(c0.get()) {
            Some(i) => {
                c0.set(V::Integer(i));
                1
            }
            None => 0,
        },
        1 | 2 => {
            let (Some(a), Some(b)) = (num(c0.get()), num(c1().get())) else { return 0 };
            // op_divide: Value::from(a / b).try_promote_number(); op_modulo: push_stack(a % b)
            c0.set(if kind == 1 { V::from(a / b).try_promote_number() } else { V::Number(a % b) });
            1
        }
        FAST_BITS => {
            let Some(a) = int(c0.get()) else { return 0 };
            if x == 3 {
                c0.set(V::Integer(a.wrapping_neg()));
                return 1;
            }
            let Some(b) = int(c1().get()) else { return 0 };
            c0.set(V::Integer(match x {
                0 => a & b,
                1 => a | b,
                _ => a ^ b,
            }));
            1
        }
        3 => match num(c0.get()) {
            Some(a) => {
                c0.set(V::Number(-a));
                1
            }
            None => 0,
        },
        4 => {
            let c = CTX.0.get();
            if c.is_null() {
                return 0;
            }
            // SAFETY: the running region's OpCtx (see m129_jit_op): its method's ops
            let (ops, n) = unsafe { ((*c).ops as *const Op<'static>, (*c).nops) };
            if x >= n {
                return 0;
            }
            // SAFETY: x < n
            let (Op::GetScriptGlobals { script } | Op::M155GlobalSlot { script, .. }) = (unsafe { &*ops.add(x) }) else { return 0 };
            match script.m129_globals_ready() {
                Some(g) => {
                    c0.set(V::Object(g));
                    1
                }
                None => 0,
            }
        }
        5 => {
            // op_set_slot_coerce_i: object first (null/undefined: the generic op raises the error), then the value
            if !matches!(c0.get(), V::Object(_)) {
                return 0;
            }
            let Some(i) = int(c1().get()) else { return 0 };
            c1().set(V::Integer(i));
            m128_jit_set_slot(cell, x as u32)
        }
        _ => 0,
    }
}

/// Stack effect (values popped, values pushed) of the ops a region may run through `m129_jit_op`; None = not one.
/// The run-time check of the resulting stack pointer backs this table up (a mismatch leaves the region).
pub fn generic_effect(op: &Op<'_>) -> Option<(u32, u32)> {
    let lz = |m: &crate::avm2::multiname::Multiname<'_>| m.has_lazy_name() as u32 + m.has_lazy_ns() as u32;
    Some(match op {
        Op::PushString { .. } | Op::PushNamespace { .. } | Op::GetScriptGlobals { .. } | Op::GetOuterScope { .. }
        | Op::GetScopeObject { .. } | Op::M155ScopeSlot { .. } | Op::FindDef { .. } | Op::NewFunction { .. } | Op::HasNext2 { .. }
        // (Mission 155: the first op of the sequence only; the others follow it unchanged)
        | Op::M155HasNextIf { .. } | Op::M155GlobalSlot { .. } => (0, 1),
        Op::FindProperty { multiname } | Op::FindPropStrict { multiname } => (lz(multiname), 1),
        Op::GetPropertyStatic { .. } => (1, 1),
        Op::GetPropertySlow { multiname } => (1 + lz(multiname), 1),
        Op::GetPropertyFast { .. } => (2, 1),
        Op::SetPropertyStatic { .. } => (2, 0),
        Op::SetPropertySlow { multiname } | Op::InitProperty { multiname } => (2 + lz(multiname), 0),
        Op::SetPropertyFast { .. } => (3, 0),
        Op::GetSuper { multiname } | Op::DeleteProperty { multiname } => (1 + lz(multiname), 1),
        Op::SetSuper { multiname } => (2 + lz(multiname), 0),
        Op::CallProperty { multiname, num_args } | Op::CallPropLex { multiname, num_args } | Op::CallSuper { multiname, num_args }
        | Op::ConstructProp { multiname, num_args } => (num_args + 1 + lz(multiname), 1),
        Op::CallPropVoid { multiname, num_args } => (num_args + 1 + lz(multiname), 0),
        Op::CallMethod { num_args, push_return_value, .. } | Op::CallNative { num_args, push_return_value, .. } => {
            (num_args + 1, *push_return_value as u32)
        }
        Op::CallStatic { num_args, .. } | Op::Construct { num_args } => (num_args + 1, 1),
        Op::Call { num_args } => (num_args + 2, 1),
        Op::ConstructSuper { num_args } => (num_args + 1, 0),
        Op::NewArray { num_args } => (*num_args, 1),
        Op::NewObject { num_args } => (num_args * 2, 1),
        Op::SetSlot { .. } | Op::SetSlotCoerceI { .. } | Op::SetSlotNoCoerce { .. } => (2, 0),
        Op::GetSlot { .. } | Op::Coerce { .. } | Op::CoerceB | Op::CoerceD | Op::CoerceI | Op::CoerceO | Op::CoerceS
        | Op::CoerceU | Op::ConvertO | Op::ConvertS | Op::IsType { .. } | Op::AsType { .. } | Op::TypeOf | Op::Negate
        | Op::NegateI | Op::Increment | Op::Decrement | Op::IncrementI | Op::DecrementI | Op::BitNot | Op::Not => (1, 1),
        Op::Add { .. } | Op::AddI | Op::Subtract { .. } | Op::SubtractI | Op::Multiply | Op::MultiplyI | Op::Divide
        | Op::Modulo | Op::LShift | Op::RShift | Op::URShift | Op::BitAnd | Op::BitOr | Op::BitXor | Op::Equals
        | Op::StrictEquals | Op::LessThan | Op::LessEquals | Op::GreaterThan | Op::GreaterEquals | Op::In
        | Op::InstanceOf | Op::IsTypeLate | Op::AsTypeLate | Op::NextName | Op::NextValue | Op::HasNext => (2, 1),
        Op::PushScope { .. } | Op::PushWith => (1, 0),
        Op::PopScope | Op::IncLocal { .. } | Op::DecLocal { .. } | Op::IncLocalI { .. } | Op::DecLocalI { .. } => (0, 0),
        // (not Throw: it never continues, and the op after it may be a jump target of another depth)
        _ => return None,
    })
}
/// Loop-head table entries (2-way sets, since Mission 155.2 WAYS places; 44 bytes each on the Wii). Mission 129: 2048 (88 KiB; 4096 with a 256 KiB
/// arena ran Run 3 out of MEM2 in Dolphin): method-entry regions made 1024 thrash (a compiled entry that was replaced left its code unreachable in the arena until the next
/// flush, so the arena filled and the flush limit was reached at any budget).
const TABLE: usize = 2048;
/// Mission 155 (E2): with compiled loops only.
const TABLE_LOOPS: usize = 256;
/// Whole-cache flushes when the arena is full. Mission 129: the first MAX_FLUSH are free; after that a flush needs
/// FLUSH_GAP region lookups (compiled or not) since the previous one (deterministic rate limit; region calls would not
/// do: with a full, stale cache they nearly stop; M128 froze the cache after MAX_FLUSH, so
/// code that became hot later in a long game was never compiled).
pub static FLUSHES: AtomicU32 = AtomicU32::new(0);
const MAX_FLUSH: u32 = 64;
const FLUSH_GAP: u32 = 500_000;

/// PC harness only (WIIFLASH_M128_JIT_STATS=1): which ops end regions (rejections) and where compiled regions exit
/// at run time (weighted by executions): the list of ops to translate next.
#[cfg(not(target_os = "rvl-ios"))]
pub mod pcstats {
    use std::collections::HashMap;
    use std::sync::Mutex;
    pub static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    pub static EXITS: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
    pub static REJ: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
    /// Mission 129: generic ops run from regions (by op name).
    pub static GEN: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
    pub fn name(op: &crate::avm2::op::Op<'_>) -> String {
        let d = format!("{op:?}");
        d.split(|c: char| c == ' ' || c == '{' || c == '(').next().unwrap_or("").to_string()
    }
    pub fn add(m: &Mutex<Option<HashMap<String, u64>>>, k: String) {
        *m.lock().unwrap().get_or_insert_with(HashMap::new).entry(k).or_insert(0) += 1;
    }
    fn top(m: &Mutex<Option<HashMap<String, u64>>>, n: usize) -> String {
        let g = m.lock().unwrap();
        let mut v: Vec<(&String, &u64)> = g.as_ref().map(|h| h.iter().collect()).unwrap_or_default();
        v.sort_by(|a, b| b.1.cmp(a.1));
        v.iter().take(n).map(|(k, c)| format!("{k}={c}")).collect::<Vec<_>>().join(", ")
    }
    /// Mission 129: compile census (key = (ops address, ip), content hash, size).
    #[derive(Default)]
    pub struct Census {
        n: u64,
        bytes: u64,
        keys: HashMap<(usize, usize), u32>,
        same_key: u64,
        same_key_bytes: u64,
        hashes: HashMap<u64, (usize, usize)>,
        same_code_new_key: u64,
        same_code_new_key_bytes: u64,
        sizes: Vec<u32>,
    }
    pub static CENSUS: Mutex<Option<Census>> = Mutex::new(None);
    pub fn compiled(key: usize, ip: usize, code: &[u32]) {
        use std::hash::{Hash, Hasher};
        let mut g = CENSUS.lock().unwrap();
        let c = g.get_or_insert_with(Census::default);
        let b = code.len() as u64 * 4;
        c.n += 1;
        c.bytes += b;
        c.sizes.push(b as u32);
        let k = c.keys.entry((key, ip)).or_insert(0);
        if *k > 0 {
            c.same_key += 1;
            c.same_key_bytes += b;
        }
        *k += 1;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        code.hash(&mut h);
        ip.hash(&mut h);
        match c.hashes.get(&h.finish()) {
            Some(&kk) if kk != (key, ip) => {
                c.same_code_new_key += 1;
                c.same_code_new_key_bytes += b;
            }
            Some(_) => {}
            None => {
                c.hashes.insert(h.finish(), (key, ip));
            }
        }
    }
    fn census() -> String {
        let mut g = CENSUS.lock().unwrap();
        let Some(c) = g.as_mut() else { return "none".into() };
        c.sizes.sort_unstable();
        let q = |f: f64| c.sizes.get(((c.sizes.len() as f64 - 1.0) * f) as usize).copied().unwrap_or(0);
        format!("compiles {}, {} bytes; distinct keys {}; recompiles of a key {} ({} bytes); same code under a new key {} ({} bytes); region bytes median {} p90 {} p99 {} max {}",
            c.n, c.bytes, c.keys.len(), c.same_key, c.same_key_bytes, c.same_code_new_key, c.same_code_new_key_bytes, q(0.5), q(0.9), q(0.99), q(1.0))
    }
    pub fn report() -> String {
        format!("M128 JIT exits (op at exit, executions): {}
M128 JIT rejections (reason: blocking op): {}
M129 JIT generic ops (op, executions): {}
M129 JIT compile census: {}", top(&EXITS, 40), top(&REJ, 40), top(&GEN, 40), census())
    }
}

#[inline(always)]
pub fn on() -> bool {
    JIT.load(Relaxed)
}

/// Mission 155 (E2): compiled LOOPS only: the ordinary interpreter (and m155_lean.rs) runs everything, and only a loop
/// that keeps going (a method call past its 8th jump back, then every 16th) is counted and compiled, into a small code
/// area. The full JIT (`on`) slows down games whose time is spread over many small methods; this costs them nothing.
pub static LOOPS: AtomicBool = AtomicBool::new(false);
pub static LOOPS_BUDGET: AtomicU32 = AtomicU32::new(96 * 1024);
/// Counted jumps back (each stands for 16) before a loop is compiled.
pub static LOOPS_HOT: AtomicU32 = AtomicU32::new(24);
#[inline(always)]
pub fn loops() -> bool {
    LOOPS.load(Relaxed) && !JIT.load(Relaxed)
}
fn budget() -> u32 {
    if on() { BUDGET.load(Relaxed) } else { LOOPS_BUDGET.load(Relaxed) }
}
fn hot() -> u32 {
    if on() { HOT.load(Relaxed) } else { LOOPS_HOT.load(Relaxed) }
}

/// Largest share (percent) of ops without generated code in a compiled loop, and the loops left alone for it.
pub static LOOPS_HEAVY: AtomicU32 = AtomicU32::new(20);
pub static LOOPS_SKIPPED: AtomicU32 = AtomicU32::new(0);

// Mission 156 (G1): a method called very often whose loops only turn a few times (Run 3's neighbour linking: 1,050 calls
// of 4 turns per update) never reached the 8th jump back. Its calls are counted at their first jump back; after
// SHORT_CALLS of them the loops are looked up (and compiled) from the first jump on. A method whose loops then do not
// run compiled SHORT_MISSES times in a row goes back to the 8-jump rule for good.
const SHORT_N: usize = 512;
/// [loops of a method, a small method]: for small methods it is a rate: the counts are halved every LEAN_WINDOW calls
/// (about 1 % of all small calls and more), so that the code area holds the busiest ones of the present scene.
const SHORT_CALLS: [u32; 2] = [1500, 10_000];
const LEAN_WINDOW: u32 = 1 << 20;
static LEAN_CALLS: Stat = Stat(Cell::new(0));
const SHORT_MISSES: u32 = 64;
const SHORT_NEVER: u32 = u32::MAX;
struct Short(UnsafeCell<[(usize, u32, u32); SHORT_N]>);
// SAFETY: single-threaded use (see `Global`).
unsafe impl Sync for Short {}
static SHORT: [Short; 2] = [const { Short(UnsafeCell::new([(0, 0, 0); SHORT_N])) }; 2];
// [1]: Mission 156 (G1): calls of small methods (m155_lean.rs); a hot one gets a compiled region of the whole method
// that runs on the small call's own frame.
pub const LEAN: usize = 1;
pub static LEAN_ON: AtomicBool = AtomicBool::new(false);
pub static SHORT_ON: AtomicBool = AtomicBool::new(true);
/// Methods that got the rule / that lost it again.
pub static SHORT_METHODS: [[AtomicU32; 2]; 2] = [const { [const { AtomicU32::new(0) }; 2] }; 2];
#[inline(always)]
pub fn short_on() -> bool {
    SHORT_ON.load(Relaxed)
}
#[inline(always)]
fn short_at(key: usize) -> usize {
    ((key >> 4) ^ (key >> 13)) & (SHORT_N - 1)
}
/// First jump back of a call of the method with its ops at `key`: true = look its loops up now.
#[inline(never)]
pub fn short_hot<const T: usize>(key: usize) -> bool {
    if T == LEAN {
        LEAN_CALLS.add(1);
        if LEAN_CALLS.get() % LEAN_WINDOW == 0 {
            // SAFETY: single-threaded use; no reference is kept
            unsafe { &mut *SHORT[T].0.get() }.iter_mut().filter(|e| e.1 < SHORT_CALLS[T]).for_each(|e| e.1 /= 2);
        }
    }
    // SAFETY: single-threaded use; no reference is kept
    let e = unsafe { &mut (*SHORT[T].0.get())[short_at(key)] };
    if e.0 != key {
        // a busier method keeps its place: it loses one count per visit of another method
        if e.0 != 0 && e.1 != SHORT_NEVER && e.1 > 0 {
            if e.1 < SHORT_CALLS[T] {
                e.1 -= 1;
            }
            return false;
        }
        *e = (key, 1, 0);
        return false;
    }
    if e.1 >= SHORT_CALLS[T] {
        return e.1 != SHORT_NEVER;
    }
    e.1 += 1;
    if e.1 == SHORT_CALLS[T] {
        SHORT_METHODS[T][0].fetch_add(1, Relaxed);
    }
    false
}
/// A loop of this method was looked up: did it run compiled?
#[inline(always)]
pub fn short_ran<const T: usize>(key: usize, ran: bool) {
    // SAFETY: as in `short_hot`
    let e = unsafe { &mut (*SHORT[T].0.get())[short_at(key)] };
    if e.0 != key || e.1 != SHORT_CALLS[T] {
        return;
    }
    if ran {
        e.2 = 0;
    } else {
        e.2 += 1;
        if e.2 >= SHORT_MISSES {
            e.1 = SHORT_NEVER;
            SHORT_METHODS[T][1].fetch_add(1, Relaxed);
        }
    }
}

/// Mission 155 (E2): the code of a method (its ops at `key`) is being freed: no region may be found for these ops again
/// (another method's code can get the same address).
pub fn forget(key: usize) {
    // SAFETY: as in `short_hot`
    for t in &SHORT {
        // SAFETY: as in `short_hot`
        let sh = unsafe { &mut (*t.0.get())[short_at(key)] };
        if sh.0 == key {
            *sh = (0, 0, 0);
        }
    }
    // SAFETY: single-threaded use (see `Global`); no region of this method can be running (its activation would keep it)
    if let Some(st) = unsafe { &mut *G.0.get() } {
        for e in st.table.iter_mut().filter(|e| e.key == key) {
            e.key = 0;
            e.state = 0;
            e.hits = 0;
            FORGOTTEN.fetch_add(1, Relaxed);
        }
    }
}
pub static FORGOTTEN: AtomicU32 = AtomicU32::new(0);
/// Mission 155 (E2): the game has ended: table and code area are given back.
pub fn end_session() {
    // SAFETY: as in `short_hot`
    SHORT.iter().for_each(|t| unsafe { *t.0.get() = [(0, 0, 0); SHORT_N] });
    if ACTIVE.get() != 0 {
        return;
    }
    // SAFETY: single-threaded use (see `Global`); no region is running
    let g = unsafe { &mut *G.0.get() };
    #[cfg(target_os = "rvl-ios")]
    if let Some(st) = g.as_ref().filter(|s| !s.arena.is_null()) {
        // SAFETY: allocated in `enter` with this layout
        unsafe { std::alloc::dealloc(st.arena as *mut u8, std::alloc::Layout::from_size_align(st.cap * 4, 32).unwrap()) };
    }
    *g = None;
    PENDING_FLUSH.0.set(0);
    CODE_BYTES.store(0, Relaxed);
}
/// Part of a method's verified code: tells the compiler when the code goes away.
pub struct CodeOwner(pub usize);
impl Drop for CodeOwner {
    fn drop(&mut self) {
        forget(self.0);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Value layout
// ---------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub size: i32,
    pub t_undef: u8,
    pub t_null: u8,
    pub t_bool: u8,
    pub t_int: u8,
    pub t_num: u8,
    pub off_bool: i32,
    pub off_int: i32,
    pub off_num: i32,
}

fn bytes(v: Value<'_>) -> [u8; 16] {
    let mut m = std::mem::MaybeUninit::<[u8; 16]>::zeroed();
    // SAFETY: Value is at most 16 bytes (asserted in value.rs); the buffer is zeroed first, so padding reads as 0.
    unsafe {
        std::ptr::write(m.as_mut_ptr() as *mut Value<'_>, v);
        m.assume_init()
    }
}

/// The byte layout of the scalar `Value` variants, or None if it is not "tag byte at offset 0 + aligned payload".
pub fn probe() -> Option<Layout> {
    if std::mem::size_of::<Value<'_>>() != 16 || std::mem::align_of::<Value<'_>>() > 8 {
        return None;
    }
    let tag = |vs: &[Value<'_>]| -> Option<u8> {
        let t = bytes(vs[0])[0];
        vs.iter().all(|v| bytes(*v)[0] == t).then_some(t)
    };
    let t_undef = tag(&[Value::Undefined])?;
    let t_null = tag(&[Value::Null])?;
    let t_bool = tag(&[Value::Bool(false), Value::Bool(true)])?;
    let ints = [Value::Integer(0), Value::Integer(-1), Value::Integer(0x1234_5678), Value::Integer(i32::MIN)];
    let t_int = tag(&ints)?;
    let nums = [0.0, -0.0, 1.5, f64::NAN, f64::INFINITY, f64::from_bits(0x0123_4567_89AB_CDEF)];
    let t_num = tag(&nums.map(Value::Number))?;
    let mut ts = [t_undef, t_null, t_bool, t_int, t_num];
    ts.sort();
    if ts.windows(2).any(|w| w[0] == w[1]) {
        return None;
    }
    let off_int = (4..16).step_by(4).find(|&k| {
        [0i32, -1, 0x1234_5678, i32::MIN].iter().all(|&n| {
            let b = bytes(Value::Integer(n));
            i32::from_ne_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]) == n
        })
    })?;
    let off_num = (8..16).step_by(8).find(|&k| {
        nums.iter().all(|&n| {
            let b = bytes(Value::Number(n));
            u64::from_ne_bytes(b[k..k + 8].try_into().unwrap()) == n.to_bits()
        })
    })?;
    let off_bool = (1..16).find(|&k| bytes(Value::Bool(true))[k] == 1 && bytes(Value::Bool(false))[k] == 0)?;
    Some(Layout { size: 16, t_undef, t_null, t_bool, t_int, t_num, off_bool: off_bool as i32, off_int: off_int as i32, off_num: off_num as i32 })
}

/// Mission 129 (C6): layout facts for the inline slot read (GetSlot without a helper call; the Wii only: the PC
/// harness's interpreter cannot read host objects): the tag byte of Value::Object, where the cell holds the object's
/// ScriptObjectData address (the `gc_base` of every object type: they all have it as a prefix field), and where that
/// struct holds the slots' data pointer and length. Probed from a live object, then checked against every value of
/// every frame compiled (`obj_verify`); any mismatch turns the inline read off for good (the helper is used).
#[derive(Clone, Copy)]
pub struct ObjLay {
    pub tag: u8,
    pub ptr_off: i32,
    pub slots_ptr: i32,
    pub slots_len: i32,
    /// Mission 130 (H1): slots are 8-byte packed values (B3)
    pub packed: bool,
    /// Mission 156 (F1): the block `slots_ptr` points into: count at -4, type byte of slot i at -5 - i, payload (cell
    /// bytes 8..16) at 8 * i (`m156_slots`); slots_len is not used
    pub split: bool,
    /// Mission 130 (H1): the object templates (PK_TPL) are valid: packed objects are unpacked inline
    pub pk_obj: bool,
}

/// Mission 130 (H1): number of `Object` kinds of `Object::m130_pack`.
const PK_KINDS: usize = 52;
/// Mission 130 (H1): the 16 bytes of `Value::Object` for each object kind with a null pointer field (the generated
/// code copies the template, then stores the pointer at `ObjLay::ptr_off`).
#[repr(align(8))] // Mission 155.1 (D1): read with lfd
struct PkTpl(UnsafeCell<[[u8; 16]; PK_KINDS]>);
// SAFETY: written once at the probe, single-threaded use (see `Global`).
unsafe impl Sync for PkTpl {}
static PK_TPL: PkTpl = PkTpl(UnsafeCell::new([[0; 16]; PK_KINDS]));

/// Mission 130 (H1): fills PK_TPL; true when every kind gives "template + pointer at ptr_off" for two different
/// pointers (no pointer is dereferenced: the values are only written to a byte buffer).
fn pk_probe(ptr_off: usize) -> bool {
    if ptr_off + 4 > 16 {
        return false;
    }
    let (p1, p2) = (0x8000_1000usize, 0x8123_4560usize);
    let mut t = [[0u8; 16]; PK_KINDS];
    for (k, tk) in t.iter_mut().enumerate() {
        // SAFETY: the objects are never used as objects (no deref, no trace): only their bytes are read
        let (b1, b2) = unsafe {
            (bytes(Value::Object(crate::avm2::Object::m130_unpack(k as u16, p1 as *const ()))),
             bytes(Value::Object(crate::avm2::Object::m130_unpack(k as u16, p2 as *const ()))))
        };
        let w = |b: &[u8; 16]| u32::from_ne_bytes([b[ptr_off], b[ptr_off + 1], b[ptr_off + 2], b[ptr_off + 3]]) as usize;
        if w(&b1) != p1 || w(&b2) != p2 {
            return false;
        }
        let mut z1 = b1;
        let mut z2 = b2;
        z1[ptr_off..ptr_off + 4].fill(0);
        z2[ptr_off..ptr_off + 4].fill(0);
        if z1 != z2 {
            return false;
        }
        // the kind must round-trip through the real pack
        // SAFETY: as above
        let o = unsafe { crate::avm2::Object::m130_unpack(k as u16, p1 as *const ()) };
        if o.m130_pack().0 as usize != k {
            return false;
        }
        *tk = z1;
    }
    // SAFETY: single-threaded, written before any code that reads it is generated
    unsafe { *PK_TPL.0.get() = t };
    // Mission 131 (E1f): every template "zeros + one byte (base + kind) at kb"? Then the routine stores directly.
    let mut simple = 0;
    if ptr_off % 4 == 0 {
        for kb in 0..16 {
            if (ptr_off..ptr_off + 4).contains(&kb) {
                continue;
            }
            let base = t[0][kb];
            let fits = t.iter().enumerate().all(|(k, tk)| {
                base as usize + k < 256 && tk.iter().enumerate().all(|(j, &x)| if j == kb { x as usize == base as usize + k } else { x == 0 })
            });
            if fits {
                simple = 0x1_0000 | (base as u32) << 8 | kb as u32;
                break;
            }
        }
    }
    PK_SIMPLE.store(simple, Relaxed);
    true
}
/// Mission 131 (E1f): bit 16 = object templates are "one kind byte"; bits 8..15 = base, 0..7 = byte offset.
static PK_SIMPLE: AtomicU32 = AtomicU32::new(0);
/// 0 not probed yet, 1 ObjLay valid, 2 off (unavailable or a check failed).
struct ObjState(Cell<(u8, ObjLay)>);
// SAFETY: single-threaded use (see `Global`).
unsafe impl Sync for ObjState {}
static OBJ: ObjState = ObjState(Cell::new((0, ObjLay { tag: 0, ptr_off: 0, slots_ptr: 0, slots_len: 0, packed: false, split: false, pk_obj: false })));
/// Mission 156 (G1): slot writes of values without a GC pointer inline (m156-setslot-off.txt), and the places compiled so.
pub static SET_INLINE: AtomicBool = AtomicBool::new(true);
pub static SET_SITES: AtomicU32 = AtomicU32::new(0);
pub static M129_INLINE_SLOT: AtomicBool = AtomicBool::new(true);
pub static OBJ_FAIL: AtomicU32 = AtomicU32::new(0);

fn word_at(addr: usize) -> u32 {
    // SAFETY: only called with addresses inside a live ScriptObjectData (see obj_check)
    unsafe { std::ptr::read_unaligned(addr as *const u32) }
}
/// Mission 155.1 (D1): free memory asked for before a loop is compiled.
const COMPILE_ROOM: usize = 96 << 10;
/// The object facts of `v` (Some only for an Object) as the generated code would read them, compared with Rust's.
fn obj_check(o: crate::avm2::Object<'_>, b: &[u8; 16], ol: &ObjLay) -> bool {
    use crate::avm2::object::ScriptObjectData;
    let base = gc_arena::Gc::as_ptr(o.gc_base()) as usize;
    let at = ol.ptr_off as usize;
    if u32::from_ne_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize != base || b[0] != ol.tag {
        return false;
    }
    // SAFETY: base is the live object's ScriptObjectData
    let (p, n) = unsafe { (*(base as *const ScriptObjectData<'_>)).m129_slots_raw() };
    if ol.split {
        return word_at(base + ol.slots_ptr as usize) as usize == p && word_at(p - 4) as usize == n;
    }
    word_at(base + ol.slots_ptr as usize) as usize == p && word_at(base + ol.slots_len as usize) as usize == n
}
fn obj_probe(lay: &Layout, data: &[Cell<Value<'_>>]) -> Option<ObjLay> {
    use crate::avm2::object::ScriptObjectData;
    // Mission 130 (H1): 16-byte Values, or 8-byte packed values (B3)
    let ss = ScriptObjectData::m129_slot_size();
    let packed = cfg!(feature = "wiiflash_compact_slots") && ss == 8;
    if !cfg!(target_os = "rvl-ios") || std::mem::size_of::<usize>() != 4 || !(ss == 16 || packed) {
        return None;
    }
    let (o, v) = data.iter().find_map(|c| match c.get() {
        Value::Object(o) => Some((o, c.get())),
        _ => None,
    })?;
    let b = bytes(v);
    let tag = b[0];
    if [lay.t_undef, lay.t_null, lay.t_bool, lay.t_int, lay.t_num].contains(&tag) {
        return None;
    }
    let base = gc_arena::Gc::as_ptr(o.gc_base()) as usize;
    let ptr_off = (4..16).step_by(4).find(|&k| u32::from_ne_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]) as usize == base)? as i32;
    let so = ScriptObjectData::m129_slots_offset();
    // SAFETY: base is the live object's ScriptObjectData
    let (p, n) = unsafe { (*(base as *const ScriptObjectData<'_>)).m129_slots_raw() };
    let (w0, w1) = (word_at(base + so) as usize, word_at(base + so + 4) as usize);
    let split = ScriptObjectData::M156_SPLIT;
    let (slots_ptr, slots_len) = if split && w0 == p {
        (so as i32, 0)
    } else if split {
        return None;
    } else if w0 == p && w1 == n && p != n {
        (so as i32, so as i32 + 4)
    } else if w1 == p && w0 == n && p != n {
        (so as i32 + 4, so as i32)
    } else {
        return None;
    };
    let pk_obj = packed && pk_probe(ptr_off as usize);
    if split && (packed || lay.off_bool != 8 || lay.off_int != 8 || lay.off_num != 8 || ptr_off < 8) {
        return None; // Mission 156: not the fixed layout the split read copies (cannot happen with repr(C, u8))
    }
    Some(ObjLay { tag, ptr_off, slots_ptr, slots_len, packed, split, pk_obj })
}
/// Every value of the frame against the object facts: tag byte == ObjLay::tag exactly for objects, and their pointer
/// and slots as the generated code reads them.
fn obj_verify(ol: &ObjLay, data: &[Cell<Value<'_>>]) -> bool {
    data.iter().all(|c| {
        let v = c.get();
        let b = bytes(v);
        match v {
            Value::Object(o) => obj_check(o, &b, ol),
            _ => b[0] != ol.tag,
        }
    })
}
/// Mission 131 (G1): layout facts for the inline Vector element read: the byte of Value::Object that tells the object
/// kind and its value for VectorObject, and the offsets of the element Vec's data pointer and length in
/// VectorObjectData (16-byte elements only).
#[derive(Clone, Copy)]
pub struct VecLay {
    pub kb: i32,
    pub kval: u8,
    pub vptr: i32,
    pub vlen: i32,
    /// Mission 156 (E1): the byte that tells the element store's form, its value for 16-byte values, f64 and i32 stores
    pub vform: i32,
    pub forms: [u8; 3],
}
/// Mission 131 (G1, m131-vecinline-off.txt turns it off).
pub static M131_VECINLINE: AtomicBool = AtomicBool::new(true);
/// Mission 131 (G1): sites compiled inline / probe failures (statistics).
pub static M131_VEC_SITES: AtomicU32 = AtomicU32::new(0);
pub static M131_VEC_FAIL: AtomicU32 = AtomicU32::new(0);
/// Mission 131 (G1): why the probe/verify turned the inline read off (0 none; 1 build; 2 tag/kind; 3 template;
/// 4 no kind byte; 5 verify).
pub static M131_VEC_WHY: AtomicU32 = AtomicU32::new(0);
/// 0 not probed yet, 1 VecLay valid, 2 off.
struct VecState(Cell<(u8, VecLay)>);
// SAFETY: single-threaded use (see `Global`).
unsafe impl Sync for VecState {}
static VEC: VecState = VecState(Cell::new((0, VecLay { kb: 0, kval: 0, vptr: 0, vlen: 0, vform: 0, forms: [0; 3] })));
/// Mission 131 (G1): the facts `enter` found for the region being compiled (read by `compile_with` when it has `obj`).
static VEC_NOW: VecState = VecState(Cell::new((0, VecLay { kb: 0, kval: 0, vptr: 0, vlen: 0, vform: 0, forms: [0; 3] })));
pub fn m131_vec_state() -> u8 {
    VEC.0.get().0
}
/// The facts of one vector value as the generated code reads them, compared with Rust's.
fn vec_check(vl: &VecLay, ol: &ObjLay, v: Value<'_>) -> bool {
    let b = bytes(v);
    let Value::Object(o) = v else { return true };
    match o.as_vector_object() {
        Some(vo) => {
            let (base, raw) = vo.m131_raw();
            let at = ol.ptr_off as usize;
            let Some((p, _, n, f)) = raw else { return false };
            b[vl.kb as usize] == vl.kval
                && vl.forms[f] == word_at((base + vl.vform as usize) & !3).to_be_bytes()[vl.vform as usize & 3]
                && u32::from_ne_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize == base
                && word_at(base + vl.vptr as usize) as usize == p
                && word_at(base + vl.vlen as usize) as usize == n
        }
        None => b[vl.kb as usize] != vl.kval,
    }
}
/// Some(Ok(facts)), Some(Err(())) = cannot work in this build (off for good), None = no usable vector yet (later).
fn vec_probe(ol: &ObjLay, data: &[Cell<Value<'_>>]) -> Option<Result<VecLay, ()>> {
    if !cfg!(target_os = "rvl-ios") || cfg!(feature = "wiiflash_compact_vectors") || std::mem::size_of::<usize>() != 4
        || std::mem::size_of::<Value<'_>>() != 16
    {
        M131_VEC_WHY.store(1, Relaxed);
        return Some(Err(()));
    }
    let (o, vo, v) = data.iter().find_map(|c| match c.get() {
        Value::Object(o) => o.as_vector_object().map(|vo| (o, vo, c.get())),
        _ => None,
    })?;
    let (base, raw) = vo.m131_raw();
    let (p, _, _, _) = raw?;
    let b = bytes(v);
    let (kv, _) = o.m130_pack();
    let at = ol.ptr_off as usize;
    if b[0] != ol.tag || kv as usize >= PK_KINDS {
        M131_VEC_WHY.store(2, Relaxed);
        return Some(Err(()));
    }
    // the kind byte: same bytes as the real value for kind kv, and different from every other kind there
    let mut t = [[0u8; 16]; PK_KINDS];
    for (k, tk) in t.iter_mut().enumerate() {
        // SAFETY: the object is only written into a byte buffer (no deref, no trace)
        *tk = bytes(Value::Object(unsafe { crate::avm2::Object::m130_unpack(k as u16, base as *const ()) }));
    }
    // the real value's tag byte and pointer word as in its kind's template (other bytes may be padding: not compared)
    let tv = t[kv as usize];
    if tv[0] != b[0] || tv[at..at + 4] != b[at..at + 4] {
        M131_VEC_WHY.store(3, Relaxed);
        return Some(Err(()));
    }
    // a byte where the vector kind's template differs from every other kind's, and the real value has that byte
    let kb = (1..16).find(|&j| !(at..at + 4).contains(&j) && tv[j] == b[j] && t.iter().enumerate().all(|(k, tk)| k == kv as usize || tk[j] != tv[j]));
    let Some(kb) = kb else {
        M131_VEC_WHY.store(4, Relaxed);
        return Some(Err(()));
    };
    // Mission 156 (E1): the offsets inside the element store from stores made for this (one layout for every vector),
    // and where the store stands in this object; `vec_check` then compares every vector of the frame
    let Some(sl) = crate::avm2::vector::m156_store_layout() else {
        M131_VEC_WHY.store(4, Relaxed);
        return Some(Err(()));
    };
    let at = vo.m156_store_at() as i32;
    let _ = p;
    Some(Ok(VecLay { kb: kb as i32, kval: b[kb], vptr: at + sl.ptr as i32, vlen: at + sl.len as i32, vform: at + sl.form as i32, forms: sl.forms }))
}
/// The vector facts to compile with (None: GetPropertyFast calls the helper); `ol` = this compile's object facts.
fn vec_layout(ol: &ObjLay, data: &[Cell<Value<'_>>]) -> Option<VecLay> {
    if !M131_VECINLINE.load(Relaxed) {
        return None;
    }
    let (st, vl) = VEC.0.get();
    match st {
        1 => {
            if data.iter().all(|c| vec_check(&vl, ol, c.get())) {
                Some(vl)
            } else {
                M131_VEC_WHY.store(5, Relaxed);
                VEC.0.set((2, vl));
                M131_VEC_FAIL.fetch_add(1, Relaxed);
                None
            }
        }
        2 => None,
        _ => match vec_probe(ol, data) {
            None => None,
            Some(Ok(vl)) if data.iter().all(|c| vec_check(&vl, ol, c.get())) => {
                VEC.0.set((1, vl));
                Some(vl)
            }
            Some(r) => {
                if r.is_ok() {
                    M131_VEC_WHY.store(5, Relaxed);
                }
                VEC.0.set((2, vl));
                M131_VEC_FAIL.fetch_add(1, Relaxed);
                None
            }
        },
    }
}

/// The object facts to compile with (None: GetSlot calls the helper).
fn obj_layout(lay: &Layout, data: &[Cell<Value<'_>>]) -> Option<ObjLay> {
    if !M129_INLINE_SLOT.load(Relaxed) || !cfg!(target_os = "rvl-ios") {
        return None;
    }
    let (st, ol) = OBJ.0.get();
    match st {
        1 => {
            if obj_verify(&ol, data) {
                Some(ol)
            } else {
                OBJ.0.set((2, ol));
                OBJ_FAIL.fetch_add(1, Relaxed);
                None
            }
        }
        2 => None,
        _ => {
            if !data.iter().any(|c| matches!(c.get(), Value::Object(_))) {
                return None; // probe at a later compile
            }
            match obj_probe(lay, data).filter(|ol| obj_verify(ol, data)) {
                Some(ol) => {
                    OBJ.0.set((1, ol));
                    Some(ol)
                }
                None => {
                    OBJ.0.set((2, ol));
                    OBJ_FAIL.fetch_add(1, Relaxed);
                    None
                }
            }
        }
    }
}

/// Checks the layout against live values (every cell of the frame being compiled): the tag byte classifies each value
/// exactly as Rust's own match does.
fn verify(lay: &Layout, data: &[Cell<Value<'_>>]) -> bool {
    data.iter().all(|c| {
        let v = c.get();
        let t = bytes(v)[0];
        let rust = match v {
            Value::Undefined => Some(lay.t_undef),
            Value::Null => Some(lay.t_null),
            Value::Bool(_) => Some(lay.t_bool),
            Value::Integer(_) => Some(lay.t_int),
            Value::Number(_) => Some(lay.t_num),
            _ => None,
        };
        match rust {
            Some(r) => t == r,
            None => ![lay.t_undef, lay.t_null, lay.t_bool, lay.t_int, lay.t_num].contains(&t),
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Code generator
// ---------------------------------------------------------------------------------------------------------------

/// Registers of generated code: r31 frame base, r30 timeout-counter pointer, r29 counter value, r28 ops executed
/// (count mode), r27 pointer to the ops accumulator (count mode).
const RD: u32 = 31;
const RC: u32 = 30;
const RT: u32 = 29;
const RN: u32 = 28;
const RA: u32 = 27;
/// Mission 129: the generic op helper's address (saved at SP+8; loaded once per region entry).
const RH: u32 = 26;
const FRAME: i32 = 32;

/// Native helper addresses (PC interpreter: HELPER_BASE + 4 * index).
pub struct Helpers {
    pub get_slot: u32,
    pub get_index: u32,
    pub set_slot: u32,
    pub null_false: u32,
    pub binop: u32,
    /// Mission 129: m129_jit_op, m129_jit_fast
    pub op: u32,
    pub fast: u32,
    pub cmp: u32,
}
impl Helpers {
    /// The PC interpreter's helper addresses (also used by the `checks` on every target).
    pub fn pc() -> Self {
        Helpers { get_slot: P::HELPER_BASE, get_index: P::HELPER_BASE + 4, set_slot: P::HELPER_BASE + 8, null_false: P::HELPER_BASE + 12, binop: P::HELPER_BASE + 16, op: P::HELPER_BASE + 20, fast: P::HELPER_BASE + 24, cmp: P::HELPER_BASE + 28 }
    }
}

/// The generic exit's ip (the region returns ip u32::MAX; see OpCtx::exit).
const GEN_EXIT: usize = u32::MAX as usize;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Fx {
    Label(usize),
    Exit(usize, u32),
}

struct Gen<'l> {
    c: Vec<u32>,
    fix: Vec<(usize, Fx)>,
    lay: &'l Layout,
    count: bool,
    /// Mission 129 (C6): inline slot reads (None: helper)
    obj: Option<ObjLay>,
    /// Mission 131 (E1): the arena holds the shared packed-slot unpack routine (packed reads call it)
    pk_stub: bool,
    /// Mission 131 (E1): `bl` instructions to the unpack routine, patched by `link`
    pk_calls: Vec<usize>,
    /// Mission 131 (G1): inline Vector element reads (None: helper)
    vec: Option<VecLay>,
}
/// Mission 131 (E1): word index of the shared unpack routine in the arena (0 = none); set once with the arena.
pub static PK_STUB_AT: AtomicU32 = AtomicU32::new(0);
/// Mission 131 (E1): packed reads compiled as a call of the shared routine
pub static PK_STUB_SITES: AtomicU32 = AtomicU32::new(0);
/// GetSlot reads compiled inline (C6).
pub static INLINE_SLOTS: AtomicU32 = AtomicU32::new(0);
/// Mission 130 (H1): of those, reads of packed slots
pub static PK_INLINE: AtomicU32 = AtomicU32::new(0);

impl Gen<'_> {
    fn e(&mut self, w: u32) {
        self.c.push(w);
    }
    fn li32(&mut self, r: u32, v: i32) {
        if (-32768..32768).contains(&v) {
            self.e(P::li(r, v));
        } else {
            self.e(P::lis(r, ((v as u32) >> 16) as u16 as i16 as i32));
            if v as u32 & 0xffff != 0 {
                self.e(P::ori(r, r, v as u32 & 0xffff));
            }
        }
    }
    fn off(&self, k: u32, field: i32) -> i32 {
        k as i32 * self.lay.size + field
    }
    fn copy(&mut self, dst: u32, src: u32) {
        if dst == src {
            return;
        }
        for w in 0..(self.lay.size / 8) {
            self.e(P::lfd(0, self.off(src, 8 * w), RD));
            self.e(P::stfd(0, self.off(dst, 8 * w), RD));
        }
    }
    fn set_tag(&mut self, k: u32, t: u8) {
        self.e(P::li(0, t as i32));
        self.e(P::stb(0, self.off(k, 0), RD));
    }
    /// Branch (to be patched) with condition: bc bo, bi -> fx.
    fn bc_to(&mut self, bo: u32, bi: u32, fx: Fx) {
        self.fix.push((self.c.len(), fx));
        self.e(P::bc(bo, bi, 0));
    }
    fn b_to(&mut self, fx: Fx) {
        self.fix.push((self.c.len(), fx));
        self.e(P::b(0));
    }
    /// Local forward branch: returns the index to patch with `here`.
    fn bc_fwd(&mut self, bo: u32, bi: u32) -> usize {
        self.e(P::bc(bo, bi, 0));
        self.c.len() - 1
    }
    fn b_fwd(&mut self) -> usize {
        self.e(P::b(0));
        self.c.len() - 1
    }
    fn here(&mut self, at: usize) {
        let t = self.c.len();
        assert!(P::patch_branch(&mut self.c, at, t));
    }
    fn guard_tag(&mut self, k: u32, t: u8, exit: Fx) {
        self.e(P::lbz(0, self.off(k, 0), RD));
        self.e(P::cmpwi(0, 0, t as i32));
        self.bc_to(P::BO_F, P::EQ, exit);
    }
    /// Truth value (coerce_to_boolean) of cell k into cr0: EQ set = false. Bool/Integer/Null/Undefined only.
    fn truth(&mut self, k: u32, exit: Fx) {
        let l = *self.lay;
        self.e(P::lbz(0, self.off(k, 0), RD));
        self.e(P::cmpwi(0, 0, l.t_bool as i32));
        let to_bool = self.bc_fwd(P::BO_T, P::EQ);
        self.e(P::cmpwi(0, 0, l.t_int as i32));
        let to_int = self.bc_fwd(P::BO_T, P::EQ);
        self.e(P::cmpwi(0, 0, l.t_undef as i32));
        let to_f1 = self.bc_fwd(P::BO_T, P::EQ);
        self.e(P::cmpwi(0, 0, l.t_null as i32));
        let to_f2 = self.bc_fwd(P::BO_T, P::EQ);
        self.b_to(exit);
        self.here(to_bool);
        self.e(P::lbz(3, self.off(k, l.off_bool), RD));
        let d1 = self.b_fwd();
        self.here(to_int);
        self.e(P::lwz(3, self.off(k, l.off_int), RD));
        let d2 = self.b_fwd();
        self.here(to_f1);
        self.here(to_f2);
        self.e(P::li(3, 0));
        self.here(d1);
        self.here(d2);
        self.e(P::cmpwi(0, 3, 0));
    }
    /// Numeric comparison of cells a, b (both Integer or both Number) into r7 (1 = true); cmp as in M127CmpIf (0 ==,
    /// 1 ===, 2 <, 3 <=, 4 >, 5 >=); NaN compares false. Other operand types: Mission 129 `slow` = m129_jit_cmp's
    /// address (b = a + 1): the helper decides (pure cases) or the region exits; None: exit.
    fn cmp_r7(&mut self, a: u32, b: u32, cmp: u8, exit: Fx, slow: Option<u32>) {
        let mut to_slow = Vec::new();
        self.e(P::lbz(5, self.off(a, 0), RD));
        self.e(P::lbz(6, self.off(b, 0), RD));
        self.e(P::cmpwi(0, 5, self.lay.t_int as i32));
        let to_num = self.bc_fwd(P::BO_F, P::EQ);
        self.e(P::cmpwi(0, 6, self.lay.t_int as i32));
        to_slow.push(self.bc_fwd(P::BO_F, P::EQ));
        self.e(P::lwz(3, self.off(a, self.lay.off_int), RD));
        self.e(P::lwz(4, self.off(b, self.lay.off_int), RD));
        self.e(P::cmpw(6, 3, 4));
        let to_dec = self.b_fwd();
        self.here(to_num);
        self.e(P::cmpwi(0, 5, self.lay.t_num as i32));
        to_slow.push(self.bc_fwd(P::BO_F, P::EQ));
        self.e(P::cmpwi(0, 6, self.lay.t_num as i32));
        to_slow.push(self.bc_fwd(P::BO_F, P::EQ));
        self.e(P::lfd(1, self.off(a, self.lay.off_num), RD));
        self.e(P::lfd(2, self.off(b, self.lay.off_num), RD));
        self.e(P::fcmpu(6, 1, 2));
        self.here(to_dec);
        // r7 = comparison result from cr6 (NaN: only the unordered bit is set -> false for every cmp).
        let bits: &[u32] = match cmp {
            0 | 1 => &[P::EQ],
            2 => &[P::LT],
            3 => &[P::LT, P::EQ],
            4 => &[P::GT],
            _ => &[P::GT, P::EQ],
        };
        self.e(P::li(7, 0));
        let mut sets = Vec::new();
        for &bit in bits {
            sets.push(self.bc_fwd(P::BO_T, 6 * 4 + bit));
        }
        let end = self.b_fwd();
        for at in sets {
            self.here(at);
        }
        self.e(P::li(7, 1));
        self.here(end);
        match slow {
            Some(f) => {
                let done = self.b_fwd();
                for at in to_slow {
                    self.here(at);
                }
                self.e(P::addi(3, RD, self.off(a, 0)));
                self.e(P::li(4, cmp as i32));
                self.li32(12, f as i32);
                self.e(P::mtctr(12));
                self.e(P::BCTRL);
                self.e(P::cmpwi(0, 3, 2));
                self.bc_to(P::BO_T, P::EQ, exit);
                self.e(P::mr(7, 3));
                self.here(done);
            }
            None => {
                for at in to_slow {
                    self.fix.push((at, exit));
                }
            }
        }
    }
    /// timeout_check without reaching the boundary, else exit before the op.
    fn tick(&mut self, exit: Fx) {
        self.e(P::cmplwi(7, RT, 9999));
        self.bc_to(P::BO_F, 7 * 4 + P::LT, exit);
        self.e(P::addi(RT, RT, 1));
    }
    /// SetSlotNoCoerce: cell k = object, k + 1 = value. WiiFlash Mission 156 (G1): undefined, null, a bool, a number or an
    /// int is stored inline (type byte + 8-byte payload, like the read). Such a value holds no GC pointer, and the
    /// collector only wants to hear of an object that gains one, so there is no barrier to run. Strings, objects, a target
    /// that is no object and an index out of range take the helper as before.
    fn call_set_slot(&mut self, k: u32, idx: u32, helpers: &Helpers, exit: Fx) {
        let l = *self.lay;
        let plain = [l.t_undef, l.t_null, l.t_bool, l.t_num, l.t_int].iter().all(|&t| t < 5);
        let Some(ol) = self.obj.filter(|ol| idx < 2040 && ol.split && plain && ol.tag > 5 && SET_INLINE.load(Relaxed)) else {
            return self.call_helper(helpers.set_slot, k, idx, exit);
        };
        self.e(P::lbz(0, self.off(k + 1, 0), RD));
        self.e(P::cmplwi(0, 0, 5));
        let h1 = self.bc_fwd(P::BO_F, P::LT);
        self.e(P::lbz(7, self.off(k, 0), RD));
        self.e(P::cmpwi(0, 7, ol.tag as i32));
        let h2 = self.bc_fwd(P::BO_F, P::EQ);
        self.e(P::lwz(5, self.off(k, ol.ptr_off), RD));
        self.e(P::lwz(5, ol.slots_ptr, 5));
        self.e(P::lwz(6, -4, 5));
        self.e(P::cmplwi(0, 6, idx));
        let h3 = self.bc_fwd(P::BO_F, P::GT);
        self.e(P::lfd(1, self.off(k + 1, 8), RD));
        self.e(P::stb(0, -5 - idx as i32, 5));
        self.e(P::stfd(1, idx as i32 * 8, 5));
        let done = self.b_fwd();
        for h in [h1, h2, h3] {
            self.here(h);
        }
        self.call_helper(helpers.set_slot, k, idx, exit);
        self.here(done);
        SET_SITES.fetch_add(1, Relaxed);
    }
    fn call_get_slot(&mut self, k: u32, idx: u32, helpers: &Helpers, exit: Fx) {
        // Mission 129 (C6): the helper's read inline (object tag, slot index < slots length, 16-byte copy); anything
        // else (not an object, index out of range: the helper/interpreter decides) takes the helper call
        if let Some(ol) = self.obj.filter(|_| idx < 2040) {
            if ol.packed && self.pk_stub {
                // Mission 131 (E1d): the whole read in the shared routine (object tag, bounds, unpack; anything else
                // tail-calls the get_slot helper with the same arguments): 5 words per site instead of ~30
                self.e(P::addi(3, RD, self.off(k, 0)));
                self.e(P::li(4, idx as i32));
                self.pk_calls.push(self.c.len());
                self.e(P::b(0) | 1);
                self.e(P::cmpwi(0, 3, 0));
                self.bc_to(P::BO_T, P::EQ, exit);
                PK_INLINE.fetch_add(1, Relaxed);
                PK_STUB_SITES.fetch_add(1, Relaxed);
                INLINE_SLOTS.fetch_add(1, Relaxed);
                return;
            }
            let o = idx as i32 * 16;
            self.e(P::lbz(0, self.off(k, 0), RD));
            self.e(P::cmpwi(0, 0, ol.tag as i32));
            let s1 = self.bc_fwd(P::BO_F, P::EQ);
            self.e(P::lwz(5, self.off(k, ol.ptr_off), RD));
            if ol.split {
                self.e(P::lwz(5, ol.slots_ptr, 5));
                self.e(P::lwz(6, -4, 5));
            } else {
                self.e(P::lwz(6, ol.slots_len, 5));
            }
            self.e(P::cmplwi(0, 6, idx));
            let s2 = self.bc_fwd(P::BO_F, P::GT);
            if !ol.split {
                self.e(P::lwz(5, ol.slots_ptr, 5));
            }
            if ol.packed {
                // Mission 130 (H1): unpack the 8-byte value (big-endian: tag half-word, kind half-word, low word)
                let o = idx as i32 * 8;
                let mut done = Vec::new();
                let mut helper = vec![s1, s2];
                self.e(P::lhz(6, o, 5));
                self.e(P::cmplwi(0, 6, 0xFFF9));
                // tag half-word below 0xFFF9: a Number, its bits unchanged
                let not_num = self.bc_fwd(P::BO_F, P::LT);
                self.e(P::lfd(0, o, 5));
                let (t_num, off_num, t_int, off_int, t_null) = (self.lay.t_num, self.lay.off_num, self.lay.t_int, self.lay.off_int, self.lay.t_null);
                self.set_tag(k, t_num);
                self.e(P::stfd(0, self.off(k, off_num), RD));
                done.push(self.b_fwd());
                self.here(not_num);
                self.e(P::lwz(7, o + 4, 5));
                self.e(P::cmplwi(0, 6, 0xFFFC));
                let not_int = self.bc_fwd(P::BO_F, P::EQ);
                self.set_tag(k, t_int);
                self.e(P::stw(7, self.off(k, off_int), RD));
                done.push(self.b_fwd());
                self.here(not_int);
                self.e(P::cmplwi(0, 6, 0xFFFA));
                let not_null = self.bc_fwd(P::BO_F, P::EQ);
                self.set_tag(k, t_null);
                done.push(self.b_fwd());
                self.here(not_null);
                if ol.pk_obj {
                    self.e(P::cmplwi(0, 6, 0xFFFE));
                    helper.push(self.bc_fwd(P::BO_F, P::EQ));
                    self.e(P::lhz(8, o + 2, 5));
                    self.e(P::cmplwi(0, 8, PK_KINDS as u32));
                    helper.push(self.bc_fwd(P::BO_F, P::LT));
                    self.e(P::rlwinm(8, 8, 4, 0, 27)); // kind * 16 (H1b: one instruction instead of 4 adds)
                    self.li32(9, PK_TPL.0.get() as usize as i32);
                    self.e(P::add(9, 9, 8));
                    self.e(P::lfd(0, 0, 9));
                    self.e(P::lfd(1, 8, 9));
                    self.e(P::stfd(0, self.off(k, 0), RD));
                    self.e(P::stfd(1, self.off(k, 8), RD));
                    self.e(P::stw(7, self.off(k, ol.ptr_off), RD));
                    done.push(self.b_fwd());
                } else {
                    helper.push(self.b_fwd());
                }
                for h in helper {
                    self.here(h);
                }
                self.call_helper(helpers.get_slot, k, idx, exit);
                for d in done {
                    self.here(d);
                }
                PK_INLINE.fetch_add(1, Relaxed);
                INLINE_SLOTS.fetch_add(1, Relaxed);
                return;
            }
            if ol.split {
                // Mission 156 (F1): type byte + 8-byte payload, as many instructions as the 16-byte copy
                self.e(P::lbz(0, -5 - idx as i32, 5));
                self.e(P::lfd(1, idx as i32 * 8, 5));
                self.e(P::stb(0, self.off(k, 0), RD));
            } else {
                self.e(P::lfd(0, o, 5));
                self.e(P::lfd(1, o + 8, 5));
                self.e(P::stfd(0, self.off(k, 0), RD));
            }
            self.e(P::stfd(1, self.off(k, 8), RD));
            let done = self.b_fwd();
            self.here(s1);
            self.here(s2);
            self.call_helper(helpers.get_slot, k, idx, exit);
            self.here(done);
            INLINE_SLOTS.fetch_add(1, Relaxed);
            return;
        }
        self.call_helper(helpers.get_slot, k, idx, exit);
    }
    /// Mission 129 (C2): op `ip` (stack depth `s`, `s2` after it) through m129_jit_op. The timeout counter goes to
    /// memory before (the op may run user code, which counts too) and is reloaded after; a 0 result leaves the region
    /// through the generic exit (OpCtx::exit).
    fn call_op(&mut self, ip: usize, s: u32, s2: u32) {
        self.e(P::stw(RT, 0, RC));
        self.li32(3, ip as i32);
        self.li32(4, s as i32);
        self.li32(5, s2 as i32);
        self.e(P::mtctr(RH));
        self.e(P::BCTRL);
        self.e(P::lwz(RT, 0, RC));
        self.e(P::cmpwi(0, 3, 0));
        self.bc_to(P::BO_T, P::EQ, Fx::Exit(GEN_EXIT, 0));
    }
    /// Mission 131 (F2): Add (0) / Subtract (1) / Multiply (2) on cells a, a+1: Number op Number and (Add/Subtract)
    /// Integer op Integer without overflow inline, result in cell a (same tag, payload rewritten); anything else calls
    /// the binop helper (which may exit). Uses r0, r3-r8, f1, f2 (scratch between ops).
    fn binop_inline(&mut self, a: u32, k: u32, helper: u32, exit: Fx) {
        let b = a + 1;
        let (tn, ti) = (self.lay.t_num as i32, self.lay.t_int as i32);
        let mut to_slow = Vec::new();
        let mut to_done = Vec::new();
        self.e(P::lbz(5, self.off(a, 0), RD));
        self.e(P::lbz(6, self.off(b, 0), RD));
        self.e(P::cmpwi(0, 5, tn));
        let to_int = self.bc_fwd(P::BO_F, P::EQ);
        self.e(P::cmpwi(0, 6, tn));
        to_slow.push(self.bc_fwd(P::BO_F, P::EQ));
        self.e(P::lfd(1, self.off(a, self.lay.off_num), RD));
        self.e(P::lfd(2, self.off(b, self.lay.off_num), RD));
        self.e(match k {
            0 => P::fadd(1, 1, 2),
            1 => P::fsub(1, 1, 2),
            _ => P::fmul(1, 1, 2),
        });
        self.e(P::stfd(1, self.off(a, self.lay.off_num), RD));
        to_done.push(self.b_fwd());
        self.here(to_int);
        if k < 2 {
            self.e(P::cmpwi(0, 5, ti));
            to_slow.push(self.bc_fwd(P::BO_F, P::EQ));
            self.e(P::cmpwi(0, 6, ti));
            to_slow.push(self.bc_fwd(P::BO_F, P::EQ));
            self.e(P::lwz(3, self.off(a, self.lay.off_int), RD));
            self.e(P::lwz(4, self.off(b, self.lay.off_int), RD));
            if k == 0 {
                // r7 = r3 + r4; signed overflow iff (r3 ^ r7) & (r4 ^ r7) < 0
                self.e(P::add(7, 3, 4));
                self.e(P::xor(8, 3, 7));
                self.e(P::xor(0, 4, 7));
            } else {
                // r7 = r3 - r4; signed overflow iff (r3 ^ r4) & (r3 ^ r7) < 0
                self.e(P::subf(7, 4, 3));
                self.e(P::xor(8, 3, 4));
                self.e(P::xor(0, 3, 7));
            }
            self.e(P::and(8, 8, 0));
            self.e(P::cmpwi(0, 8, 0));
            to_slow.push(self.bc_fwd(P::BO_T, P::LT));
            self.e(P::stw(7, self.off(a, self.lay.off_int), RD));
            to_done.push(self.b_fwd());
        } else {
            to_slow.push(self.b_fwd());
        }
        for at in to_slow {
            self.here(at);
        }
        self.call_helper(helper, a, k, exit);
        for at in to_done {
            self.here(at);
        }
        M131_NUMINLINE_SITES.fetch_add(1, Relaxed);
    }
    /// Mission 131 (G1): GetPropertyFast on cells k (object), k+1 (name): a VectorObject (tag + kind byte) with an
    /// Integer index below its length -> the 16-byte element into cell k; anything else -> the get_index helper.
    /// Uses r0, r3-r8, f0 (scratch between ops).
    fn vec_get(&mut self, k: u32, vl: VecLay, ol: ObjLay, helper: u32, exit: Fx) {
        let mut to_slow = Vec::new();
        self.e(P::lbz(5, self.off(k, 0), RD));
        self.e(P::cmpwi(0, 5, ol.tag as i32));
        to_slow.push(self.bc_fwd(P::BO_F, P::EQ));
        self.e(P::lbz(5, self.off(k, vl.kb), RD));
        self.e(P::cmpwi(0, 5, vl.kval as i32));
        to_slow.push(self.bc_fwd(P::BO_F, P::EQ));
        self.e(P::lbz(6, self.off(k + 1, 0), RD));
        self.e(P::cmpwi(0, 6, self.lay.t_int as i32));
        to_slow.push(self.bc_fwd(P::BO_F, P::EQ));
        self.e(P::lwz(3, self.off(k, ol.ptr_off), RD));
        self.e(P::lwz(4, self.off(k + 1, self.lay.off_int), RD));
        self.e(P::lwz(7, vl.vlen, 3));
        // unsigned: a negative index is never below the length
        self.e(P::cmplw(0, 4, 7));
        to_slow.push(self.bc_fwd(P::BO_F, P::LT));
        self.e(P::lwz(8, vl.vptr, 3));
        // Mission 156 (E1): f64 store, i32 store, or 16-byte values
        self.e(P::lbz(6, vl.vform, 3));
        self.e(P::cmpwi(0, 6, vl.forms[1] as i32));
        let not_f = self.bc_fwd(P::BO_F, P::EQ);
        let (t_num, off_num, t_int, off_int) = (self.lay.t_num, self.lay.off_num, self.lay.t_int, self.lay.off_int);
        self.e(P::rlwinm(4, 4, 3, 0, 28));
        self.e(P::add(8, 8, 4));
        self.e(P::lfd(0, 0, 8));
        self.set_tag(k, t_num);
        self.e(P::stfd(0, self.off(k, off_num), RD));
        let done_f = self.b_fwd();
        self.here(not_f);
        self.e(P::cmpwi(0, 6, vl.forms[2] as i32));
        let not_i = self.bc_fwd(P::BO_F, P::EQ);
        self.e(P::rlwinm(4, 4, 2, 0, 29));
        self.e(P::add(8, 8, 4));
        self.e(P::lwz(7, 0, 8));
        self.set_tag(k, t_int);
        self.e(P::stw(7, self.off(k, off_int), RD));
        let done_i = self.b_fwd();
        self.here(not_i);
        self.e(P::rlwinm(4, 4, 4, 0, 27));
        self.e(P::add(8, 8, 4));
        self.e(P::lfd(0, 0, 8));
        self.e(P::stfd(0, self.off(k, 0), RD));
        self.e(P::lfd(0, 8, 8));
        self.e(P::stfd(0, self.off(k, 8), RD));
        let done = self.b_fwd();
        for at in to_slow {
            self.here(at);
        }
        self.call_helper(helper, k, 0, exit);
        self.here(done);
        self.here(done_f);
        self.here(done_i);
        M131_VEC_SITES.fetch_add(1, Relaxed);
    }
    /// Calls helper `f(&cell[k], arg)`; a 0 result exits to `exit` (the helper changed nothing).
    fn call_helper(&mut self, f: u32, k: u32, arg: u32, exit: Fx) {
        self.e(P::addi(3, RD, self.off(k, 0)));
        self.li32(4, arg as i32);
        self.li32(12, f as i32);
        self.e(P::mtctr(12));
        self.e(P::BCTRL);
        self.e(P::cmpwi(0, 3, 0));
        self.bc_to(P::BO_T, P::EQ, exit);
    }
}

pub struct Region {
    pub code: Vec<u32>,
    pub ops: usize,
    /// Mission 129 (C7): branches to the shared prologue (`bl`, false) / epilogue (`b`, true), patched by `link`
    pub shared: Vec<(usize, bool)>,
    /// Mission 131 (E1): `bl` to the shared unpack routine, patched by `link`
    pub pk: Vec<usize>,
}

/// Mission 129 (C7): one prologue and one epilogue for every region, at the start of the code arena (a region was
/// about 130 bytes of save/restore code around its body; the Run 3 hot set did not fit the arena and flushed ~100
/// times per route). Returns (code, index of the epilogue). The prologue (index 0) is entered with `bl` after the
/// region's `mflr r0` and returns to the region with `blr`; exits branch to the epilogue with r3 = ip, r4 = sp.
fn shared_stub(count: bool, helper_op: u32, get_slot: u32, pk: Option<(&Layout, ObjLay)>) -> (Vec<u32>, usize, usize) {
    let mut c = vec![
        P::stwu(P::SP, -FRAME, P::SP),
        P::stw(0, FRAME + 4, P::SP),
        P::stw(31, 28, P::SP),
        P::stw(30, 24, P::SP),
        P::stw(29, 20, P::SP),
        P::stw(28, 16, P::SP),
        P::stw(27, 12, P::SP),
        P::stw(RH, 8, P::SP),
        P::mr(RD, 3),
        P::mr(RC, 4),
        P::mr(RT, 5),
        P::mr(RA, 6),
        P::li(RN, 0),
        P::lis(RH, (helper_op >> 16) as u16 as i16 as i32),
        P::ori(RH, RH, helper_op & 0xffff),
        P::BLR,
    ];
    let epi = c.len();
    c.push(P::stw(RT, 0, RC));
    if count {
        c.extend([P::lwz(0, 0, RA), P::add(0, 0, RN), P::stw(0, 0, RA)]);
    }
    c.extend([
        P::lwz(RH, 8, P::SP),
        P::lwz(27, 12, P::SP),
        P::lwz(28, 16, P::SP),
        P::lwz(29, 20, P::SP),
        P::lwz(30, 24, P::SP),
        P::lwz(31, 28, P::SP),
        P::lwz(0, FRAME + 4, P::SP),
        P::mtlr(0),
        P::addi(P::SP, P::SP, FRAME),
        P::BLR,
    ]);
    let up = match pk {
        Some((lay, ol)) if ol.packed => {
            let up = c.len();
            c.extend(pk_get_code(lay, ol, get_slot));
            up
        }
        _ => 0,
    };
    (c, epi, up)
}

/// Mission 131 (E1): the shared packed-slot read. In: r5 = the 8-byte packed value (big-endian: tag half-word, kind
/// half-word, low word), r3 = the destination frame cell. Out: r3 = 1 done (cell written), 0 = not handled (the
/// caller takes the helper; nothing was written). Uses r0, r6-r9, f0, f1 (volatile), returns with blr.
/// Same cases and stores as the M130 H1 inline code: Number (bits unchanged), int, null, object kinds < PK_KINDS.
/// Mission 131 (E1d): the complete packed GetSlot read, called with `bl` (r3 = the object cell, r4 = slot index;
/// returns r3 != 0 with the value in the cell). Not an object of the probed kind, index out of range, or a value the
/// unpack code does not handle (string, boxed Number, unknown object kind): tail call of the get_slot helper with the
/// same r3/r4, which returns to the call site exactly as an inline helper call would.
fn pk_get_code(lay: &Layout, ol: ObjLay, get_slot: u32) -> Vec<u32> {
    let body = pk_unpack_code(lay, ol);
    let slow = 10 + body.len() - 2; // the body's final "li r3,0; blr" becomes the tail call
    let mut c = vec![
        P::lbz(0, 0, 3),
        P::cmpwi(0, 0, ol.tag as i32),
        P::bc(P::BO_F, P::EQ, (slow as i32 - 2) * 4),
        P::lwz(5, ol.ptr_off as i32, 3),
        P::lwz(6, ol.slots_len as i32, 5),
        P::cmplw(0, 6, 4),
        P::bc(P::BO_F, P::GT, (slow as i32 - 6) * 4),
        P::lwz(5, ol.slots_ptr as i32, 5),
        P::rlwinm(6, 4, 3, 0, 28), // index * 8
        P::add(5, 5, 6),
    ];
    c.extend_from_slice(&body[..body.len() - 2]);
    debug_assert_eq!(c.len(), slow);
    c.extend([P::lis(12, (get_slot >> 16) as u16 as i16 as i32), P::ori(12, 12, get_slot & 0xffff), P::mtctr(12), P::BCTR]);
    c
}

fn pk_unpack_code(lay: &Layout, ol: ObjLay) -> Vec<u32> {
    // Mission 131 (E1f): objects first (most slot reads in the Run 3 hot set; the E1-E1e order cost an object read
    // ~43 instructions), then Number, int, null, Boolean, undefined; "fail" = li r3,0; blr (the last two words).
    // Small assembler: branches to labels resolved at the end.
    enum W { I(u32), Bf(u32, u32, &'static str) } // bc bo, bi -> label
    let mut v: Vec<W> = Vec::new();
    let mut labels: Vec<(&'static str, usize)> = Vec::new();
    let i = |v: &mut Vec<W>, w: u32| v.push(W::I(w));
    let ok = |v: &mut Vec<W>| {
        v.push(W::I(P::li(3, 1)));
        v.push(W::I(P::BLR));
    };
    i(&mut v, P::lhz(6, 0, 5));
    i(&mut v, P::lwz(7, 4, 5));
    if ol.pk_obj {
        i(&mut v, P::cmplwi(0, 6, 0xFFFE));
        v.push(W::Bf(P::BO_F, P::EQ, "notobj"));
        i(&mut v, P::lhz(8, 2, 5));
        i(&mut v, P::cmplwi(0, 8, PK_KINDS as u32));
        v.push(W::Bf(P::BO_F, P::LT, "fail"));
        let simple = PK_SIMPLE.load(Relaxed);
        if simple & 0x1_0000 != 0 {
            // every template = zeros + one kind byte (base + kind) at kb: direct stores
            let (kb, base) = ((simple & 0xff) as i32, ((simple >> 8) & 0xff) as i32);
            i(&mut v, P::li(0, 0));
            for w in 0..4 {
                if w * 4 != ol.ptr_off {
                    i(&mut v, P::stw(0, w * 4, 3));
                }
            }
            if base != 0 {
                i(&mut v, P::addi(8, 8, base));
            }
            i(&mut v, P::stb(8, kb, 3));
        } else {
            let tpl = PK_TPL.0.get() as usize as u32;
            i(&mut v, P::rlwinm(8, 8, 4, 0, 27)); // kind * 16
            i(&mut v, P::lis(9, (tpl >> 16) as u16 as i16 as i32));
            i(&mut v, P::ori(9, 9, tpl & 0xffff));
            i(&mut v, P::add(9, 9, 8));
            i(&mut v, P::lfd(0, 0, 9));
            i(&mut v, P::lfd(1, 8, 9));
            i(&mut v, P::stfd(0, 0, 3));
            i(&mut v, P::stfd(1, 8, 3));
        }
        i(&mut v, P::stw(7, ol.ptr_off, 3));
        ok(&mut v);
        labels.push(("notobj", v.len()));
    }
    i(&mut v, P::cmplwi(0, 6, 0xFFF9));
    v.push(W::Bf(P::BO_F, P::LT, "notnum"));
    i(&mut v, P::lfd(0, 0, 5));
    i(&mut v, P::li(0, lay.t_num as i32));
    i(&mut v, P::stb(0, 0, 3));
    i(&mut v, P::stfd(0, lay.off_num, 3));
    ok(&mut v);
    labels.push(("notnum", v.len()));
    i(&mut v, P::cmplwi(0, 6, 0xFFFC));
    v.push(W::Bf(P::BO_F, P::EQ, "notint"));
    i(&mut v, P::li(0, lay.t_int as i32));
    i(&mut v, P::stb(0, 0, 3));
    i(&mut v, P::stw(7, lay.off_int, 3));
    ok(&mut v);
    labels.push(("notint", v.len()));
    i(&mut v, P::cmplwi(0, 6, 0xFFFA));
    v.push(W::Bf(P::BO_F, P::EQ, "notnull"));
    i(&mut v, P::li(0, lay.t_null as i32));
    i(&mut v, P::stb(0, 0, 3));
    ok(&mut v);
    labels.push(("notnull", v.len()));
    i(&mut v, P::cmplwi(0, 6, 0xFFFB));
    v.push(W::Bf(P::BO_F, P::EQ, "notbool"));
    i(&mut v, P::li(0, lay.t_bool as i32));
    i(&mut v, P::stb(0, 0, 3));
    i(&mut v, P::stb(7, lay.off_bool, 3));
    ok(&mut v);
    labels.push(("notbool", v.len()));
    i(&mut v, P::cmplwi(0, 6, 0xFFF9));
    v.push(W::Bf(P::BO_F, P::EQ, "fail"));
    i(&mut v, P::li(0, lay.t_undef as i32));
    i(&mut v, P::stb(0, 0, 3));
    ok(&mut v);
    labels.push(("fail", v.len()));
    i(&mut v, P::li(3, 0));
    i(&mut v, P::BLR);
    let at = |l: &str| labels.iter().find(|x| x.0 == l).expect("label").1 as i32;
    v.iter()
        .enumerate()
        .map(|(n, w)| match *w {
            W::I(x) => x,
            W::Bf(bo, bi, l) => P::bc(bo, bi, (at(l) - n as i32) * 4),
        })
        .collect()
}

/// Mission 129 (C7): patches a region's shared-stub branches for its place `at` in the arena (stub at 0, epilogue at
/// `epi`). False if out of range (cannot happen in a 1 MiB arena).
fn link(code: &mut [u32], at: usize, shared: &[(usize, bool)], epi: usize, pk: &[usize], unpack: usize) -> bool {
    // Mission 131 (E1): the unpack calls as a third target
    if !pk.is_empty() && unpack == 0 {
        return false;
    }
    let all = shared.iter().map(|&(i, e)| (i, if e { epi } else { 0 })).chain(pk.iter().map(|&i| (i, unpack)));
    all.collect::<Vec<_>>().into_iter().all(|(i, t)| {
        let t = t as i64;
        let rel = (t - (at + i) as i64) * 4;
        if !(-(1 << 25)..(1 << 25)).contains(&rel) {
            return false;
        }
        code[i] = (code[i] & !0x03ff_fffc) | (rel as u32 & 0x03ff_fffc);
        true
    })
}

/// Mission 129 (C7): shared prologue/epilogue on (m128-jit-on.txt "shared=0": every region carries its own).
pub static M129_SHARED: AtomicBool = AtomicBool::new(true);

/// Stack effect / successors of a supported op at `ip` with depth `s`; None = unsupported (side exit).
/// Returns successors (ip, sp).
fn succ(op: &Op<'_>, ip: usize, s: u32) -> Option<Vec<(usize, u32)>> {
    if let Some(v) = succ_native(op, ip, s) {
        return Some(v);
    }
    // Mission 129 (C2): an op run through m129_jit_op
    if calls_on() && let Some((pop, push)) = generic_effect(op) {
        return Some(vec![(ip + 1, s.checked_sub(pop)? + push)]);
    }
    None
}
/// Mission 155.1 (E3): the compiled loops see the newer combined ops as the first op they were made of (the others are
/// still behind it), so their code is what it was.
#[inline(always)]
fn plain<'gc>(op: &Op<'gc>) -> Op<'gc> {
    match *op {
        Op::M1551LocalGetter { local, .. } => Op::GetLocal { index: local as u32 },
        Op::M1551VecGet { multiname } => Op::GetPropertyFast { multiname },
        Op::M1551NotIf { .. } => Op::Not,
        op => op,
    }
}
fn succ_native(op: &Op<'_>, ip: usize, s: u32) -> Option<Vec<(usize, u32)>> {
    Some(match op {
        Op::GetLocal { .. } | Op::PushInt { .. } | Op::PushUint { .. } | Op::PushDouble { .. } | Op::PushTrue
        | Op::PushFalse | Op::PushNull | Op::PushUndefined | Op::Dup => vec![(ip + 1, s + 1)],
        Op::SetLocal { .. } | Op::Pop | Op::AddI | Op::SubtractI | Op::MultiplyI | Op::GetPropertyFast { .. } => {
            vec![(ip + 1, s.checked_sub(1)?)]
        }
        Op::SetSlotNoCoerce { .. } => vec![(ip + 1, s.checked_sub(2)?)],
        Op::LessThan | Op::LessEquals | Op::GreaterThan | Op::GreaterEquals | Op::Equals | Op::Add { .. } | Op::Subtract { .. }
        | Op::Multiply => vec![(ip + 1, s.checked_sub(1)?)],
        Op::LookupSwitch(ls) if ls.case_offsets.len() <= 64 => {
            let s = s.checked_sub(1)?;
            let mut v = vec![(ls.default_offset.get(), s)];
            v.extend(ls.case_offsets.iter().map(|c| (c.get(), s)));
            v
        }
        Op::StoreLocal { .. } | Op::Kill { .. } | Op::Swap | Op::Not | Op::GetSlot { .. } | Op::IncLocalI { .. }
        | Op::DecLocalI { .. } | Op::IncrementI | Op::DecrementI | Op::CoerceA | Op::Nop => vec![(ip + 1, s)],
        Op::Jump { offset } => vec![(*offset, s)],
        Op::IfTrue { offset } | Op::IfFalse { offset } => vec![(*offset, s - 1), (ip + 1, s - 1)],
        Op::PopJump { offset } => vec![(*offset, s - 1)],
        Op::M125LocalSlot { .. } => vec![(ip + 2, s + 1), (ip + 1, s + 1)],
        Op::M125LocalLocal { .. } => vec![(ip + 2, s + 2)],
        Op::M125SetLocalGetLocal { .. } => vec![(ip + 2, s)],
        Op::M125SlotSlot { .. } => vec![(ip + 2, s), (ip + 1, s)],
        Op::M125IfLocalTrue { offset, .. } | Op::M125IfLocalFalse { offset, .. } => vec![(*offset, s), (ip + 3, s)],
        Op::M155DupIf { pop_next, pop_taken, offset, .. } => {
            vec![(*offset, s - *pop_taken as u32), (ip + 2 + *pop_next as usize, s - *pop_next as u32)]
        }
        Op::M155NextValue { .. } | Op::M155LocalLocalSlot { .. } => vec![(ip + 2, s + 2)],
        Op::M155IfLocal { offset, .. } => vec![(*offset, s), (ip + 2, s)],
        Op::M155IfSlot { offset, .. } => vec![(*offset, s), (ip + 3, s)],
        Op::M125IfPopTrue { offset } | Op::M125IfPopFalse { offset } => vec![(*offset, s - 1), (ip + 2, s - 1)],
        // (=== only with the M129 helper: the inline path alone would exit at every non-number)
        Op::M127CmpIf { cmp, offset, .. } if *cmp != 1 || fast_on() => vec![(*offset, s - 2), (ip + 2, s - 2)],
        Op::M127NullIf { offset, .. } => vec![(*offset, s - 1), (ip + 3, s - 1)],
        _ => return None,
    })
}

/// Translates the region of `ops` entered at `entry` with absolute stack pointer `sp0` (cells index) in a frame of
/// `frame_len` cells. `count`: also count executed AVM2 ops (PC harness statistics).
/// Only ops in `entry..=hi` (the loop: head to its backward branch) are translated; others are exits.
pub fn compile(ops: &[Op<'_>], entry: usize, hi: usize, sp0: u32, frame_len: usize, lay: &Layout, helpers: &Helpers, count: bool) -> Result<Region, &'static str> {
    compile_with(ops, entry, hi, sp0, frame_len, lay, helpers, count, None, false)
}
/// `compile` with Mission 129's inline slot reads (`obj`).
#[allow(clippy::too_many_arguments)]
fn compile_with(ops: &[Op<'_>], entry: usize, hi: usize, sp0: u32, frame_len: usize, lay: &Layout, helpers: &Helpers, count: bool, obj: Option<ObjLay>, shared_stub: bool) -> Result<Region, &'static str> {
    if frame_len * 16 + 16 > 32000 {
        return Err("frame too large");
    }
    // 1. Region: depth of every reachable supported op (BFS from the entry).
    let mut depth: HashMap<usize, u32> = HashMap::new();
    let mut order: Vec<usize> = Vec::new();
    let mut work = std::collections::VecDeque::from([(entry, sp0)]);
    let mut exits_unsupported: HashMap<usize, u32> = HashMap::new();
    while let Some((ip, s)) = work.pop_front() {
        if ip >= ops.len() {
            return Err("ip out of range");
        }
        if let Some(&d) = depth.get(&ip).or(exits_unsupported.get(&ip)) {
            if d != s {
                return Err("inconsistent depth");
            }
            continue;
        }
        if (s as usize) > frame_len {
            return Err("depth beyond frame");
        }
        match if ip < entry || ip > hi { None } else { succ(&plain(&ops[ip]), ip, s) } {
            Some(nx) if order.len() < MAX_OPS && nx.iter().all(|&(_, d)| (d as usize) < frame_len + 1) => {
                depth.insert(ip, s);
                order.push(ip);
                work.extend(nx);
            }
            _ => {
                exits_unsupported.insert(ip, s);
            }
        }
    }
    if order.len() < 2 {
        #[cfg(not(target_os = "rvl-ios"))]
        if pcstats::ON.load(Relaxed) {
            for &ip in exits_unsupported.keys() {
                pcstats::add(&pcstats::REJ, format!("small: {}", pcstats::name(&ops[ip])));
            }
        }
        return Err("region too small");
    }
    // Mission 155 (E2): a loop that is mostly calls into the interpreter's own functions gains nothing (Super Mario
    // Crossover: +3 % cycles in Dolphin) and keeps code space from the loops that do.
    if loops() {
        let heavy = order.iter().filter(|&&ip| succ_native(&plain(&ops[ip]), ip, depth[&ip]).is_none() && fast_kind(&plain(&ops[ip]), ip).is_none_or(|k| k.0 == FAST_CALL)).count();
        #[cfg(not(target_os = "rvl-ios"))]
        if std::env::var_os("WIIFLASH_M155_LOOPS_LOG").is_some() {
            println!("M155 loop {entry}..{hi}: {} ops, {heavy} through the interpreter", order.len());
        }
        if heavy * 100 > order.len() * LOOPS_HEAVY.load(Relaxed) as usize {
            LOOPS_SKIPPED.fetch_add(1, Relaxed);
            return Err("mostly interpreter calls");
        }
    }
    order.sort_unstable();
    // 2. Code.
    let vec = match (obj, VEC_NOW.0.get()) {
        (Some(_), (1, vl)) => Some(vl),
        _ => None,
    };
    let mut g = Gen { c: Vec::new(), fix: Vec::new(), lay, count, obj, pk_stub: shared_stub && PK_STUB_AT.load(Relaxed) != 0, pk_calls: Vec::new(), vec };
    let l = *lay;
    // Mission 129: comparisons of other operand types through m129_jit_cmp instead of an exit
    let cmpf = if fast_on() { Some(helpers.cmp) } else { None };
    let mut shared: Vec<(usize, bool)> = Vec::new();
    if shared_stub {
        g.e(P::mflr(0));
        shared.push((g.c.len(), false));
        g.e(P::b(0) | 1);
    } else {
    for w in [
        P::stwu(P::SP, -FRAME, P::SP),
        P::mflr(0),
        P::stw(0, FRAME + 4, P::SP),
        P::stw(31, 28, P::SP),
        P::stw(30, 24, P::SP),
        P::stw(29, 20, P::SP),
        P::stw(28, 16, P::SP),
        P::stw(27, 12, P::SP),
        P::stw(RH, 8, P::SP),
        P::mr(RD, 3),
        P::mr(RC, 4),
        P::mr(RT, 5),
        P::mr(RA, 6),
        P::li(RN, 0),
    ] {
        g.e(w);
    }
    g.li32(RH, helpers.op as i32);
    }
    g.b_to(Fx::Label(entry));
    let mut label: HashMap<usize, usize> = HashMap::new();
    for (n, &ip) in order.iter().enumerate() {
        label.insert(ip, g.c.len());
        let s = depth[&ip];
        let here_exit = Fx::Exit(ip, s);
        if count {
            g.e(P::addi(RN, RN, 1));
        }
        let next = order.get(n + 1).copied();
        // Fall through to `t` (ip, depth) unless it is the next op emitted.
        let flow = |g: &mut Gen<'_>, t: usize| {
            if Some(t) != next {
                g.b_to(Fx::Label(t));
            }
        };
        let now = plain(&ops[ip]);
        match &now {
            Op::GetLocal { index } => {
                g.copy(s, *index);
                flow(&mut g, ip + 1);
            }
            Op::SetLocal { index } => {
                g.copy(*index, s - 1);
                flow(&mut g, ip + 1);
            }
            Op::StoreLocal { index } => {
                g.copy(*index, s - 1);
                flow(&mut g, ip + 1);
            }
            Op::Kill { index } => {
                g.set_tag(*index, l.t_undef);
                flow(&mut g, ip + 1);
            }
            Op::PushInt { value } => {
                g.set_tag(s, l.t_int);
                g.li32(0, *value);
                g.e(P::stw(0, g.off(s, l.off_int), RD));
                flow(&mut g, ip + 1);
            }
            Op::PushUint { value } if *value <= i32::MAX as u32 => {
                g.set_tag(s, l.t_int);
                g.li32(0, *value as i32);
                g.e(P::stw(0, g.off(s, l.off_int), RD));
                flow(&mut g, ip + 1);
            }
            Op::PushDouble { .. } | Op::PushUint { .. } => {
                let v = match &ops[ip] {
                    Op::PushDouble { value } => *value,
                    Op::PushUint { value } => *value as f64,
                    _ => unreachable!(),
                };
                let b = v.to_ne_bytes();
                g.set_tag(s, l.t_num);
                g.li32(0, u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as i32);
                g.e(P::stw(0, g.off(s, l.off_num), RD));
                g.li32(0, u32::from_ne_bytes([b[4], b[5], b[6], b[7]]) as i32);
                g.e(P::stw(0, g.off(s, l.off_num + 4), RD));
                flow(&mut g, ip + 1);
            }
            Op::PushTrue | Op::PushFalse => {
                g.set_tag(s, l.t_bool);
                g.e(P::li(0, matches!(ops[ip], Op::PushTrue) as i32));
                g.e(P::stb(0, g.off(s, l.off_bool), RD));
                flow(&mut g, ip + 1);
            }
            Op::PushNull => {
                g.set_tag(s, l.t_null);
                flow(&mut g, ip + 1);
            }
            Op::PushUndefined => {
                g.set_tag(s, l.t_undef);
                flow(&mut g, ip + 1);
            }
            Op::Pop | Op::CoerceA | Op::Nop => flow(&mut g, ip + 1),
            Op::Dup => {
                g.copy(s, s - 1);
                flow(&mut g, ip + 1);
            }
            Op::Swap => {
                for w in 0..(l.size / 8) {
                    g.e(P::lfd(0, g.off(s - 1, 8 * w), RD));
                    g.e(P::lfd(1, g.off(s - 2, 8 * w), RD));
                    g.e(P::stfd(0, g.off(s - 2, 8 * w), RD));
                    g.e(P::stfd(1, g.off(s - 1, 8 * w), RD));
                }
                flow(&mut g, ip + 1);
            }
            Op::Not => {
                g.truth(s - 1, here_exit);
                g.e(P::li(4, 0));
                let skip = g.bc_fwd(P::BO_F, P::EQ);
                g.e(P::li(4, 1));
                g.here(skip);
                g.set_tag(s - 1, l.t_bool);
                g.e(P::stb(4, g.off(s - 1, l.off_bool), RD));
                flow(&mut g, ip + 1);
            }
            Op::GetSlot { index } => {
                g.call_get_slot(s - 1, *index as u32, helpers, here_exit);
                flow(&mut g, ip + 1);
            }
            Op::IncLocalI { index } | Op::DecLocalI { index } => {
                let k = *index;
                g.guard_tag(k, l.t_int, here_exit);
                g.e(P::lwz(3, g.off(k, l.off_int), RD));
                g.e(P::addi(3, 3, if matches!(ops[ip], Op::IncLocalI { .. }) { 1 } else { -1 }));
                g.e(P::stw(3, g.off(k, l.off_int), RD));
                flow(&mut g, ip + 1);
            }
            Op::IncrementI | Op::DecrementI => {
                g.guard_tag(s - 1, l.t_int, here_exit);
                g.e(P::lwz(3, g.off(s - 1, l.off_int), RD));
                g.e(P::addi(3, 3, if matches!(ops[ip], Op::IncrementI) { 1 } else { -1 }));
                g.e(P::stw(3, g.off(s - 1, l.off_int), RD));
                flow(&mut g, ip + 1);
            }
            Op::AddI | Op::SubtractI => {
                g.guard_tag(s - 2, l.t_int, here_exit);
                g.guard_tag(s - 1, l.t_int, here_exit);
                g.e(P::lwz(3, g.off(s - 2, l.off_int), RD));
                g.e(P::lwz(4, g.off(s - 1, l.off_int), RD));
                g.e(if matches!(ops[ip], Op::AddI) { P::add(3, 3, 4) } else { P::subf(3, 4, 3) });
                g.e(P::stw(3, g.off(s - 2, l.off_int), RD));
                flow(&mut g, ip + 1);
            }
            Op::MultiplyI => {
                g.guard_tag(s - 2, l.t_int, here_exit);
                g.guard_tag(s - 1, l.t_int, here_exit);
                g.e(P::lwz(3, g.off(s - 2, l.off_int), RD));
                g.e(P::lwz(4, g.off(s - 1, l.off_int), RD));
                g.e(P::mullw(3, 3, 4));
                g.e(P::stw(3, g.off(s - 2, l.off_int), RD));
                flow(&mut g, ip + 1);
            }
            Op::GetPropertyFast { .. } => {
                // The op's own first path (obj[index] on Array/Vector/ByteArray storage) in a helper, else exit.
                // Mission 131 (G1): Vector + Integer index in range inline first.
                match (g.vec, g.obj) {
                    (Some(vl), Some(ol)) => g.vec_get(s - 2, vl, ol, helpers.get_index, here_exit),
                    _ => g.call_helper(helpers.get_index, s - 2, 0, here_exit),
                }
                flow(&mut g, ip + 1);
            }
            Op::SetSlotNoCoerce { index } => {
                g.call_set_slot(s - 2, *index as u32, helpers, here_exit);
                flow(&mut g, ip + 1);
            }
            Op::LookupSwitch(ls) => {
                // index = Integer (else exit); negative or >= len -> default (lookup_switch's `as usize` + get()).
                g.guard_tag(s - 1, l.t_int, here_exit);
                g.tick(here_exit);
                g.e(P::lwz(3, g.off(s - 1, l.off_int), RD));
                for (n, c) in ls.case_offsets.iter().enumerate() {
                    g.e(P::cmplwi(0, 3, n as u32));
                    g.bc_to(P::BO_T, P::EQ, Fx::Label(c.get()));
                }
                g.b_to(Fx::Label(ls.default_offset.get()));
            }
            Op::Jump { offset } => {
                g.tick(here_exit);
                g.b_to(Fx::Label(*offset));
            }
            Op::IfTrue { offset } | Op::IfFalse { offset } => {
                g.truth(s - 1, here_exit);
                g.tick(here_exit);
                let bo = if matches!(ops[ip], Op::IfTrue { .. }) { P::BO_F } else { P::BO_T };
                g.bc_to(bo, P::EQ, Fx::Label(*offset));
                flow(&mut g, ip + 1);
            }
            Op::PopJump { offset } => {
                g.tick(here_exit);
                g.b_to(Fx::Label(*offset));
            }
            Op::M125LocalSlot { local, slot } => {
                g.copy(s, *local);
                g.call_get_slot(s, *slot, helpers, Fx::Exit(ip + 1, s + 1));
                flow(&mut g, ip + 2);
            }
            Op::M125LocalLocal { a, b } => {
                g.copy(s, *a);
                g.copy(s + 1, *b);
                flow(&mut g, ip + 2);
            }
            Op::M125SetLocalGetLocal { set, get } => {
                g.copy(*set, s - 1);
                g.copy(s - 1, *get);
                flow(&mut g, ip + 2);
            }
            Op::M125SlotSlot { a, b } => {
                g.call_get_slot(s - 1, *a, helpers, here_exit);
                g.call_get_slot(s - 1, *b, helpers, Fx::Exit(ip + 1, s));
                flow(&mut g, ip + 2);
            }
            Op::M125IfLocalTrue { local, offset } | Op::M125IfLocalFalse { local, offset } => {
                g.truth(*local, here_exit);
                g.tick(here_exit);
                let bo = if matches!(ops[ip], Op::M125IfLocalTrue { .. }) { P::BO_F } else { P::BO_T };
                g.bc_to(bo, P::EQ, Fx::Label(*offset));
                flow(&mut g, ip + 3);
            }
            Op::M155DupIf { jump_if, pop_next, offset, .. } => {
                g.truth(s - 1, here_exit);
                g.tick(here_exit);
                g.bc_to(if *jump_if { P::BO_F } else { P::BO_T }, P::EQ, Fx::Label(*offset));
                flow(&mut g, ip + 2 + *pop_next as usize);
            }
            // (the two GetLocals; NextValue, Coerce and GetSlot follow)
            Op::M155NextValue { object: a, index: b, .. } | Op::M155LocalLocalSlot { a, b, .. } => {
                g.copy(s, *a as u32);
                g.copy(s + 1, *b as u32);
                flow(&mut g, ip + 2);
            }
            // Mission 155 (E1): the branches of folded code. The slot value goes to the first free cell (the ops they
            // replaced pushed there), and every exit is before the op.
            Op::M155IfLocal { jump_if, local, offset } => {
                g.truth(*local as u32, here_exit);
                g.tick(here_exit);
                g.bc_to(if *jump_if { P::BO_F } else { P::BO_T }, P::EQ, Fx::Label(*offset as usize));
                flow(&mut g, ip + 2);
            }
            Op::M155IfSlot { jump_if, local, slot, offset } => {
                g.copy(s, *local as u32);
                g.call_get_slot(s, *slot as u32, helpers, here_exit);
                g.truth(s, here_exit);
                g.tick(here_exit);
                g.bc_to(if *jump_if { P::BO_F } else { P::BO_T }, P::EQ, Fx::Label(*offset as usize));
                flow(&mut g, ip + 3);
            }
            Op::M125IfPopTrue { offset } | Op::M125IfPopFalse { offset } => {
                g.truth(s - 1, here_exit);
                g.tick(here_exit);
                let bo = if matches!(ops[ip], Op::M125IfPopTrue { .. }) { P::BO_F } else { P::BO_T };
                g.bc_to(bo, P::EQ, Fx::Label(*offset));
                flow(&mut g, ip + 2);
            }
            Op::M127CmpIf { cmp, jump_if, offset } => {
                g.cmp_r7(s - 2, s - 1, *cmp, here_exit, cmpf);
                g.tick(here_exit);
                g.e(P::cmpwi(0, 7, 0));
                g.bc_to(if *jump_if { P::BO_F } else { P::BO_T }, P::EQ, Fx::Label(*offset));
                flow(&mut g, ip + 2);
            }
            Op::Add { .. } | Op::Subtract { .. } | Op::Multiply | Op::Equals => {
                let k = match ops[ip] { Op::Add { .. } => 0, Op::Subtract { .. } => 1, Op::Multiply => 2, _ => 3 };
                if k < 3 && M131_NUMINLINE.load(Relaxed) && !m128_only() {
                    g.binop_inline(s - 2, k, helpers.binop, here_exit);
                } else {
                    g.call_helper(helpers.binop, s - 2, k, here_exit);
                }
                flow(&mut g, ip + 1);
            }
            Op::LessThan | Op::LessEquals | Op::GreaterThan | Op::GreaterEquals => {
                let cmp = match ops[ip] { Op::LessThan => 2, Op::LessEquals => 3, Op::GreaterThan => 4, _ => 5 };
                g.cmp_r7(s - 2, s - 1, cmp, here_exit, cmpf);
                g.set_tag(s - 2, l.t_bool);
                g.e(P::stb(7, g.off(s - 2, l.off_bool), RD));
                flow(&mut g, ip + 1);
            }
            Op::M127NullIf { jump_if, offset } => {
                let k = s - 1;
                g.e(P::lbz(0, g.off(k, 0), RD));
                g.e(P::li(7, 1));
                g.e(P::cmpwi(0, 0, l.t_null as i32));
                let d1 = g.bc_fwd(P::BO_T, P::EQ);
                g.e(P::cmpwi(0, 0, l.t_undef as i32));
                let d2 = g.bc_fwd(P::BO_T, P::EQ);
                g.e(P::li(7, 0));
                let mut ds = Vec::new();
                for t in [l.t_int, l.t_num, l.t_bool] {
                    g.e(P::cmpwi(0, 0, t as i32));
                    ds.push(g.bc_fwd(P::BO_T, P::EQ));
                }
                // Anything else: the helper decides String / non-XML Object (false) or exits (XML, XMLList).
                g.call_helper(helpers.null_false, k, 0, here_exit);
                g.e(P::li(7, 0));
                g.here(d1);
                g.here(d2);
                for at in ds {
                    g.here(at);
                }
                g.tick(here_exit);
                g.e(P::cmpwi(0, 7, 0));
                g.bc_to(if *jump_if { P::BO_F } else { P::BO_T }, P::EQ, Fx::Label(*offset));
                flow(&mut g, ip + 3);
            }
            op if calls_on() && generic_effect(op).is_some() => {
                let (pop, push) = generic_effect(op).unwrap();
                let fast = if fast_on() { fast_kind(op, ip) } else { None };
                match fast {
                    Some((kind, x)) => {
                        // fast path in m129_jit_fast; the generic op (in the same call) only when it declines
                        let k = s - pop;
                        let mut skip = None;
                        if kind == FAST_COERCE_I {
                            // Integer: CoerceI changes nothing
                            g.e(P::lbz(0, g.off(k, 0), RD));
                            g.e(P::cmpwi(0, 0, l.t_int as i32));
                            skip = Some(g.bc_fwd(P::BO_T, P::EQ));
                        }
                        if kind == FAST_BITS {
                            // Mission 156 (G1): Integer operands here, the others in the helper
                            g.e(P::lbz(0, g.off(k, 0), RD));
                            g.e(P::cmpwi(0, 0, l.t_int as i32));
                            let s1 = g.bc_fwd(P::BO_F, P::EQ);
                            let s2 = (x != 3).then(|| {
                                g.e(P::lbz(0, g.off(k + 1, 0), RD));
                                g.e(P::cmpwi(0, 0, l.t_int as i32));
                                g.bc_fwd(P::BO_F, P::EQ)
                            });
                            g.e(P::lwz(3, g.off(k, l.off_int), RD));
                            if x == 3 {
                                g.e(P::li(4, 0));
                                g.e(P::subf(3, 3, 4)); // 0 - r3
                            } else {
                                g.e(P::lwz(4, g.off(k + 1, l.off_int), RD));
                                g.e(match x {
                                    0 => P::and(3, 3, 4),
                                    1 => P::or(3, 3, 4),
                                    _ => P::xor(3, 3, 4),
                                });
                            }
                            g.e(P::stw(3, g.off(k, l.off_int), RD));
                            skip = Some(g.b_fwd());
                            g.here(s1);
                            if let Some(at) = s2 {
                                g.here(at);
                            }
                        }
                        // m129_jit_fast(cell, arg, ip, sp, want): the fast path, or (declined) the generic op
                        g.e(P::stw(RT, 0, RC));
                        g.e(P::addi(3, RD, g.off(k, 0)));
                        g.li32(4, (kind | (x << 4)) as i32);
                        g.li32(5, ip as i32);
                        g.li32(6, s as i32);
                        g.li32(7, (s - pop + push) as i32);
                        g.li32(12, helpers.fast as i32);
                        g.e(P::mtctr(12));
                        g.e(P::BCTRL);
                        g.e(P::lwz(RT, 0, RC));
                        g.e(P::cmpwi(0, 3, 0));
                        g.bc_to(P::BO_T, P::EQ, Fx::Exit(GEN_EXIT, 0));
                        if let Some(at) = skip {
                            g.here(at);
                        }
                    }
                    None => g.call_op(ip, s, s - pop + push),
                }
                flow(&mut g, ip + 1);
            }
            _ => return Err("internal: unsupported op in region"),
        }
    }
    // 3. Exit stubs (every unsupported successor and every guard exit), then the common epilogue.
    let mut exits: Vec<Fx> = Vec::new();
    for (_, fx) in &g.fix {
        if let Fx::Exit(..) = fx {
            if !exits.contains(fx) {
                exits.push(*fx);
            }
        }
    }
    for (&ip, &s) in &exits_unsupported {
        if !exits.contains(&Fx::Exit(ip, s)) {
            exits.push(Fx::Exit(ip, s));
        }
    }
    let mut stub: HashMap<Fx, usize> = HashMap::new();
    let mut to_epi = Vec::new();
    for fx in &exits {
        let Fx::Exit(ip, s) = *fx else { continue };
        stub.insert(*fx, g.c.len());
        g.li32(3, ip as i32);
        g.li32(4, s as i32);
        if shared_stub {
            shared.push((g.c.len(), true));
            g.e(P::b(0));
        } else {
            to_epi.push(g.b_fwd());
        }
    }
    let epi = g.c.len();
    for at in to_epi {
        if !P::patch_branch(&mut g.c, at, epi) {
            return Err("branch range");
        }
    }
    if !shared_stub {
    g.e(P::stw(RT, 0, RC));
    if count {
        g.e(P::lwz(0, 0, RA));
        g.e(P::add(0, 0, RN));
        g.e(P::stw(0, 0, RA));
    }
    for w in [
        P::lwz(RH, 8, P::SP),
        P::lwz(27, 12, P::SP),
        P::lwz(28, 16, P::SP),
        P::lwz(29, 20, P::SP),
        P::lwz(30, 24, P::SP),
        P::lwz(31, 28, P::SP),
        P::lwz(0, FRAME + 4, P::SP),
        P::mtlr(0),
        P::addi(P::SP, P::SP, FRAME),
        P::BLR,
    ] {
        g.e(w);
    }
    }
    // 4. Patch.
    let fix = std::mem::take(&mut g.fix);
    for (at, fx) in fix {
        let t = match fx {
            Fx::Label(ip) => match label.get(&ip) {
                Some(&t) => t,
                None => match exits_unsupported.get(&ip) {
                    Some(&s) => stub[&Fx::Exit(ip, s)],
                    None => return Err("internal: label"),
                },
            },
            Fx::Exit(..) => stub[&fx],
        };
        if !P::patch_branch(&mut g.c, at, t) {
            return Err("branch range");
        }
    }
    Ok(Region { code: g.c, ops: order.len(), shared, pk: g.pk_calls })
}

// ---------------------------------------------------------------------------------------------------------------
// Runtime: hotness table, code arena, calls
// ---------------------------------------------------------------------------------------------------------------

/// Native helper called by generated code: the fast-run GetSlot on the cell at `cell` (1 = done, 0 = not an object:
/// nothing done, the generated code exits before the op).
pub extern "C" fn m128_jit_get_slot(cell: *mut u8, index: u32) -> u32 {
    // SAFETY: `cell` is a frame cell address computed by generated code from the frame base it was given.
    let cell = unsafe { &*(cell as *const Cell<Value<'static>>) };
    if let Value::Object(o) = cell.get() {
        cell.set(o.get_slot(index as usize));
        1
    } else {
        0
    }
}

/// The GC mutation context of the running region (set by `backedge` before every call; used by `set_slot`).
static MC: Global2 = Global2(Cell::new(std::ptr::null()));
struct Global2(Cell<*const ()>);
// SAFETY: single-threaded use (see `Global`).
unsafe impl Sync for Global2 {}

/// Native helper: GetPropertyFast's first path on cells k (object) and k+1 (name): `obj[index]` from Array, Vector or
/// ByteArray storage (get_index_property: pure). 1 = done (result in cell k), 0 = nothing done.
pub extern "C" fn m128_jit_get_index(cell: *mut u8, _unused: u32) -> u32 {
    // SAFETY: two consecutive frame cells (generated code computes the address from the frame base).
    let (oc, nc) = unsafe { (&*(cell as *const Cell<Value<'static>>), &*(cell.add(16) as *const Cell<Value<'static>>)) };
    if let Value::Object(o) = oc.get() {
        if let Some(i) = nc.get().try_as_index() {
            if let Some(v) = o.get_index_property(i) {
                oc.set(v);
                return 1;
            }
        }
    }
    0
}

/// Native helper: SetSlotNoCoerce on cells k (object) and k+1 (value). 0 = not an object (null/undefined: the
/// interpreter raises the error), nothing done.
pub extern "C" fn m128_jit_set_slot(cell: *mut u8, index: u32) -> u32 {
    // SAFETY: as above; MC is the live Mutation of the running AVM2 code (set by `backedge` just before the region).
    let (oc, vc) = unsafe { (&*(cell as *const Cell<Value<'static>>), &*(cell.add(16) as *const Cell<Value<'static>>)) };
    let mc = MC.0.get() as *const gc_arena::Mutation<'static>;
    if mc.is_null() {
        return 0;
    }
    if let Value::Object(o) = oc.get() {
        o.set_slot_no_coerce(index as usize, vc.get(), unsafe { &*mc });
        1
    } else {
        0
    }
}

/// Native helper for M127NullIf (`x == null`): 1 = the comparison is false without user code (String, or an Object that
/// is neither XML nor XMLList: abstract_eq's `(Object, Null) => false`); 0 = exit (the interpreter runs abstract_eq).
pub extern "C" fn m128_jit_null_false(cell: *mut u8, _unused: u32) -> u32 {
    // SAFETY: a frame cell (see m128_jit_get_slot).
    let c = unsafe { &*(cell as *const Cell<Value<'static>>) };
    match c.get() {
        Value::String(_) => 1,
        Value::Object(o) if o.as_xml_object().is_none() && o.as_xml_list_object().is_none() => 1,
        _ => 0,
    }
}

/// `abstract_eq` for the operand pairs it decides without user code or allocation (else None).
fn eq_pure<'gc>(a: Value<'gc>, b: Value<'gc>) -> Option<bool> {
    let xmlish = |v: &Value<'_>| matches!(v, Value::Object(o) if o.as_xml_object().is_some() || o.as_xml_list_object().is_some());
    if xmlish(&a) || xmlish(&b) {
        return None;
    }
    use Value as V;
    Some(match (a, b) {
        (V::Object(x), V::Object(y)) => {
            if (x.as_qname_object().is_some() && y.as_qname_object().is_some())
                || (x.as_namespace_object().is_some() && y.as_namespace_object().is_some())
            {
                return None;
            }
            crate::avm2::Object::ptr_eq(x, y)
        }
        (V::Undefined | V::Null, V::Undefined | V::Null) => true,
        (V::Integer(x), V::Integer(y)) => x == y,
        (V::Integer(x), V::Number(y)) => x as f64 == y,
        (V::Number(x), V::Integer(y)) => x == y as f64,
        (V::Number(x), V::Number(y)) => x == y,
        (V::String(x), V::String(y)) => x == y,
        (V::Bool(x), V::Bool(y)) => x == y,
        (V::Object(_), V::Undefined | V::Null) | (V::Undefined | V::Null, V::Object(_)) => false,
        (V::Undefined | V::Null, V::Integer(_) | V::Number(_) | V::String(_))
        | (V::Integer(_) | V::Number(_) | V::String(_), V::Undefined | V::Null) => false,
        _ => return None,
    })
}

/// op_multiply for numeric operands (same steps: checked int*int, else both as f64).
fn m128_mul(a: Value<'static>, b: Value<'static>) -> Option<Value<'static>> {
    if let (Value::Integer(n1), Value::Integer(n2)) = (a, b) {
        if let Some(r) = n1.checked_mul(n2) {
            return Some(r.into());
        }
    }
    let num = |v: Value<'static>| match v {
        Value::Integer(i) => Some(i as f64),
        Value::Number(n) => Some(n),
        _ => None,
    };
    Some((num(a)? * num(b)?).into())
}

/// Native helper for Add (0), Subtract (1), Multiply (2) and Equals (3) on cells k, k+1: the numeric arms of op_add /
/// op_subtract / op_multiply (same expressions) and `eq_pure`; result in cell k, 1 = done, 0 = nothing done (exit).
pub extern "C" fn m128_jit_binop(cell: *mut u8, kind: u32) -> u32 {
    // SAFETY: two consecutive frame cells (see m128_jit_get_index).
    let (ac, bc) = unsafe { (&*(cell as *const Cell<Value<'static>>), &*(cell.add(16) as *const Cell<Value<'static>>)) };
    use Value as V;
    let (a, b) = (ac.get(), bc.get());
    let r: Value<'static> = match (kind, a, b) {
        (3, a, b) => match eq_pure(a, b) {
            Some(t) => t.into(),
            None => return 0,
        },
        (0, V::Integer(n1), V::Integer(n2)) => match n1.checked_add(n2) {
            Some(r) => r.into(),
            None => ((n1 as i64 + n2 as i64) as f64).into(),
        },
        (0, V::Integer(n1), V::Number(n2)) => (n1 as f64 + n2).into(),
        (0, V::Number(n1), V::Integer(n2)) => (n1 + n2 as f64).into(),
        (0, V::Number(n1), V::Number(n2)) => (n1 + n2).into(),
        (1, V::Integer(n1), V::Integer(n2)) => match n1.checked_sub(n2) {
            Some(r) => r.into(),
            None => ((n1 as i64 - n2 as i64) as f64).into(),
        },
        (1, V::Integer(n1), V::Number(n2)) => (n1 as f64 - n2).into(),
        (1, V::Number(n1), V::Integer(n2)) => (n1 - n2 as f64).into(),
        (1, V::Number(n1), V::Number(n2)) => (n1 - n2).into(),
        (2, a @ (V::Integer(_) | V::Number(_)), b @ (V::Integer(_) | V::Number(_))) => match m128_mul(a, b) {
            Some(v) => v,
            None => return 0,
        },
        _ => return 0,
    };
    ac.set(r);
    1
}

#[derive(Clone, Copy)]
struct Entry {
    key: usize,
    ip: u32,
    hits: u32,
    /// 0 counting, 1 compiled, 2 rejected.
    state: u8,
    sp: u32,
    /// Word offset of the region in the arena (compiled) .
    at: u32,
    len: u32,
    op: [u8; 16],
}

/// Mission 155.2: places a loop can have in the table (h0 ^ 0..WAYS; the table is much larger than that).
const WAYS: usize = 8;
#[derive(Debug, PartialEq)]
enum Place {
    Found(usize),
    Free(usize),
    Full,
}
/// Mission 155.2: where loop (key, ip) is, or which entry it may take. Before, a loop had two places and a newcomer
/// replaced any entry that was not compiled, REJECTED ones too: two hot loops that cannot be compiled and fell on the
/// same two places threw each other out and were analysed again and again (Crossover, Dolphin: 6,405 times, 2.8 s in 10,895
/// updates; which loops meet depends on addresses, so every build and game behaved differently). Compiled entries
/// (their code would stay unreachable in the arena, Mission 129) and rejected ones now keep their place.
#[inline(always)]
fn place(table: &[Entry], h0: usize, key: usize, ip: u32, op: &[u8; 16]) -> Place {
    let e = &table[h0];
    if e.key == key && e.ip == ip && e.op == *op {
        return Place::Found(h0);
    }
    place_other(table, h0, key, ip, op)
}
fn place_other(table: &[Entry], h0: usize, key: usize, ip: u32, op: &[u8; 16]) -> Place {
    let mut free = Place::Full;
    let mut best = u32::MAX;
    for h in (0..WAYS).map(|k| h0 ^ k) {
        let e = &table[h];
        if e.key == key && e.ip == ip {
            if e.op == *op {
                return Place::Found(h);
            }
            if e.state != 1 {
                // the same place in the code with another op now: this entry can never be found again
                (free, best) = (Place::Free(h), 0);
                continue;
            }
        }
        // empty first, then the counting entry that ran least
        let cost = match (e.key, e.state) {
            (0, _) => 1,
            (_, 0) => e.hits.saturating_add(2),
            _ => continue,
        };
        if cost < best {
            (free, best) = (Place::Free(h), cost);
        }
    }
    free
}
#[cfg(test)]
mod m1552_place_tests {
    use super::*;
    const E: Entry = Entry { key: 0, ip: 0, hits: 0, state: 0, sp: 0, at: 0, len: 0, op: [0; 16] };
    #[test]
    fn m156_short_loops_get_their_rule_and_lose_it() {
        let k = 0x7_1234_0010usize;
        for _ in 0..SHORT_CALLS[0] {
            assert!(!short_hot::<0>(k));
        }
        assert!(short_hot::<0>(k));
        short_ran::<0>(k, true);
        for _ in 0..SHORT_MISSES {
            assert!(short_hot::<0>(k));
            short_ran::<0>(k, false);
        }
        assert!(!short_hot::<0>(k)); // given up
        forget(k); // the code is freed: a new method at the address starts at zero
        assert!(!short_hot::<0>(k));
        // another method on the same place does not take it from a hot one
        let k2 = k + (SHORT_N << 4) + (SHORT_N << 13 << 4);
        if short_at(k2) == short_at(k) {
            for _ in 0..SHORT_CALLS[0] { short_hot::<0>(k); }
            assert!(!short_hot::<0>(k2) && short_hot::<0>(k));
        }
        forget(k);
    }
    #[test]
    fn m1552_rejected_loops_keep_their_place() {
        let mut t = vec![E; 16];
        let op = [7; 16];
        // eight rejected or compiled loops on the same first place: all stay, a ninth gets none
        for k in 1..=8usize {
            let Place::Free(h) = place(&t, 5, k * 64, 3, &op) else { panic!("no place for {k}") };
            assert!(h < 8);
            t[h] = Entry { key: k * 64, ip: 3, state: if k % 3 == 0 { 1 } else { 2 }, op, ..E };
        }
        for k in 1..=8usize {
            assert!(matches!(place(&t, 5, k * 64, 3, &op), Place::Found(h) if t[h].key == k * 64));
        }
        assert_eq!(place(&t, 5, 9 * 64, 3, &op), Place::Full);
        // a counting entry is given up, the one that ran least
        t[2].state = 0;
        t[2].hits = 9;
        t[6].state = 0;
        t[6].hits = 4;
        assert_eq!(place(&t, 5, 9 * 64, 3, &op), Place::Free(6));
        // an empty one before that; the same code place with another op before everything
        t[1] = E;
        assert_eq!(place(&t, 5, 9 * 64, 3, &op), Place::Free(1));
        let (h, key) = (0..8).map(|h| (h, t[h].key)).find(|&(h, _)| t[h].state == 2).unwrap();
        assert_eq!(place(&t, 5, key, 3, &[8; 16]), Place::Free(h));
        // the other half of the table is never touched
        assert!(t[8..].iter().all(|e| e.key == 0));
    }
}

struct State {
    table: Vec<Entry>,
    lay: Option<Option<Layout>>,
    #[cfg(target_os = "rvl-ios")]
    arena: *mut u32,
    #[cfg(not(target_os = "rvl-ios"))]
    arena: Vec<u32>,
    used: usize,
    cap: usize,
    /// Mission 129 (C7): words at the arena start holding the shared prologue/epilogue (regions start here), and the
    /// epilogue's index
    base: usize,
    epi: usize,
    /// LOOKUPS at the last flush.
    last_flush: u32,
}

struct Global(UnsafeCell<Option<State>>);
// SAFETY: AVM2 code runs on one thread (the player thread); the table is only touched from `m128_fast_run`.
unsafe impl Sync for Global {}
static G: Global = Global(UnsafeCell::new(None));

fn op_bytes(op: &Op<'_>) -> [u8; 16] {
    let mut b = [0u8; 16];
    let n = std::mem::size_of::<Op<'_>>().min(16);
    // SAFETY: reading the op's own bytes (Op is plain data; compared only for identity of the loop-head op).
    unsafe { std::ptr::copy_nonoverlapping(op as *const Op<'_> as *const u8, b.as_mut_ptr(), n) };
    b
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wiiflash_m128_codesync(p: *mut u8, len: u32);
}

/// Called by the fast run when a backward branch to `ip` was taken with stack pointer `sp`. Returns the new
/// (ip, sp) if a region ran. `tc` is the timeout counter (updated).
#[inline(never)]
pub fn backedge<'gc>(ops: &[Op<'gc>], ip: usize, from: usize, sp: usize, data: &[Cell<Value<'gc>>], tc: &mut u32, mc: &gc_arena::Mutation<'gc>, ctx: *mut OpCtx) -> Option<(usize, usize)> {
    chain(ops, ip, from, sp, data, tc, mc, ctx)
}

/// Mission 129 (C1): called at the start of a method (ip 0, stack pointer `sp` = its locals) while the JIT and method
/// regions are on: counts the entry and runs (compiling when hot) the region of the whole method.
#[inline(never)]
pub fn method_entry<'gc>(ops: &[Op<'gc>], sp: usize, data: &[Cell<Value<'gc>>], tc: &mut u32, mc: &gc_arena::Mutation<'gc>, ctx: *mut OpCtx) -> Option<(usize, usize)> {
    if ops.len() < 2 {
        return None;
    }
    enter(ops, 0, ops.len() - 1, sp, data, tc, mc, true, ctx)
}


/// Mission 156 (G1): the whole small method on its own frame (`data`; locals = the first `sp` cells).
#[inline(always)]
pub fn lean_on() -> bool {
    LEAN_ON.load(Relaxed) && loops()
}
#[inline(never)]
pub fn lean_entry<'gc>(ops: &[Op<'gc>], sp: usize, data: &[Cell<Value<'gc>>], tc: &mut u32, mc: &gc_arena::Mutation<'gc>, ctx: *mut OpCtx) -> Option<(usize, usize)> {
    enter(ops, 0, ops.len() - 1, sp, data, tc, mc, true, ctx)
}

/// Where the last region exit will continue after the interpreter ran the exit op: (method ops, ip + 1, loop bound).
struct Resume(Cell<(usize, usize, usize)>);
// SAFETY: single-threaded use (see `Global`).
unsafe impl Sync for Resume {}
static RESUME: Resume = Resume(Cell::new((0, usize::MAX, 0)));
/// Region entries made at resume points / regions run by chaining (statistics).
pub static RESUMES: AtomicU32 = AtomicU32::new(0);
pub static CHAINS: AtomicU32 = AtomicU32::new(0);
/// Resume entries + chaining on (m128-jit-on.txt "resume=0" turns them off: loop-head regions only).
pub static RESUME_ON: AtomicBool = AtomicBool::new(false); // TRIED - NO GAIN on PowerPC (w5 Dolphin): opt-in "resume=1"

/// Called at the start of every fast run while the JIT is on: if the interpreter just executed the op a region exited
/// at, and the next op (`ip`) begins a hot region of the same loop, run it.
#[inline(always)]
pub fn resume<'gc>(ops: &[Op<'gc>], ip: usize, sp: usize, data: &[Cell<Value<'gc>>], tc: &mut u32, mc: &gc_arena::Mutation<'gc>, ctx: *mut OpCtx) -> Option<(usize, usize)> {
    let (k, rip, hi) = RESUME.0.get();
    if rip != ip || k != ops.as_ptr() as usize {
        return None;
    }
    RESUME.0.set((0, usize::MAX, 0));
    resume_slow(ops, ip, hi, sp, data, tc, mc, ctx)
}
#[inline(never)]
fn resume_slow<'gc>(ops: &[Op<'gc>], ip: usize, hi: usize, sp: usize, data: &[Cell<Value<'gc>>], tc: &mut u32, mc: &gc_arena::Mutation<'gc>, ctx: *mut OpCtx) -> Option<(usize, usize)> {
    let r = chain(ops, ip, hi, sp, data, tc, mc, ctx);
    if r.is_some() {
        RESUMES.fetch_add(1, Relaxed);
    }
    r
}

/// Runs the region at `ip` (counting / compiling it when not compiled), then, while a region exits at the start of
/// another compiled region (a loop head), that one (at most 8 in a row); remembers the final exit as resume point.
fn chain<'gc>(ops: &[Op<'gc>], ip: usize, hi: usize, sp: usize, data: &[Cell<Value<'gc>>], tc: &mut u32, mc: &gc_arena::Mutation<'gc>, ctx: *mut OpCtx) -> Option<(usize, usize)> {
    let mut r = enter(ops, ip, hi, sp, data, tc, mc, true, ctx)?;
    if !RESUME_ON.load(Relaxed) || r.0 == GEN_EXIT {
        return Some(r);
    }
    for _ in 0..8 {
        if r.0 >= ops.len() || r.0 == ip {
            break;
        }
        match enter(ops, r.0, hi, r.1, data, tc, mc, false, ctx) {
            Some(n) if n.0 == GEN_EXIT => return Some(n),
            Some(n) => {
                CHAINS.fetch_add(1, Relaxed);
                r = n;
            }
            None => break,
        }
    }
    RESUME.0.set((ops.as_ptr() as usize, r.0 + 1, hi));
    Some(r)
}

/// Whole-cache flush (only with no region running): compiled entries count again.
fn flush_allowed(st: &State) -> bool {
    FLUSHES.load(Relaxed) < MAX_FLUSH || LOOKUPS.get().wrapping_sub(st.last_flush) >= FLUSH_GAP
}
fn flush(st: &mut State) {
    FLUSHES.fetch_add(1, Relaxed);
    st.last_flush = LOOKUPS.get();
    // Mission 129 (C8): keep the most-run regions (moved down to the arena start, at most half of it): the same ~200
    // regions were recompiled after every flush (PC census: 4,714 compiles of 182 keys on the Run 3 route)
    let keep = if M129_KEEP.load(Relaxed) { keep_hot(st) } else { st.base };
    let decay = M129_DECAY.load(Relaxed);
    for x in st.table.iter_mut() {
        if x.state == 1 && x.at as usize >= keep {
            x.state = 0;
            x.hits = 0;
        } else if x.state == 1 {
            x.hits /= 2;
        } else if decay && x.state == 0 {
            // Mission 129: counts age at every flush (halved), so a method recompiles only if it is hot again, not
            // because it reached the threshold over the whole game
            x.hits /= 2;
        }
    }
    st.used = keep;
    CODE_BYTES.store((st.used * 4) as u32, Relaxed);
}

/// Mission 129 (C8): the flush keeps compiled regions (m128-jit-on.txt "keep=0": every region is dropped).
pub static M129_KEEP: AtomicBool = AtomicBool::new(true);
/// Regions kept / bytes moved by flushes (statistics).
pub static KEPT: Stat = Stat(Cell::new(0));
pub static KEPT_BYTES: Stat = Stat(Cell::new(0));

/// Moves the most-run compiled regions (run at least once since the last flush; together at most half the arena)
/// down to the arena start, in arena order, and re-links their shared-stub branches. Kept entries get their new
/// place; the others are left at old places >= the returned end (the caller drops them). Only called with no region
/// running (nothing on the stack points into the arena).
fn keep_hot(st: &mut State) -> usize {
    let mut c: Vec<usize> = (0..st.table.len()).filter(|&i| st.table[i].state == 1 && st.table[i].hits > 0).collect();
    c.sort_by(|&a, &b| st.table[b].hits.cmp(&st.table[a].hits));
    let room = (st.cap - st.base) / 2;
    let mut sum = 0;
    let mut kept = Vec::new();
    for i in c {
        let n = (st.table[i].len as usize + 3) & !3;
        if sum + n <= room {
            sum += n;
            kept.push(i);
        }
    }
    kept.sort_by_key(|&i| st.table[i].at);
    let mut dst = st.base;
    for &i in &kept {
        let (at, len) = (st.table[i].at as usize, st.table[i].len as usize);
        debug_assert!(dst <= at);
        #[cfg(target_os = "rvl-ios")]
        // SAFETY: both ranges inside the arena (dst <= at, at + len <= used <= cap); ptr::copy handles the overlap.
        // Only the Wii relinks: its regions are linked for their arena place (the PC's for st.base, see `run`).
        unsafe {
            std::ptr::copy(st.arena.add(at), st.arena.add(dst), len);
            let code = std::slice::from_raw_parts_mut(st.arena.add(dst), len);
            relocate(code, at, dst, st.base);
        }
        #[cfg(not(target_os = "rvl-ios"))]
        st.arena.copy_within(at..at + len, dst);
        st.table[i].at = dst as u32;
        dst += (len + 3) & !3;
        KEPT.add(1);
        KEPT_BYTES.add(len as u32 * 4);
    }
    #[cfg(target_os = "rvl-ios")]
    if dst > st.base {
        // SAFETY: the moved range (inside the arena)
        unsafe { wiiflash_m128_codesync(st.arena.add(st.base) as *mut u8, (((dst - st.base) * 4 + 31) & !31) as u32) };
    }
    // anything kept that was not moved past `dst` keeps its new place; entries at old places >= dst are dropped
    // by the caller (`at >= keep`): a kept entry's new place is < dst, a dropped one's old place may also be < dst,
    // so mark dropped ones explicitly
    let keepset: std::collections::HashSet<usize> = kept.into_iter().collect();
    for (i, x) in st.table.iter_mut().enumerate() {
        if x.state == 1 && !keepset.contains(&i) {
            x.at = u32::MAX; // dropped below
        }
    }
    dst
}

/// Mission 129 (C8): a region moved from word `from` to word `to`: its branches to the shared stub (I-form branches
/// whose target lies before `base`; a region's own branches never leave it) are re-aimed. Regions contain only
/// instructions, so every primary opcode 18 word is a branch.
fn relocate(code: &mut [u32], from: usize, to: usize, base: usize) {
    for (i, w) in code.iter_mut().enumerate() {
        if *w >> 26 != 18 || *w & 2 != 0 {
            continue;
        }
        let rel = ((*w & 0x03ff_fffc) << 6) as i32 >> 6;
        let t = (from + i) as i64 + (rel / 4) as i64;
        if t < 0 || t as usize >= base {
            continue;
        }
        let nrel = ((t - (to + i) as i64) * 4) as i32;
        *w = (*w & !0x03ff_fffc) | (nrel as u32 & 0x03ff_fffc);
    }
}

/// `create` false: only an already compiled region runs (no table entry is made or counted).
#[allow(clippy::too_many_arguments)]
fn enter<'gc>(ops: &[Op<'gc>], ip: usize, from: usize, sp: usize, data: &[Cell<Value<'gc>>], tc: &mut u32, mc: &gc_arena::Mutation<'gc>, create: bool, ctx: *mut OpCtx) -> Option<(usize, usize)> {
    // SAFETY: single-threaded use (see `Global`).
    let st = unsafe { &mut *G.0.get() };
    let st = st.get_or_insert_with(|| State {
        table: vec![Entry { key: 0, ip: 0, hits: 0, state: 0, sp: 0, at: 0, len: 0, op: [0; 16] }; if on() { TABLE } else { TABLE_LOOPS }],
        lay: None,
        #[cfg(target_os = "rvl-ios")]
        arena: std::ptr::null_mut(),
        #[cfg(not(target_os = "rvl-ios"))]
        arena: Vec::new(),
        used: 0,
        cap: 0,
        base: 0,
        epi: 0,
        last_flush: 0,
    });
    LOOKUPS.add(1);
    if PENDING_FLUSH.get() > 0 && ACTIVE.get() == 0 && flush_allowed(st) {
        // no region is running: the deferred flush is safe now
        PENDING_FLUSH.0.set(0);
        DEFERRED_FLUSHES.add(1);
        flush(st);
    }
    let key = ops.as_ptr() as usize;
    let h0 = ((key >> 4) ^ (key >> 12) ^ ip.wrapping_mul(0x9E37)) & (st.table.len() - 1);
    let ob = op_bytes(&ops[ip]);
    let h = match place(&st.table, h0, key, ip as u32, &ob) {
        Place::Found(h) => h,
        _ if !create => return None,
        Place::Free(v) => {
            st.table[v] = Entry { key, ip: ip as u32, hits: 0, state: 0, sp: sp as u32, at: 0, len: 0, op: ob };
            v
        }
        Place::Full => {
            SET_FULL.add(1);
            return None;
        }
    };
    let e = &mut st.table[h];
    match e.state {
        2 => return None,
        // Mission 129 (C8): a compiled entry counts its runs (which regions a flush keeps)
        1 => e.hits = e.hits.saturating_add(1),
        _ if !create => return None,
        _ => {
            e.hits += 1;
            if e.hits < hot() {
                return None;
            }
            if PENDING_FLUSH.get() > 0 {
                // the cache is full and a flush waits for the outermost region to end
                e.hits = 0;
                return None;
            }
            // Mission 155.1 (D1): the code and its tables grow by doubling and cannot report a refusal: with no room for
            // them this loop stays interpreted for now (it is an optional speed-up) and is counted again.
            if Vec::<u8>::new().try_reserve_exact(COMPILE_ROOM).is_err() {
                e.hits = 0;
                return None;
            }
            // Mission 155.1 (D1): only the cells below `sp` are live. The ones above keep values of earlier activations
            // (M129 clears the locals only) whose objects may be collected: the layout checks followed them.
            let live = &data[..sp.min(data.len())];
            let lay = *st.lay.get_or_insert_with(probe);
            let e = &mut st.table[h];
            let Some(lay) = lay.filter(|l| verify(l, live)) else {
                LAYOUT_FAIL.fetch_add(1, Relaxed);
                e.state = 2;
                return None;
            };
            let t0 = std::time::Instant::now();
            #[cfg(target_os = "rvl-ios")]
            let helpers = Helpers {
                get_slot: m128_jit_get_slot as usize as u32,
                get_index: m128_jit_get_index as usize as u32,
                set_slot: m128_jit_set_slot as usize as u32,
                null_false: m128_jit_null_false as usize as u32,
                binop: m128_jit_binop as usize as u32,
                op: m129_jit_op as usize as u32,
                fast: m129_jit_fast as usize as u32,
                cmp: m129_jit_cmp as usize as u32,
            };
            #[cfg(not(target_os = "rvl-ios"))]
            let helpers = Helpers::pc();
            let obj = obj_layout(&lay, live);
            // Mission 131 (G1): vector facts for this compile (only with object facts)
            let vl = obj.as_ref().and_then(|ol| vec_layout(ol, live));
            VEC_NOW.0.set(match vl { Some(v) => (1, v), None => (0, VEC_NOW.0.get().1) });
            let count = cfg!(not(target_os = "rvl-ios"));
            let r = compile_with(ops, ip, from, sp as u32, data.len(), &lay, &helpers, count, obj, M129_SHARED.load(Relaxed));
            COMPILE_US.fetch_add(t0.elapsed().as_micros() as u32, Relaxed);
            let r = match r {
                Ok(r) => r,
                Err(why) => {
                    #[cfg(not(target_os = "rvl-ios"))]
                    if pcstats::ON.load(Relaxed) && why != "region too small" {
                        pcstats::add(&pcstats::REJ, format!("{why}: {}", pcstats::name(&ops[ip])));
                    }
                    REJECTED.fetch_add(1, Relaxed);
                    LAST_REJECT.store(why.len() as u32, Relaxed);
                    e.state = 2;
                    return None;
                }
            };
            // Arena.
            if st.cap == 0 {
                let cap = (budget() as usize / 4).max(1024);
                #[cfg(target_os = "rvl-ios")]
                {
                    let lay = std::alloc::Layout::from_size_align(cap * 4, 32).unwrap();
                    // SAFETY: non-zero size; freed never (the code cache lives as long as the game).
                    let p = unsafe { std::alloc::alloc(lay) } as *mut u32;
                    if p.is_null() {
                        st.table[h].state = 2;
                        FULL.fetch_add(1, Relaxed);
                        return None;
                    }
                    st.arena = p;
                }
                #[cfg(not(target_os = "rvl-ios"))]
                {
                    st.arena = vec![0; cap];
                }
                st.cap = cap;
                // Mission 129 (C7): the shared prologue/epilogue at the arena start (kept across flushes)
                let (stub, epi, up) = shared_stub(count, helpers.op, helpers.get_slot, obj.map(|o| (&lay, o)));
                PK_STUB_AT.store(up as u32, Relaxed);
                #[cfg(target_os = "rvl-ios")]
                // SAFETY: inside the new arena (cap >= 1024 words); then made executable.
                unsafe {
                    std::ptr::copy_nonoverlapping(stub.as_ptr(), st.arena, stub.len());
                    wiiflash_m128_codesync(st.arena as *mut u8, ((stub.len() * 4 + 31) & !31) as u32);
                }
                #[cfg(not(target_os = "rvl-ios"))]
                st.arena[..stub.len()].copy_from_slice(&stub);
                st.base = (stub.len() + 3) & !3;
                st.epi = epi;
                st.used = st.base;
            }
            // Mission 129 (C7): 16-byte aligned regions (32 before: with the shared stub most regions are small)
            let mut at = (st.used + 3) & !3;
            if at + r.code.len() > st.cap {
                FULL.fetch_add(1, Relaxed);
                let r_len = r.code.len();
                // Flush the whole cache (no region is running: we are in the interpreter) and start again at 0, at
                // most MAX_FLUSH times; compiled entries become "counting" again. A region larger than the arena
                // stays rejected.
                if st.base + r_len > st.cap {
                    st.table[h].state = 2;
                    return None;
                }
                // Mission 129: a region is running further up (this compile came from user code that a generic op
                // call ran: its code must stay where it is), or the flush rate limit applies: flush later (at a
                // region entry with no region running); count again
                if ACTIVE.get() > 0 || !flush_allowed(st) {
                    if ACTIVE.get() > 0 {
                        BUSY_REFUSED.add(1);
                    }
                    PENDING_FLUSH.0.set(1);
                    st.table[h].state = 0;
                    st.table[h].hits = 0;
                    return None;
                }
                flush(st);
                at = (st.used + 3) & !3;
                if at + r_len > st.cap {
                    // the kept regions leave no room for this one: drop them too
                    for x in st.table.iter_mut() {
                        if x.state == 1 {
                            x.state = 0;
                            x.hits = 0;
                        }
                    }
                    st.used = st.base;
                    at = st.base;
                }
            }
            let mut r = r;
            // The PC runs a region copied behind the stub (see `run`): linked for that place; the Wii in place.
            let place = if cfg!(target_os = "rvl-ios") { at } else { st.base };
            if !link(&mut r.code, place, &r.shared, st.epi, &r.pk, PK_STUB_AT.load(Relaxed) as usize) {
                st.table[h].state = 2;
                REJECTED.fetch_add(1, Relaxed);
                return None;
            }
            #[cfg(target_os = "rvl-ios")]
            // SAFETY: inside the arena (checked above); then make it executable.
            unsafe {
                std::ptr::copy_nonoverlapping(r.code.as_ptr(), st.arena.add(at), r.code.len());
                let len = ((r.code.len() * 4 + 31) & !31) as u32;
                wiiflash_m128_codesync(st.arena.add(at) as *mut u8, len);
            }
            #[cfg(not(target_os = "rvl-ios"))]
            st.arena[at..at + r.code.len()].copy_from_slice(&r.code);
            st.used = at + r.code.len();
            CODE_BYTES.store((st.used * 4) as u32, Relaxed);
            COMPILED.fetch_add(1, Relaxed);
            #[cfg(not(target_os = "rvl-ios"))]
            if pcstats::ON.load(Relaxed) {
                pcstats::compiled(key, ip, &r.code);
            }
            if ip == 0 && from + 1 == ops.len() {
                METHOD_REGIONS.add(1);
            }
            let e = &mut st.table[h];
            e.state = 1;
            e.at = at as u32;
            e.len = r.code.len() as u32;
            e.hits = 0; // compiled: runs since the last flush (C8)
        }
    }
    let e = st.table[h];
    if e.sp != sp as u32 {
        return None;
    }
    CALLS.fetch_add(1, Relaxed);
    // Mission 129: regions nest (a generic op call can run user code that enters another region): save and restore
    // the per-run globals; no reference to the state is held while the region runs
    let saved_mc = MC.0.get();
    let saved_ctx = CTX.0.get();
    MC.0.set(mc as *const gc_arena::Mutation<'gc> as *const ());
    if !ctx.is_null() {
        // SAFETY: the caller's OpCtx (live for this call)
        unsafe { (*ctx).tc = tc as *mut u32 };
    }
    CTX.0.set(ctx);
    ACTIVE.add(1);
    #[cfg(target_os = "rvl-ios")]
    let code = st.arena.wrapping_add(e.at as usize);
    #[cfg(not(target_os = "rvl-ios"))]
    let (code, entry) = {
        // the stub, then the region (linked for st.base)
        let mut v = st.arena[..st.base].to_vec();
        v.extend_from_slice(&st.arena[e.at as usize..(e.at + e.len) as usize]);
        (v, st.base)
    };
    #[cfg(target_os = "rvl-ios")]
    let entry = 0;
    let r = run(code, entry, data, tc);
    ACTIVE.0.set(ACTIVE.get() - 1);
    CTX.0.set(saved_ctx);
    MC.0.set(saved_mc);
    #[cfg(not(target_os = "rvl-ios"))]
    if pcstats::ON.load(Relaxed) {
        if let Some((nip, _)) = r {
            pcstats::add(&pcstats::EXITS, ops.get(nip).map(pcstats::name).unwrap_or_else(|| "end".into()));
        }
    }
    r
}

#[cfg(target_os = "rvl-ios")]
fn run(code: *mut u32, _entry: usize, data: &[Cell<Value<'_>>], tc: &mut u32) -> Option<(usize, usize)> {
    type F = unsafe extern "C" fn(*mut u8, *mut u32, u32, *mut u32) -> u64;
    let mut ops_acc = 0u32;
    // SAFETY: the region was generated for this method's ops, entry ip and stack pointer (checked by the caller), and
    // made executable with wiiflash_m128_codesync; it only touches the frame cells below data.len().
    let r = unsafe {
        let f: F = std::mem::transmute(code);
        f(data.as_ptr() as *mut u8, tc as *mut u32, *tc, &mut ops_acc)
    };
    Some(((r >> 32) as u32 as usize, (r as u32) as usize))
}

#[cfg(not(target_os = "rvl-ios"))]
fn run(code: Vec<u32>, entry: usize, data: &[Cell<Value<'_>>], tc: &mut u32) -> Option<(usize, usize)> {
    const D: u32 = 0x1000_0000;
    const C: u32 = 0x2000_0000;
    const A: u32 = 0x2000_0010;
    const S: u32 = 0x3000_0000;
    let host = data.as_ptr() as *mut u8;
    let len = (data.len() * 16) as u32;
    let mut ctr_cell = *tc;
    let ctr_ptr: *mut u32 = &mut ctr_cell;
    let mut h = |r: &mut [u32; 32], i: usize| {
        if i == 5 || i == 6 {
            // Mission 129: the generic op; the generated code keeps the timeout counter in the C window (ctr_cell)
            let c = CTX.0.get();
            if !c.is_null() {
                // SAFETY: the running region's OpCtx (see `enter`)
                unsafe { (*c).tc = ctr_ptr };
            }
            if i == 5 {
                r[3] = m129_jit_op(r[3], r[4], r[5]);
                return;
            }
            let off = r[3].wrapping_sub(D);
            // kinds 1, 2, 5, 7 read two cells (NegateI = kind 7 x 3 one; a call: the receiver at least)
            let need = if matches!(r[4] & 15, 0 | 3 | 4 | FAST_CALL) || r[4] == (FAST_BITS | 3 << 4) { 16 } else { 32 };
            assert!(off + need <= len, "fast helper cell outside the frame");
            // SAFETY: inside the frame (checked).
            r[3] = m129_jit_fast(unsafe { host.add(off as usize) }, r[4], r[5], r[6], r[7]);
            return;
        }
        let off = r[3].wrapping_sub(D);
        let need = if i == 0 || i == 3 { 16 } else { 32 }; // binop (4) and cmp (7) read two cells
        assert!(off + need <= len, "helper {i} cell outside the frame");
        // SAFETY: inside the frame (checked).
        let p = unsafe { host.add(off as usize) };
        r[3] = match i {
            0 => m128_jit_get_slot(p, r[4]),
            1 => m128_jit_get_index(p, r[4]),
            2 => m128_jit_set_slot(p, r[4]),
            3 => m128_jit_null_false(p, r[4]),
            4 => m128_jit_binop(p, r[4]),
            7 => m129_jit_cmp(p, r[4]),
            _ => panic!("unknown helper {i}"),
        };
    };
    let mut acc = 0u32;
    let mut stack = [0u8; 256];
    let code = &code[..];
    let mut cpu = P::Cpu::new(&mut h);
    cpu.windows.push(P::Window { base: D, host, len });
    cpu.windows.push(P::Window { base: C, host: ctr_ptr as *mut u8, len: 4 });
    cpu.windows.push(P::Window { base: A, host: &mut acc as *mut u32 as *mut u8, len: 4 });
    cpu.windows.push(P::Window { base: S, host: stack.as_mut_ptr(), len: 256 });
    cpu.r[1] = S + 240;
    cpu.r[3] = D;
    cpu.r[4] = C;
    cpu.r[5] = *tc;
    cpu.r[6] = A;
    if let Err(err) = cpu.run(code, entry, 1 << 32) {
        panic!("M128 JIT: generated code failed in the PowerPC interpreter: {err}");
    }
    let (ip, sp) = (cpu.r[3] as usize, cpu.r[4] as usize);
    drop(cpu);
    // SAFETY: ctr_ptr = &mut ctr_cell (the interpreter no longer runs)
    *tc = unsafe { *ctr_ptr };
    OPS_IN_JIT.fetch_add(acc, Relaxed);
    Some((ip, sp))
}

/// E1 self-test: generate, run, rewrite and re-run code (instruction-cache maintenance) against a Rust reference.
/// Returns a one-line result. On the Wii the code runs natively; on the PC in the interpreter.
pub fn selftest() -> String {
    // f(n, k) = sum_{i<n} (i + k), with the constant k patched in place between runs.
    fn gen_code(k: i32) -> Vec<u32> {
        vec![
            P::li(5, 0),        // i
            P::li(6, 0),        // sum
            // loop (2):
            P::cmpw(0, 5, 3),
            P::bc(P::BO_F, P::LT, 4 * 5), // -> 7
            P::addi(7, 5, k as i16 as i32),
            P::add(6, 6, 7),
            P::addi(5, 5, 1),
            // 7: (after patch the loop branch goes back from here) -- layout: b back is at 7, exit at 8
            P::b(-4 * 5), // -> 2
            P::mr(3, 6),
            P::BLR,
        ]
    }
    let mut ok = 0u32;
    let mut bad = 0u32;
    let reference = |n: i32, k: i32| (0..n).map(|i| i + k).sum::<i32>();
    #[allow(unused_mut)]
    let mut runf = |code: &[u32], n: i32| -> Result<i32, String> {
        #[cfg(target_os = "rvl-ios")]
        {
            // SAFETY: 32-byte aligned private buffer, made executable before the call.
            unsafe {
                let lay = std::alloc::Layout::from_size_align(256, 32).unwrap();
                static mut BUF: *mut u32 = std::ptr::null_mut();
                if BUF.is_null() {
                    BUF = std::alloc::alloc(lay) as *mut u32;
                    if BUF.is_null() {
                        return Err("no memory".into());
                    }
                }
                std::ptr::copy_nonoverlapping(code.as_ptr(), BUF, code.len());
                wiiflash_m128_codesync(BUF as *mut u8, 256);
                let f: unsafe extern "C" fn(i32) -> i32 = std::mem::transmute(BUF);
                Ok(f(n))
            }
        }
        #[cfg(not(target_os = "rvl-ios"))]
        {
            let mut h = |_: &mut [u32; 32], _: usize| {};
            let mut cpu = P::Cpu::new(&mut h);
            cpu.r[3] = n as u32;
            cpu.run(code, 0, 1 << 20)?;
            Ok(cpu.r[3] as i32)
        }
    };
    // The exit branch at word 3 must reach word 8 (after the back branch).
    for round in 0..200 {
        let k = (round % 7) as i32 - 3;
        let mut code = gen_code(k);
        if !P::patch_branch(&mut code, 3, 8) {
            return "selftest: patch failed".into();
        }
        let n = 10 + (round % 13) as i32;
        match runf(&code, n) {
            Ok(v) if v == reference(n, k) => ok += 1,
            _ => bad += 1,
        }
    }
    SELFTEST.store(if bad == 0 { 1 } else { 2 }, Relaxed);
    format!("selftest {} ({ok} ok, {bad} wrong of 200 runs with code rewritten in place)", if bad == 0 { "PASS" } else { "FAIL" })
}

pub fn line() -> String {
    format!(
        "jit {}: selftest {}, regions {} (rejected {}), code {} of {} bytes, calls {} (resumed {}, chained {}), ops in regions {}, compile {} ms, layout failures {}, cache full {}, flushes {} (kept {} regions, {} bytes moved); M129 calls {} methods {} fast {}: generic ops {} (left region {}), method regions {}, busy refusals {} (deferred flushes {}), set full {}, fast paths taken {} declined {}, inline slot reads {} (layout {})",
        if on() { "ON" } else if loops() { "loops only" } else { "off" },
        ["not run", "PASS", "FAIL"][SELFTEST.load(Relaxed).min(2) as usize],
        COMPILED.load(Relaxed),
        REJECTED.load(Relaxed),
        CODE_BYTES.load(Relaxed),
        budget(),
        CALLS.load(Relaxed),
        RESUMES.load(Relaxed),
        CHAINS.load(Relaxed),
        if cfg!(target_os = "rvl-ios") { "n/a (PC count)".to_string() } else { OPS_IN_JIT.load(Relaxed).to_string() },
        COMPILE_US.load(Relaxed) / 1000,
        LAYOUT_FAIL.load(Relaxed),
        FULL.load(Relaxed),
        FLUSHES.load(Relaxed),
        KEPT.get(),
        KEPT_BYTES.get(),
        if M129_CALLS.load(Relaxed) { "on" } else { "off" },
        if M129_METHODS.load(Relaxed) { "on" } else { "off" },
        if M129_FAST.load(Relaxed) { "on" } else { "off" },
        GEN_CALLS.get(),
        GEN_EXITS.get(),
        METHOD_REGIONS.get(),
        BUSY_REFUSED.get(),
        DEFERRED_FLUSHES.get(),
        SET_FULL.get(),
        FAST_DONE.get(),
        FAST_DECLINED.get(),
        INLINE_SLOTS.load(Relaxed),
        match OBJ.0.get().0 { _ if !cfg!(target_os = "rvl-ios") => "off (PC: helper)", 0 => "not probed", 1 => "ok", _ => if OBJ_FAIL.load(Relaxed) > 0 { "FAILED" } else { "off" } },
    )
}

/// Mission 128: unit checks (pub so the experiment crate's tests can run them: ruffle_core's own test build does
/// not compile because of unrelated AVM1 test code). Each panics on failure.
#[allow(dead_code)]
pub mod checks {
    use super::*;

    pub fn m128_jit_layout_and_selftest() {
        let l = probe().expect("layout probe");
        assert_eq!(l.size, 16);
        assert!(selftest().contains("PASS"));
    }

    /// Runs a compiled region in the interpreter on `frame`; returns (ip, sp, counter).
    fn exec(ops: &[Op<'static>], entry: usize, sp0: u32, frame: &[Cell<Value<'static>>], tc: u32) -> (usize, usize, u32) {
        // Mission 129 (C7): the same region with the shared prologue/epilogue, linked behind the stub at an
        // arbitrary arena place, on a copy of the frame: same exit, counter and frame bytes
        let copy: Vec<Cell<Value<'static>>> = frame.iter().map(|c| Cell::new(c.get())).collect();
        let shared = exec_mode(ops, entry, sp0, &copy, tc, true);
        let out = exec_mode(ops, entry, sp0, frame, tc, false);
        assert_eq!(shared, out, "shared-stub region differs");
        for (a, b) in copy.iter().zip(frame) {
            assert_eq!(bytes(a.get()), bytes(b.get()), "shared-stub region wrote a different frame");
        }
        out
    }
    fn exec_mode(ops: &[Op<'static>], entry: usize, sp0: u32, frame: &[Cell<Value<'static>>], tc: u32, shared: bool) -> (usize, usize, u32) {
        let lay = probe().unwrap();
        set_m128_only(true);
        let r = compile_with(ops, entry, ops.len(), sp0, frame.len(), &lay, &Helpers::pc(), true, None, shared);
        set_m128_only(false);
        let mut r = r.unwrap();
        let mut code = r.code.clone();
        let mut at = 0;
        if shared {
            let (stub, epi, _) = shared_stub(true, Helpers::pc().op, Helpers::pc().get_slot, None);
            at = stub.len() + 5; // an unaligned place: the link arithmetic, not the alignment, is tested
            assert!(link(&mut r.code, at, &r.shared, epi, &r.pk, 0));
            // C8: moved further up by a flush that keeps it (relocate re-aims the stub branches)
            let base = stub.len();
            relocate(&mut r.code, at, at + 9, base);
            at += 9;
            code = stub;
            code.resize(at, 0);
            code.extend_from_slice(&r.code);
        }
        let host = frame.as_ptr() as *mut u8;
        let mut h = |_: &mut [u32; 32], i: usize| panic!("no helper expected (helper {i})");
        let (mut ctr, mut acc, mut stack) = (tc, 0u32, [0u8; 256]);
        let mut cpu = P::Cpu::new(&mut h);
        cpu.windows.push(P::Window { base: 0x1000_0000, host, len: (frame.len() * 16) as u32 });
        cpu.windows.push(P::Window { base: 0x2000_0000, host: &mut ctr as *mut u32 as *mut u8, len: 4 });
        cpu.windows.push(P::Window { base: 0x2000_0010, host: &mut acc as *mut u32 as *mut u8, len: 4 });
        cpu.windows.push(P::Window { base: 0x3000_0000, host: stack.as_mut_ptr(), len: 256 });
        cpu.r[1] = 0x3000_0000 + 240;
        cpu.r[3] = 0x1000_0000;
        cpu.r[4] = 0x2000_0000;
        cpu.r[5] = tc;
        cpu.r[6] = 0x2000_0010;
        cpu.run(&code, at, 10_000_000).unwrap();
        let out = (cpu.r[3] as usize, cpu.r[4] as usize);
        drop(cpu);
        (out.0, out.1, ctr)
    }

    /// Mission 131 (F2): inline Add/Subtract/Multiply give exactly the m128_jit_binop result (same variant and payload bits) for
    /// Number and Integer pairs, overflow, NaN, -0 and infinities; mixed pairs and int*int still take the helper.
    #[cfg(not(target_os = "rvl-ios"))] // runs the region in the PC PowerPC interpreter (`run`)
    pub fn m131_jit_numinline() {
        let lay = probe().unwrap();
        let (n, i) = (Value::Number, Value::Integer);
        let cases: Vec<(Value<'static>, Value<'static>)> = vec![
            (n(1.5), n(2.25)), (n(f64::NAN), n(1.0)), (n(-0.0), n(0.0)), (n(-0.0), n(-0.0)), (n(f64::INFINITY), n(f64::INFINITY)),
            (n(1e308), n(1e308)), (n(0.1), n(0.2)), (n(-3.0), n(0.0)),
            (i(5), i(7)), (i(i32::MAX), i(1)), (i(i32::MIN), i(1)), (i(i32::MIN), i(-1)), (i(i32::MAX), i(-1)), (i(-1), i(i32::MIN)),
            (i(0), i(0)), (i(46341), i(46341)), (i(3), n(0.5)), (n(0.5), i(3)), (Value::Bool(true), i(1)), (Value::Null, n(1.0)),
        ];
        // same value: variant and exact payload bits (padding bytes are not part of a Value: the inline code rewrites
        // only the payload, as the M128 AddI/SubtractI/MultiplyI code does)
        let same = |x: Value<'static>, y: Value<'static>| match (x, y) {
            (Value::Integer(x), Value::Integer(y)) => x == y,
            (Value::Number(x), Value::Number(y)) => x.to_bits() == y.to_bits(),
            (Value::Bool(x), Value::Bool(y)) => x == y,
            (Value::Null, Value::Null) | (Value::Undefined, Value::Undefined) => true,
            _ => false,
        };
        let before = M131_NUMINLINE_SITES.load(Relaxed);
        for k in 0..3u32 {
            for &(a, b) in &cases {
                let op = match k { 0 => Op::Add { inputs_integral: false }, 1 => Op::Subtract { inputs_integral: false }, _ => Op::Multiply };
                let ops: Vec<Op<'static>> = vec![
                    Op::GetLocal { index: 0 },
                    Op::GetLocal { index: 1 },
                    op,
                    Op::SetLocal { index: 2 },
                    Op::ReturnVoid { return_type: None },
                ];
                let frame: Vec<Cell<Value<'static>>> = (0..5).map(|_| Cell::new(Value::Undefined)).collect();
                frame[0].set(a);
                frame[1].set(b);
                // expected: the helper on a copy of the two operands
                let want: Vec<Cell<Value<'static>>> = vec![Cell::new(a), Cell::new(b)];
                let done = m128_jit_binop(want.as_ptr() as *mut u8, k);
                let r = compile_with(&ops, 0, ops.len(), 3, frame.len(), &lay, &Helpers::pc(), true, None, false).unwrap();
                let mut tc = 0;
                let out = run(r.code.clone(), 0, &frame, &mut tc).unwrap();
                if done == 1 {
                    assert_eq!(out, (4, 3), "k {k} {a:?} {b:?}");
                    // same value (variant and exact payload bits); padding bytes are not part of a Value (the inline
                    // code rewrites only the payload, as the M128 AddI/SubtractI/MultiplyI code does)
                    assert!(same(frame[2].get(), want[0].get()), "k {k} {a:?} {b:?}: got {:?} want {:?}", frame[2].get(), want[0].get());
                } else {
                    // the helper declined: the region exits before the op with both operands on the stack
                    assert_eq!(out, (2, 5), "k {k} {a:?} {b:?}");
                    assert!(same(frame[3].get(), a) && same(frame[4].get(), b), "k {k} {a:?} {b:?}");
                }
            }
        }
        assert!(M131_NUMINLINE_SITES.load(Relaxed) > before, "no inline site compiled");
    }

    /// MultiplyI (mullw, wrapping like i32::wrapping_mul) in a loop: local1 = product of local0..1.
    pub fn m128_jit_multiply_loop() {
        let ops: Vec<Op<'static>> = vec![
            Op::GetLocal { index: 1 },   // 0 loop head
            Op::GetLocal { index: 0 },   // 1
            Op::MultiplyI,               // 2
            Op::SetLocal { index: 1 },   // 3
            Op::DecLocalI { index: 0 },  // 4
            Op::GetLocal { index: 0 },   // 5
            Op::IfTrue { offset: 0 },    // 6
            Op::ReturnVoid { return_type: None }, // 7 exit
        ];
        let frame: Vec<Cell<Value<'static>>> = (0..4).map(|_| Cell::new(Value::Undefined)).collect();
        frame[0].set(Value::Integer(5));
        frame[1].set(Value::Integer(1));
        let (ip, sp, _) = exec(&ops, 0, 2, &frame, 0);
        assert_eq!((ip, sp), (7, 2));
        assert!(matches!(frame[1].get(), Value::Integer(120)));
        frame[0].set(Value::Integer(20));
        frame[1].set(Value::Integer(1));
        exec(&ops, 0, 2, &frame, 0);
        let want = (1..=20i32).fold(1i32, |a, b| a.wrapping_mul(b));
        assert!(matches!(frame[1].get(), Value::Integer(v) if v == want));
        // a Number operand exits before the MultiplyI with the operands still on the stack
        frame[0].set(Value::Number(2.0));
        frame[1].set(Value::Integer(3));
        let (ip, sp, _) = exec(&ops, 0, 2, &frame, 0);
        assert_eq!((ip, sp), (2, 4));
    }

    pub fn m128_jit_integer_loop_matches_interpreter_semantics() {
        // locals: 0 = i, 1 = sum, 2 = n. Code (ip):
        // 0 GetLocal 0; 1 GetLocal 2; 2 M127CmpIf(<, jump_if=false -> 9) [3 = its IfFalse]; 4 GetLocal 1; 5 GetLocal 0;
        // 6 AddI; 7 SetLocal 1; 8 IncLocalI 0 ... then Jump 0 at 9? -> layout below.
        let ops: Vec<Op<'static>> = vec![
            Op::GetLocal { index: 0 },                                       // 0  loop head
            Op::GetLocal { index: 2 },                                       // 1
            Op::M127CmpIf { cmp: 2, jump_if: false, offset: 11 },           // 2  (fused LessThan + IfFalse)
            Op::IfFalse { offset: 11 },                                      // 3  (the fused sequence's own branch)
            Op::GetLocal { index: 1 },                                       // 4
            Op::GetLocal { index: 0 },                                       // 5
            Op::AddI,                                                        // 6
            Op::SetLocal { index: 1 },                                       // 7
            Op::IncLocalI { index: 0 },                                      // 8
            Op::Nop,                                                         // 9
            Op::Jump { offset: 0 },                                          // 10
            Op::ReturnVoid { return_type: None },                            // 11 (unsupported: exit)
        ];
        // M127CmpIf skips its compare op AND branch: here ip 2 continues at 4 (ip + 2). Fix the layout accordingly:
        // the fused op stands for (LessThan at 2, IfFalse at 3).
        let frame: Vec<Cell<Value<'static>>> = (0..6).map(|_| Cell::new(Value::Undefined)).collect();
        frame[0].set(Value::Integer(0));
        frame[1].set(Value::Integer(0));
        frame[2].set(Value::Integer(100));
        let (ip, sp, tc) = exec(&ops, 0, 3, &frame, 0);
        assert_eq!((ip, sp), (11, 3));
        assert!(matches!(frame[1].get(), Value::Integer(4950)));
        assert!(matches!(frame[0].get(), Value::Integer(100)));
        // 100 iterations x 2 branches (the compare-branch and the Jump) + the final compare-branch.
        assert_eq!(tc, 201);
        // Timeout boundary: the branch that would reach 10000 is left to the interpreter (exit before it).
        frame[0].set(Value::Integer(0));
        frame[1].set(Value::Integer(0));
        let (ip, sp, tc) = exec(&ops, 0, 3, &frame, 9990);
        assert_eq!(tc, 9999);
        assert!(ip == 2 || ip == 10, "exit at a branch, got {ip}");
        assert!(sp == 5 || sp == 3);
        // A non-integer operand exits before the op (nothing done).
        frame[0].set(Value::Number(0.5));
        frame[1].set(Value::Integer(0));
        let (ip, sp, _) = exec(&ops, 0, 3, &frame, 0);
        assert_eq!((ip, sp), (2, 5));
        assert!(matches!(frame[1].get(), Value::Integer(0)));
        // Integer overflow wraps (AddI semantics).
        frame[0].set(Value::Integer(0));
        frame[1].set(Value::Integer(i32::MAX));
        frame[2].set(Value::Integer(2));
        let _ = exec(&ops, 0, 3, &frame, 0);
        assert!(matches!(frame[1].get(), Value::Integer(v) if v == i32::MAX.wrapping_add(1)));
    }

    pub fn m128_jit_number_compare_and_truth() {
        // NaN compares false for every relation; -0 == 0; Bool/Null truth tests.
        for (a, b, cmp, want) in [
            (f64::NAN, 1.0, 2u8, false), (1.0, f64::NAN, 5, false), (f64::NAN, f64::NAN, 0, false),
            (-0.0, 0.0, 0, true), (-0.0, 0.0, 2, false), (1.5, 2.5, 3, true), (f64::INFINITY, 1.0, 4, true),
        ] {
            let ops: Vec<Op<'static>> = vec![
                Op::GetLocal { index: 0 },
                Op::GetLocal { index: 1 },
                Op::M127CmpIf { cmp, jump_if: true, offset: 6 },
                Op::Nop,
                Op::PushFalse,                    // 4: not taken
                Op::ReturnVoid { return_type: None },
                Op::PushTrue,                     // 6: taken
                Op::ReturnVoid { return_type: None },
            ];
            let frame: Vec<Cell<Value<'static>>> = (0..5).map(|_| Cell::new(Value::Undefined)).collect();
            frame[0].set(Value::Number(a));
            frame[1].set(Value::Number(b));
            let (ip, sp, _) = exec(&ops, 0, 2, &frame, 0);
            assert_eq!(sp, 3);
            assert_eq!(ip, if want { 7 } else { 5 }, "{a} {b} cmp {cmp}");
            assert!(matches!(frame[2].get(), Value::Bool(t) if t == want));
        }
        // Not / IfTrue on Bool, Integer, Null, Undefined.
        for (v, truth) in [(Value::Bool(true), true), (Value::Bool(false), false), (Value::Integer(0), false),
            (Value::Integer(-3), true), (Value::Null, false), (Value::Undefined, false)] {
            let ops: Vec<Op<'static>> = vec![
                Op::GetLocal { index: 0 },
                Op::Not,
                Op::SetLocal { index: 1 },
                Op::GetLocal { index: 0 },
                Op::IfTrue { offset: 6 },
                Op::ReturnVoid { return_type: None },
                Op::ReturnVoid { return_type: None },
            ];
            let frame: Vec<Cell<Value<'static>>> = (0..4).map(|_| Cell::new(Value::Undefined)).collect();
            frame[0].set(v);
            let (ip, _, _) = exec(&ops, 0, 2, &frame, 0);
            assert!(matches!(frame[1].get(), Value::Bool(b) if b == !truth));
            assert_eq!(ip, if truth { 6 } else { 5 });
        }
    }
}
