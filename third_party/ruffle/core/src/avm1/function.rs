//! Code relating to executable functions + calling conventions.

use super::NativeObject;
use crate::avm1::activation::Activation;
use crate::avm1::error::Error;
use crate::avm1::object::super_object::SuperObject;
use crate::avm1::object_reference::MovieClipReference;
use crate::avm1::property::Attribute;
use crate::avm1::property_decl::PropertyOrder;
use crate::avm1::scope::Scope;
use crate::avm1::value::Value;
use crate::avm1::{ArrayBuilder, Object};
use crate::display_object::TDisplayObject;
use crate::string::{AvmString, StringContext, SwfStrExt as _};
use crate::tag_utils::SwfSlice;
use gc_arena::{Collect, Gc, Mutation, barrier::unlock, lock::Lock};
use ruffle_macros::istr;
use std::{borrow::Cow, cell::Cell, num::NonZeroU8};
use swf::{SwfStr, avm1::types::FunctionFlags};

/// Represents a function defined in Ruffle's code.
pub type NativeFunction = for<'gc> fn(
    &mut Activation<'_, 'gc>,
    Object<'gc>,
    &[Value<'gc>],
) -> Result<Value<'gc>, Error<'gc>>;

/// Represents a function defined in Ruffle's code, compatible with ASnative.
pub type TableNativeFunction = for<'gc> fn(
    &mut Activation<'_, 'gc>,
    Object<'gc>,
    &[Value<'gc>],
    u16,
) -> Result<Value<'gc>, Error<'gc>>;

/// Indicates the reason for an execution
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ExecutionReason {
    /// This execution is a "normal" function call from ActionScript bytecode.
    FunctionCall,

    /// This execution is a "normal" constructor call from ActionScript bytecode.
    ConstructorCall,

    /// This execution is a property call, such as a getter, a setter, or
    /// a watcher call.
    PropertyCall { property_id: u32 },

    /// This execution is a "special" internal function call from the player,
    /// such as `toString` or event handlers.
    Special,
}

/// Represents a function defined in the AVM1 runtime, either through
/// `DefineFunction` or `DefineFunction2`.
#[derive(Clone, Collect)]
#[collect(no_drop)]
pub struct Avm1Function<'gc> {
    /// The file format version of the SWF that generated this function.
    swf_version: u8,

    /// A reference to the underlying SWF data.
    data: SwfSlice,

    /// The name of the function, if not anonymous.
    name: Option<AvmString<'gc>>,

    /// The number of registers to allocate for this function's private register
    /// set. Any register beyond this ID will be served from the global one.
    register_count: u8,

    /// The parameters of the function.
    params: Vec<Param<'gc>>,

    /// The scope the function was born into.
    scope: Gc<'gc, Scope<'gc>>,

    /// The constant pool the function executes with.
    constant_pool: Gc<'gc, Vec<Value<'gc>>>,

    /// The base movie clip that the function was defined on.
    /// This is the movie clip that contains the bytecode.
    base_clip: MovieClipReference<'gc>,

    /// The flags that define the preloaded registers of the function.
    #[collect(require_static)]
    flags: FunctionFlags,

    /// WiiFlash Mission 63: may calls reuse one kept local scope (static filter, see `wiiflash_m63_scan`).
    #[collect(require_static)]
    wiiflash_m63_eligible: bool,

    /// WiiFlash Mission 63: 0 = free, 1 = in use by a call, 2 = stopped (the locals object was touched).
    #[collect(require_static)]
    wiiflash_m63_state: Cell<u8>,

    /// WiiFlash Mission 63: the kept local scope (made on the first qualifying call).
    wiiflash_m63_scope: Lock<Option<Gc<'gc, Scope<'gc>>>>,

    /// WiiFlash Mission 109: why the M63 filter refused this function (0 = eligible; counter index; scan op).
    #[collect(require_static)]
    wiiflash_m109_why: (u8, u8),

    /// WiiFlash Mission 109: kept-scope filter with SetVariable accepted (see `wiiflash_m109_scan_op`).
    #[collect(require_static)]
    wiiflash_m109_eligible: bool,
    /// WiiFlash Mission 109 (m109-locals-off.txt): eligible for a kept scope except that the flags define `arguments`
    /// and/or `super` as locals; after the call the kept locals must hold exactly those (then they are removed).
    wiiflash_m109_locals: bool,
}

