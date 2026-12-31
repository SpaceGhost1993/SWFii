//! Represents AVM1 scope chain resolution.

use crate::avm1::activation::Activation;
use crate::avm1::callable_value::CallableValue;
use crate::avm1::error::Error;
use crate::avm1::object::stage_object::resolve_path_property;
use crate::avm1::property::Attribute;
use crate::avm1::{Object, Value};
use crate::display_object::TDisplayObject;
use crate::string::AvmString;
use gc_arena::{Collect, Gc, Mutation};

/// Indicates what kind of scope a scope is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScopeClass {
    /// Scope represents global scope.
    Global,

    /// Target represents timeline scope. All timeline actions execute with
    /// the current clip object in lieu of a local scope, and the timeline scope
    /// can be changed via `tellTarget`.
    Target,

    /// Scope represents local scope and is inherited when a closure is defined.
    Local,

    /// Scope represents an object added to the scope chain with `with`.
    /// It is not inherited when closures are defined.
    With,
}

/// Represents a scope chain for an AVM1 activation.
#[derive(Clone, Collect)]
#[collect(no_drop)]
pub struct Scope<'gc> {
    parent: Option<Gc<'gc, Scope<'gc>>>,
    #[collect(require_static)]
    class: ScopeClass,
    values: Object<'gc>,
}

impl<'gc> Scope<'gc> {
    /// Construct a global scope (one without a parent).
    pub fn from_global_object(globals: Object<'gc>) -> Self {
        Scope {
            parent: None,
            class: ScopeClass::Global,
            values: globals,
        }
    }

    /// Construct a child scope of another scope.
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn new_local_scope(parent: Gc<'gc, Self>, mc: &Mutation<'gc>) -> Self {
        Scope {
            parent: Some(parent),
            class: ScopeClass::Local,
            values: Object::new_without_proto(mc),
        }
    }

    /// Construct a scope for use with `tellTarget` code where the timeline
    /// scope has been replaced with another given object.
    pub fn new_target_scope(
        parent: Gc<'gc, Self>,
        clip: Object<'gc>,
        mc: &Mutation<'gc>,
    ) -> Gc<'gc, Self> {
        let mut scope = (*parent).clone();

        if scope.class == ScopeClass::Target {
            scope.values = clip;
        } else {
            scope.parent = scope.parent.map(|p| Self::new_target_scope(p, clip, mc));
        }

