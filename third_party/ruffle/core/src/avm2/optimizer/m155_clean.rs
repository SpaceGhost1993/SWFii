//! WiiFlash Mission 155 (D3): removes code that cannot run and values nobody uses.
//!
//! Obfuscators (and compilers' `&&`/`||`) put many branches on constants into ActionScript 3 code: a local is set to
//! `true` once and tested in front of every operation, with junk behind the side that is never taken. The type-aware
//! pass (with `fold`) turns such branches into `Pop`/`PopJump` and blocks that cannot be reached into `Nop`; this pass
//! removes what is left of them: the pushes, `Not`s and stores that fed them and the jumps around removed code.
//!
//! Nothing here depends on types. Only operations that cannot throw, call ActionScript or be observed are removed.
use super::type_aware::recalculate_jump_targets;
use crate::avm2::op::Op;
use crate::avm2::verify::Exception;
use crate::wiiflash_m155 as m;
use std::cell::Cell;
use std::collections::HashSet;

type Ops<'a, 'gc> = &'a [Cell<Op<'gc>>];

/// Liveness is computed per op; bigger methods only lose stores to locals that are read nowhere.
const MAX_LIVENESS_OPS: usize = 6000;

pub fn clean<'gc>(ops: Ops<'_, 'gc>, exceptions: &[Exception<'gc>], targets: &mut HashSet<usize>) {
    let before = ops.iter().filter(|o| !o.get().is_nop()).count();
    for _ in 0..12 {
        let mut changed = thread_jumps(ops);
        changed |= remove_unreachable(ops, exceptions);
        recalculate_jump_targets(ops, exceptions, targets);
        changed |= empty_jumps(ops);
        recalculate_jump_targets(ops, exceptions, targets);
        changed |= pairs(ops, targets);
        changed |= short_circuits(ops, targets);
        changed |= dead_stores(ops, exceptions);
        if !changed {
            break;
        }
    }
    // the same rule as postprocess_peephole, which still saw the junk code: nobody reads the scope stack
    let reads_scopes = |o: Op<'_>| {
        matches!(
            o,
            Op::GetScopeObject { .. } | Op::SetGlobalSlot { .. } | Op::FindProperty { .. } | Op::FindPropStrict { .. }
                | Op::NewFunction { .. } | Op::NewClass { .. } | Op::PopScope
        )
    };
    if !ops.iter().any(|o| reads_scopes(o.get())) {
        for op in ops {
            if let Op::PushScope { input_not_null: true } = op.get() {
                op.set(Op::Pop);
            }
        }
        recalculate_jump_targets(ops, exceptions, targets);
        while pairs(ops, targets) {}
    }
    let after = ops.iter().filter(|o| !o.get().is_nop()).count();
    m::FOLD_OPS.add((before - after) as u32);
}

fn target<'gc>(op: Op<'gc>) -> Option<usize> {
    match op {
        Op::IfTrue { offset } | Op::IfFalse { offset } | Op::Jump { offset } | Op::PopJump { offset } => Some(offset),
        _ => None,
    }
}

/// The first op at or after `i` that does something.
fn skip_nops(ops: Ops<'_, '_>, mut i: usize) -> usize {
    while i < ops.len() && ops[i].get().is_nop() {
        i += 1;
    }
    i
}

/// A jump to a jump goes to the final target.
fn thread_jumps(ops: Ops<'_, '_>) -> bool {
    let mut changed = false;
    for op in ops {
        let Some(t) = target(op.get()) else { continue };
        let mut to = t;
        for _ in 0..8 {
            match ops.get(skip_nops(ops, to)).map(|o| o.get()) {
                Some(Op::Jump { offset }) if offset != to => to = offset,
                _ => break,
            }
        }
        if to != t {
            op.set(match op.get() {
                Op::IfTrue { .. } => Op::IfTrue { offset: to },
                Op::IfFalse { .. } => Op::IfFalse { offset: to },
                Op::PopJump { .. } => Op::PopJump { offset: to },
                _ => Op::Jump { offset: to },
            });
            changed = true;
        }
    }
    changed
}

fn ends_flow(op: Op<'_>) -> bool {
    matches!(
        op,
        Op::Jump { .. } | Op::PopJump { .. } | Op::ReturnVoid { .. } | Op::ReturnValue { .. } | Op::Throw | Op::LookupSwitch(_)
    )
}

fn successors<'gc>(op: Op<'gc>, i: usize, mut f: impl FnMut(usize)) {
    if let Some(t) = target(op) {
        f(t);
    }
    if let Op::LookupSwitch(s) = op {
        s.case_offsets.iter().chain(std::slice::from_ref(&s.default_offset)).for_each(|t| f(t.get()));
    }
    if !ends_flow(op) {
        f(i + 1);
    }
}