/// WiiFlash Mission 63: false if the declared body contains an action that can store into or capture a local scope.
fn wiiflash_m63_scan(code: &[u8]) -> bool {
    wiiflash_m109_scan_op(code, false).is_none()
}

#[cfg(test)]
pub(super) fn wiiflash_m109_test_scan(code: &[u8], allow: bool) -> Option<u8> {
    wiiflash_m109_scan_op(code, allow)
}

/// WiiFlash Mission 109: the first opcode `wiiflash_m63_scan` refuses (0xff when the body is cut short), or None.
/// `allow_set_variable`: SetVariable (0x1d), SetTarget (0x8b) and SetTarget2 (0x20) are accepted (m109-call-off.txt =
/// refused as in M63). SetVariable cannot
/// store into the kept local scope while it is untouched: `Scope::set` stores into a Local scope only when it already
/// has the name (`has_property`), and an untouched scope is an empty plain object without prototype, so the value goes
/// to an outer scope exactly as with a fresh scope; slash/dot paths resolve objects and never define on the local
/// scope either. Whatever touches the scope anyway is caught by the unchanged after-call `wiiflash_m63_untouched` test,
/// which retires the kept scope for good, as in M63. The scope object itself never escapes (no closure, `with` target,
/// or catch here: DefineFunction/2, With, Try stay refused).
fn wiiflash_m109_scan_op(code: &[u8], allow_set_variable: bool) -> Option<u8> {
    let mut i = 0;
    while i < code.len() {
        let op = code[i];
        if allow_set_variable && op == 0x1d {
            i += 1;
            continue;
        }
        // SetTarget (0x8b) / SetTarget2 (0x20): `Scope::new_target_scope` makes a copy of the local scope that shares its
        // locals object and lives only in this activation (nothing here can capture it), so the locals object is
        // reached exactly as before and any write to it is still caught by the after-call test.
        if allow_set_variable && (op == 0x8b || op == 0x20) {
            if op == 0x20 {
                i += 1;
            } else {
                let Some(len) = code.get(i + 1..i + 3) else { return Some(0xff) };
                i += 3 + u16::from_le_bytes([len[0], len[1]]) as usize;
            }
            continue;
        }
        // DefineLocal, DefineLocal2, DefineFunction, DefineFunction2, With, Try, SetVariable, Delete, Delete2,
        // SetTarget, SetTarget2, Call
        if matches!(op, 0x3c | 0x41 | 0x9b | 0x8e | 0x94 | 0x8f | 0x1d | 0x3a | 0x3b | 0x8b | 0x20 | 0x9e) {
            return Some(op);
        }
        if op >= 0x80 {
            let Some(len) = code.get(i + 1..i + 3) else { return Some(0xff) };
            i += 3 + u16::from_le_bytes([len[0], len[1]]) as usize;
        } else {
            i += 1;
        }
    }
    None
}

