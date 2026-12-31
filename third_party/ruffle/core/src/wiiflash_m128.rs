//! WiiFlash Mission 128: AVM2 execution switches.
//!
//! F1/F3 stack cache (`STACKCACHE`, opt-in switch m128-stackcache-on.txt / WIIFLASH_M128_STACKCACHE_ON): `run_actions`
//! executes runs of simple ops (local/stack moves, constant pushes, slot reads of objects, integer arithmetic on
//! integers, branches) in `Activation::m128_fast_run` with the operand-stack pointer and the timeout counter held in
//! locals instead of re-reading them from memory around every op (Mission 127 Wii disassembly: the stack pointer was
//! loaded twice per push and the timeout counter through two pointer loads per branch). Every other op, and every
//! simple op whose operands it does not handle, runs in the original dispatch unchanged.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static STACKCACHE: AtomicBool = AtomicBool::new(false); // opt-in since 2026-12-05 (no gain on PowerPC)

#[inline(always)]
pub fn stackcache() -> bool {
    STACKCACHE.load(Relaxed)
}

/// Compares two numbers exactly as `Activation::m127_num_cmp` (and so the original Equals/LessThan/... ops) does for
/// them: Integer pairs as i32, mixed or Number pairs as the f64 values (IEEE; NaN -> false). `cmp`: 0 ==, 2 <, 3 <=,
/// 4 >, 5 >=; 1 (StrictEquals) and non-numbers -> None (the original op runs).
#[inline(always)]
pub fn num_cmp(cmp: u8, a: crate::avm2::Value<'_>, b: crate::avm2::Value<'_>) -> Option<bool> {
    use crate::avm2::Value;
    if cmp == 1 {
        return None;
    }
    let (a, b) = match (a, b) {
        (Value::Integer(a), Value::Integer(b)) => {
            return Some(match cmp {
                0 => a == b,
                2 => a < b,
                3 => a <= b,
                4 => a > b,
                _ => a >= b,
            })
        }
        (Value::Integer(a), Value::Number(b)) => (a as f64, b),
        (Value::Number(a), Value::Integer(b)) => (a, b as f64),
        (Value::Number(a), Value::Number(b)) => (a, b),
        _ => return None,
    };
    Some(match cmp {
        0 => a == b,
        2 => a < b,
        3 => a <= b,
        4 => a > b,
        _ => a >= b,
    })
}

/// G1 (switch nullobj, default on): `x == null` (M127NullIf) decides a non-XML Object as false without abstract_eq.
pub static NULLOBJ: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn nullobj() -> bool {
    NULLOBJ.load(Relaxed)
}