fn remove_unreachable<'gc>(ops: Ops<'_, 'gc>, exceptions: &[Exception<'gc>]) -> bool {
    let mut seen = vec![false; ops.len()];
    let mut work = vec![0];
    while let Some(start) = work.pop() {
        let mut i = start;
        while i < ops.len() && !seen[i] {
            seen[i] = true;
            let op = ops[i].get();
            successors(op, i, |t| {
                if t != i + 1 {
                    work.push(t);
                }
            });
            if op.can_throw_error() && !op.is_nop() {
                for e in exceptions {
                    if i >= e.from_offset && i < e.to_offset && !seen[e.target_offset] {
                        work.push(e.target_offset);
                    }
                }
            }
            if ends_flow(op) && target(op) != Some(i + 1) && !matches!(op, Op::LookupSwitch(_)) {
                break;
            }
            if let Op::LookupSwitch(s) = op
                && !s.case_offsets.iter().chain(std::slice::from_ref(&s.default_offset)).any(|t| t.get() == i + 1)
            {
                break;
            }
            i += 1;
        }
    }
    let mut changed = false;
    for (op, seen) in ops.iter().zip(&seen) {
        if !seen && !op.get().is_nop() {
            op.set(Op::Nop);
            changed = true;
        }
    }
    changed
}

/// Branches over nothing.
fn empty_jumps(ops: Ops<'_, '_>) -> bool {
    let mut changed = false;
    for (i, op) in ops.iter().enumerate() {
        let o = op.get();
        let Some(t) = target(o) else { continue };
        if t > i && skip_nops(ops, i + 1) >= t {
            op.set(if matches!(o, Op::Jump { .. }) { Op::Nop } else { Op::Pop });
            changed = true;
        }
    }
    changed
}

/// Rewrites of two ops that always run one after the other.
fn pairs(ops: Ops<'_, '_>, targets: &HashSet<usize>) -> bool {
    let mut any = false;
    let mut i = 0;
    while i < ops.len() {
        let a = ops[i].get();
        if a.is_nop() {
            i += 1;
            continue;
        }
        // the next op that does something, unless code from elsewhere joins in between
        let mut j = i + 1;
        while j < ops.len() && ops[j].get().is_nop() && !targets.contains(&j) {
            j += 1;
        }
        if j >= ops.len() || targets.contains(&j) {
            i += 1;
            continue;
        }
        let b = ops[j].get();
        let known = match a {
            Op::PushTrue => Some(true),
            Op::PushFalse | Op::PushNull => Some(false),
            _ => None,
        };
        let new = match (a, b) {
            (p, Op::Pop) if p.is_pure_push() => Some((Op::Nop, Op::Nop)),
            (p, Op::PopJump { offset }) if p.is_pure_push() => Some((Op::Nop, Op::Jump { offset })),
            (Op::Not | Op::CoerceB | Op::TypeOf, Op::Pop | Op::PopJump { .. }) => Some((Op::Nop, b)),
            (_, Op::IfTrue { offset }) if known.is_some() => {
                Some((Op::Nop, if known == Some(true) { Op::Jump { offset } } else { Op::Nop }))
            }
            (_, Op::IfFalse { offset }) if known.is_some() => {
                Some((Op::Nop, if known == Some(false) { Op::Jump { offset } } else { Op::Nop }))
            }
            (_, Op::Not) if known.is_some() => {
                Some((Op::Nop, if known == Some(true) { Op::PushFalse } else { Op::PushTrue }))
            }
            (Op::Not, Op::IfTrue { offset }) => Some((Op::Nop, Op::IfFalse { offset })),
            (Op::Not, Op::IfFalse { offset }) => Some((Op::Nop, Op::IfTrue { offset })),
            (Op::CoerceB, Op::IfTrue { .. } | Op::IfFalse { .. } | Op::Not) => Some((Op::Nop, b)),
            (Op::Dup, Op::SetLocal { index }) => Some((Op::Nop, Op::StoreLocal { index })),
            (Op::StoreLocal { index }, Op::Pop) => Some((Op::Nop, Op::SetLocal { index })),
            (Op::SetLocal { index }, Op::GetLocal { index: k }) if index == k => Some((Op::Nop, Op::StoreLocal { index })),
            _ => None,
        };
        match new {
            Some((x, y)) => {
                ops[i].set(x);
                ops[j].set(y);
                any = true;
                // what is in front may pair up now
                while i > 0 && ops[i].get().is_nop() && !targets.contains(&i) {
                    i -= 1;
                }
            }
            None => i += 1,
        }
    }
    any
}

