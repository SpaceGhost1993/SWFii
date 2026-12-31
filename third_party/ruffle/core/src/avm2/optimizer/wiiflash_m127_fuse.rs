//! WiiFlash Mission 127 (B4): compare-and-branch fusion for the most frequent remaining op pairs of Run 3 gameplay
//! (M127 route profile, levels 1-4: 2.2 billion ops, ~489,000 per Flash update; compare + branch pairs ~6%, the
//! PushNull/Equals/branch null test 2%).
//!
//! Same rules as Mission 125 (wiiflash_m125_fuse.rs): runs after every other pass (offsets are final); each fused op
//! REPLACES the first op of its sequence, does the work of the whole sequence by calling the original ops' own code,
//! and continues after it; the other ops stay in place, so a jump into the middle of a sequence runs the original
//! ops. Decisions use a copy of the original ops. `ip` moves past an op only once that op has completed, so an error
//! is reported at the op that threw. This pass runs before M125's, and M125 never fuses a position this pass took.
//!
//! Fused (exact):
//! - Equals|StrictEquals|LessThan|LessEquals|GreaterThan|GreaterEquals, IfTrue o  -> M127CmpIf { jump_if: true }
//! - (same comparisons), IfFalse o                                                -> M127CmpIf { jump_if: false }
//! - PushNull, Equals, IfTrue|IfFalse o                                           -> M127NullIf
//! Switch m127-cmpfuse-off.txt (read before any method is verified).

use crate::avm2::op::Op;
use std::sync::atomic::Ordering::Relaxed;

fn cmp_kind(op: &Op<'_>) -> Option<u8> {
    match op {
        Op::Equals => Some(0),
        Op::StrictEquals => Some(1),
        Op::LessThan => Some(2),
        Op::LessEquals => Some(3),
        Op::GreaterThan => Some(4),
        Op::GreaterEquals => Some(5),
        _ => None,
    }
}

fn branch(op: Option<Op<'_>>) -> Option<(bool, usize)> {
    match op {
        Some(Op::IfTrue { offset }) => Some((true, offset)),
        Some(Op::IfFalse { offset }) => Some((false, offset)),
        _ => None,
    }
}

pub fn fuse(code: &mut [Op<'_>]) {
    if !crate::wiiflash_profile::M127_FUSE.load(Relaxed) {
        return;
    }
    // WiiFlash Mission 142 (E5): the copy made fallibly (fault injection: FATAL 44,192 B here); refused = this method
    // keeps its unfused ops (the same semantics as with the switch off), never the FATAL screen
    let mut orig: Vec<Op<'_>> = Vec::new();
    if orig.try_reserve_exact(code.len()).is_err() {
        crate::wiiflash_m142::FUSE_SKIPPED.fetch_add(1, Relaxed);
        return;
    }
    orig.extend_from_slice(code);
    for k in 0..orig.len() {
        let b = orig.get(k + 1).copied();
        let c = orig.get(k + 2).copied();
        let fused = match orig[k] {
            Op::PushNull if matches!(b, Some(Op::Equals)) => branch(c).map(|(j, o)| (Op::M127NullIf { jump_if: j, offset: o }, 6)),
            ref a => match (cmp_kind(a), branch(b)) {
                (Some(cmp), Some((j, o))) => Some((Op::M127CmpIf { cmp, jump_if: j, offset: o }, cmp as usize)),
                _ => None,
            },
        };
        if let Some((op, kind)) = fused {
            code[k] = op;
            crate::wiiflash_profile::M127_FUSED[kind].fetch_add(1, Relaxed);
        }
    }
}
