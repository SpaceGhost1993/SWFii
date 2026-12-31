//! WiiFlash Mission 125 (E2): fused ops for the most frequent op sequences (Run 3 gameplay: 500,000 ops per frame,
//! dispatch ~ half of the interpreter's own time on the Wii).
//!
//! Runs after every other pass (after NOP removal: offsets are final). Each fused op REPLACES the first op of its
//! sequence and does the work of the whole sequence, then continues after it; the other ops of the sequence stay in
//! place, unchanged, so a jump into the middle of a sequence runs the original ops. Decisions are made from the
//! original ops (a copy), so every position gets its own fusion and nothing depends on what was fused before it.
//! Errors keep their original position: the instruction pointer is advanced past an op only once that op has
//! completed, so the exception-range test (`ip - 1`) sees the op that threw, as without fusion. Branch timeouts use
//! `?` as the original branch ops do.
//!
//! Fused (exact):
//! - GetLocal a, GetSlot s           -> M125LocalSlot (getslot may throw: after the first op, ip is past it)
//! - GetLocal a, GetLocal b          -> M125LocalLocal
//! - SetLocal a, GetLocal b          -> M125SetLocalGetLocal (a == b is already StoreLocal)
//! - GetSlot s, GetSlot t            -> M125SlotSlot (the first may throw: ip still on it; the second: ip past the first)
//! - GetLocal a, Not, IfFalse o      -> M125IfLocalTrue  (jump when the local is truthy: !(!x) = coerce_to_boolean(x))
//! - GetLocal a, Not, IfTrue o       -> M125IfLocalFalse (jump when the local is falsy)
//! - Not, IfFalse o                  -> M125IfPopTrue
//! - Not, IfTrue o                   -> M125IfPopFalse
//! Mission 155 (D3, D8, D10): GetLocal(, GetSlot), If -> M155IfLocal / M155IfSlot; GetScopeObject, GetSlot -> M155ScopeSlot;
//! Dup, If(, Pop) -> M155DupIf (see `thread`); HasNext2, If -> M155HasNextIf; GetLocal, GetLocal, NextValue, Coerce ->
//! M155NextValue; GetLocal, GetLocal, GetSlot -> M155LocalLocalSlot; GetScriptGlobals, GetSlot(, IsTypeLate) ->
//! M155GlobalSlot.
//! coerce_to_boolean has no side effects (no user code), so evaluating it once instead of Not + the branch's own
//! coercion of a Boolean gives the same branch. Switch m125-avm2fuse-off.txt (read before any method is verified).

use crate::avm2::op::Op;
use std::sync::atomic::Ordering::Relaxed;

