//! WiiFlash Mission 129: AVM2 execution switches (set by the player from SD:/wiiflash/m129-*.txt; see the player's
//! src/m129.rs and notes/M129_ARCHITECTURE.md).
//!
//! frameinit (default on, m129-frameinit-off.txt): a bytecode method's new stack frame clears only its LOCAL registers
//! to `undefined`, not its operand-stack part. Exact: the operand stack of a frame is only read below the stack pointer,
//! and every slot below the stack pointer was written by a push of this activation (the stack pointer only grows by
//! `push`, which writes the slot; `reset_stack` sets it to the end of the locals); the value stack is never traced by
//! the GC (collections run only with no frame live: `StackData::trace` asserts it), so a stale value above the stack
//! pointer is never read and never traced. Locals keep the AS3 rule (undefined until written).
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static FRAMEINIT: AtomicBool = AtomicBool::new(true);

#[inline(always)]
pub fn frameinit() -> bool {
    FRAMEINIT.load(Relaxed)
}

/// WiiFlash Mission 131 (F1a, "lean calls"; default on, m131-call-off.txt / WIIFLASH_M131_CALL_OFF): a call of a
/// bytecode method whose signature is resolved and whose code is verified (its per-method call plan, `Method::m131_plan`,
/// is made after its first ordinary call) with exactly as many arguments as declared parameters, not variadic and not
/// setting dxns, sets its frame up from the plan: no resolve/verify calls, no body lookup, arguments that already have
/// the parameter's exact type (int/Integer, Number/Number, Boolean/Bool, an object of exactly the declared class) are
/// not coerced (coerce_to_type would return them unchanged); anything else takes the ordinary coercion.
pub static M131_CALL: AtomicBool = AtomicBool::new(true);
/// Calls that used a plan / calls of plan-less or declined bytecode methods (statistics; player thread only).
pub static M131_CALL_STATS: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0) }; 2];

#[inline(always)]
pub fn m131_call() -> bool {
    M131_CALL.load(Relaxed)
}
/// Counts a call in `M131_CALL_STATS[i]` (plain load + store: the counters are written by the player thread only).
#[inline(always)]
pub fn m131_count(i: usize) {
    let c = &M131_CALL_STATS[i];
    c.store(c.load(Relaxed).wrapping_add(1), Relaxed);
}
/// Mission 131: bytes of one method's GC data (F1a adds the 4-byte plan; reported in the m130 line).
pub fn m131_method_size() -> usize {
    crate::avm2::wiiflash_m131_method_size()
}
