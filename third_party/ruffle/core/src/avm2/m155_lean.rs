//! WiiFlash Mission 155 (D4): calls of small methods without an activation.
//!
//! A bytecode call sets up a value stack frame, an `Activation`, a call stack entry and the interpreter loop's own
//! state, and takes them down again. In Run 3 five methods of 15-55 ops are 80 % of 6,500 calls per update.
//! `run` executes such a method directly: locals and operands live in a small array on the native stack, and only
//! operations that cannot throw, call ActionScript, or see an activation run here, on exactly the values their
//! ordinary implementation has a fast case for. At the first operation that is not like that NOTHING of it is done:
//! the ordinary activation is set up with the locals and operands as they are and the interpreter goes on at that very
//! operation (`resume`). So every effect happens once, in order, and errors are raised by the ordinary code with the
//! ordinary call stack.
//!
//! No collection can happen meanwhile (the collector runs between frames only), so values in the array need no roots.
use crate::avm2::activation::Activation;
use crate::avm2::error::Error;
use crate::avm2::function::FunctionArgs;
use crate::avm2::method::Method;
use crate::avm2::object::{ClassObject, TObject as _};
use crate::avm2::op::Op;
use crate::avm2::scope::ScopeChain;
use crate::avm2::value::Value;
use crate::wiiflash_m155 as m;
use std::mem::MaybeUninit;

/// Locals + operand stack of a method that can run here.
const FRAME: usize = 24;
/// Methods longer than this are not looked at.
const MAX_OPS: usize = 400;

/// Is there a way from the start to a return that consists of operations `run` knows? (Asked once per method.)
#[inline(never)]
pub fn eligible(code: &[Op<'_>], frame: usize) -> bool {
    if frame > FRAME || code.is_empty() || code.len() > MAX_OPS {
        return false;
    }
    let mut seen = vec![false; code.len()];
    let mut work = vec![0usize];
    while let Some(mut i) = work.pop() {
        while i < code.len() && !seen[i] {
            seen[i] = true;
            match &code[i] {
                Op::ReturnValue { .. } | Op::ReturnVoid { .. } => return true,
                Op::Jump { offset } | Op::PopJump { offset } => i = *offset,
                Op::IfTrue { offset } | Op::IfFalse { offset } | Op::M155IfLocal { offset, .. } | Op::M155DupIf { offset, .. } => {
                    work.push(*offset);
                    i += 1;
                }
                // (a fused op's own sequence follows it: the walk sees the parts)
                Op::M125IfLocalTrue { offset, .. } | Op::M125IfLocalFalse { offset, .. } => {
                    work.push(*offset);
                    i += 3;
                }
                Op::M125IfPopTrue { offset } | Op::M125IfPopFalse { offset } | Op::M127CmpIf { offset, .. } => {
                    work.push(*offset);
                    i += 2;
                }
                Op::M127NullIf { offset, .. } | Op::M155IfSlot { offset, .. } => {
                    work.push(*offset);
                    i += 3;
                }
                // (natives of m155_native.rs run here; another method leaves, and a method that mostly leaves is dropped)
                Op::CallMethod { num_args, .. } if *num_args <= 4 => i += 1,
                Op::M1551LocalGetter { .. } => i += 1,
                Op::M1551VecGet { .. } => i += 2,
                Op::M1551NotIf { offset, .. } => {
                    work.push(*offset);
                    i += 4;
                }
                op if known(op) => i += 1,
                _ => break,
            }
        }
    }
    false
}

fn known(op: &Op<'_>) -> bool {
    matches!(
        op,
        Op::GetLocal { .. } | Op::SetLocal { .. } | Op::StoreLocal { .. } | Op::Kill { .. } | Op::PushInt { .. }
            | Op::PushUint { .. } | Op::PushDouble { .. } | Op::PushTrue | Op::PushFalse | Op::PushNull
            | Op::PushUndefined | Op::PushString { .. } | Op::Pop | Op::Dup | Op::Swap | Op::Not | Op::GetSlot { .. }
            | Op::SetSlotNoCoerce { .. } | Op::IncLocalI { .. } | Op::DecLocalI { .. } | Op::AddI | Op::SubtractI
            | Op::MultiplyI | Op::IncrementI | Op::DecrementI | Op::NegateI | Op::Negate | Op::Add { .. }
            | Op::Subtract { .. } | Op::Multiply | Op::Divide | Op::Modulo | Op::BitAnd | Op::BitOr | Op::BitXor
            | Op::BitNot | Op::LShift | Op::RShift | Op::CoerceI | Op::CoerceD | Op::CoerceB | Op::CoerceA | Op::Nop
            | Op::M125LocalSlot { .. } | Op::M125LocalLocal { .. } | Op::M125SetLocalGetLocal { .. }
            | Op::M155LocalLocalSlot { .. } | Op::M155GlobalSlot { is_type: false, .. }
            | Op::M125SlotSlot { .. } | Op::Equals | Op::StrictEquals | Op::GetOuterScope { .. } | Op::LessThan | Op::LessEquals | Op::GreaterThan
            | Op::GreaterEquals | Op::GetScriptGlobals { .. } | Op::CallNative { .. } | Op::GetPropertyFast { .. }
    )
}

/// A comparison that needs no conversion and no ActionScript (cmp as in Op::M127CmpIf).
#[inline(always)]
fn compare<'gc>(cmp: u8, a: Value<'gc>, b: Value<'gc>) -> Option<bool> {
    match crate::wiiflash_m128::num_cmp(cmp, a, b) {
        None if cmp == 0 => a.m155_simple_eq(b),
        None if cmp == 1 => Some(a.strict_eq(&b)),
        t => t,
    }
}