/// (values popped, values pushed) of an op, None = not listed here.
fn effect(op: Op<'_>) -> Option<(usize, usize)> {
    Some(match op {
        Op::Nop | Op::CoerceA | Op::Debug { .. } | Op::DebugFile { .. } | Op::DebugLine { .. } => (0, 0),
        Op::Kill { .. } | Op::IncLocal { .. } | Op::IncLocalI { .. } | Op::DecLocal { .. } | Op::DecLocalI { .. } => (0, 0),
        Op::PushTrue | Op::PushFalse | Op::PushNull | Op::PushUndefined | Op::PushInt { .. } | Op::PushUint { .. } => (0, 1),
        Op::PushDouble { .. } | Op::PushString { .. } | Op::GetLocal { .. } | Op::HasNext2 { .. } => (0, 1),
        Op::GetScopeObject { .. } | Op::GetOuterScope { .. } | Op::GetScriptGlobals { .. } => (0, 1),
        Op::Dup => (1, 2),
        Op::Pop | Op::SetLocal { .. } | Op::PushScope { .. } => (1, 0),
        Op::StoreLocal { .. } | Op::GetSlot { .. } | Op::Not | Op::TypeOf => (1, 1),
        Op::Coerce { .. } | Op::CoerceB | Op::CoerceD | Op::CoerceI | Op::CoerceO | Op::CoerceS | Op::CoerceU => (1, 1),
        Op::ConvertO | Op::ConvertS | Op::AsType { .. } | Op::IsType { .. } => (1, 1),
        Op::Increment | Op::IncrementI | Op::Decrement | Op::DecrementI | Op::Negate | Op::NegateI | Op::BitNot => (1, 1),
        Op::Add { .. } | Op::AddI | Op::Subtract { .. } | Op::SubtractI | Op::Multiply | Op::MultiplyI => (2, 1),
        Op::Divide | Op::Modulo | Op::BitAnd | Op::BitOr | Op::BitXor | Op::LShift | Op::RShift | Op::URShift => (2, 1),
        Op::Equals | Op::StrictEquals | Op::LessThan | Op::LessEquals | Op::GreaterThan | Op::GreaterEquals => (2, 1),
        Op::IsTypeLate | Op::AsTypeLate | Op::InstanceOf | Op::In | Op::NextName | Op::NextValue => (2, 1),
        Op::Swap => (2, 2),
        Op::SetSlot { .. } | Op::SetSlotCoerceI { .. } | Op::SetSlotNoCoerce { .. } => (2, 0),
        Op::GetPropertyFast { .. } => (2, 1),
        Op::GetPropertyStatic { .. } => (1, 1),
        Op::CallMethod { num_args, push_return_value, .. } | Op::CallNative { num_args, push_return_value, .. } => {
            (num_args as usize + 1, push_return_value as usize)
        }
        Op::ConstructSlot { num_args, .. } => (num_args as usize + 1, 1),
        _ => return None,
    })
}

/// Where a jump to `at` really goes when the top of the stack is a value of known truth that the code there only tests
/// or drops: the op to go on at, with the value gone.
fn resolve(ops: Ops<'_, '_>, at: usize, truth: bool) -> Option<usize> {
    let i = skip_nops(ops, at);
    match ops.get(i)?.get() {
        Op::IfTrue { offset } => Some(if truth { offset } else { i + 1 }),
        Op::IfFalse { offset } => Some(if truth { i + 1 } else { offset }),
        Op::Pop => Some(i + 1),
        Op::PopJump { offset } => Some(offset),
        _ => None,
    }
}