impl<'gc> Avm1Function<'gc> {
    /// Construct a function from a DefineFunction2 action.
    pub fn from_swf_function(
        gc_context: &Mutation<'gc>,
        swf_version: u8,
        actions: SwfSlice,
        swf_function: swf::avm1::types::DefineFunction2,
        scope: Gc<'gc, Scope<'gc>>,
        constant_pool: Gc<'gc, Vec<Value<'gc>>>,
        base_clip: MovieClipReference<'gc>,
    ) -> Self {
        let encoding = SwfStr::encoding_for_version(swf_version);
        let name = if swf_function.name.is_empty() {
            None
        } else {
            Some(AvmString::new(
                gc_context,
                swf_function.name.decode(encoding),
            ))
        };

        let params = swf_function
            .params
            .iter()
            .map(|p| Param {
                register: p.register_index,
                name: AvmString::new(gc_context, p.name.decode(encoding)),
            })
            .collect();

        let flags = swf_function.flags;
        let wiiflash_m63_eligible = crate::wiiflash_profile::m63_fast()
            && swf_function.params.iter().all(|p| p.register_index.is_some())
            && flags.intersects(FunctionFlags::PRELOAD_ARGUMENTS | FunctionFlags::SUPPRESS_ARGUMENTS)
            && flags.intersects(FunctionFlags::PRELOAD_SUPER | FunctionFlags::SUPPRESS_SUPER)
            && wiiflash_m63_scan(swf_function.actions);

        let wiiflash_m109_why = if !swf_function.params.iter().all(|p| p.register_index.is_some()) {
            (crate::wiiflash_m109::NE_PARAMS as u8, 0)
        } else if !flags.intersects(FunctionFlags::PRELOAD_ARGUMENTS | FunctionFlags::SUPPRESS_ARGUMENTS) {
            (crate::wiiflash_m109::NE_ARGS as u8, 0)
        } else if !flags.intersects(FunctionFlags::PRELOAD_SUPER | FunctionFlags::SUPPRESS_SUPER) {
            (crate::wiiflash_m109::NE_SUPER as u8, 0)
        } else if let Some(op) = wiiflash_m109_scan_op(swf_function.actions, false) {
            // the opcode the M109 scan refuses (0 = only SetVariable, which M109 accepts)
            (crate::wiiflash_m109::NE_SCAN as u8, wiiflash_m109_scan_op(swf_function.actions, true).unwrap_or(op & 0))
        } else {
            (0, 0)
        };
        // WiiFlash Mission 109: the M63 filter with SetVariable accepted (used while m109-call is on).
        let wiiflash_m109_eligible = crate::wiiflash_profile::m63_fast()
            && wiiflash_m109_why.0 as usize != crate::wiiflash_m109::NE_PARAMS
            && wiiflash_m109_why.0 as usize != crate::wiiflash_m109::NE_ARGS
            && wiiflash_m109_why.0 as usize != crate::wiiflash_m109::NE_SUPER
            && wiiflash_m109_scan_op(swf_function.actions, true).is_none();
        // Exactness of reusing such a kept scope: the scan refuses everything that could capture or enumerate the locals
        // object (nested functions, with, DefineLocal, Delete, ...), so it is reachable only by name lookups in this
        // activation; it starts each call empty with the same keys defined in the same order as a fresh one.
        let wiiflash_m109_locals = crate::wiiflash_profile::m63_fast()
            && (wiiflash_m109_why.0 as usize == crate::wiiflash_m109::NE_ARGS
                || wiiflash_m109_why.0 as usize == crate::wiiflash_m109::NE_SUPER)
            && wiiflash_m109_scan_op(swf_function.actions, true).is_none();
        Avm1Function {
            wiiflash_m109_why,
            wiiflash_m109_eligible,
            wiiflash_m109_locals,
            swf_version,
            data: actions,
            name,
            register_count: swf_function.register_count,
            params,
            scope,
            constant_pool,
            base_clip,
            flags,
            wiiflash_m63_eligible,
            wiiflash_m63_state: Cell::new(0),
            wiiflash_m63_scope: Lock::new(None),
        }
    }

    pub fn swf_version(&self) -> u8 {
        self.swf_version
    }