/// Mission 156 (G1): `Value::coerce_to_type` for the cases that run no ActionScript, allocate nothing and cannot fail.
#[inline(never)]
fn converted<'gc>(arg: Value<'gc>, class: crate::avm2::class::Class<'gc>) -> Option<Value<'gc>> {
    if !crate::wiiflash_m156::args() {
        return None;
    }
    if class.m129_not_builtin() {
        return match arg {
            Value::Object(o) if o.is_of_type(class) => Some(arg),
            Value::Undefined | Value::Null => Some(Value::Null),
            _ => None,
        };
    }
    if class.is_builtin_number() {
        return if let Value::Integer(n) = arg { Some(Value::Number(n as f64)) } else { None };
    }
    if class.is_builtin_string() {
        return match arg {
            Value::String(_) => Some(arg),
            Value::Undefined | Value::Null => Some(Value::Null),
            _ => None,
        };
    }
    if class.is_builtin_object() {
        return Some(if matches!(arg, Value::Undefined | Value::Null) { Value::Null } else { arg });
    }
    None
}

/// The call. None = not done here (nothing happened): take the ordinary call. The caller has checked that the method
/// has a plan (verified, resolved, not variadic) and that the argument count is the declared one.
#[inline(never)]
pub fn run<'gc>(
    method: Method<'gc>,
    plan: u32,
    scope: ScopeChain<'gc>,
    receiver: Value<'gc>,
    bound_superclass: Option<ClassObject<'gc>>,
    args: &FunctionArgs<'_, 'gc>,
    act: &mut Activation<'_, 'gc>,
) -> Option<Result<Value<'gc>, Error<'gc>>> {
    let num_locals = ((plan >> 12) & 0x3ff) as usize;
    debug_assert!((plan & 0xfff) as usize <= FRAME);
    // (PC: `Value` has an 8-byte tag there and generated code writes its first byte only, so the frame starts cleared; the
    // Wii's tag is that one byte: every match in its code reads it with lbz)
    #[cfg(not(target_os = "rvl-ios"))]
    let mut frame = [const { MaybeUninit::<Value<'gc>>::zeroed() }; FRAME];
    #[cfg(target_os = "rvl-ios")]
    let mut frame = [const { MaybeUninit::<Value<'gc>>::uninit() }; FRAME];
    let d = frame.as_mut_ptr() as *mut Value<'gc>;
    // SAFETY (this and every `d.add`): the verifier has shown that the code uses locals < num_locals and at most
    // max_stack operands, and num_locals + max_stack <= FRAME; an operand is written before it is read.
    macro_rules! at {
        ($i:expr) => {
            *unsafe { &mut *d.add($i) }
        };
    }
    at!(0) = receiver;
    let mut n = 1;
    for p in method.resolved_param_config() {
        let mut arg = args.get_at(n - 1);
        if let Some(class) = p.param_type {
            // as m131_init_fast: these are the arguments that need no coercion
            let exact = match arg {
                Value::Integer(_) => class.is_builtin_int(),
                Value::Number(_) => class.is_builtin_number(),
                Value::Bool(_) => class.is_builtin_boolean(),
                Value::Object(o) => class.m129_not_builtin() && o.instance_class() == class,
                _ => false,
            };
            if !exact {
                // Mission 156 (G1)
                let Some(v) = converted(arg, class) else { return None };
                arg = v;
            }
        }
        at!(n) = arg;
        n += 1;
    }
    while n < num_locals {
        at!(n) = Value::Undefined;
        n += 1;
    }

    let code = method.get_verified_info().parsed_code.as_slice();
    let mut ip = 0usize;
    let mut sp = num_locals;
    let mut tc = *act.context.actions_since_timeout_check;
    // the interpreter counts the start of a method and every branch; the 10000th is left to it
    if tc + 1 >= 10000 {
        return None;
    }
    tc += 1;
    // Mission 156 (G1): a hot small method runs compiled, on this frame; where its region ends (at the return, or at an op
    // it cannot do here) the loop below goes on.
    {
        use crate::avm2::wiiflash_m128_jit as jitm;
        // (a handful of ops: entering a region costs as much as running them)
        if code.len() >= 12 && jitm::lean_on() && jitm::short_hot::<{ jitm::LEAN }>(code.as_ptr() as usize) {
            // SAFETY: Value and Cell<Value> have the same layout; the region reads only cells that are initialised (the
            // locals, and operands it or this frame's code wrote)
            let data = unsafe { std::slice::from_raw_parts(d as *const std::cell::Cell<Value<'gc>>, FRAME) };
            let mut err: Option<Error<'gc>> = None;
            let mut octx = jitm::OpCtx {
                act: act as *mut Activation<'_, 'gc> as *mut (),
                ops: code.as_ptr() as *const (),
                nops: code.len(),
                tc: std::ptr::null_mut(),
                err: &mut err as *mut Option<Error<'gc>> as *mut (),
                exit: (0, 0),
                tramp: crate::avm2::activation::m156_lean_tramp,
                lean: true,
            };
            let mc = act.gc();
            let cx: *mut jitm::OpCtx = &mut octx;
            let mut t2 = tc;
            let r = jitm::lean_entry(code, num_locals, data, &mut t2, mc, cx);
            jitm::short_ran::<{ jitm::LEAN }>(code.as_ptr() as usize, r.is_some());
            if let Some((nip, nsp)) = r {
                tc = t2;
                // SAFETY: octx lives in this block; the region that wrote it has returned
                (ip, sp) = if nip == u32::MAX as usize { unsafe { (*cx).exit } } else { (nip, nsp) };
                #[cfg(not(target_os = "rvl-ios"))] // PC diagnostics: where compiled small methods hand over
                if m::small_log() {
                    println!("m156 lean region {} -> ip {ip} sp {sp} (locals {num_locals}): {:?}", method.wiiflash_label(), code[ip]);
                }
                debug_assert!(err.is_none()); // (small calls and natives without an error result only)
            }
        }
    }
    macro_rules! tick {
        () => {
            if tc + 1 >= 10000 {
                break;
            }
            tc += 1;
        };
    }
    macro_rules! push {
        ($v:expr) => {{
            at!(sp) = $v;
            sp += 1;
            ip += 1;
        }};
    }
    // int op int / anything else: the interpreter
    macro_rules! int2 {
        ($f:expr) => {{
            let (Value::Integer(a), Value::Integer(b)) = (at!(sp - 2), at!(sp - 1)) else { break };
            sp -= 1;
            #[allow(clippy::redundant_closure_call)]
            {
                at!(sp - 1) = Value::Integer($f(a, b));
            }
            ip += 1;
        }};
    }
    macro_rules! num {
        ($v:expr) => {
            match $v {
                Value::Number(n) => n,
                Value::Integer(n) => n as f64,
                _ => break,
            }
        };
    }
    macro_rules! cmp {
        ($k:expr) => {{
            let Some(t) = compare($k, at!(sp - 2), at!(sp - 1)) else { break };
            sp -= 1;
            at!(sp - 1) = Value::Bool(t);
            ip += 1;
        }};
    }
    macro_rules! goto {
        ($cond:expr, $offset:expr, $len:expr) => {
            ip = if $cond { *$offset } else { ip + $len }
        };
    }
    loop {
        match &code[ip] {
            Op::GetLocal { index } => push!(at!(*index as usize)),
            Op::M125LocalSlot { local, slot } => {
                let v = at!(*local as usize);
                let Value::Object(o) = v else { break };
                at!(sp) = o.get_slot(*slot as usize);
                sp += 1;
                ip += 2;
            }
            Op::GetSlot { index } => {
                let Value::Object(o) = at!(sp - 1) else { break };
                at!(sp - 1) = o.get_slot(*index);
                ip += 1;
            }
            Op::M125LocalLocal { a, b } => {
                at!(sp) = at!(*a as usize);
                at!(sp + 1) = at!(*b as usize);
                sp += 2;
                ip += 2;
            }
            Op::SetSlotNoCoerce { index } => {
                let Value::Object(o) = at!(sp - 2) else { break };
                o.set_slot_no_coerce(*index, at!(sp - 1), act.gc());
                sp -= 2;
                ip += 1;
            }
            Op::SetLocal { index } => {
                sp -= 1;
                at!(*index as usize) = at!(sp);
                ip += 1;
            }
            Op::StoreLocal { index } => {
                at!(*index as usize) = at!(sp - 1);
                ip += 1;
            }
            Op::M125SetLocalGetLocal { set, get } => {
                at!(*set as usize) = at!(sp - 1);
                at!(sp - 1) = at!(*get as usize);
                ip += 2;
            }
            Op::M125SlotSlot { a, b } => {
                let Value::Object(o) = at!(sp - 1) else { break };
                let Value::Object(o) = o.get_slot(*a as usize) else { break };
                at!(sp - 1) = o.get_slot(*b as usize);
                ip += 2;
            }
            Op::Kill { index } => {
                at!(*index as usize) = Value::Undefined;
                ip += 1;
            }
            Op::PushInt { value } => push!((*value).into()),
            Op::PushUint { value } => push!((*value).into()),
            Op::PushDouble { value } => push!((*value).into()),
            Op::PushTrue => push!(Value::Bool(true)),
            Op::PushFalse => push!(Value::Bool(false)),
            Op::PushNull => push!(Value::Null),
            Op::PushUndefined => push!(Value::Undefined),
            Op::PushString { string } => push!((*string).into()),
            Op::GetOuterScope { index } => push!(scope.get_unchecked(*index).values()),
            Op::Dup => push!(at!(sp - 1)),
            Op::Pop => {
                sp -= 1;
                ip += 1;
            }
            Op::Swap => {
                let (a, b) = (at!(sp - 2), at!(sp - 1));
                at!(sp - 2) = b;
                at!(sp - 1) = a;
                ip += 1;
            }
            Op::Not => {
                at!(sp - 1) = Value::Bool(!at!(sp - 1).coerce_to_boolean());
                ip += 1;
            }
            Op::CoerceB => {
                at!(sp - 1) = Value::Bool(at!(sp - 1).coerce_to_boolean());
                ip += 1;
            }
            Op::CoerceA | Op::Nop => ip += 1,
            Op::CoerceI => {
                let v = match at!(sp - 1) {
                    Value::Integer(n) => n,
                    // in range: the conversion of any such number is truncation
                    Value::Number(n) if n > -2147483649.0 && n < 2147483648.0 => n as i32,
                    _ => break,
                };
                at!(sp - 1) = Value::Integer(v);
                ip += 1;
            }
            Op::CoerceD => {
                at!(sp - 1) = Value::Number(num!(at!(sp - 1)));
                ip += 1;
            }
            Op::IncLocalI { index } => {
                let Value::Integer(n) = at!(*index as usize) else { break };
                at!(*index as usize) = Value::Integer(n.wrapping_add(1));
                ip += 1;
            }
            Op::DecLocalI { index } => {
                let Value::Integer(n) = at!(*index as usize) else { break };
                at!(*index as usize) = Value::Integer(n.wrapping_sub(1));
                ip += 1;
            }
            Op::IncrementI => {
                let Value::Integer(n) = at!(sp - 1) else { break };
                at!(sp - 1) = Value::Integer(n.wrapping_add(1));
                ip += 1;
            }
            Op::DecrementI => {
                let Value::Integer(n) = at!(sp - 1) else { break };
                at!(sp - 1) = Value::Integer(n.wrapping_sub(1));
                ip += 1;
            }
            Op::NegateI => {
                let Value::Integer(n) = at!(sp - 1) else { break };
                at!(sp - 1) = Value::Integer(n.wrapping_neg());
                ip += 1;
            }
            Op::BitNot => {
                let Value::Integer(n) = at!(sp - 1) else { break };
                at!(sp - 1) = Value::Integer(!n);
                ip += 1;
            }
            Op::AddI => int2!(|a: i32, b: i32| a.wrapping_add(b)),
            Op::SubtractI => int2!(|a: i32, b: i32| a.wrapping_sub(b)),
            Op::MultiplyI => int2!(|a: i32, b: i32| a.wrapping_mul(b)),
            Op::BitAnd => int2!(|a: i32, b: i32| a & b),
            Op::BitOr => int2!(|a: i32, b: i32| a | b),
            Op::BitXor => int2!(|a: i32, b: i32| a ^ b),
            Op::LShift => int2!(|a: i32, b: i32| a << (b & 0x1f)),
            Op::RShift => int2!(|a: i32, b: i32| a >> (b & 0x1f)),
            Op::Negate => {
                at!(sp - 1) = Value::Number(-num!(at!(sp - 1)));
                ip += 1;
            }
            Op::Add { .. } => {
                let v = match (at!(sp - 2), at!(sp - 1)) {
                    (Value::Integer(a), Value::Integer(b)) => match a.checked_add(b) {
                        Some(r) => Value::Integer(r),
                        None => Value::Number((a as i64 + b as i64) as f64),
                    },
                    (a, b) => Value::Number(num!(a) + num!(b)),
                };
                sp -= 1;
                at!(sp - 1) = v;
                ip += 1;
            }
            Op::Subtract { .. } => {
                let v = match (at!(sp - 2), at!(sp - 1)) {
                    (Value::Integer(a), Value::Integer(b)) => match a.checked_sub(b) {
                        Some(r) => Value::Integer(r),
                        None => Value::Number((a as i64 - b as i64) as f64),
                    },
                    (a, b) => Value::Number(num!(a) - num!(b)),
                };
                sp -= 1;
                at!(sp - 1) = v;
                ip += 1;
            }
            Op::Multiply => {
                let v = match (at!(sp - 2), at!(sp - 1)) {
                    (Value::Integer(a), Value::Integer(b)) if a.checked_mul(b).is_some() => {
                        Value::Integer(a.wrapping_mul(b))
                    }
                    (a, b) => Value::Number(num!(a) * num!(b)),
                };
                sp -= 1;
                at!(sp - 1) = v;
                ip += 1;
            }
            Op::Divide => {
                let v = Value::Number(num!(at!(sp - 2)) / num!(at!(sp - 1))).try_promote_number();
                sp -= 1;
                at!(sp - 1) = v;
                ip += 1;
            }
            Op::Modulo => {
                let v = Value::Number(crate::ecma_conversions::wiiflash_rem(num!(at!(sp - 2)), num!(at!(sp - 1))));
                sp -= 1;
                at!(sp - 1) = v;
                ip += 1;
            }
            Op::Equals => cmp!(0),
            Op::StrictEquals => cmp!(1),
            Op::LessThan => cmp!(2),
            Op::LessEquals => cmp!(3),
            Op::GreaterThan => cmp!(4),
            Op::GreaterEquals => cmp!(5),
            Op::M127CmpIf { cmp, jump_if, offset } => {
                let Some(t) = compare(*cmp, at!(sp - 2), at!(sp - 1)) else { break };
                tick!();
                sp -= 2;
                goto!(t == *jump_if, offset, 2);
            }
            Op::M127NullIf { jump_if, offset } => {
                let t = match at!(sp - 1) {
                    Value::Null | Value::Undefined => true,
                    Value::Integer(_) | Value::Number(_) | Value::Bool(_) | Value::String(_) => false,
                    Value::Object(o)
                        if crate::wiiflash_m128::nullobj()
                            && o.as_xml_object().is_none()
                            && o.as_xml_list_object().is_none() =>
                    {
                        false
                    }
                    _ => break,
                };
                tick!();
                sp -= 1;
                goto!(t == *jump_if, offset, 3);
            }
            Op::M155DupIf { jump_if, pop_next, pop_taken, offset } => {
                tick!();
                if at!(sp - 1).coerce_to_boolean() == *jump_if {
                    sp -= *pop_taken as usize;
                    ip = *offset;
                } else {
                    sp -= *pop_next as usize;
                    ip += 2 + *pop_next as usize;
                }
            }
            Op::M1551LocalGetter { local, index } => {
                let v = at!(*local as usize);
                match crate::avm2::m155_native::field(v, *index as usize) {
                    Some(v) => {
                        at!(sp) = v;
                        ip += 2;
                    }
                    None => {
                        at!(sp) = v;
                        ip += 1;
                    }
                }
                sp += 1;
            }
            Op::M1551VecGet { .. } => {
                let Some(Op::Coerce { class }) = code.get(ip + 1) else { break };
                let Some(v) = crate::avm2::m155_native::element(at!(sp - 2), at!(sp - 1), *class) else { break };
                sp -= 1;
                at!(sp - 1) = v;
                ip += 2;
            }
            Op::M1551NotIf { jump_if, offset } => {
                tick!();
                sp -= 1;
                goto!(at!(sp).coerce_to_boolean() == *jump_if, offset, 4);
            }
            Op::M155LocalLocalSlot { a, b, slot } => {
                let Value::Object(o) = at!(*b as usize) else { break };
                at!(sp) = at!(*a as usize);
                at!(sp + 1) = o.get_slot(*slot as usize);
                sp += 2;
                ip += 3;
            }
            Op::M155GlobalSlot { is_type: false, slot, script } => {
                let Some(g) = script.m155_ready_globals() else { break };
                at!(sp) = g.get_slot(*slot as usize);
                sp += 1;
                ip += 2;
            }
            Op::M155IfSlot { jump_if, local, slot, offset } => {
                let Value::Object(o) = at!(*local as usize) else { break };
                tick!();
                goto!(o.get_slot(*slot as usize).coerce_to_boolean() == *jump_if, offset, 3);
            }
            Op::M155IfLocal { jump_if, local, offset } => {
                tick!();
                goto!(at!(*local as usize).coerce_to_boolean() == *jump_if, offset, 2);
            }
            Op::M125IfLocalTrue { local, offset } => {
                tick!();
                goto!(at!(*local as usize).coerce_to_boolean(), offset, 3);
            }
            Op::M125IfLocalFalse { local, offset } => {
                tick!();
                goto!(!at!(*local as usize).coerce_to_boolean(), offset, 3);
            }
            Op::M125IfPopTrue { offset } => {
                tick!();
                sp -= 1;
                goto!(at!(sp).coerce_to_boolean(), offset, 2);
            }
            Op::M125IfPopFalse { offset } => {
                tick!();
                sp -= 1;
                goto!(!at!(sp).coerce_to_boolean(), offset, 2);
            }
            Op::IfTrue { offset } => {
                tick!();
                sp -= 1;
                goto!(at!(sp).coerce_to_boolean(), offset, 1);
            }
            Op::IfFalse { offset } => {
                tick!();
                sp -= 1;
                goto!(!at!(sp).coerce_to_boolean(), offset, 1);
            }
            Op::Jump { offset } => {
                tick!();
                ip = *offset;
            }
            Op::PopJump { offset } => {
                tick!();
                sp -= 1;
                ip = *offset;
            }
            Op::GetScriptGlobals { script } => match script.m155_ready_globals() {
                Some(g) => push!(Value::Object(g)),
                None => break,
            },
            Op::GetPropertyFast { .. } => {
                let (Value::Object(o), name @ (Value::Integer(_) | Value::Number(_))) = (at!(sp - 2), at!(sp - 1)) else {
                    break;
                };
                let Some(v) = name.try_as_index().and_then(|i| o.get_index_property(i)) else { break };
                sp -= 1;
                at!(sp - 1) = v;
                ip += 1;
            }
            Op::CallMethod { index, num_args, push_return_value } => {
                if *num_args == 0
                    && *push_return_value
                    && let Some(v) = crate::avm2::m155_native::field(at!(sp - 1), *index)
                {
                    at!(sp - 1) = v;
                    ip += 1;
                    continue;
                }
                let base = sp - *num_args as usize;
                // SAFETY: the operands are initialised (see above)
                let args = unsafe { std::slice::from_raw_parts(d.add(base), *num_args as usize) };
                let args = FunctionArgs::from_slice(args);
                let Some(v) = crate::avm2::m155_native::leaf(at!(base - 1), *index, &args, act) else { break };
                sp = base - 1;
                if *push_return_value {
                    at!(sp) = v;
                    sp += 1;
                }
                ip += 1;
            }
            // (natives that get by with any activation: `[Ruffle(FastCall)]`; the interpreter passes its own)
            Op::CallNative { method, num_args, push_return_value } => {
                let base = sp - *num_args as usize;
                let receiver = at!(base - 1);
                if matches!(receiver, Value::Null | Value::Undefined) {
                    break;
                }
                // SAFETY: the operands are initialised (see above)
                let args = unsafe { std::slice::from_raw_parts(d.add(base), *num_args as usize) };
                let v = method(act, receiver, FunctionArgs::from_slice(args)).expect("FastCall methods should not return Err");
                sp = base - 1;
                if *push_return_value {
                    at!(sp) = v;
                    sp += 1;
                }
                ip += 1;
            }
            Op::ReturnValue { return_type } => {
                let v = at!(sp - 1);
                if let Some(class) = return_type {
                    let exact = match v {
                        Value::Integer(_) => class.is_builtin_int(),
                        Value::Number(_) => class.is_builtin_number(),
                        Value::Bool(_) => class.is_builtin_boolean(),
                        _ => false,
                    };
                    if !exact {
                        break;
                    }
                }
                *act.context.actions_since_timeout_check = tc;
                m::SMALL_DONE.add(1);
                method.m155_done();
                return Some(Ok(v));
            }
            Op::ReturnVoid { return_type } => {
                if return_type.is_some_and(|c| !c.is_builtin_void()) {
                    break;
                }
                *act.context.actions_since_timeout_check = tc;
                m::SMALL_DONE.add(1);
                method.m155_done();
                return Some(Ok(Value::Undefined));
            }
            _ => break,
        }
    }
    // The interpreter goes on here. (Its own start-of-method count is already in `tc`.)
    *act.context.actions_since_timeout_check = tc;
    m::SMALL_LEFT.add(1);
    #[cfg(not(target_os = "rvl-ios"))] // PC diagnostics: where calls leave
    if m::small_log() {
        println!("m155 left {} at {ip}: {:?}", method.wiiflash_label(), code[ip]);
    }
    method.m155_left_early();
    // SAFETY: locals and operands below sp are initialised
    let values = unsafe { std::slice::from_raw_parts(d, sp) };
    Some(resume(method, plan, scope, bound_superclass, act, values, ip))
}

/// The ordinary activation for a call that `run` started: `values` = locals and operands, `ip` = the next operation.
#[inline(never)]
fn resume<'gc>(
    method: Method<'gc>,
    plan: u32,
    scope: ScopeChain<'gc>,
    bound_superclass: Option<ClassObject<'gc>>,
    act: &mut Activation<'_, 'gc>,
    values: &[Value<'gc>],
    ip: usize,
) -> Result<Value<'gc>, Error<'gc>> {
    let mc = act.gc();
    let caller_dxns = act.default_xml_namespace();
    let frame_size = (plan & 0xfff) as usize;
    let stack = act.context.avm2.stack;
    let frame = stack.get_frame_init(frame_size, 0);
    let mut activation = Activation::from_nothing(act.context);
    activation.m155_init_resumed(
        method,
        scope,
        values,
        frame,
        bound_superclass,
        caller_dxns,
        ((plan >> 12) & 0x3ff) as usize,
        plan & (1 << 28) != 0,
    );
    activation.context.avm2.push_call(mc, method);
    let result = activation.run_actions_at(method, ip, false);
    activation.cleanup();
    activation.context.avm2.pop_call(mc);
    result
}