        Gc::new(mc, scope)
    }

    /// WiiFlash Mission 109: whether `cand` has exactly the structure `new_target_scope(cur, clip)` would build
    /// (same classes, same objects and the same shared parents at every level; the Target level holding `clip`).
    /// Scopes are never mutated after creation, so `cand` can then be used in place of a new copy.
    pub fn wiiflash_m109_same_as_retarget(cand: Gc<'gc, Self>, cur: Gc<'gc, Self>, clip: Object<'gc>) -> bool {
        let (mut cand, mut cur) = (cand, cur);
        loop {
            if cand.class != cur.class {
                return false;
            }
            if cur.class == ScopeClass::Target {
                // new_target_scope keeps `cur.parent` itself here and replaces the values.
                return Object::ptr_eq(cand.values, clip)
                    && match (cand.parent, cur.parent) {
                        (Some(a), Some(b)) => Gc::ptr_eq(a, b),
                        (None, None) => true,
                        _ => false,
                    };
            }
            if !Object::ptr_eq(cand.values, cur.values) {
                return false;
            }
            // Above a non-Target level, new_target_scope copies the parent re-targeted: compare it the same way.
            match (cand.parent, cur.parent) {
                (Some(a), Some(b)) => {
                    cand = a;
                    cur = b;
                }
                (None, None) => return true,
                _ => return false,
            }
        }
    }

    /// Construct a with scope to be used as the scope during a with block.
    ///
    /// A with block adds an object to the top of the scope chain, so unqualified
    /// references will try to resolve on that object first.
    pub fn new_with_scope(parent_scope: Gc<'gc, Self>, with_object: Object<'gc>) -> Self {
        Scope {
            parent: Some(parent_scope),
            class: ScopeClass::With,
            values: with_object,
        }
    }

    /// Construct an arbitrary scope.
    pub fn new(parent: Gc<'gc, Self>, class: ScopeClass, with_object: Object<'gc>) -> Self {
        Scope {
            parent: Some(parent),
            class,
            values: with_object,
        }
    }

    /// Returns a reference to the current local scope object.
    pub fn locals(&self) -> &Object<'gc> {
        &self.values
    }

    /// Returns a reference to the current local scope object.
    pub fn locals_cell(&self) -> Object<'gc> {
        self.values
    }

    /// Returns a reference to the parent scope object.
    pub fn parent(&self) -> Option<Gc<'gc, Scope<'gc>>> {
        self.parent
    }

    /// Produces first the scope itself, then its ancestors
    pub fn ancestors(scope: Gc<'gc, Scope<'gc>>) -> impl Iterator<Item = Gc<'gc, Scope<'gc>>> {
        core::iter::successors(Some(scope), |scope| scope.parent)
    }

    /// Returns the class.
    pub fn class(&self) -> ScopeClass {
        self.class
    }

    /// Resolve a particular value in the scope chain and the object which this value would expect as its `this` parameter if called.
    ///
    /// Because scopes are object chains, the same rules for `Object::get`
    /// still apply here. This function is allowed to yield `None` to indicate
    /// that the result will be calculated on the AVM stack.
    /// WiiFlash Mission 146 (B3): the object of the first level `resolve` tests for an own value (`wiiflash_m75_own`),
    /// after its empty-locals skips (M71); None when `resolve` would not test one that way first (removed clip, the
    /// M36/M75 switches off, end of chain).
    pub fn wiiflash_m146_first_level(&self) -> Option<Object<'gc>> {
        if !(crate::wiiflash_profile::m36_scope_fast() && crate::wiiflash_profile::m75_on(2)) {
            return None;
        }
        let mut scope = self;
        loop {
            let values = scope.values;
            if let Some(clip) = values.as_display_object() {
                return (!clip.avm1_removed()).then_some(values);
            }
            if crate::wiiflash_profile::m71_on(4) && values.wiiflash_m71_empty_plain() {
                scope = Gc::as_ref(scope.parent?);
                continue;
            }
            return Some(values);
        }
    }

    pub fn resolve(
        &self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<CallableValue<'gc>, Error<'gc>> {
        let _profile=crate::wiiflash_profile::detail(crate::wiiflash_profile::RESOLVE);
        crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_SCOPE);
        let mut scope = self;
        #[cfg(feature = "wiiflash_child_probe")]
        let (probe_double, mut probe_level) = {
            crate::wiiflash_profile::child_probe::r(0);
            (crate::wiiflash_profile::child_probe::double(), 0usize)
        };
        let mut m109_level = 0usize;
        loop {
            crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_SCOPE_LEVEL);
            crate::wiiflash_m109::diag(crate::wiiflash_m109::RS_LEVEL);
            // The current target (`this` if it's a clip, otherwise the caller's target) stands in
            // for a removed clip that no longer takes part in variable resolution.
            let values = match scope.values.as_display_object() {
                Some(clip) if clip.avm1_removed() => activation.target_clip_or_root().object1(),
                _ => Some(scope.values),
            };
            // WiiFlash Mission 71: a plain object with no native data and an empty map (an unused local scope) fails
            // every test below: no own value, no clip lookup, has_property false (no own key; proto() reads
            // `__proto__` from the empty map, so there is no prototype). Go straight to the parent level.
            if crate::wiiflash_profile::m71_on(4)
                && let Some(values) = values
                && values.wiiflash_m71_empty_plain()
            {
                crate::wiiflash_m109::diag(crate::wiiflash_m109::RS_SKIP);
                match scope.parent {
                    Some(parent) => {
                        scope = Gc::as_ref(parent);
                        continue;
                    }
                    None => break,
                }
            }

            // WiiFlash Mission #36: an own, stored, getter-free property found with one lookup
            // returns the same value `has_property` + `get` would (see
            // `wiiflash_own_plain_value`); removed clips keep the original path.
            // WiiFlash Mission 75: the same lookup also tells when `values` has no own key `name` at all
            // (`own_absent`); the tests below then do not repeat that own-key test.
            let mut own_absent = false;
            if crate::wiiflash_profile::m36_scope_fast()
                && let Some(values) = values
                && values.as_display_object().is_none_or(|clip| !clip.avm1_removed())
            {
                if crate::wiiflash_profile::m75_on(2) {
                    // WiiFlash Mission 112 (opt-in m112-var-on.txt): the same answer through the lookup cache.
                    let own = if crate::wiiflash_m112::var_on() {
                        values.wiiflash_m112_own(name, activation)
                    } else {
                        values.wiiflash_m75_own(name, activation)
                    };
                    match own {
                        crate::avm1::object::WiiflashM75Own::Plain(value) => {
                            crate::wiiflash_m109::diag(crate::wiiflash_m109::RS_OWN0 + m109_level.min(2));
                            #[cfg(feature = "wiiflash_child_probe")]
                            crate::wiiflash_profile::child_probe::r(1);
                            return Ok(CallableValue::Callable(values, value));
                        }
                        crate::avm1::object::WiiflashM75Own::Absent => own_absent = true,
                        crate::avm1::object::WiiflashM75Own::Other => {}
                    }
                } else if let Some(value) = values.wiiflash_own_plain_value(name, activation) {
                    #[cfg(feature = "wiiflash_child_probe")]
                    crate::wiiflash_profile::child_probe::r(1);
                    return Ok(CallableValue::Callable(values, value));
                }
            }

            // WiiFlash Mission 44: child clips and clip-level misses without the repeated own lookup and child
            // scan (see `wiiflash_m44_clip_lookup`); `None` keeps the original `has_property` + `get`.
            #[cfg(feature = "wiiflash_m44_resolve")]
            let m44_found = match values {
                Some(values) if crate::wiiflash_profile::m44_clip_resolve() => {
                    match values.wiiflash_m75_clip_lookup(name, activation, own_absent) {
                        crate::avm1::object::WiiflashClipLookup::Child(value) => {
                            crate::wiiflash_m109::diag(crate::wiiflash_m109::RS_CHILD);
                            return Ok(CallableValue::Callable(values, value));
                        }
                        crate::avm1::object::WiiflashClipLookup::ProtoHas(found) => Some(found),
                        crate::avm1::object::WiiflashClipLookup::Fallback => None,
                    }
                }
                _ => None,
            };
            #[cfg(not(feature = "wiiflash_m44_resolve"))]
            let m44_found: Option<bool> = None;

            #[cfg(feature = "wiiflash_child_probe")]
            if probe_double != 0 && let Some(values) = values && (probe_double == 1 || (probe_double == 2) == values.as_display_object().is_some()) {
                std::hint::black_box(values.has_property(activation, std::hint::black_box(name)));
            }
            let found = match m44_found {
                Some(found) => found,
                None if own_absent => {
                    values.is_some_and(|values| values.wiiflash_m75_has_property_not_own(activation, name))
                }
                None => values.is_some_and(|values| values.has_property(activation, name)),
            };
            #[cfg(feature = "wiiflash_child_probe")]
            if let Some(values) = values {
                use crate::wiiflash_profile::child_probe::r;
                use crate::display_object::TDisplayObjectContainer;
                let dobj = values.as_display_object();
                if found {
                    r(9 + probe_level.min(2));
                    let own = values.has_own_property(activation, name);
                    let removed = dobj.is_some_and(|d| d.avm1_removed());
                    if own && !removed {
                        r(2);
                    } else if let Some(d) = dobj.filter(|_| !removed && !own && !name.starts_with(b'_'))
                        && d.as_container().and_then(|c| c.child_by_name(&name, activation.is_case_sensitive())).is_some()
                    {
                        r(4);
                    } else if dobj.is_some() {
                        r(5);
                    } else {
                        r(3);
                    }
                } else {
                    r(if dobj.is_some() { 6 } else { 7 });
                }
                probe_level += 1;
            }
            if found && let Some(values) = values {
                crate::wiiflash_m109::diag(crate::wiiflash_m109::RS_HAS);
                return values
                    .get(name, activation)
                    .map(|v| CallableValue::Callable(values, v));
            }

            let Some(parent) = scope.parent else { break };
            scope = Gc::as_ref(parent);
            m109_level += 1;
        }
        crate::wiiflash_m109::diag(crate::wiiflash_m109::RS_NONE);

        #[cfg(feature = "wiiflash_child_probe")]
        crate::wiiflash_profile::child_probe::r(8);
        debug_assert_eq!(scope.class, ScopeClass::Global);
        // Resolve path properties (`_global`, `_root`, `_levelN`, etc.) when the scope chain has no clip at all (playerglobal).
        let value = resolve_path_property(activation.target_clip_or_root(), name, activation)
            .unwrap_or(Value::Undefined);
        Ok(CallableValue::UnCallable(value))
    }

    /// Update a particular value in the scope chain.
    ///
    /// Traverses the scope chain in search of a value. If it's found, it's overwritten.
    /// The traversal stops at Target scopes, which represents the movie clip timeline
    /// the code is executing in.
    /// If the value is not found, it is defined on this Target scope.
    pub fn set(
        &self,
        name: AvmString<'gc>,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        let removed = self
            .values
            .as_display_object()
            .is_some_and(|o| o.avm1_removed());

        if !removed
            && (self.class == ScopeClass::Target || self.locals().has_property(activation, name))
        {
            // Value found on this object, so overwrite it.
            // Or we've hit the executing movie clip, so create it here.
            self.locals().set(name, value, activation)
        } else if let Some(parent) = self.parent {
            // Traverse the scope chain in search of the value.
            parent.set(name, value, activation)
        } else {
            debug_assert_eq!(self.class, ScopeClass::Global);
            // This should only happen for playerglobals; define it on the top level scope.
            self.locals().set(name, value, activation)
        }
    }

    /// Define a named local variable on the scope.
    ///
    /// If the property does not already exist on the local scope, it will be created.
    /// Otherwise, the existing property will be set to `value`. This does not crawl the scope
    /// chain. Any properties with the same name deeper in the scope chain will be shadowed.
    pub fn define_local(
        &self,
        name: AvmString<'gc>,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        // When defining a local in a with scope, we first need to check if that local already exists on the with target
        // If it does, then the property of the target itself should be modified
        // If it doesn't, then the property should be defined in the first non-with parent scope
        if let (ScopeClass::With, Some(parent)) = (self.class, self.parent) {
            // Does this property already exist on the target?
            if self.locals().has_own_property(activation, name) {
                self.locals().set(name, value, activation)
            } else {
                // Otherwise, carry up the scope chain
                parent.define_local(name, value, activation)
            }
        } else {
            self.locals().set(name, value, activation)
        }
    }

    /// Create a local property on the activation.
    ///
    /// This inserts a value as a stored property on the local scope. If the property already
    /// exists, it will be forcefully overwritten. Used internally to initialize objects.
    pub fn force_define_local(&self, name: AvmString<'gc>, value: Value<'gc>, mc: &Mutation<'gc>) {
        self.locals()
            .define_value(mc, name, value, Attribute::empty());
    }

    /// Delete a value from scope.
    pub fn delete(&self, activation: &mut Activation<'_, 'gc>, name: AvmString<'gc>) -> bool {
        if self.locals().has_property(activation, name) {
            return self.locals().delete(activation, name);
        }

        if let Some(parent) = self.parent {
            return parent.delete(activation, name);
        }

        false
    }
}