    pub fn name(&self) -> Option<AvmString<'gc>> {
        self.name
    }

    pub fn scope(&self) -> Gc<'gc, Scope<'gc>> {
        self.scope
    }

    pub fn register_count(&self) -> u8 {
        self.register_count
    }

    fn debug_string_for_call(
        &self,
        activation: &mut Activation<'_, 'gc>,
        name: ExecutionName<'gc>,
        args: &[Value<'gc>],
    ) -> String {
        let mut result = match self.name.map(ExecutionName::Dynamic).unwrap_or(name) {
            ExecutionName::Static(n) => n.to_owned(),
            ExecutionName::Dynamic(n) => n.to_utf8_lossy().into_owned(),
        };
        result.push('(');
        for i in 0..args.len() {
            let arg_type = args.get(i).unwrap().type_of(activation);
            result.push_str(&arg_type.to_string());

            if i < args.len() - 1 {
                result.push_str(", ");
            }
        }
        result.push(')');
        result
    }

    fn load_this(&self, frame: &mut Activation<'_, 'gc>, this: Value<'gc>, preload_r: &mut u8) {
        let preload = self.flags.contains(FunctionFlags::PRELOAD_THIS);
        let suppress = self.flags.contains(FunctionFlags::SUPPRESS_THIS);

        if preload {
            // The register is set to undefined if both flags are set.
            let this = if suppress { Value::Undefined } else { this };
            frame.set_local_register(*preload_r, this);
            *preload_r += 1;
        }
    }

    fn load_arguments(
        &self,
        frame: &mut Activation<'_, 'gc>,
        args: &[Value<'gc>],
        caller: Option<Object<'gc>>,
        preload_r: &mut u8,
    ) {
        let preload = self.flags.contains(FunctionFlags::PRELOAD_ARGUMENTS);
        let suppress = self.flags.contains(FunctionFlags::SUPPRESS_ARGUMENTS);

        if suppress && !preload {
            return;
        }

        crate::wiiflash_m109::count(crate::wiiflash_m109::ARGS);
        let arguments = ArrayBuilder::new(frame).with(args.iter().cloned());

        arguments.define_value(
            frame.gc(),
            istr!(frame, "callee"),
            frame.callee.unwrap().into(),
            Attribute::DONT_ENUM,
        );

        arguments.define_value(
            frame.gc(),
            istr!(frame, "caller"),
            caller.map(Value::from).unwrap_or(Value::Null),
            Attribute::DONT_ENUM,
        );

        let arguments = Value::from(arguments);

        // Contrarily to `this` and `super`, setting both flags is equivalent to just setting `preload`.
        if preload {
            frame.set_local_register(*preload_r, arguments);
            *preload_r += 1;
        } else {
            frame.force_define_local(istr!(frame, "arguments"), arguments);
        }
    }

    fn load_super(
        &self,
        frame: &mut Activation<'_, 'gc>,
        this: Option<Object<'gc>>,
        depth: u8,
        preload_r: &mut u8,
    ) {
        let preload = self.flags.contains(FunctionFlags::PRELOAD_SUPER);
        let suppress = self.flags.contains(FunctionFlags::SUPPRESS_SUPER);

        // TODO: `super` should only be defined if this was a method call (depth > 0?)
        // `f[""]()` emits a CallMethod op, causing `this` to be undefined, but `super` is a function; what is it?
        let zuper = this.filter(|_| !suppress).map(|this| {
            crate::wiiflash_m109::count(crate::wiiflash_m109::SUPER);
            let zuper = NativeObject::Super(SuperObject::new(this, depth));
            Object::new_with_native(frame.strings(), None::<Value<'_>>, zuper).into()
        });

        if preload {
            // The register is set to undefined if both flags are set.
            frame.set_local_register(*preload_r, zuper.unwrap_or(Value::Undefined));
            *preload_r += 1;
        } else if let Some(zuper) = zuper {
            frame.force_define_local(istr!(frame, "super"), zuper);
        }
    }

    fn load_root(&self, frame: &mut Activation<'_, 'gc>, preload_r: &mut u8) {
        if self.flags.contains(FunctionFlags::PRELOAD_ROOT) {
            let root = frame.base_clip().avm1_root().object1_or_undef();
            frame.set_local_register(*preload_r, root);
            *preload_r += 1;
        }
    }

    fn load_parent(&self, frame: &mut Activation<'_, 'gc>, preload_r: &mut u8) {
        if self.flags.contains(FunctionFlags::PRELOAD_PARENT) {
            // If _parent is undefined (because this is a root timeline), it actually does not get pushed,
            // and _global ends up incorrectly taking _parent's register.
            // See test for more info.
            if let Some(parent) = frame.base_clip().avm1_parent() {
                frame.set_local_register(*preload_r, parent.object1_or_undef());
                *preload_r += 1;
            }
        }
    }

    fn load_global(&self, frame: &mut Activation<'_, 'gc>, preload_r: &mut u8) {
        if self.flags.contains(FunctionFlags::PRELOAD_GLOBAL) {
            let global = frame.global_object();
            frame.set_local_register(*preload_r, global.into());
            *preload_r += 1;
        }
    }

    /// Execute the given function bytecode.
    #[expect(clippy::too_many_arguments)]
    fn exec(
        &self,
        gc_self: Gc<'gc, Avm1Function<'gc>>,
        name: ExecutionName<'gc>,
        activation: &mut Activation<'_, 'gc>,
        this: Value<'gc>,
        depth: u8,
        args: &[Value<'gc>],
        reason: ExecutionReason,
        callee: Object<'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let this_obj = match this {
            Value::Object(obj) => Some(obj),
            _ => None,
        };

        let target = activation.target_clip_or_root();
        let is_closure = activation.swf_version() >= 6;

        let this_do = this_obj
            .and_then(|this| this.as_display_object())
            .unwrap_or(target);

        let base_clip = if is_closure || reason == ExecutionReason::Special {
            self.base_clip
                .resolve_reference(activation)
                .map(|(_, _, dobj)| dobj)
                .unwrap_or(this_do)
        } else {
            this_do
        };
        let (swf_version, parent_scope) = if is_closure {
            // Function calls in a v6+ SWF are proper closures, and "close" over the scope that defined the function:
            // * Use the SWF version from the SWF that defined the function.
            // * Use the base clip from when the function was defined.
            // * Close over the scope from when the function was defined.
            (self.swf_version(), self.scope())
        } else {
            // Function calls in a v5 SWF are *not* closures, and will use the settings of
            // `this`, regardless of the function's origin:
            // * Use the SWF version of `this`.
            // * Use the base clip of `this`.
            // * Allocate a new scope using the given base clip. No previous scope is closed over.
            let swf_version = base_clip.swf_version().max(5);
            let base_clip_obj = base_clip.object1().unwrap();
            // TODO: It would be nice to avoid these extra Scope allocs.
            let scope = Gc::new(
                activation.gc(),
                Scope::new(
                    activation.global_scope(),
                    super::scope::ScopeClass::Target,
                    base_clip_obj,
                ),
            );
            (swf_version, scope)
        };

        let setup_before=crate::wiiflash_profile::enabled().then(||activation.gc().metrics().wiiflash_counters());
        crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_SCRIPT_CALL); let _setup=crate::wiiflash_profile::detail(crate::wiiflash_profile::CALL_SETUP);
        // WiiFlash Mission 63 (tools/patch_m63_scope.py): reuse the kept, untouched local scope when allowed.
        let m63_kept = if is_closure
            && (self.wiiflash_m63_eligible
                || (self.wiiflash_m109_eligible && crate::wiiflash_m109::call_on())
                || (self.wiiflash_m109_locals && crate::wiiflash_m109::locals_on()))
            && self.wiiflash_m63_state.get() == 0
            && crate::wiiflash_profile::m63_fast()
        {
            let kept = match self.wiiflash_m63_scope.get() {
                Some(kept) => kept,
                None => {
                    let kept = Gc::new(activation.gc(), Scope::new_local_scope(parent_scope, activation.gc()));
                    unlock!(Gc::write(activation.gc(), gc_self), Avm1Function, wiiflash_m63_scope).set(Some(kept));
                    kept
                }
            };
            self.wiiflash_m63_state.set(1);
            crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_M63_KEPT_SCOPE);
            Some(kept)
        } else {
            None
        };
        {
            use crate::wiiflash_m109 as m9;
            m9::count(m9::SCRIPT_CALLS);
            if m63_kept.is_some() {
                m9::count(m9::KEPT);
            } else {
                m9::count(m9::FRESH);
                if !is_closure {
                    m9::count(m9::V5);
                } else if !(self.wiiflash_m63_eligible
                    || (self.wiiflash_m109_eligible && crate::wiiflash_m109::call_on())
                    || (self.wiiflash_m109_locals && crate::wiiflash_m109::locals_on()))
                    && self.wiiflash_m109_why.0 != 0
                {
                    m9::count(self.wiiflash_m109_why.0 as usize);
                    if self.wiiflash_m109_why.0 as usize == m9::NE_SCAN {
                        m9::count_scan_op(self.wiiflash_m109_why.1);
                    }
                } else if self.wiiflash_m63_state.get() == 1 {
                    m9::count(m9::BUSY);
                } else if self.wiiflash_m63_state.get() == 2 {
                    m9::count(m9::RETIRED);
                }
            }
        }
        let child_scope = match m63_kept {
            Some(kept) => kept,
            None => Gc::new(
                activation.gc(),
                Scope::new_local_scope(parent_scope, activation.gc()),
            ),
        };

        // The caller is the previous callee.
        let arguments_caller = activation.callee;

        let name = if cfg!(any(feature = "avm_debug", feature = "tracy_avm")) {
            Cow::Owned(self.debug_string_for_call(activation, name, args))
        } else {
            Cow::Borrowed("[Anonymous]")
        };

        let is_this_inherited = self
            .flags
            .intersects(FunctionFlags::PRELOAD_THIS | FunctionFlags::SUPPRESS_THIS);
        let local_this = if is_this_inherited {
            activation.this_cell()
        } else {
            this
        };

        // WiiFlash Mission 71: up to 8 registers stay on the native stack (same values, no heap allocation).
        let local_registers: smallvec::SmallVec<[_; 8]> = (0..self.register_count())
            .map(|_| Cell::new(Value::Undefined))
            .collect();

        let max_recursion_depth = activation.context.avm1.max_recursion_depth();
        let mut frame = Activation::from_action(
            activation.context,
            activation.id.function(&name, reason, max_recursion_depth)?,
            swf_version,
            child_scope,
            self.constant_pool,
            base_clip,
            local_this,
            Some(callee),
            &local_registers,
        );

        // Local register #0 is always left free.
        let mut preload_r = 1;
        self.load_this(&mut frame, this, &mut preload_r);
        self.load_arguments(&mut frame, args, arguments_caller, &mut preload_r);
        self.load_super(&mut frame, this_obj, depth, &mut preload_r);
        self.load_root(&mut frame, &mut preload_r);
        self.load_parent(&mut frame, &mut preload_r);
        self.load_global(&mut frame, &mut preload_r);

        // Any unassigned args are set to undefined to prevent assignments from leaking to the parent scope (#2166)
        let args_iter = args
            .iter()
            .cloned()
            .chain(std::iter::repeat(Value::Undefined));

        //TODO: What happens if the argument registers clash with the
        //preloaded registers? What gets done last?
        for (param, value) in self.params.iter().zip(args_iter) {
            if let Some(register) = param.register {
                frame.set_local_register(register.get(), value);
            } else {
                frame.force_define_local(param.name, value);
            }
        }

        if let Some(before)=setup_before {crate::wiiflash_profile::setup_alloc(before,frame.gc().metrics().wiiflash_counters());}
        drop(_setup);
        let result = frame.run_actions_ref(&self.data); // Mission 140 (B): no SwfSlice clone per call
        if let Some(kept) = m63_kept {
            // Free again only while provably untouched; otherwise this function stops sharing for good.
            let reusable = if self.wiiflash_m109_locals && !self.wiiflash_m63_eligible && !self.wiiflash_m109_eligible {
                // The locals this call defined (load_arguments, then load_super), in that order.
                let mut names = smallvec::SmallVec::<[AvmString<'gc>; 2]>::new();
                if !self.flags.intersects(FunctionFlags::PRELOAD_ARGUMENTS | FunctionFlags::SUPPRESS_ARGUMENTS) {
                    names.push(istr!(&frame, "arguments"));
                }
                if !self.flags.intersects(FunctionFlags::PRELOAD_SUPER | FunctionFlags::SUPPRESS_SUPER) && this_obj.is_some() {
                    names.push(istr!(&frame, "super"));
                }
                let ok = kept.locals().wiiflash_m109_reset_locals(frame.gc(), &names);
                crate::wiiflash_m109::count(if ok { crate::wiiflash_m109::LOCALS_RESET } else { crate::wiiflash_m109::LOCALS_RETIRED });
                ok
            } else {
                kept.locals().wiiflash_m63_untouched()
            };
            self.wiiflash_m63_state.set(if reusable { 0 } else { 2 });
        }
        Ok(result?.value())
    }
}

#[derive(Debug, Clone, Collect)]
#[collect(no_drop)]
struct Param<'gc> {
    /// The register the argument will be preloaded into.
    ///
    /// If `register` is `None`, then this parameter will be stored in a named variable in the
    /// function activation and can be accessed using `GetVariable`/`SetVariable`.
    /// Otherwise, the parameter is loaded into a register and must be accessed with
    /// `Push`/`StoreRegister`.
    #[collect(require_static)]
    register: Option<NonZeroU8>,

    /// The name of the parameter.
    name: AvmString<'gc>,
}