/// `push constant; ...; if -> L; pop; ...; L: if -> T` (`&&`, `||` on a constant): the first branch goes where the
/// second one would, and the constant is never pushed.
fn short_circuits(ops: Ops<'_, '_>, targets: &HashSet<usize>) -> bool {
    let mut any = false;
    // backwards: inner constants first
    for p in (0..ops.len()).rev() {
        let truth = match ops[p].get() {
            Op::PushTrue => true,
            Op::PushFalse | Op::PushNull => false,
            _ => continue,
        };
        let mut edits: Vec<(usize, Op<'_>)> = Vec::new();
        // values above the constant
        let mut above = 0usize;
        let mut i = p + 1;
        let done = loop {
            if i >= ops.len() || i > p + 400 {
                break false;
            }
            // other code joins here: only fine if the constant ends here
            if targets.contains(&i) {
                if above == 0
                    && edits.is_empty()
                    && ops[p + 1..i].iter().all(|o| o.get().is_nop())
                    && let Some(to) = resolve(ops, i, truth)
                {
                    ops[p].set(Op::Jump { offset: to });
                    any = true;
                }
                break false;
            }
            let op = ops[i].get();
            match op {
                Op::IfTrue { offset } | Op::IfFalse { offset } if above == 1 => {
                    let Some(to) = resolve(ops, offset, truth) else { break false };
                    edits.push((
                        i,
                        if matches!(op, Op::IfTrue { .. }) { Op::IfTrue { offset: to } } else { Op::IfFalse { offset: to } },
                    ));
                    above = 0;
                }
                Op::Jump { offset } if above == 0 => {
                    let Some(to) = resolve(ops, offset, truth) else { break false };
                    edits.push((i, Op::Jump { offset: to }));
                    break true;
                }
                Op::Pop if above == 0 => {
                    edits.push((i, Op::Nop));
                    break true;
                }
                _ => {
                    let Some((pop, push)) = effect(op) else { break false };
                    if pop > above {
                        break false;
                    }
                    above = above - pop + push;
                }
            }
            i += 1;
        };
        if done {
            ops[p].set(Op::Nop);
            edits.into_iter().for_each(|(i, op)| ops[i].set(op));
            any = true;
            // targets only gained entries we did not add: the caller recalculates before the next use
            return true;
        }
    }
    any
}

/// (locals read, local written) by an op; bit 63 stands for every local from 63 on.
fn uses(op: Op<'_>) -> (u64, Option<u32>) {
    let bit = |i: u32| 1u64 << i.min(63);
    match op {
        Op::GetLocal { index } => (bit(index), None),
        Op::SetLocal { index } | Op::StoreLocal { index } | Op::Kill { index } => (0, Some(index)),
        Op::IncLocal { index } | Op::IncLocalI { index } | Op::DecLocal { index } | Op::DecLocalI { index } => {
            (bit(index), None)
        }
        Op::HasNext2 { object_register, index_register } => (bit(object_register) | bit(index_register), None),
        _ => (0, None),
    }
}

/// Stores to a local that is not read afterwards.
fn dead_stores<'gc>(ops: Ops<'_, 'gc>, exceptions: &[Exception<'gc>]) -> bool {
    if !ops.iter().any(|o| uses(o.get()).1.is_some()) {
        return false;
    }
    let n = ops.len();
    // live[i] = locals read after op i-1, before being written, on some way through the code
    let mut live = vec![0u64; n + 1];
    if n > MAX_LIVENESS_OPS {
        let read = ops.iter().fold(0, |r, o| r | uses(o.get()).0);
        live.fill(read);
    } else {
        loop {
            let mut changed = false;
            for i in (0..n).rev() {
                let op = ops[i].get();
                let mut l = 0;
                successors(op, i, |t| l |= live[t]);
                let (r, w) = uses(op);
                if let Some(w) = w
                    && w < 63
                {
                    l &= !(1 << w);
                }
                l |= r;
                if !exceptions.is_empty() && op.can_throw_error() {
                    for e in exceptions {
                        if i >= e.from_offset && i < e.to_offset {
                            l |= live[e.target_offset];
                        }
                    }
                }
                if l != live[i] {
                    live[i] = l;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
    let mut any = false;
    for (i, op) in ops.iter().enumerate() {
        let o = op.get();
        let Some(w) = uses(o).1 else { continue };
        if live[i + 1] & (1 << w.min(63)) == 0 {
            op.set(if matches!(o, Op::SetLocal { .. }) { Op::Pop } else { Op::Nop });
            any = true;
        }
    }
    any
}

/// PC diagnostics: WIIFLASH_M155_DUMP=#1866,#4658 prints the final ops of these methods.
#[cfg(not(target_os = "rvl-ios"))]
pub fn dump<'gc>(method: crate::avm2::method::Method<'gc>, code: &[Op<'gc>]) {
    static WANT: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
        std::env::var("WIIFLASH_M155_DUMP").map(|v| v.split(',').map(|x| format!("{x} ")).collect()).unwrap_or_default()
    });
    if WANT.is_empty() {
        return;
    }
    let label = method.wiiflash_label();
    if WANT.iter().any(|w| label.contains(w.as_str())) {
        println!("m155dump ==== {label}: {} ops", code.len());
        for (i, op) in code.iter().enumerate() {
            let mut t = format!("{op:?}");
            t.truncate(t.char_indices().nth(110).map_or(t.len(), |x| x.0));
            println!("m155dump {i:5} {t}");
        }
    }
}