/// Mission 155 (D10): a branch from `at` to `to` keeps a value whose truth is `truth`. Where the code there only asks for
/// that truth again (`a || b || c`, `if (a && b)`), the answer is known: where it really goes, and whether the value is
/// dropped on the way. Forward only: a loop keeps its own jump back (compiled loops start there).
fn thread(orig: &[Op<'_>], at: usize, mut to: usize, truth: bool) -> (usize, bool) {
    for _ in 0..16 {
        let branch = |i: usize| match orig.get(i) {
            Some(Op::IfTrue { offset }) => Some(if truth { *offset } else { i + 1 }),
            Some(Op::IfFalse { offset }) => Some(if truth { i + 1 } else { *offset }),
            _ => None,
        };
        let (next, drop) = match orig.get(to) {
            Some(Op::Dup) => match branch(to + 1) {
                Some(next) => (next, false),
                None => break,
            },
            Some(Op::Pop) => (to + 1, true),
            // Mission 155.1 (E3): on through a plain jump
            Some(Op::Jump { offset }) if crate::wiiflash_m155::fuse_1551() && *offset > to => (*offset, false),
            _ => match branch(to) {
                Some(next) => (next, true),
                None => break,
            },
        };
        if next <= at + 3 || next >= orig.len() {
            break;
        }
        if drop {
            let mut next = next;
            while crate::wiiflash_m155::fuse_1551()
                && let Some(Op::Jump { offset }) = orig.get(next)
                && *offset > next
                && *offset < orig.len()
            {
                next = *offset;
            }
            return (next, true);
        }
        to = next;
    }
    (to, false)
}

pub fn fuse(code: &mut [Op<'_>]) {
    if !crate::wiiflash_profile::M125_FUSE.load(Relaxed) {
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
    let n = orig.len();
    for k in 0..n {
        let a = orig[k];
        let b = orig.get(k + 1).copied();
        let c = orig.get(k + 2).copied();
        let small = |x: usize| u32::try_from(x).ok();
        let fused = match (a, b, c) {
            (Op::GetLocal { index }, Some(Op::Not), Some(Op::IfFalse { offset })) => Some((Op::M125IfLocalTrue { local: index, offset }, 0)),
            (Op::GetLocal { index }, Some(Op::Not), Some(Op::IfTrue { offset })) => Some((Op::M125IfLocalFalse { local: index, offset }, 1)),
            // Mission 155 (D3): the clean pass has removed most `Not`s
            (Op::GetLocal { index }, Some(Op::IfTrue { offset }), _) if crate::wiiflash_m155::fold() => Some((Op::M155IfLocal { local: index, jump_if: true, offset }, 0)),
            (Op::GetLocal { index }, Some(Op::IfFalse { offset }), _) if crate::wiiflash_m155::fold() => Some((Op::M155IfLocal { local: index, jump_if: false, offset }, 1)),
            (Op::GetLocal { index }, Some(Op::GetSlot { index: s }), Some(Op::IfTrue { offset } | Op::IfFalse { offset }))
                if crate::wiiflash_m155::fold() && index < 65536 && s < 65536 =>
            {
                Some((Op::M155IfSlot { local: index as u16, slot: s as u16, jump_if: matches!(c, Some(Op::IfTrue { .. })), offset }, 2))
            }
            // Mission 155 (D8)
            (Op::GetScopeObject { index }, Some(Op::GetSlot { index: s }), _) if crate::wiiflash_m155::fold() => match (small(index), small(s)) {
                (Some(index), Some(slot)) => Some((Op::M155ScopeSlot { index, slot }, 2)),
                _ => None,
            },
            // Mission 155.1 (E3)
            (Op::GetLocal { index: x }, Some(Op::CallMethod { index: m, num_args: 0, push_return_value: true }), _)
                if crate::wiiflash_m155::fuse_1551() && x < 65536 && small(m).is_some() =>
            {
                Some((Op::M1551LocalGetter { local: x as u16, index: m as u32 }, 2))
            }
            (Op::GetPropertyFast { multiname }, Some(Op::Coerce { .. }), _) if crate::wiiflash_m155::fuse_1551() => {
                Some((Op::M1551VecGet { multiname }, 2))
            }
            (Op::Not, Some(Op::Dup), Some(Op::IfTrue { offset } | Op::IfFalse { offset }))
                if crate::wiiflash_m155::fuse_1551()
                    && matches!(orig.get(k + 3), Some(Op::Pop))
                    && offset > k + 1
                    && thread(&orig, k + 1, offset, matches!(c, Some(Op::IfTrue { .. }))).1 =>
            {
                let taken = matches!(c, Some(Op::IfTrue { .. }));
                Some((Op::M1551NotIf { jump_if: !taken, offset: thread(&orig, k + 1, offset, taken).0 }, 6))
            }
            // Mission 155 (D10)
            (Op::Dup, Some(Op::IfTrue { offset } | Op::IfFalse { offset }), _) if crate::wiiflash_m155::fold() => {
                let jump_if = matches!(b, Some(Op::IfTrue { .. }));
                let (offset, pop_taken) = if offset > k { thread(&orig, k, offset, jump_if) } else { (offset, false) };
                Some((Op::M155DupIf { jump_if, pop_next: matches!(c, Some(Op::Pop)), pop_taken, offset }, 6))
            }
            (Op::HasNext2 { object_register: o, index_register: i }, Some(Op::IfTrue { offset } | Op::IfFalse { offset }), _)
                if crate::wiiflash_m155::fold() && o < 65536 && i < 65536 =>
            {
                Some((Op::M155HasNextIf { jump_if: matches!(b, Some(Op::IfTrue { .. })), object: o as u16, index: i as u16, offset }, 6))
            }
            (Op::GetLocal { index: x }, Some(Op::GetLocal { index: y }), Some(Op::NextValue))
                if crate::wiiflash_m155::fold() && x < 65536 && y < 65536 && matches!(orig.get(k + 3), Some(Op::Coerce { .. })) =>
            {
                let Some(Op::Coerce { class }) = orig.get(k + 3) else { unreachable!() };
                Some((Op::M155NextValue { object: x as u16, index: y as u16, class: *class }, 3))
            }
            (Op::GetLocal { index: x }, Some(Op::GetLocal { index: y }), Some(Op::GetSlot { index: s }))
                if crate::wiiflash_m155::fold() && x < 65536 && y < 65536 && small(s).is_some() =>
            {
                Some((Op::M155LocalLocalSlot { a: x as u16, b: y as u16, slot: s as u32 }, 3))
            }
            (Op::GetScriptGlobals { script }, Some(Op::GetSlot { index: s }), _) if crate::wiiflash_m155::fold() && s < 65536 => {
                Some((Op::M155GlobalSlot { is_type: matches!(c, Some(Op::IsTypeLate)), slot: s as u16, script }, 2))
            }
            (Op::GetLocal { index }, Some(Op::GetSlot { index: s }), _) => small(s).map(|slot| (Op::M125LocalSlot { local: index, slot }, 2)),
            (Op::GetLocal { index }, Some(Op::GetLocal { index: i2 }), _) => Some((Op::M125LocalLocal { a: index, b: i2 }, 3)),
            (Op::SetLocal { index }, Some(Op::GetLocal { index: i2 }), _) if index != i2 => Some((Op::M125SetLocalGetLocal { set: index, get: i2 }, 4)),
            (Op::GetSlot { index: s }, Some(Op::GetSlot { index: t }), _) => match (small(s), small(t)) {
                (Some(a), Some(b)) => Some((Op::M125SlotSlot { a, b }, 5)),
                _ => None,
            },
            (Op::Not, Some(Op::IfFalse { offset }), _) => Some((Op::M125IfPopTrue { offset }, 6)),
            (Op::Not, Some(Op::IfTrue { offset }), _) => Some((Op::M125IfPopFalse { offset }, 7)),
            _ => None,
        };
        if let Some((op, kind)) = fused {
            code[k] = op;
            crate::wiiflash_profile::M125_FUSED[kind].fetch_add(1, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mission 155 (D10): random programs of nested `!`, `&&`, `||` and `if`, fused and unfused, do the same.
    #[test]
    fn m155_logic_chains_fused_same() {
        let mut seed = 0x155u64;
        let mut rnd = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n) as usize
        };
        fn expr(c: &mut Vec<Op<'static>>, depth: usize, rnd: &mut dyn FnMut(u64) -> usize) {
            match if depth == 0 { 0 } else { rnd(5) } {
                0 => c.push(Op::GetLocal { index: rnd(4) as u32 }),
                1 => {
                    expr(c, depth - 1, rnd);
                    c.push(Op::Not);
                }
                k => {
                    expr(c, depth - 1, rnd);
                    c.push(Op::Dup);
                    let at = c.len();
                    c.push(Op::Nop);
                    c.push(Op::Pop);
                    expr(c, depth - 1, rnd);
                    let offset = c.len();
                    c[at] = if k % 2 == 0 { Op::IfTrue { offset } } else { Op::IfFalse { offset } };
                }
            }
        }
        fn run(code: &[Op<'static>], locals: usize) -> (Vec<bool>, usize) {
            let mut l: Vec<bool> = (0..4).map(|i| locals >> i & 1 != 0).collect();
            let (mut st, mut ip, mut n) = (Vec::new(), 0, 0);
            loop {
                n += 1;
                match code[ip] {
                    Op::GetLocal { index } => st.push(l[index as usize]),
                    Op::SetLocal { index } => l[index as usize] = st.pop().unwrap(),
                    Op::Not => {
                        let v: bool = st.pop().unwrap();
                        st.push(!v);
                    }
                    Op::Dup => st.push(*st.last().unwrap()),
                    Op::Pop => {
                        st.pop().unwrap();
                    }
                    Op::IfTrue { offset } | Op::IfFalse { offset } => {
                        if st.pop().unwrap() == matches!(code[ip], Op::IfTrue { .. }) {
                            ip = offset;
                            continue;
                        }
                    }
                    Op::M155DupIf { jump_if, pop_next, pop_taken, offset } => {
                        if *st.last().unwrap() == jump_if {
                            if pop_taken {
                                st.pop();
                            }
                            ip = offset;
                        } else {
                            if pop_next {
                                st.pop();
                            }
                            ip += 2 + pop_next as usize;
                        }
                        continue;
                    }
                    // Mission 155.1: everything `fuse` makes of these programs
                    Op::Jump { offset } => {
                        ip = offset;
                        continue;
                    }
                    Op::M1551NotIf { jump_if, offset } => {
                        ip = if st.pop().unwrap() == jump_if { offset } else { ip + 4 };
                        continue;
                    }
                    Op::M125IfPopTrue { offset } | Op::M125IfPopFalse { offset } => {
                        ip = if st.pop().unwrap() == matches!(code[ip], Op::M125IfPopTrue { .. }) { offset } else { ip + 2 };
                        continue;
                    }
                    Op::M125IfLocalTrue { local, offset } | Op::M125IfLocalFalse { local, offset } => {
                        ip = if l[local as usize] == matches!(code[ip], Op::M125IfLocalTrue { .. }) { offset } else { ip + 3 };
                        continue;
                    }
                    Op::M155IfLocal { local, jump_if, offset } => {
                        ip = if l[local as usize] == jump_if { offset } else { ip + 2 };
                        continue;
                    }
                    Op::M125SetLocalGetLocal { set, get } => {
                        l[set as usize] = st.pop().unwrap();
                        st.push(l[get as usize]);
                        ip += 1;
                    }
                    Op::M125LocalLocal { a, b } => {
                        st.push(l[a as usize]);
                        st.push(l[b as usize]);
                        ip += 1;
                    }
                    Op::Nop => {
                        assert!(st.is_empty());
                        return (l, n);
                    }
                    _ => unreachable!(),
                }
                ip += 1;
            }
        }
        let mut not_ifs = 0;
        let (mut fused_ops, mut rerouted, mut before, mut after) = (0, 0, 0, 0);
        for _ in 0..4000 {
            let mut c = Vec::new();
            for _ in 0..1 + rnd(3) {
                expr(&mut c, 4, &mut rnd);
                let at = c.len();
                c.push(Op::Nop);
                let k = rnd(4) as u32;
                c.extend([Op::GetLocal { index: k }, Op::Not, Op::SetLocal { index: k }]);
                let mut offset = c.len();
                if rnd(2) == 0 {
                    // else: the first part jumps over it
                    let k = rnd(4) as u32;
                    c.push(Op::Jump { offset: offset + 4 });
                    offset += 1;
                    c.extend([Op::GetLocal { index: k }, Op::Not, Op::SetLocal { index: k }]);
                }
                c[at] = if rnd(2) == 0 { Op::IfTrue { offset } } else { Op::IfFalse { offset } };
            }
            c.push(Op::Nop); // the end
            let mut f = c.clone();
            for k in 0..c.len() {
                let jump_if = matches!(c.get(k + 1), Some(Op::IfTrue { .. }));
                if let (Op::Dup, Some(Op::IfTrue { offset } | Op::IfFalse { offset })) = (c[k], c.get(k + 1).copied()) {
                    let (to, pop_taken) = thread(&c, k, offset, jump_if);
                    f[k] = Op::M155DupIf { jump_if, pop_next: matches!(c.get(k + 2), Some(Op::Pop)), pop_taken, offset: to };
                    fused_ops += 1;
                    rerouted += (to != offset) as usize;
                }
            }
            let mut g = c.clone();
            fuse(&mut g);
            not_ifs += g.iter().filter(|o| matches!(o, Op::M1551NotIf { .. })).count();
            for locals in 0..16 {
                assert_eq!(run(&c, locals).0, run(&g, locals).0);
                let (a, b) = (run(&c, locals), run(&f, locals));
                assert_eq!(a.0, b.0);
                before += a.1;
                after += b.1;
            }
        }
        println!("m155 logic chains: {fused_ops} fused, {rerouted} rerouted, {before} -> {after} ops");
        println!("m1551 not + branch: {not_ifs}");
        assert!(not_ifs > 500);
        assert!(fused_ops > 4000 && rerouted > 1000 && after < before);
    }
}