/// Represents a function that can be defined in the Ruffle runtime or by the
/// AVM1 bytecode itself.
#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
enum Executable<'gc> {
    /// A function provided by the Ruffle runtime and implemented in Rust.
    Native(#[collect(require_static)] NativeFunction),

    TableNative {
        #[collect(require_static)]
        native: TableNativeFunction,
        index: u16,
    },

    /// ActionScript data defined by a previous `DefineFunction` or
    /// `DefineFunction2` action.
    Action(Gc<'gc, Avm1Function<'gc>>),
}

/// Indicates the default name to use for this execution in debug builds.
#[derive(Debug)]
pub enum ExecutionName<'gc> {
    Static(&'static str),
    Dynamic(AvmString<'gc>),
}

impl From<&'static str> for ExecutionName<'_> {
    fn from(string: &'static str) -> Self {
        ExecutionName::Static(string)
    }
}

impl<'gc> From<AvmString<'gc>> for ExecutionName<'gc> {
    fn from(string: AvmString<'gc>) -> Self {
        ExecutionName::Dynamic(string)
    }
}

#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
pub struct FunctionObject<'gc> {
    /// The code that will be invoked when this object is called.
    function: Executable<'gc>,
    /// The code that will be invoked when this object is constructed.
    ///
    /// If `None`, falls back to `function`.
    #[collect(require_static)]
    constructor: Option<NativeFunction>,
}

