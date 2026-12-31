//! WiiFlash Mission 155 (D1): lean calls of small native methods.
//!
//! The ordinary native call sets up a stack frame, an `Activation`, coerced argument copies and a call stack entry.
//! For the methods below none of that can be observed: they never return an error, never call ActionScript, and use of
//! the activation they get only its context. (The same contract as upstream's `[Ruffle(FastCall)]`, which the optimizer
//! only uses when the receiver's class is final. Those methods are included.) Everything else about the call stays:
//! method lookup through the vtable, argument count and types.
use crate::avm2::activation::Activation;
use crate::avm2::function::FunctionArgs;
use crate::avm2::globals::flash::display::display_object as d;
use crate::avm2::error::Error;
use crate::avm2::method::{Method, MethodKind, NativeMethodImpl};
use crate::avm2::object::TObject as _;
use crate::avm2::value::Value;

/// Methods that satisfy the contract (each body checked, Mission 155).
const LEAN: &[NativeMethodImpl] = &[
    d::get_x, d::set_x, d::get_y, d::set_y,
    d::get_width, d::get_height,
    d::get_scale_x, d::set_scale_x, d::get_scale_y, d::set_scale_y,
    d::get_alpha, d::set_alpha,
    d::get_visible, // not set_visible: hiding an object drops its focus, which can run ActionScript
    d::get_rotation, d::set_rotation,
    d::get_parent, d::get_root, d::get_stage, d::get_name,
    d::get_mouse_x, d::get_mouse_y,
];

/// Asked once per method, when it is loaded.
pub fn lean(m: NativeMethodImpl) -> bool {
    LEAN.iter().any(|f| std::ptr::fn_addr_eq(*f, m))
}

/// WiiFlash Mission 155 (D12): `receiver.method(args)` when that is one of the natives above; None = nothing was done.
#[inline]
pub fn leaf<'gc>(
    receiver: Value<'gc>,
    index: usize,
    args: &FunctionArgs<'_, 'gc>,
    activation: &mut Activation<'_, 'gc>,
) -> Option<Value<'gc>> {
    let Value::Object(object) = receiver else { return None };
    let method = object.vtable().get_full_method(index)?.method;
    let MethodKind::Native { native_method, m155_lean: true, .. } = method.method_kind() else { return None };
    if object.get_bound_method(index).is_some() {
        return None;
    }
    call(method, *native_method, receiver, args, activation)
}

/// WiiFlash Mission 155.1 (E3): `receiver.method()` when the method only returns a slot of its object (a getter): the
/// slot is read here, without a call. Super Mario Crossover asks 770 blocks per moving character this way.
#[inline(always)]
pub fn field<'gc>(receiver: Value<'gc>, index: usize) -> Option<Value<'gc>> {
    let Value::Object(object) = receiver else { return None };
    object.vtable().get_full_method(index)?.method.m1551_field(object)
}

/// WiiFlash Mission 155.1 (E3): `vector[index]` for a Vector.<class>. Its elements were converted to `class` when they
/// were stored, so reading them as `class` needs no check. None = not that simple, nothing was done.
#[inline(always)]
pub fn element<'gc>(object: Value<'gc>, index: Value<'gc>, class: crate::avm2::class::Class<'gc>) -> Option<Value<'gc>> {
    let (Value::Object(object), Value::Integer(index)) = (object, index) else { return None };
    let storage = object.as_vector_storage()?;
    if index < 0 || storage.value_type() != Some(class) {
        return None;
    }
    // (numbers and strings: the ordinary way)
    storage.get_optional(index as usize).filter(|v| matches!(v, Value::Object(_) | Value::Null))
}

/// WiiFlash Mission 155 (D11): `receiver.method(args)` for the two kinds of calls without an activation: a small native
/// without arguments (`x`, `width`, ...) and a small ActionScript method (m155_lean.rs). The same steps as
/// `Value::call_method_with_args` and `exec`; None = nothing was done, the general call decides.
#[inline]
pub fn direct<'gc>(
    receiver: Value<'gc>,
    index: usize,
    args: &FunctionArgs<'_, 'gc>,
    activation: &mut Activation<'_, 'gc>,
) -> Option<Result<Value<'gc>, Error<'gc>>> {
    use crate::wiiflash_m155 as m;
    let Value::Object(object) = receiver else { return None };
    let full = object.vtable().get_full_method(index)?;
    let method = full.method;
    match method.method_kind() {
        MethodKind::Native { native_method, m155_lean: true, .. } => {
            if args.len() != 0
                || !m::lean_native()
                || !method.signature().is_empty()
                || !method.m155_resolved()
                || method.is_variadic()
                || object.get_bound_method(index).is_some()
            {
                return None;
            }
            m::LEAN_CALLS.add(1);
            Some(native_method(activation, receiver, FunctionArgs::empty()))
        }
        MethodKind::Bytecode { .. } => {
            let plan = method.m131_plan();
            if !method.m155_small()
                || plan == 0
                || !m::small_calls()
                || !crate::wiiflash_m129::m131_call()
                || args.len() != ((plan >> 22) & 0x3f) as usize
                || method.needs_arguments_object()
                || object.get_bound_method(index).is_some()
                || crate::wiiflash_profile::m99_stack_low()
            {
                return None;
            }
            crate::avm2::m155_lean::run(method, plan, full.scope(), receiver, full.super_class_obj, args, activation)
        }
        _ => None,
    }
}

/// The call, or None when it needs the ordinary path (switch off, other argument count, an argument that needs more
/// than Integer -> Number, `...rest`, signature not resolved yet).
#[inline]
pub fn call<'gc>(
    method: Method<'gc>,
    f: NativeMethodImpl,
    receiver: Value<'gc>,
    args: &FunctionArgs<'_, 'gc>,
    activation: &mut Activation<'_, 'gc>,
) -> Option<Value<'gc>> {
    use crate::wiiflash_m155 as m;
    if !m::lean_native() {
        return None;
    }
    let n = args.len();
    if n != method.signature().len() || n > 4 || !method.m155_resolved() || method.is_variadic() {
        return None;
    }
    m::LEAN_CALLS.add(1);
    if n == 0 {
        return f(activation, receiver, FunctionArgs::empty()).ok();
    }
    let mut copy = [Value::Undefined; 4];
    for (i, p) in method.resolved_param_config().iter().enumerate() {
        let arg = args.get_at(i);
        copy[i] = match p.param_type {
            None => arg,
            Some(class) => match arg {
                Value::Integer(_) if class.is_builtin_int() => arg,
                Value::Integer(v) if class.is_builtin_number() => Value::Number(v as f64),
                Value::Number(_) if class.is_builtin_number() => arg,
                Value::Bool(_) if class.is_builtin_boolean() => arg,
                _ => return None,
            },
        };
    }
    f(activation, receiver, FunctionArgs::from_slice(&copy[..n])).ok()
}