impl<'gc> FunctionObject<'gc> {
    /// Builds a new function object.
    ///
    /// `fn_proto` refers to the implicit proto of the function object, and the
    /// `prototype` refers to the explicit prototype of the function. If the
    /// prototype is present, it will be linked with the newly-created object.
    pub fn build(
        self,
        context: &StringContext<'gc>,
        fn_proto: Option<Value<'gc>>,
        prototype: Option<Object<'gc>>,
    ) -> Object<'gc> {
        let obj = Object::new(context, fn_proto);
        let native = NativeObject::Function(Gc::new(context.gc(), self));
        obj.set_native(context.gc(), native);

        if let Some(prototype) = prototype {
            prototype.define_value(
                context.gc(),
                istr!(context, "constructor"),
                Value::Object(obj),
                Attribute::DONT_ENUM,
            );
            obj.define_value(
                context.gc(),
                istr!(context, "prototype"),
                prototype.into(),
                Attribute::DONT_ENUM | Attribute::DONT_DELETE,
            );
        }

        obj
    }

    /// Builds a system class object with own properties inserted in the
    /// `order` selected by [`PropertyOrder`].
    pub fn build_class_object(
        self,
        context: &StringContext<'gc>,
        fn_proto: Object<'gc>,
        prototype: Object<'gc>,
        function_class: Object<'gc>,
        order: PropertyOrder,
    ) -> Object<'gc> {
        let obj = Object::new_without_proto(context.gc());
        let native = NativeObject::Function(Gc::new(context.gc(), self));
        obj.set_native(context.gc(), native);

        let attr = Attribute::DONT_ENUM | Attribute::DONT_DELETE;
        let define = |name: AvmString<'gc>, value: Value<'gc>| {
            obj.define_value(context.gc(), name, value, attr);
        };
        let constructor_name = istr!(context, "constructor");
        let proto_name = istr!(context, "__proto__");
        let prototype_name = istr!(context, "prototype");

        match order {
            PropertyOrder::PrototypeFirst => {
                define(prototype_name, prototype.into());
                define(constructor_name, function_class.into());
                define(proto_name, fn_proto.into());
                prototype.define_value(context.gc(), constructor_name, Value::Object(obj), attr);
            }
            PropertyOrder::PrototypeLast => {
                define(constructor_name, function_class.into());
                define(proto_name, fn_proto.into());
                prototype.define_value(context.gc(), constructor_name, Value::Object(obj), attr);
                define(prototype_name, prototype.into());
            }
        }

        obj
    }

    /// A function that does nothing.
    ///
    /// This can also serve as a no-op constructor.
    pub fn empty() -> Self {
        Self {
            function: Executable::Native(|_, _, _| Ok(Value::Undefined)),
            constructor: None,
        }
    }

    /// A function with AVM1 bytecode.
    pub fn bytecode(function: Gc<'gc, Avm1Function<'gc>>) -> Self {
        Self {
            function: Executable::Action(function),
            constructor: None,
        }
    }

    /// A function with a native executable.
    pub fn native(function: NativeFunction) -> Self {
        Self {
            function: Executable::Native(function),
            constructor: None,
        }
    }

    /// A function with a native executable, compatible with ASnative.
    pub fn table_native(native: TableNativeFunction, index: u16) -> Self {
        Self {
            function: Executable::TableNative { native, index },
            constructor: None,
        }
    }

    /// A native constructor.
    ///
    /// This differs from [`Self::native`] in two important ways:
    /// - When called through `new`, the return value will always become the result of the
    ///   operation. Native constructors should therefore generally return either `this`,
    ///   if the object was successfully constructed, or `undefined` if not.
    /// - When called as a normal function, `function` will be called instead of `constructor`;
    ///   if it is `None`, the return value will be `undefined`.
    pub fn constructor(constructor: NativeFunction, function: Option<NativeFunction>) -> Self {
        Self {
            function: Executable::Native(function.unwrap_or(|_, _, _| Ok(Value::Undefined))),
            constructor: Some(constructor),
        }
    }

    /// Execute the given code.
    ///
    /// This is fairly low-level; prefer using other call methods if possible.
    #[expect(clippy::too_many_arguments)]
    pub fn exec(
        self,
        name: ExecutionName<'gc>,
        activation: &mut Activation<'_, 'gc>,
        this: Value<'gc>,
        depth: u8,
        args: &[Value<'gc>],
        reason: ExecutionReason,
        callee: Object<'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        match self.function {
            Executable::Native(nf) => {
                crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_NATIVE_CALL); let _profile=crate::wiiflash_profile::detail(crate::wiiflash_profile::NATIVE);
                // TODO: Change NativeFunction to accept `this: Value`.
                let this = this.coerce_to_object_or_bare(activation)?;
                nf(activation, this, args)
            }
            Executable::TableNative { native, index } => {
                crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_NATIVE_CALL); let _profile=crate::wiiflash_profile::detail(crate::wiiflash_profile::NATIVE);
                // TODO: Change TableNativeFunction to accept `this: Value`.
                let this = this.coerce_to_object_or_bare(activation)?;
                native(activation, this, args, index)
            }
            Executable::Action(af) => af.exec(af, name, activation, this, depth, args, reason, callee),
        }
    }

    /// Execute the given code as a constructor.
    ///
    /// This is fairly low-level; prefer using other call methods if possible.
    #[expect(clippy::too_many_arguments)]
    pub fn exec_constructor(
        self,
        name: ExecutionName<'gc>,
        activation: &mut Activation<'_, 'gc>,
        this: Value<'gc>,
        depth: u8,
        args: &[Value<'gc>],
        reason: ExecutionReason,
        callee: Object<'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let constr = match self.constructor {
            Some(constr) => Executable::Native(constr),
            None => self.function,
        };
        match constr {
            Executable::Native(nf) => {
                crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_NATIVE_CALL); let _profile=crate::wiiflash_profile::detail(crate::wiiflash_profile::NATIVE);
                // TODO: Change NativeFunction to accept `this: Value`.
                let this = this.coerce_to_object_or_bare(activation)?;
                nf(activation, this, args)
            }
            Executable::TableNative { native, index } => {
                crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_NATIVE_CALL); let _profile=crate::wiiflash_profile::detail(crate::wiiflash_profile::NATIVE);
                // TODO: Change TableNativeFunction to accept `this: Value`.
                let this = this.coerce_to_object_or_bare(activation)?;
                native(activation, this, args, index)
            }
            Executable::Action(af) => af.exec(af, name, activation, this, depth, args, reason, callee),
        }
    }

    pub fn call(
        self,
        name: impl Into<ExecutionName<'gc>>,
        activation: &mut Activation<'_, 'gc>,
        callee: Object<'gc>,
        this: Value<'gc>,
        args: &[Value<'gc>],
    ) -> Result<Value<'gc>, Error<'gc>> {
        self.exec(
            name.into(),
            activation,
            this,
            0,
            args,
            ExecutionReason::FunctionCall,
            callee,
        )
    }

    pub fn construct_on_existing(
        self,
        activation: &mut Activation<'_, 'gc>,
        callee: Object<'gc>,
        this: Object<'gc>,
        args: &[Value<'gc>],
    ) -> Result<(), Error<'gc>> {
        Self::define_constructor_props(activation, this, callee.into());

        // Always ignore the constructor's return value.
        let _ = self.exec_constructor(
            ExecutionName::Static("[ctor]"),
            activation,
            this.into(),
            1,
            args,
            ExecutionReason::ConstructorCall,
            callee,
        )?;

        Ok(())
    }

    pub fn construct(
        self,
        activation: &mut Activation<'_, 'gc>,
        callee: Object<'gc>,
        args: &[Value<'gc>],
    ) -> Result<Value<'gc>, Error<'gc>> {
        let prototype = callee.prototype(activation);
        let this = Object::new(activation.strings(), prototype);

        Self::define_constructor_props(activation, this, callee.into());

        // Propagate the return value only for native constructors.
        let propagate = self.constructor.is_some();
        let ret = self.exec_constructor(
            ExecutionName::Static("[ctor]"),
            activation,
            this.into(),
            1,
            args,
            ExecutionReason::ConstructorCall,
            callee,
        )?;
        Ok(if propagate { ret } else { this.into() })
    }

    fn define_constructor_props(
        activation: &mut Activation<'_, 'gc>,
        this: Object<'gc>,
        callee: Value<'gc>,
    ) {
        this.define_value(
            activation.gc(),
            istr!("__constructor__"),
            callee,
            Attribute::DONT_ENUM,
        );
        if activation.swf_version() < 7 {
            this.define_value(
                activation.gc(),
                istr!("constructor"),
                callee,
                Attribute::DONT_ENUM,
            );
        }
    }
}
