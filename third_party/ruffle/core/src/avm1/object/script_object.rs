use crate::avm1::activation::Activation;
use crate::avm1::error::Error;
use crate::avm1::function::{ExecutionName, ExecutionReason, FunctionObject};
use crate::avm1::object::{NativeObject, stage_object};
use crate::avm1::property::{Attribute, Property};
use crate::avm1::property_map::{Entry, PropertyMap};
#[cfg(feature = "wiiflash_handler_filter")]
use crate::avm1::property_map::may_be_button_handler_name;
#[cfg(feature = "wiiflash_handler_filter")]
use crate::display_object::TDisplayObjectContainer as _;
use crate::avm1::{ObjectPtr, Value};
use crate::context::UpdateContext;
use crate::display_object::{DisplayObject, TDisplayObject as _};
use crate::ecma_conversions::f64_to_wrapping_i32;
use crate::string::{AvmString, StringContext};
#[cfg(feature="wiiflash_borrowed_indices")]
use crate::string::WStr;
use core::{fmt, mem};
use gc_arena::lock::RefLock;
use gc_arena::{Collect, DynamicRoot, Gc, GcWeak, Mutation, Rootable};
use ruffle_macros::istr;
use std::cell::Ref;

use super::super_object::SuperObject;

#[derive(Clone, Collect)]
#[collect(no_drop)]
pub struct Watcher<'gc> {
    callback: Object<'gc>,
    user_data: Value<'gc>,
}

impl<'gc> Watcher<'gc> {
    fn new(callback: Object<'gc>, user_data: Value<'gc>) -> Self {
        Self {
            callback,
            user_data,
        }
    }

    fn call(
        &self,
        activation: &mut Activation<'_, 'gc>,
        property_id: u32,
        name: AvmString<'gc>,
        old_value: Value<'gc>,
        new_value: Value<'gc>,
        this: Object<'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let args = [Value::String(name), old_value, new_value, self.user_data];
        let exec = self.callback.as_function().unwrap();
        exec.exec(
            ExecutionName::Dynamic(name),
            activation,
            this.into(),
            0,
            &args,
            ExecutionReason::PropertyCall { property_id },
            self.callback,
        )
    }
}

/// WiiFlash Mission 75: answer of `Object::wiiflash_m75_own`.
pub(crate) enum WiiflashM75Own<'gc> {
    Plain(Value<'gc>),
    Absent,
    Other,
}

/// Result of `Object::wiiflash_m44_clip_lookup` (WiiFlash Mission 44).
#[cfg(feature = "wiiflash_m44_resolve")]
pub(crate) enum WiiflashClipLookup<'gc> {
    /// `has_property` is true and `get` returns this value.
    Child(Value<'gc>),
    /// No own property and no child of that name: `has_property` equals this.
    ProtoHas(bool),
    /// Not covered: use the original `has_property` + `get`.
    Fallback,
}

/// Result of `Object::wiiflash_lookup_for_get` (WiiFlash Mission #10).
pub(super) enum WiiflashLocalLookup<'gc> {
    Getter(u32, Object<'gc>),
    Found(Option<Value<'gc>>),
    Fallback,
}

#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
pub struct Object<'gc>(Gc<'gc, RefLock<ObjectData<'gc>>>);

#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
pub struct ObjectWeak<'gc>(GcWeak<'gc, RefLock<ObjectData<'gc>>>);

impl<'gc> ObjectWeak<'gc> {
    pub fn upgrade(self, mc: &Mutation<'gc>) -> Option<Object<'gc>> {
        self.0.upgrade(mc).map(Object)
    }
}

impl fmt::Debug for ObjectWeak<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectWeak")
            .field("ptr", &GcWeak::as_ptr(self.0))
            .finish()
    }
}

#[derive(Clone)]
#[expect(clippy::type_complexity)]
pub struct ObjectHandle(DynamicRoot<Rootable![RefLock<ObjectData<'_>>]>);

impl ObjectHandle {
    pub fn stash<'gc>(context: &UpdateContext<'gc>, this: Object<'gc>) -> Self {
        Self(context.dynamic_root.stash(context.gc(), this.0))
    }

    pub fn fetch<'gc>(&self, context: &UpdateContext<'gc>) -> Object<'gc> {
        Object(context.dynamic_root.fetch(&self.0))
    }
}

#[derive(Collect)]
#[collect(no_drop)]
struct ObjectData<'gc> {
    native: NativeObject<'gc>,
    properties: PropertyMap<'gc, Property<'gc>>,
    interfaces: Option<Vec<Object<'gc>>>,
    watchers: PropertyMap<'gc, Watcher<'gc>>,
}

impl fmt::Debug for Object<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Object")
            .field("ptr", &Gc::as_ptr(self.0))
            .finish()
    }
}

impl<'gc> Object<'gc> {
    pub fn as_weak(self) -> ObjectWeak<'gc> {
        ObjectWeak(Gc::downgrade(self.0))
    }

    pub fn new(context: &StringContext<'gc>, proto: Option<impl Into<Value<'gc>>>) -> Self {
        Self::new_impl(context, proto.map(Into::into), NativeObject::None)
    }

    pub fn new_with_native(
        context: &StringContext<'gc>,
        proto: Option<impl Into<Value<'gc>>>,
        native: NativeObject<'gc>,
    ) -> Self {
        Self::new_impl(context, proto.map(Into::into), native)
    }

    /// WiiFlash Mission 109: `Object::new` with room for `props` properties besides `__proto__` (same object; the
    /// property map just does not grow while they are added). Bounded by 64.
    pub fn wiiflash_m109_new_sized(context: &StringContext<'gc>, proto: Option<impl Into<Value<'gc>>>, props: usize) -> Self {
        if !crate::wiiflash_m109::alloc_on() {
            return Self::new(context, proto);
        }
        Self::wiiflash_m109_new_impl(context, proto.map(Into::into), NativeObject::None, 1 + props.min(64))
    }

    fn new_impl(
        context: &StringContext<'gc>,
        proto: Option<Value<'gc>>,
        native: NativeObject<'gc>,
    ) -> Self {
        Self::wiiflash_m109_new_impl(context, proto, native, 0)
    }

    #[inline(always)]
    fn wiiflash_m109_new_impl(
        context: &StringContext<'gc>,
        proto: Option<Value<'gc>>,
        native: NativeObject<'gc>,
        capacity: usize,
    ) -> Self {
        crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_OBJECT);
        let object = Self(Gc::new(
            context.gc(),
            RefLock::new(ObjectData {
                native,
                properties: if capacity == 0 { PropertyMap::new() } else { PropertyMap::wiiflash_m109_with_capacity(capacity) },
                interfaces: None,
                watchers: PropertyMap::new(),
            }),
        ));
        if let Some(proto) = proto {
            object.define_value(
                context.gc(),
                istr!(context, "__proto__"),
                proto,
                Attribute::DONT_ENUM | Attribute::DONT_DELETE,
            );
        }
        object
    }

    // Creates a Object, without assigning any __proto__ property.
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn new_without_proto(gc_context: &Mutation<'gc>) -> Self {
        crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_OBJECT);
        Self(Gc::new(
            gc_context,
            RefLock::new(ObjectData {
                native: NativeObject::None,
                properties: PropertyMap::new(),
                interfaces: None,
                watchers: PropertyMap::new(),
            }),
        ))
    }

    /// Gets the value of a data property on this object, ignoring attributes.
    ///
    /// Doesn't look up the prototype chain and ignores virtual properties, thus cannot cause
    /// any side-effects.
    pub fn get_data(
        self,
        name: AvmString<'gc>,
        activation: &Activation<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        self.0
            .borrow()
            .properties
            .wiiflash_get_name(name, activation.is_case_sensitive())
            .map(|property| property.data())
    }

    /// Sets a data property on this object, ignoring attributes.
    ///
    /// Doesn't look up the prototype chain and ignores virtual properties, but still might
    /// call to watchers.
    pub fn set_data(
        self,
        name: AvmString<'gc>,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        // TODO: Call watchers.
        match self
            .0
            .borrow_mut(activation.gc())
            .properties
            .entry(name, activation.is_case_sensitive())
        {
            // WiiFlash Mission 112: a data write keeps the layout version (see PropertyMap).
            Entry::Occupied(mut entry) => entry.wiiflash_m112_data_mut().set_data(value),
            Entry::Vacant(entry) => entry.insert(Property::new_stored(value, Attribute::empty())),
        }
        Ok(())
    }

    // TODO: Make an iterator?
    pub fn own_properties(self) -> Vec<(AvmString<'gc>, Value<'gc>)> {
        self.0
            .borrow()
            .properties
            .iter()
            .filter_map(|(k, p)| {
                if p.is_enumerable() {
                    Some((k, p.data()))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Retrieve a named, non-virtual property from this object exclusively, taking
    /// attributes into account.
    ///
    /// This function should not inspect prototype chains. Instead, use
    /// `get_stored` to do ordinary property look-up and resolution.
    pub fn get_local_stored(
        self,
        name: impl Into<AvmString<'gc>>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        // TODO(moulins): can this special case be removed? (as `super` never has properties)
        if self.as_super_object().is_some() {
            return None;
        }

        let name = name.into();
        let read = self.0.borrow();

        read.properties
            .wiiflash_get_name(name, activation.is_case_sensitive())
            .filter(|property| property.allow_swf_version(activation.swf_version()))
            .map(|property| property.data())
            .or_else(|| {
                read.native
                    .as_display_object()
                    .and_then(|dobj| stage_object::get_property(dobj, name, activation))
            })
    }

    /// Set a named property on the object.
    /// WiiFlash Mission 140 (B): `set` of a key this object already holds without a setter, on an object that is not a
    /// display object, array or `super` and has no watcher: the general path would find no watcher, find the key own
    /// (no prototype walk), find no setter and write it through `entry` (`set_data`, M112 data-write version rule):
    /// four lookups of the same key. Here one lookup and the same write. False = nothing done (general path).
    #[inline]
    pub(crate) fn wiiflash_m140_set_own(self, name: AvmString<'gc>, value: Value<'gc>, activation: &mut Activation<'_, 'gc>) -> bool {
        match self.native_no_super() {
            NativeObject::Super(_) | NativeObject::Array(_) => return false,
            native if native.as_display_object().is_some() => return false,
            _ => {}
        }
        let case_sensitive = activation.is_case_sensitive();
        let index = {
            let read = self.0.borrow();
            if !read.watchers.wiiflash_m140_is_empty() {
                return false;
            }
            match read.properties.wiiflash_m140_index(name, case_sensitive) {
                Some(i) if read.properties.wiiflash_m140_at(i).is_some_and(|p| p.setter().is_none()) => i,
                _ => return false,
            }
        };
        self.0.borrow_mut(activation.gc()).properties.wiiflash_m140_data_mut(index).set_data(value);
        true
    }

    /// WiiFlash Mission 146 (B4): `wiiflash_m140_set_own` at a site-hinted index: the key there must be exactly `name`
    /// (case-sensitive lookups: one entry per name), with every other M140 condition re-checked. False = nothing done.
    #[inline]
    pub(crate) fn wiiflash_m146_set_hint(self, name: AvmString<'gc>, value: Value<'gc>, index: usize, activation: &mut Activation<'_, 'gc>) -> bool {
        if name.is_empty() {
            return false;
        }
        {
            let read = self.0.borrow();
            match &read.native {
                NativeObject::Super(_) | NativeObject::Array(_) => return false,
                native if native.as_display_object().is_some() => return false,
                _ => {}
            }
            if !read.watchers.wiiflash_m140_is_empty()
                || !read.properties.wiiflash_m146_index_exact(index, name).is_some_and(|p| p.setter().is_none())
            {
                return false;
            }
        }
        self.0.borrow_mut(activation.gc()).properties.wiiflash_m140_data_mut(index).set_data(value);
        true
    }

    /// WiiFlash Mission 146 (B4): the index `wiiflash_m146_set_hint` could use next time (hint fill).
    pub(crate) fn wiiflash_m146_set_index(self, name: AvmString<'gc>) -> Option<usize> {
        let read = self.0.borrow();
        match &read.native {
            NativeObject::Super(_) | NativeObject::Array(_) => return None,
            native if native.as_display_object().is_some() => return None,
            _ => {}
        }
        let i = read.properties.wiiflash_m140_index(name, true)?;
        read.properties.wiiflash_m140_at(i).is_some_and(|p| p.setter().is_none()).then_some(i)
    }

    pub(super) fn set_local(
        self,
        name: AvmString<'gc>,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
        this: Object<'gc>,
    ) -> Result<(), Error<'gc>> {
        match self.native_no_super() {
            // TODO: `super` cannot have properties set on it
            // TODO: What happens if you set `super.__proto__`?
            NativeObject::Super(_) => return Ok(()),
            NativeObject::Array(_) => {
                if name == istr!("length") {
                    let new_length = value.coerce_to_i32(activation)?;
                    let old_length = self.get_data(istr!("length"), activation);
                    if let Some(Value::Number(old_length)) = old_length {
                        for i in new_length.max(0)..f64_to_wrapping_i32(old_length) {
                            self.delete_element(activation, i);
                        }
                    }
                } else if let Some(index) = parse_array_index(name) {
                    let length = self.length(activation)?;
                    if index >= length {
                        self.set_length(activation, index.wrapping_add(1))?;
                    }
                }
            }
            native => {
                if let Some(dobj) = native.as_display_object() {
                    stage_object::notify_property_change(dobj, name, value, activation)?;
                    // 'magic' display object properties (such as _x, _y, etc) take
                    // priority over properties in prototypes.
                    if !self.has_own_property(activation, name)
                        && let Some(property) = activation
                            .context
                            .avm1
                            .display_properties()
                            .get_by_name(name)
                    {
                        return property.set(activation, dobj, value);
                    }
                }
            }
        }

        let (property_id, setter) = self
            .0
            .borrow()
            .properties
            .wiiflash_get_name(name, activation.is_case_sensitive())
            .map_or((0, None), |v| (v.id(), v.setter()));

        if let Some(setter) = setter
            && let Some(exec) = setter.as_function()
            && let Err(Error::ThrownValue(e)) = exec.exec(
                ExecutionName::Static("[Setter]"),
                activation,
                this.into(),
                1,
                &[value],
                ExecutionReason::PropertyCall { property_id },
                setter,
            )
        {
            return Err(Error::ThrownValue(e));
        }

        match self
            .0
            .borrow_mut(activation.gc())
            .properties
            .entry(name, activation.is_case_sensitive())
        {
            Entry::Occupied(mut entry) => {
                // WiiFlash Mission 112: a data write keeps the layout version (see PropertyMap).
                entry.wiiflash_m112_data_mut().set_data(value);
            }
            Entry::Vacant(entry) => {
                entry.insert(Property::new_stored(value, Attribute::empty()));
            }
        };

        Ok(())
    }

    /// Call the underlying object.
    ///
    /// This function takes a  `this` parameter which generally
    /// refers to the object which has this property, although
    /// it can be changed by `Function.apply`/`Function.call`.
    pub fn call(
        self,
        name: impl Into<ExecutionName<'gc>>,
        activation: &mut Activation<'_, 'gc>,
        this: Value<'gc>,
        args: &[Value<'gc>],
    ) -> Result<Value<'gc>, Error<'gc>> {
        match self.native_no_super() {
            NativeObject::Super(zuper) => zuper.call(name, activation, args),
            NativeObject::Function(func) => func.call(name, activation, self, this, args),
            _ => Ok(Value::Undefined),
        }
    }

    /// Takes an already existing object and performs this constructor (if valid) on it.
    pub fn construct_on_existing(
        self,
        activation: &mut Activation<'_, 'gc>,
        this: Object<'gc>,
        args: &[Value<'gc>],
    ) -> Result<(), Error<'gc>> {
        // `super` cannot be called as a constructor with `new`.
        if let NativeObject::Function(func) = self.native_no_super() {
            func.construct_on_existing(activation, self, this, args)
        } else {
            Ok(())
        }
    }

    /// Construct the underlying object, if this is a valid constructor, and returns the result.
    /// Calling this on something other than a constructor will return a new Undefined object.
    pub fn construct(
        self,
        activation: &mut Activation<'_, 'gc>,
        args: &[Value<'gc>],
    ) -> Result<Value<'gc>, Error<'gc>> {
        // `super` cannot be called as a constructor with `new`.
        if let NativeObject::Function(func) = self.native_no_super() {
            func.construct(activation, self, args)
        } else {
            Ok(Value::Undefined)
        }
    }

    /// Call a property getter defined on this object.
    ///
    /// Returns the value returned by the getter if the getter was present and
    /// called.
    /// WiiFlash Mission #10: one property-map lookup for `search_prototype`.
    ///
    /// Upstream `search_prototype` looked each prototype level up twice: once in
    /// `call_getter` (getter check) and again in `get_local_stored` (value). This
    /// performs that same `properties.get(name, case)` + SWF-version filter once
    /// and reports what the two calls would have found:
    /// * `Getter` - a function getter that `call_getter` would execute;
    /// * `Found`  - what `get_local_stored` returns when `call_getter` would have
    ///   returned `Ok(None)` (stored data, or the display-object fallback);
    /// * `Fallback` - `super` objects: the caller must use the original two calls.
    pub(super) fn wiiflash_lookup_for_get(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> WiiflashLocalLookup<'gc> {
        if self.as_super_object().is_some() {
            return WiiflashLocalLookup::Fallback;
        }
        let read = self.0.borrow();
        if let Some(property) = read
            .properties
            .wiiflash_m75_get_name(name, activation.is_case_sensitive())
            .filter(|property| property.allow_swf_version(activation.swf_version()))
        {
            if let Some(getter) = property.getter()
                && getter.as_function().is_some()
            {
                return WiiflashLocalLookup::Getter(property.id(), getter);
            }
            return WiiflashLocalLookup::Found(Some(property.data()));
        }
        // Same display-object fallback (with the borrow held) as `get_local_stored`.
        WiiflashLocalLookup::Found(
            read.native
                .as_display_object()
                .and_then(|dobj| stage_object::get_property(dobj, name, activation)),
        )
    }

    /// WiiFlash Mission 63: `wiiflash_lookup_for_get` for a name given as text (no string object).
    /// `Some(Some(value))`: stored property without a getter function (that function's `Found(Some)`);
    /// `Some(None)`: no such property on a non-display object (its `Found(None)`);
    /// `None`: `super`, a getter function, or a display object without the property - cases that need the name as
    /// an `AvmString` (getter call, clip properties/children by name); the caller uses the original path.
    pub(crate) fn wiiflash_m63_lookup_wstr(
        self,
        name: &crate::string::WStr,
        int_key: i32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Option<Value<'gc>>> {
        if self.as_super_object().is_some() {
            return None;
        }
        let read = self.0.borrow();
        // WiiFlash Mission 72: `name` is the decimal text of `int_key`: same entry through the number-key cache.
        let found = if crate::wiiflash_profile::m72_on(0) {
            read.properties.wiiflash_m72_get_int(int_key, name, activation.is_case_sensitive())
        } else {
            read.properties.get(name, activation.is_case_sensitive())
        };
        if let Some(property) = found
            .filter(|property| property.allow_swf_version(activation.swf_version()))
        {
            if let Some(getter) = property.getter()
                && getter.as_function().is_some()
            {
                return None;
            }
            return Some(Some(property.data()));
        }
        if read.native.as_display_object().is_some() {
            return None;
        }
        Some(None)
    }

    /// WiiFlash Mission 63: still exactly as `new_without_proto` made it - no native data, no interfaces, and no
    /// property or watcher ever stored (see `PropertyMap::wiiflash_never_stored`).
    pub(crate) fn wiiflash_m63_untouched(self) -> bool {
        let read = self.0.borrow();
        matches!(read.native, NativeObject::None)
            && read.interfaces.is_none()
            && read.properties.wiiflash_never_stored()
            && read.watchers.wiiflash_never_stored()
    }

    /// WiiFlash Mission 109 (kept scopes of functions that define `arguments`/`super` as locals): when this locals
    /// object holds exactly `names` (in that order) and nothing else was ever stored on it (no watchers, interfaces
    /// or native part), remove them and return true; the object is then empty again, as a fresh locals object.
    pub(crate) fn wiiflash_m109_reset_locals(self, gc: &Mutation<'gc>, names: &[AvmString<'gc>]) -> bool {
        {
            let read = self.0.borrow();
            if !(matches!(read.native, NativeObject::None)
                && read.interfaces.is_none()
                && read.watchers.wiiflash_never_stored()
                && read.properties.wiiflash_m109_keys_are(names))
            {
                return false;
            }
        }
        self.0.borrow_mut(gc).properties.wiiflash_m109_clear();
        true
    }

    pub(crate) fn wiiflash_m63_proto(self, activation: &mut Activation<'_, 'gc>) -> Value<'gc> {
        self.proto(activation)
    }

    /// WiiFlash Mission 69: `Object::get(name)` in one function for the cases that run no code.
    /// Walks the chain exactly like `search_prototype` (per level: the `wiiflash_lookup_for_get` lookup and
    /// SWF-version filter, then `proto()`, whose case-sensitive first-key `__proto__` read is done here under the
    /// same borrow) and returns:
    /// * `Some(data)` for a stored property without a getter function (what `get` returns: `Found(Some)`);
    /// * `Some(Undefined)` when no level has it and `find_resolve_method` finds no `__resolve` (what `get`
    ///   returns after `search_prototype` gives `None`);
    /// * `None` for `super`, a getter function, a display object without the stored property (clip
    ///   properties/children), the depth limit, a `__resolve` handler or an error. Everything read before
    ///   returning `None` is side-effect free (the M63 path relies on the same), so the caller then runs `get`.
    pub(crate) fn wiiflash_m69_get(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        self.wiiflash_m69_get_rec::<false>(name, activation, &mut crate::wiiflash_m112::Rec::new())
    }

    /// WiiFlash Mission 112: `wiiflash_m69_get` through the lookup cache (see `crate::wiiflash_m112`). Same result:
    /// a hit is only taken while everything the recorded answer depended on is unchanged; otherwise the M69 walk runs
    /// (recording what it found) and refills the slot.
    #[inline]
    pub(crate) fn wiiflash_m112_get(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        self.wiiflash_m112_get_depth(name, activation).map(|(v, _)| v)
    }

    /// WiiFlash Mission 112: `wiiflash_m112_get` with the prototype depth `search_prototype` reports for the answer
    /// (0 for own properties and clip children/display properties; unused for an absent name).
    /// Not inlined: a small function for the probe and the hit (few saved registers on the Wii); the miss path is
    /// `wiiflash_m112_miss`.
    #[inline(never)]
    pub(crate) fn wiiflash_m112_get_depth(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<(Value<'gc>, u8)> {
        use crate::wiiflash_m112 as ic;
        let mode = ic::mode(activation.is_case_sensitive(), activation.swf_version());
        let obj = Gc::as_ptr(self.0) as usize;
        let w: &crate::string::WStr = name.as_wstr();
        let (nptr, nlen) = (w as *const crate::string::WStr as *const u8 as usize, w.len() as u32);
        let stress = ic::stress();
        let i = ic::index(obj, if stress { nlen as usize } else { nptr });
        // SAFETY: one thread runs ActionScript (per-thread state on the PC); the slot is copied out, no reference to
        // the state is held across calls that could re-enter.
        let st = ic::st();
        let tab = unsafe { (*st).slots };
        if tab.is_null() {
            return self.wiiflash_m112_miss(name, activation, i, obj, nptr, nlen, mode);
        }
        // SAFETY: i < N (`ic::index`); the table is only freed between frames (pressure step, player drop).
        let slot = unsafe { *tab.add(i) };
        let (gc, dl) = unsafe { ((*st).gc, (*st).dl) };
        if slot.obj == obj && (slot.name == nptr || (stress && slot.kind != ic::ABSENT)) && slot.nlen == nlen && slot.mode == mode && slot.kind != ic::NONE {
            if slot.epoch == gc && let Some(value) = self.wiiflash_m112_hit(&slot, dl, name, activation) {
                // Hits are counted per kind (lookups = hits + misses).
                unsafe { (*st).c[slot.kind as usize] = (*st).c[slot.kind as usize].wrapping_add(1) };
                if ic::verify() {
                    self.wiiflash_m112_verify(name, value, activation, &slot);
                }
                let depth = if slot.kind == ic::PROTO { slot.n - 1 } else { 0 };
                return Some((value, depth));
            }
            unsafe { (*st).c[ic::MISS_STALE] = (*st).c[ic::MISS_STALE].wrapping_add(1) };
            if slot.epoch != gc {
                crate::wiiflash_m146::diag(crate::wiiflash_m146::S_OTHER);
            }
        } else {
            unsafe { (*st).c[ic::MISS_EMPTY] = (*st).c[ic::MISS_EMPTY].wrapping_add(1) };
        }
        self.wiiflash_m112_miss(name, activation, i, obj, nptr, nlen, mode)
    }

    /// WiiFlash Mission 112: uncached lookup (recording walk) and slot fill.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn wiiflash_m112_miss(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
        i: usize,
        obj: usize,
        nptr: usize,
        nlen: u32,
        mode: u16,
    ) -> Option<(Value<'gc>, u8)> {
        use crate::wiiflash_m112 as ic;
        let mut rec = ic::Rec::new();
        let gc_before = unsafe { (*ic::st()).gc };
        let result = self.wiiflash_m69_get_rec::<true>(name, activation, &mut rec);
        // Every path that records a kind ran no ActionScript (getter functions and `__resolve` handlers are refused);
        // the GC epoch is compared anyway.
        let mut tab = unsafe { (*ic::st()).slots };
        if tab.is_null() {
            tab = ic::ensure_table();
        }
        if !tab.is_null() && result.is_some() && rec.ok && rec.kind != ic::NONE && unsafe { (*ic::st()).gc } == gc_before {
            ic::count(ic::FILLS);
            unsafe {
                let s = &mut *ic::st();
                if rec.kind == ic::ABSENT {
                    rec.index = s.fe;
                }
                *tab.add(i) = ic::Slot { epoch: s.gc, obj, name: nptr, nlen, mode, kind: rec.kind, n: rec.n, clip: rec.clip, ptr: rec.ptr, ver: rec.ver, dl: s.dl, index: rec.index };
            }
        } else {
            ic::count(ic::NOT_CACHEABLE);
            #[cfg(not(target_os = "rvl-ios"))]
            ic::count(if rec.deep { ic::NC_DEEP } else if rec.kind == ic::NONE { ic::NC_NONE } else { ic::NC_OTHER });
        }
        let depth = if rec.kind == ic::PROTO { rec.n.saturating_sub(1) } else { 0 };
        result.map(|v| (v, depth))
    }

    /// WiiFlash Mission 112: the value of a current slot, or None when something it depended on changed.
    #[inline(always)]
    fn wiiflash_m112_hit(self, slot: &crate::wiiflash_m112::Slot, dl: u32, name: AvmString<'gc>, activation: &mut Activation<'_, 'gc>) -> Option<Value<'gc>> {
        use crate::wiiflash_m112 as ic;
        match slot.kind {
            ic::CHILD | ic::DISPLAY => {
                if slot.dl != dl {
                    crate::wiiflash_m146::diag(crate::wiiflash_m146::S_DL);
                    return None;
                }
                let read = self.0.borrow();
                if read.properties.wiiflash_m112_version() != slot.ver[0] {
                    crate::wiiflash_m146::diag(crate::wiiflash_m146::S_VER);
                    return None;
                }
                if slot.kind == ic::CHILD {
                    drop(read);
                    // SAFETY: the child is still in the receiver's child list (display-list epoch unchanged) and keeps its
                    // object alive.
                    let child: Object<'gc> = Object(unsafe { Gc::from_ptr(slot.ptr[1] as *const RefLock<ObjectData<'gc>>) });
                    // Same name text as when the child was found (see `wiiflash_m112_index_named`).
                    let Some(child_name) = child.as_display_object().and_then(|d| d.name()) else {
                        crate::wiiflash_m146::diag(crate::wiiflash_m146::S_CHILD);
                        return None;
                    };
                    let same = if slot.mode & 1 != 0 { child_name.as_wstr() == name.as_wstr() } else { child_name.as_wstr().eq_ignore_case(name.as_wstr()) };
                    if !same {
                        crate::wiiflash_m146::diag(crate::wiiflash_m146::S_CHILD);
                        return None;
                    }
                    Some(Value::Object(child))
                } else {
                    let dobj = read.native.as_display_object()?;
                    drop(read);
                    Self::wiiflash_m112_display(dobj, slot.index, name, activation)
                }
            }
            ic::PROTO | ic::ABSENT => {
                let n = slot.n as usize;
                if slot.clip && slot.dl != dl {
                    crate::wiiflash_m146::diag(crate::wiiflash_m146::S_DL);
                    return None;
                }
                // ABSENT keeps the free epoch of its fill in `index` (see `wiiflash_m69_get_rec`).
                if slot.kind == ic::ABSENT && slot.index != unsafe { (*ic::st()).fe } {
                    crate::wiiflash_m146::diag(crate::wiiflash_m146::S_FE);
                    return None;
                }
                if self.0.borrow().properties.wiiflash_m112_version() != slot.ver[0] {
                    crate::wiiflash_m146::diag(crate::wiiflash_m146::S_VER);
                    return None;
                }
                let mut holder = self;
                for l in 1..n {
                    // SAFETY: level l is level l-1's `__proto__` value; level l-1's version (checked) changes when that
                    // value is written, so level l is still referenced and alive.
                    let p: Object<'gc> = Object(unsafe { Gc::from_ptr(slot.ptr[l] as *const RefLock<ObjectData<'gc>>) });
                    if p.0.borrow().properties.wiiflash_m112_version() != slot.ver[l] {
                        crate::wiiflash_m146::diag(crate::wiiflash_m146::S_PROTO);
                        return None;
                    }
                    holder = p;
                }
                if slot.kind == ic::ABSENT {
                    return Some(Value::Undefined);
                }
                let value = holder.0.borrow().properties.wiiflash_m112_index_named(slot.index as usize, name, slot.mode & 1 != 0).map(|p| p.data())?;
                Some(value)
            }
            _ => None,
        }
    }

    /// WiiFlash Mission 112: a display-property hit (out of line: the getter call needs many registers).
    #[inline(never)]
    fn wiiflash_m112_display(dobj: crate::display_object::DisplayObject<'gc>, index: u32, name: AvmString<'gc>, activation: &mut Activation<'_, 'gc>) -> Option<Value<'gc>> {
        let property = activation.context.avm1.display_properties().wiiflash_m112_get_named(index as usize, name)?;
        Some(property.get(activation, dobj))
    }

    /// WiiFlash Mission 112 verify mode (PC): the uncached lookup must give the same value.
    #[cold]
    #[inline(never)]
    fn wiiflash_m112_verify(self, name: AvmString<'gc>, fast: Value<'gc>, activation: &mut Activation<'_, 'gc>, slot: &crate::wiiflash_m112::Slot) {
        use crate::wiiflash_m112 as ic;
        let slow = self.wiiflash_m69_get_rec::<false>(name, activation, &mut ic::Rec::new());
        ic::count(ic::VERIFY_N);
        let same = match (&slow, &fast) {
            (Some(Value::Number(a)), Value::Number(b)) => a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()),
            (Some(a), b) => a == b,
            _ => false,
        };
        if !same {
            ic::count(ic::VERIFY_DIFF);
            #[cfg(not(target_os = "rvl-ios"))]
            println!("m112 verify: GetMember {name} differs: slow {slow:?} fast {fast:?} | kind {} n {} self {:x} display {} super {} ver now {} slot ptr {:x?} ver {:?} native {:?}", slot.kind, slot.n, self.wiiflash_m112_raw(), self.as_display_object().is_some(), self.as_super_object().is_some(), self.wiiflash_m112_version(), slot.ptr, slot.ver, std::mem::discriminant(&self.0.borrow().native));
            #[cfg(not(target_os = "rvl-ios"))]
            println!("m112 verify detail: index {} key at index {:?} (map now {:?}) name index now {:?}", slot.index, self.0.borrow().properties.wiiflash_m112_key_at(slot.index as usize), (), self.0.borrow().properties.wiiflash_m112_index_of(name, activation.is_case_sensitive()));
        }
    }

    /// WiiFlash Mission 69 walk; with `REC` it also records what the answer depended on (Mission 112).
    #[inline(always)]
    pub(crate) fn wiiflash_m69_get_rec<const REC: bool>(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
        rec: &mut crate::wiiflash_m112::Rec,
    ) -> Option<Value<'gc>> {
        let case_sensitive = activation.is_case_sensitive();
        let swf_version = activation.swf_version();
        let mut p = self;
        let mut depth = 0u32;
        loop {
            if depth == 255 || p.as_super_object().is_some() {
                return None;
            }
            let first_proto = {
                let read = p.0.borrow();
                if REC {
                    rec.level(Gc::as_ptr(p.0) as usize, read.properties.wiiflash_m112_version());
                }
                // Mission 112: with REC the same lookup also gives the entry's index.
                let found = if REC {
                    read.properties.wiiflash_m112_get_name_index(name, case_sensitive)
                } else {
                    read.properties.wiiflash_m75_get_name(name, case_sensitive).map(|p| (0, p))
                };
                if let Some((index, property)) = found
                    .filter(|(_, property)| property.allow_swf_version(swf_version))
                {
                    if let Some(getter) = property.getter()
                        && getter.as_function().is_some()
                    {
                        return None;
                    }
                    if REC {
                        // Found at this level (0 = own property): remember where.
                        rec.kind = crate::wiiflash_m112::PROTO;
                        rec.index = index as u32;
                    }
                    return Some(property.data());
                }
                if let Some(dobj) = read.native.as_display_object() {
                    // WiiFlash Mission 109 (m109-member-off.txt): the receiver itself is a clip without this stored
                    // property. `search_prototype` would now look the same name up again at depth 0
                    // (`wiiflash_lookup_for_get`: the same map miss) and return the clip fallback
                    // `stage_object::get_property` when it is Some; when it is None it goes on with `proto()`. Same
                    // here, without the repeated lookup. Deeper levels that are clips keep the original path.
                    if depth == 0 && crate::wiiflash_m109::member_on() {
                        drop(read);
                        let found = if REC {
                            rec.clip = true;
                            super::stage_object::wiiflash_m112_get_property(dobj, name, activation, rec)
                        } else {
                            super::stage_object::get_property(dobj, name, activation)
                        };
                        if let Some(value) = found {
                            crate::wiiflash_m109::count(crate::wiiflash_m109::MEMBER_FAST);
                            return Some(value);
                        }
                        crate::wiiflash_m109::diag(crate::wiiflash_m109::MEMBER_FALLBACK);
                        None
                    } else {
                        return None;
                    }
                } else {
                #[cfg(feature = "wiiflash_proto_first")]
                let first = if case_sensitive {
                    read.properties.first_if_key(istr!("__proto__")).map(|property| property.data())
                } else {
                    None
                };
                #[cfg(not(feature = "wiiflash_proto_first"))]
                let first = None;
                first
                }
            };
            let proto = match first_proto {
                Some(value) => value,
                None => p.proto(activation),
            };
            match proto {
                Value::Object(next) => {
                    p = next;
                    depth += 1;
                }
                _ => break,
            }
        }
        match crate::avm1::object::find_resolve_method(Value::Object(self), activation) {
            // Mission 112: an absent name is cached only until the next GC step that frees anything (`ic::freed`):
            // with nothing freed, no string can have been replaced at the name's address, so the address identifies
            // the same name (the other kinds check the name text at the found location instead).
            Ok(None) => {
                if REC {
                    rec.kind = crate::wiiflash_m112::ABSENT;
                }
                Some(Value::Undefined)
            }
            _ => None,
        }
    }

    /// WiiFlash Mission 112: the address `Gc::as_ptr` gives (what the lookup cache stores and `Gc::from_ptr` takes).
    #[inline(always)]
    pub(crate) fn wiiflash_m112_raw(self) -> usize {
        Gc::as_ptr(self.0) as usize
    }

    /// WiiFlash Mission 146 (A): something that steers this object's cached lookups outside its map changed (its clip's
    /// child list, a child's name): new layout version. False when the object is borrowed (the caller then falls back to
    /// the global display-list epoch).
    pub(crate) fn wiiflash_m146_touch(self, mc: &Mutation<'gc>) -> bool {
        match self.0.try_borrow_mut(mc) {
            Ok(mut write) => {
                write.properties.wiiflash_m112_touch();
                true
            }
            Err(_) => false,
        }
    }

    /// WiiFlash Mission 146 (B2): the own-key value at the site hint's index, when every check the uncached lookup
    /// makes at this level gives that entry (see `crate::wiiflash_m146::SITE`). None = not usable (nothing done).
    #[inline(always)]
    /// `STRICT`: any getter refuses (the scope-level own test `wiiflash_m75_own` treats every getter as `Other`).
    pub(crate) fn wiiflash_m146_hint_get<const STRICT: bool>(self, name: AvmString<'gc>, index: usize, swf_version: u8) -> Option<Value<'gc>> {
        let read = self.0.borrow();
        if matches!(read.native, NativeObject::Super(_)) {
            return None;
        }
        let property = read.properties.wiiflash_m146_index_exact(index, name)?;
        if !property.allow_swf_version(swf_version) || property.getter().is_some_and(|g| STRICT || g.as_function().is_some()) {
            return None;
        }
        Some(property.data())
    }

    /// WiiFlash Mission 146 (B2): the index at which `name` is an own key whose plain data the lookup would return
    /// (hint fill; case-sensitive lookups only).
    pub(crate) fn wiiflash_m146_hint_index<const STRICT: bool>(self, name: AvmString<'gc>, swf_version: u8) -> Option<usize> {
        let read = self.0.borrow();
        if matches!(read.native, NativeObject::Super(_)) {
            return None;
        }
        let (i, property) = read.properties.wiiflash_m112_get_name_index(name, true)?;
        if !property.allow_swf_version(swf_version) || property.getter().is_some_and(|g| STRICT || g.as_function().is_some()) {
            return None;
        }
        Some(i)
    }

    /// WiiFlash Mission 146 (B1, PC census): the index of `name` as an own key of this object's map.
    #[cfg(not(target_os = "rvl-ios"))]
    pub(crate) fn wiiflash_m146_own_index(self, name: AvmString<'gc>, case_sensitive: bool) -> Option<usize> {
        self.0.borrow().properties.wiiflash_m112_get_name_index(name, case_sensitive).map(|(i, _)| i)
    }

    /// WiiFlash Mission 112: this object's property-map layout version.
    #[inline(always)]
    pub(crate) fn wiiflash_m112_version(self) -> u32 {
        self.0.borrow().properties.wiiflash_m112_version()
    }

    /// WiiFlash Mission #36: the value `Scope::resolve` would read from this object in one
    /// property-map lookup. `Some` only when this object (not `super`) owns a stored property
    /// `name` (same map and case rule as `has_own_property`) that is visible to this SWF version
    /// and has no getter. In exactly that case `has_property` is true (the caller has already
    /// excluded removed clips) and `get` returns this same data at prototype depth 0 (no getter,
    /// so neither `call_getter` nor `__resolve` runs). Everything else returns `None`, and the
    /// caller uses the unchanged `has_property` + `get` path.
    pub(crate) fn wiiflash_own_plain_value(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        if self.as_super_object().is_some() {
            return None;
        }
        let read = self.0.borrow();
        let property = read.properties.wiiflash_get_name(name, activation.is_case_sensitive())?;
        if property.getter().is_some() || !property.allow_swf_version(activation.swf_version()) {
            return None;
        }
        Some(property.data())
    }

    pub(super) fn call_getter(
        self,
        name: AvmString<'gc>,
        this: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Option<Value<'gc>>, Error<'gc>> {
        // TODO(moulins): is this special case necessary?
        if let Some(zuper) = self.as_super_object() {
            return zuper.this().call_getter(name, this, activation);
        }

        let (property_id, getter) = self
            .0
            .borrow()
            .properties
            .wiiflash_get_name(name, activation.is_case_sensitive())
            .filter(|property| property.allow_swf_version(activation.swf_version()))
            .map_or((0, None), |v| (v.id(), v.getter()));

        if let Some(getter) = getter
            && let Some(exec) = getter.as_function()
        {
            Ok(Some(exec.exec(
                ExecutionName::Static("[Getter]"),
                activation,
                this,
                1,
                &[],
                ExecutionReason::PropertyCall { property_id },
                getter,
            )?))
        } else {
            Ok(None)
        }
    }

    /// Call a property setter defined on this object.
    ///
    /// Returns the value returned by the setter if the setter was present and
    /// called.
    pub(super) fn call_setter(
        self,
        name: AvmString<'gc>,
        this: Value<'gc>,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Option<Value<'gc>>, Error<'gc>> {
        // TODO(moulins): is this special case necessary?
        if let Some(zuper) = self.as_super_object() {
            return zuper.this().call_setter(name, this, value, activation);
        }

        let (property_id, setter) = self
            .0
            .borrow()
            .properties
            .wiiflash_get_name(name, activation.is_case_sensitive())
            .filter(|property| property.allow_swf_version(activation.swf_version()))
            .map_or((0, None), |v| (v.id(), v.setter()));

        if let Some(setter) = setter
            && let Some(exec) = setter.as_function()
        {
            Ok(Some(exec.exec(
                ExecutionName::Static("[Setter]"),
                activation,
                this,
                1,
                &[value],
                ExecutionReason::PropertyCall { property_id },
                setter,
            )?))
        } else {
            Ok(None)
        }
    }

    /// Delete a named property from the object.
    ///
    /// Returns false if the property cannot be deleted.
    pub fn delete(self, activation: &mut Activation<'_, 'gc>, name: AvmString<'gc>) -> bool {
        // TODO(moulins): can this special case be removed (`super` never has properties to delete)
        if self.as_super_object().is_some() {
            // `super` cannot have properties deleted from it
            return false;
        }

        if let Entry::Occupied(mut entry) = self
            .0
            .borrow_mut(activation.gc())
            .properties
            .entry(name, activation.is_case_sensitive())
            && entry.get().can_delete()
        {
            entry.remove_entry();
            return true;
        }
        false
    }

    /// Define a virtual property onto a given object.
    ///
    /// A virtual property is a set of get/set functions that are called when a
    /// given named property is retrieved or stored on an object. These
    /// functions are then responsible for providing or accepting the value
    /// that is given to or taken from the AVM.
    ///
    /// It is not guaranteed that all objects accept virtual properties,
    /// especially if a property name conflicts with a built-in property, such
    /// as `__proto__`.
    pub fn add_property(
        self,
        gc_context: &Mutation<'gc>,
        name: AvmString<'gc>,
        getter: Object<'gc>,
        setter: Option<Object<'gc>>,
        attributes: Attribute,
    ) {
        //`super` cannot have properties defined on it
        if self.as_super_object().is_some() {
            return;
        }

        match self.0.borrow_mut(gc_context).properties.entry(name, false) {
            Entry::Occupied(mut entry) => entry.get_mut().set_virtual(getter, setter),
            Entry::Vacant(entry) => entry.insert(Property::new_virtual(getter, setter, attributes)),
        }
    }

    /// Define a virtual property onto a given object.
    ///
    /// A virtual property is a set of get/set functions that are called when a
    /// given named property is retrieved or stored on an object. These
    /// functions are then responsible for providing or accepting the value
    /// that is given to or taken from the AVM.
    ///
    /// It is not guaranteed that all objects accept virtual properties,
    /// especially if a property name conflicts with a built-in property, such
    /// as `__proto__`.
    pub fn add_property_with_case(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: AvmString<'gc>,
        getter: Object<'gc>,
        setter: Option<Object<'gc>>,
        attributes: Attribute,
    ) {
        //`super` cannot have properties defined on it
        if self.as_super_object().is_some() {
            return;
        }

        match self
            .0
            .borrow_mut(activation.gc())
            .properties
            .entry(name, activation.is_case_sensitive())
        {
            Entry::Occupied(mut entry) => entry.get_mut().set_virtual(getter, setter),
            Entry::Vacant(entry) => entry.insert(Property::new_virtual(getter, setter, attributes)),
        }
    }

    /// Calls the 'watcher' of a given property, if it exists.
    pub(super) fn call_watcher(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: AvmString<'gc>,
        value: &mut Value<'gc>,
        this: Object<'gc>,
    ) -> Result<(), Error<'gc>> {
        // TODO(moulins): is this special case necessary?
        if let Some(zuper) = self.as_super_object() {
            return zuper.this().call_watcher(activation, name, value, this);
        }

        let mut result = Ok(());

        // We can watch built-in properties (like tabEnabled), so property_id
        // might be 0 in that case.
        // TODO How should we handle this situation? Add some tests.
        // WiiFlash Mission 140 (B): the watcher first; the property id (a second lookup, only the watcher uses it) only
        // when there is one (before: computed for every set).
        let watcher = self
            .0
            .borrow()
            .watchers
            .get(name, activation.is_case_sensitive())
            .cloned();

        if let Some(watcher) = watcher {
            let property_id = self
                .0
                .borrow()
                .properties
                .wiiflash_get_name(name, activation.is_case_sensitive())
                .map(|p| p.id())
                .unwrap_or_default();
            let old_value = self.get_stored(name, activation)?;
            match watcher.call(activation, property_id, name, old_value, *value, this) {
                Ok(v) => *value = v,
                Err(e @ Error::ThrownValue(_)) => {
                    // The watcher sets undefined when throwing.
                    *value = Value::Undefined;
                    result = Err(e);
                }
                Err(Error::PropertyRecursionLimit) => {
                    // Just ignore the call on property recursion limit.
                }
                Err(e) => {
                    // Propagate any other errors (e.g. stack overflow).
                    result = Err(e);
                }
            };
        }

        result
    }

    /// Set the 'watcher' of a given property.
    ///
    /// The property does not need to exist at the time of this being called.
    pub fn watch(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: AvmString<'gc>,
        callback: Object<'gc>,
        user_data: Value<'gc>,
    ) {
        //`super` cannot have properties defined on it
        if self.as_super_object().is_some() {
            return;
        }

        self.0.borrow_mut(activation.gc()).watchers.insert(
            name,
            Watcher::new(callback, user_data),
            activation.is_case_sensitive(),
        );
    }

    /// Removed any assigned 'watcher' from the given property.
    ///
    /// The return value will indicate if there was a watcher present before this method was
    /// called.
    pub fn unwatch(self, activation: &mut Activation<'_, 'gc>, name: AvmString<'gc>) -> bool {
        //`super` cannot have properties defined on it
        // TODO(moulins): can this special case be removed? `super` can never have watched properties.
        if self.as_super_object().is_some() {
            return false;
        }

        self.0
            .borrow_mut(activation.gc())
            .watchers
            .remove(name, activation.is_case_sensitive())
            .is_some()
    }

    /// Define a value on an object.
    ///
    /// Unlike setting a value, this function is intended to replace any
    /// existing virtual or built-in properties already installed on a given
    /// object. As such, this should not run any setters; the resulting name
    /// slot should either be completely replaced with the value or completely
    /// untouched.
    ///
    /// It is not guaranteed that all objects accept value definitions,
    /// especially if a property name conflicts with a built-in property, such
    /// as `__proto__`.
    pub fn define_value(
        self,
        gc_context: &Mutation<'gc>,
        name: impl Into<AvmString<'gc>>,
        value: Value<'gc>,
        attributes: Attribute,
    ) {
        //`super` cannot have properties defined on it
        if self.as_super_object().is_some() {
            return;
        }

        self.0.borrow_mut(gc_context).properties.insert(
            name.into(),
            Property::new_stored(value, attributes),
            true,
        );
    }

    /// Set the attributes of a given property.
    ///
    /// Leaving `name` unspecified allows setting all properties on a given
    /// object to the same set of properties.
    ///
    /// Attributes can be set, cleared, or left as-is using the pairs of `set_`
    /// and `clear_attributes` parameters.
    pub fn set_attributes(
        self,
        gc_context: &Mutation<'gc>,
        name: Option<AvmString<'gc>>,
        set_attributes: Attribute,
        clear_attributes: Attribute,
    ) {
        // TODO(moulins): try to remove this special case? (`super` never has any properties)
        if self.as_super_object().is_some() {
            //TODO: Does ASSetPropFlags work on `super`? What would it even work on?
            return;
        }

        match name {
            None => {
                // Change *all* attributes.
                for (_name, prop) in self.0.borrow_mut(gc_context).properties.iter_mut() {
                    let new_atts = (prop.attributes() - clear_attributes) | set_attributes;
                    prop.set_attributes(new_atts);
                }
            }
            Some(name) => {
                if let Some(prop) = self
                    .0
                    .borrow_mut(gc_context)
                    .properties
                    .get_mut(name, false)
                {
                    let new_atts = (prop.attributes() - clear_attributes) | set_attributes;
                    prop.set_attributes(new_atts);
                }
            }
        }
    }

    /// Retrieve the `__proto__` of a given object.
    /// (don't confuse this with `self.prototype()`!)
    ///
    /// The proto is another object used to resolve methods across a class of
    /// multiple objects. It should also be accessible as `__proto__` from
    /// `get`.
    pub(super) fn proto(self, activation: &mut Activation<'_, 'gc>) -> Value<'gc> {
        if let Some(zuper) = self.as_super_object() {
            return zuper.proto(activation);
        }

        // Mission 19: objects are created with the interned `__proto__` as their first key.
        // That exact key is what a case-sensitive lookup would find, without hashing.
        #[cfg(feature = "wiiflash_proto_first")]
        if activation.is_case_sensitive()
            && let Some(property) = self.0.borrow().properties.first_if_key(istr!("__proto__"))
        {
            return property.data();
        }

        self.get_data(istr!("__proto__"), activation)
            .unwrap_or(Value::Undefined)
    }

    /// Retrieve the `prototype` of this object, as if it was a function.
    /// (don't confuse this with `self.proto()`!)
    pub fn prototype(self, activation: &Activation<'_, 'gc>) -> Option<Value<'gc>> {
        // Ignore getters, __proto__, and SWF version attributes.
        self.get_data(istr!("prototype"), activation)
    }

    /// Mission 19: `false` proves that `has_property` is false for all seven button handler
    /// names. It walks the same chain as `has_property`, live, on every call, so no
    /// invalidation is needed. Unusual cases answer true and take the full check.
    #[cfg(feature = "wiiflash_handler_filter")]
    pub(crate) fn wiiflash_may_have_button_handler(self, activation: &mut Activation<'_, 'gc>) -> bool {
        let mut current = self;
        for _ in 0..256 {
            let dobj = match current.native_no_super() {
                NativeObject::Super(_) => return true,
                native => native.as_display_object(),
            };
            {
                let data = current.0.borrow();
                data.properties.wiiflash_m146_mark(); // Mission 146 (H): changes to this map bump the handler epoch
                if data.properties.may_have_button_handler() {
                    return true;
                }
            }
            if crate::avm1::property_map::M145_HANDLER_NAMED.load(std::sync::atomic::Ordering::Relaxed)
                && let Some(container) = dobj.and_then(|o| o.as_container())
                && container.iter_render_list().any(|child| child.name().is_some_and(|n| may_be_button_handler_name(&n)))
            {
                return true;
            }
            match current.proto(activation) {
                Value::Object(proto) => current = proto,
                _ => return false,
            }
        }
        true
    }

    /// WiiFlash Mission 44: for a non-removed display object (never `super`) and a name that does not start with
    /// '_' and is not in this object's own map, what `has_property` and `get` would give, with one own lookup and
    /// one child scan. `has_property` checks own -> prototype chain -> display fallback; for such a name the
    /// display fallback is only the child scan (display and path properties all start with '_'), so a matching
    /// child makes it true, and `get` (prototype depth 0: own map miss, then `stage_object::get_property`, whose
    /// only non-'_' case is the same child scan) returns that child's value. Without a child it equals
    /// `proto.has_property`. All of these checks are free of side effects, so their order does not matter.
    #[cfg(feature = "wiiflash_m44_resolve")]
    pub(crate) fn wiiflash_m44_clip_lookup(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> WiiflashClipLookup<'gc> {
        self.wiiflash_m75_clip_lookup(name, activation, false)
    }

    /// WiiFlash Mission 75: `wiiflash_m44_clip_lookup`; `own_absent` = the caller has proven `has_own_property` false
    /// (`wiiflash_m75_own` gave `Absent`), so that test is not repeated.
    #[cfg(feature = "wiiflash_m44_resolve")]
    #[inline]
    pub(crate) fn wiiflash_m75_clip_lookup(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
        own_absent: bool,
    ) -> WiiflashClipLookup<'gc> {
        let Some(dobj) = self.native_no_super().as_display_object() else {
            return WiiflashClipLookup::Fallback;
        };
        if dobj.avm1_removed() || name.starts_with(b'_') || (!own_absent && self.has_own_property(activation, name)) {
            return WiiflashClipLookup::Fallback;
        }
        if let Some(value) = stage_object::get_property(dobj, name, activation) {
            return WiiflashClipLookup::Child(value);
        }
        WiiflashClipLookup::ProtoHas(match self.proto(activation) {
            Value::Object(proto) => proto.has_property(activation, name),
            _ => false,
        })
    }

    /// Checks if the object has a given named property.
    pub fn has_property(self, activation: &mut Activation<'_, 'gc>, name: AvmString<'gc>) -> bool {
        let dobj = match self.native_no_super() {
            // `super` forwards property membership tests to its underlying object.
            NativeObject::Super(zuper) => {
                return zuper.this().has_property(activation, name);
            }
            native => native.as_display_object(),
        };

        // Normal property checks
        if dobj.is_none_or(|o| !o.avm1_removed()) {
            if self.has_own_property(activation, name) {
                return true;
            } else if let Value::Object(proto) = self.proto(activation)
                && proto.has_property(activation, name)
            {
                return true;
            }
        }

        // Fallback: display object properties
        dobj.is_some_and(|o| stage_object::has_display_object_property(o, activation, name))
    }

    /// Checks if the object has a given named property on itself (and not,
    /// say, the object's prototype or superclass)
    pub fn has_own_property(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: AvmString<'gc>,
    ) -> bool {
        if let Some(zuper) = self.as_super_object() {
            // `super` forwards property membership tests to its underlying object,
            // even though it can't be enumerated.
            return zuper.this().has_own_property(activation, name);
        }

        // Note that `hasOwnProperty` does NOT return true for display object properties.
        // WiiFlash Mission 75: the same key test through the lookup with the memoised name hash (same index).
        if crate::wiiflash_profile::m75_on(1) {
            return self
                .0
                .borrow()
                .properties
                .wiiflash_get_name(name, activation.is_case_sensitive())
                .is_some();
        }
        self.0
            .borrow()
            .properties
            .contains_key(name, activation.is_case_sensitive())
    }

    /// WiiFlash Mission 75: the M36 own lookup with three answers: `Plain(data)` exactly when
    /// `wiiflash_own_plain_value` gives `Some(data)`; `Absent` when this object is not `super` and its map has no key
    /// `name` under the current case rule (then `has_own_property` is false); `Other` otherwise (a getter, or a key
    /// hidden from this SWF version, or `super`).
    // WiiFlash Mission 112: always inline (the M112 opt-in branch in Scope::resolve made LLVM outline it: a call and an
    // 8-GPR frame per scope level on the Wii; D2 had it inlined).
    #[inline(always)]
    pub(crate) fn wiiflash_m75_own(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> WiiflashM75Own<'gc> {
        if self.as_super_object().is_some() {
            return WiiflashM75Own::Other;
        }
        let read = self.0.borrow();
        match read.properties.wiiflash_m75_get_name(name, activation.is_case_sensitive()) {
            None => WiiflashM75Own::Absent,
            Some(property) if property.getter().is_some() || !property.allow_swf_version(activation.swf_version()) => {
                WiiflashM75Own::Other
            }
            Some(property) => WiiflashM75Own::Plain(property.data()),
        }
    }

    /// WiiFlash Mission 112 (opt-in m112-var-on.txt): `wiiflash_m75_own` through the lookup cache (same three answers).
    /// Hit: a PROTO slot of depth 1 (the key is this object's own, at `index`) with the same layout version, whose
    /// key at `index` is `name` (`wiiflash_m112_index_named`); the property found there is plain (no getter) and
    /// visible to this SWF version, as `wiiflash_m75_own` requires; anything else is not a hit. Miss: the same lookup
    /// as `wiiflash_m75_own` (with the entry's index) and, for a plain value, the slot the GetMember recording walk
    /// fills for it (that walk also stops at depth 0 with PROTO, n 1, at this index). `super` objects: `Other`, as
    /// `wiiflash_m75_own` (they are never filled).
    #[inline(never)]
    pub(crate) fn wiiflash_m112_own(self, name: AvmString<'gc>, activation: &mut Activation<'_, 'gc>) -> WiiflashM75Own<'gc> {
        use crate::wiiflash_m112 as ic;
        let case_sensitive = activation.is_case_sensitive();
        let swf_version = activation.swf_version();
        let mode = ic::mode(case_sensitive, swf_version);
        let obj = Gc::as_ptr(self.0) as usize;
        let w: &crate::string::WStr = name.as_wstr();
        let (nptr, nlen) = (w as *const crate::string::WStr as *const u8 as usize, w.len() as u32);
        let i = ic::index(obj, if ic::stress() { nlen as usize } else { nptr });
        let st = ic::st();
        let tab = unsafe { (*st).slots };
        if !tab.is_null() {
            // SAFETY: i < N; the table is only freed between frames.
            let slot = unsafe { *tab.add(i) };
            if slot.obj == obj
                && (slot.name == nptr || ic::stress())
                && slot.nlen == nlen
                && slot.mode == mode
                && slot.kind == ic::PROTO
                && slot.n == 1
                && slot.epoch == unsafe { (*st).gc }
                && (!slot.clip || slot.dl == unsafe { (*st).dl })
            {
                let read = self.0.borrow();
                if read.properties.wiiflash_m112_version() == slot.ver[0]
                    && let Some(property) = read.properties.wiiflash_m112_index_named(slot.index as usize, name, case_sensitive)
                    && property.getter().is_none()
                    && property.allow_swf_version(swf_version)
                {
                    let value = property.data();
                    drop(read);
                    ic::count(ic::VAR_HIT);
                    if ic::verify() {
                        self.wiiflash_m112_own_verify(name, value, activation);
                    }
                    return WiiflashM75Own::Plain(value);
                }
            }
        }
        ic::count(ic::VAR_MISS);
        self.wiiflash_m112_own_miss(name, activation, i, obj, nptr, nlen, mode)
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn wiiflash_m112_own_miss(
        self,
        name: AvmString<'gc>,
        activation: &mut Activation<'_, 'gc>,
        i: usize,
        obj: usize,
        nptr: usize,
        nlen: u32,
        mode: u16,
    ) -> WiiflashM75Own<'gc> {
        use crate::wiiflash_m112 as ic;
        if self.as_super_object().is_some() {
            return WiiflashM75Own::Other;
        }
        let read = self.0.borrow();
        let (index, property) = match read.properties.wiiflash_m112_get_name_index(name, activation.is_case_sensitive()) {
            None => return WiiflashM75Own::Absent,
            Some(found) => found,
        };
        if property.getter().is_some() || !property.allow_swf_version(activation.swf_version()) {
            return WiiflashM75Own::Other;
        }
        let value = property.data();
        let ver = read.properties.wiiflash_m112_version();
        drop(read);
        let mut tab = unsafe { (*ic::st()).slots };
        if tab.is_null() {
            tab = ic::ensure_table();
        }
        if !tab.is_null() {
            ic::count(ic::VAR_FILL);
            unsafe {
                let s = &mut *ic::st();
                *tab.add(i) = ic::Slot { epoch: s.gc, obj, name: nptr, nlen, mode, kind: ic::PROTO, n: 1, clip: false, ptr: [obj, 0, 0], ver: [ver, 0, 0], dl: s.dl, index: index as u32 };
            }
        }
        WiiflashM75Own::Plain(value)
    }

    /// WiiFlash Mission 112 verify mode (PC): `wiiflash_m75_own` must give the same plain value.
    #[cold]
    #[inline(never)]
    fn wiiflash_m112_own_verify(self, name: AvmString<'gc>, fast: Value<'gc>, activation: &mut Activation<'_, 'gc>) {
        use crate::wiiflash_m112 as ic;
        ic::count(ic::VERIFY_N);
        let same = match self.wiiflash_m75_own(name, activation) {
            WiiflashM75Own::Plain(Value::Number(a)) => matches!(fast, Value::Number(b) if a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())),
            WiiflashM75Own::Plain(a) => a == fast,
            _ => false,
        };
        if !same {
            ic::count(ic::VAR_DIFF);
            ic::count(ic::VERIFY_DIFF);
            #[cfg(not(target_os = "rvl-ios"))]
            println!("m112 verify: GetVariable own {name} differs: fast {fast:?}");
        }
    }

    /// WiiFlash Mission 75: `has_property` for an object that the caller has proven is not `super`, not a removed
    /// clip and has no own key `name` (`wiiflash_m75_own` gave `Absent`, nothing changed since): has_property's own
    /// test is then false, so what remains is its prototype test, then its display-object fallback, in that order.
    pub(crate) fn wiiflash_m75_has_property_not_own(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: AvmString<'gc>,
    ) -> bool {
        let dobj = self.native_no_super().as_display_object();
        if let Value::Object(proto) = self.proto(activation)
            && proto.has_property(activation, name)
        {
            return true;
        }
        dobj.is_some_and(|o| stage_object::has_display_object_property(o, activation, name))
    }

    /// Checks if the object has a given named property on itself that is
    /// virtual.
    pub(crate) fn has_own_virtual(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: AvmString<'gc>,
    ) -> bool {
        if let Some(zuper) = self.as_super_object() {
            // `super` forwards property membership tests to its underlying object,
            // even though it can't be enumerated.
            return zuper.this().has_own_virtual(activation, name);
        }

        self.0
            .borrow()
            .properties
            .get(name, activation.is_case_sensitive())
            .is_some_and(|property| {
                property.is_virtual() && property.allow_swf_version(activation.swf_version())
            })
    }

    /// Checks if a named property appears when enumerating the object.
    pub fn is_property_enumerable(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: AvmString<'gc>,
    ) -> bool {
        if let Some(zuper) = self.as_super_object() {
            // `super` forwards property membership tests to its underlying object,
            // even though it can't be enumerated.
            return zuper.this().is_property_enumerable(activation, name);
        }

        self.0
            .borrow()
            .properties
            .get(name, activation.is_case_sensitive())
            .is_some_and(|property| property.is_enumerable())
    }

    /// Enumerate the object.
    pub fn get_keys(
        self,
        activation: &mut Activation<'_, 'gc>,
        include_hidden: bool,
    ) -> Vec<AvmString<'gc>> {
        // TODO(moulins): can this special case be removed?
        if self.as_super_object().is_some() {
            return vec![];
        }

        let proto_keys = if let Value::Object(proto) = self.proto(activation) {
            proto.get_keys(activation, include_hidden)
        } else {
            Vec::new()
        };
        let mut out_keys = vec![];

        // Prototype keys come first.
        out_keys.extend(
            proto_keys
                .into_iter()
                .filter(|k| !self.has_own_property(activation, *k)),
        );

        // Then our own keys.
        let read = self.0.borrow();
        out_keys.extend(read.properties.iter().filter_map(move |(k, p)| {
            if include_hidden || p.is_enumerable() {
                Some(k)
            } else {
                None
            }
        }));

        // Then display object keys.
        if let Some(dobj) = read.native.as_display_object() {
            stage_object::enumerate_keys(dobj, &mut out_keys);
        }

        out_keys
    }

    /// Enumerate all interfaces implemented by this object.
    pub(super) fn interfaces(self) -> Ref<'gc, [Object<'gc>]> {
        Ref::map(self.0.borrow(), |this| match &this.interfaces {
            Some(slice) => slice.as_slice(),
            None => &[],
        })
    }

    /// Set the interface list for this object. (Only useful for prototypes.)
    /// Calling this a second time will have no effect.
    pub fn set_interfaces(self, gc_context: &Mutation<'gc>, iface_list: Vec<Object<'gc>>) {
        if self.as_super_object().is_some() {
            // `super` cannot have interfaces set on it
            return;
        }

        let mut write = self.0.borrow_mut(gc_context);
        write.interfaces.get_or_insert(iface_list);
    }

    pub(super) fn native_no_super(self) -> NativeObject<'gc> {
        self.0.borrow().native
    }

    pub fn native(self) -> NativeObject<'gc> {
        match self.0.borrow().native {
            // TODO(moulins): can `super` point to another `super`?
            NativeObject::Super(zuper) => zuper.this().native(),
            native => native,
        }
    }

    pub fn set_native(self, mc: &Mutation<'gc>, native: NativeObject<'gc>) {
        assert!(!matches!(native, NativeObject::None));

        let old_native = self.0.borrow().native;
        match old_native {
            // TODO(moulins): can `super` point to another `super`?
            NativeObject::Super(zuper) => zuper.this().set_native(mc, native),
            NativeObject::None => {
                // WiiFlash Mission 112: the native part steers lookups (display objects): new layout version.
                let mut write = self.0.borrow_mut(mc);
                write.native = native;
                write.properties.wiiflash_m112_touch();
            }
            // Trying to construct the same object twice (e.g. with `super()`) does nothing.
            _ if mem::discriminant(&old_native) == mem::discriminant(&native) => (),
            // FIXME: in FP, some native classes (e.g. Sound) appear to be constructible over
            // display objects; we don't support this properly.
            // See the `avm1/register_class_with_sound` test for an example.
            _ => tracing::warn!(
                "AVM1: tried to call set_native on an-already constructed native Object"
            ),
        }
    }

    /// Get the underlying super object, if it exists.
    pub(super) fn as_super_object(self) -> Option<SuperObject<'gc>> {
        if let NativeObject::Super(zuper) = self.native_no_super() {
            Some(zuper)
        } else {
            None
        }
    }

    /// Get the underlying function for this object, if it exists.
    pub fn as_function(self) -> Option<FunctionObject<'gc>> {
        // Even though `super` calls the class constructor, it doesn't count as a function.
        if let NativeObject::Function(func) = self.native_no_super() {
            Some(*func)
        } else {
            None
        }
    }

    /// Get the underlying stage object, if it exists, but doesn't follow `super` objects.
    /// WiiFlash Mission 71: no native data and an empty property map (see Scope::resolve).
    #[inline]
    pub(crate) fn wiiflash_m71_empty_plain(self) -> bool {
        let read = self.0.borrow();
        matches!(read.native, NativeObject::None) && read.properties.wiiflash_m71_is_empty()
    }

    /// WiiFlash Mission 71: `as_display_object_no_super().is_some()`, inlined.
    #[inline]
    pub(crate) fn wiiflash_m71_is_display_object(self) -> bool {
        self.0.borrow().native.as_display_object().is_some()
    }

    pub fn as_display_object_no_super(self) -> Option<DisplayObject<'gc>> {
        self.0.borrow().native.as_display_object()
    }

    /// Check if this object is a native array.
    ///
    /// This doesn't inspect the object's prototype chain, and so is unrelated to
    /// `instanceof Array`.
    ///
    /// Note that many built-ins don't check this and instead treat any object as
    /// array-like via its `length` and numeric properties.
    pub fn is_native_array(self) -> bool {
        matches!(self.native(), NativeObject::Array(_))
    }

    /// Get the underlying display node for this object, if it exists.
    pub fn as_display_object(self) -> Option<DisplayObject<'gc>> {
        //`super` actually can be used to invoke MovieClip methods
        self.native().as_display_object()
    }

    pub fn as_ptr(&self) -> *const ObjectPtr {
        self.0.as_ptr() as *const ObjectPtr
    }

    /// Gets the length of this object, as if it were an array.
    pub fn length(self, activation: &mut Activation<'_, 'gc>) -> Result<i32, Error<'gc>> {
        // TODO(moulins): can this special case be removed? `super` should never have a length property
        if self.as_super_object().is_some() {
            return Ok(0);
        }

        self.get_data(istr!("length"), activation)
            .unwrap_or(Value::Undefined)
            .coerce_to_i32(activation)
    }

    /// Mission 19: the loop in `Array.shift` moves every key to the end of the map, one
    /// O(n) removal at a time. When this is a real array, whose elements are the last
    /// `length` entries in index order and are plain stored values, and whose length is a
    /// number, the loop's result is: same keys in the same order, values moved down one,
    /// and `set_length` then removes the last key. Otherwise returns false and the caller
    /// runs the original loop. Neither path calls watchers or setters.
    #[cfg(feature = "wiiflash_fast_shift")]
    pub(crate) fn wiiflash_shift_elements(
        self,
        activation: &mut Activation<'_, 'gc>,
        length: i32,
    ) -> bool {
        if length < 2 || !self.is_native_array() {
            return false;
        }
        if !matches!(self.get_data(istr!("length"), activation), Some(Value::Number(_))) {
            return false;
        }
        let n = length as usize;
        self.0.borrow_mut(activation.gc()).properties.wiiflash_rotate_tail(
            n,
            |i, key| key == IndexName::new(i as i32).as_wstr(),
            |property| property.is_plain_stored(),
        )
    }

    /// Sets the length of this object, as if it were an array.
    pub fn set_length(
        self,
        activation: &mut Activation<'_, 'gc>,
        new_length: i32,
    ) -> Result<(), Error<'gc>> {
        // `super` cannot have properties set on it
        if self.as_super_object().is_some() {
            return Ok(());
        }

        if self.is_native_array() {
            let old_length = self.get_data(istr!("length"), activation);
            if let Some(Value::Number(old_length)) = old_length {
                for i in new_length.max(0)..f64_to_wrapping_i32(old_length) {
                    self.delete_element(activation, i);
                }
            }
        }

        self.set_data(istr!("length"), new_length.into(), activation)
    }

    /// Checks if this object has an element, as if it were an array.
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn has_element(self, activation: &mut Activation<'_, 'gc>, index: i32) -> bool {
        // TODO(moulins): can this special case be removed? (as `super` never has elements)
        if self.as_super_object().is_some() {
            return false;
        }

        #[cfg(feature="wiiflash_borrowed_indices")]
        {let name=IndexName::new(index);return self.0.borrow().properties.contains_key(name.as_wstr(),activation.is_case_sensitive());}
        #[cfg(not(feature="wiiflash_borrowed_indices"))]
        {let index_str = element_name(activation, index);self.has_own_property(activation, index_str)}
    }

    /// Gets a property of this object, as if it were an array.
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn get_element(self, activation: &mut Activation<'_, 'gc>, index: i32) -> Value<'gc> {
        // TODO(moulins): can this special case be removed? (as `super` never has elements to delete)
        if self.as_super_object().is_some() {
            return Value::Undefined;
        }

        #[cfg(feature="wiiflash_borrowed_indices")]
        {let name=IndexName::new(index);return self.0.borrow().properties.get(name.as_wstr(),activation.is_case_sensitive()).map(|p|p.data()).unwrap_or(Value::Undefined);}
        #[cfg(not(feature="wiiflash_borrowed_indices"))]
        {let index_str = element_name(activation, index);self.get_data(index_str, activation).unwrap_or(Value::Undefined)}
    }

    /// Sets a property of this object, as if it were an array.
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn set_element(
        self,
        activation: &mut Activation<'_, 'gc>,
        index: i32,
        value: Value<'gc>,
    ) -> Result<(), Error<'gc>> {
        match self.native_no_super() {
            // `super` cannot have properties set on it
            NativeObject::Super(_) => return Ok(()),
            NativeObject::Array(_) => {
                let length = self.length(activation)?;
                if index >= length {
                    self.set_length(activation, index.wrapping_add(1))?;
                }
            }
            _ => (),
        }

        #[cfg(feature="wiiflash_borrowed_indices")]
        {
            let name=IndexName::new(index);
            // set_data currently ignores attributes/virtual setters and has no
            // watcher call. Preserve that exact operation on an existing key.
            {let mut object=self.0.borrow_mut(activation.gc());if let Some(p)=object.properties.wiiflash_m112_get_mut_data(name.as_wstr(),activation.is_case_sensitive()){p.set_data(value);return Ok(());}}
            // A new property needs an owned, traced key. Never retain the stack view.
            let key = AvmString::new(activation.gc(),name.as_wstr().to_owned());
            return self.set_data(key,value,activation);
        }
        #[cfg(not(feature="wiiflash_borrowed_indices"))]
        {let index_str = element_name(activation, index);self.set_data(index_str, value, activation)}
    }

    /// Deletes a property of this object as if it were an array.
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn delete_element(self, activation: &mut Activation<'_, 'gc>, index: i32) -> bool {
        // TODO(moulins): can this special case be removed? (as `super` never has elements to delete)
        if self.as_super_object().is_some() {
            return false;
        }

        #[cfg(feature="wiiflash_borrowed_indices")]
        {
            let name=IndexName::new(index);let mut object=self.0.borrow_mut(activation.gc());let case=activation.is_case_sensitive();
            if object.properties.get(name.as_wstr(),case).is_some_and(|p|p.can_delete()) {object.properties.remove(name.as_wstr(),case);return true;}
            return false;
        }
        #[cfg(not(feature="wiiflash_borrowed_indices"))]
        {let index_str = element_name(activation, index);self.delete(activation, index_str)}
    }
}

// Stack-owned ASCII decimal name; only borrowed during a property-map call.
#[cfg(feature="wiiflash_borrowed_indices")]
struct IndexName{bytes:[u8;11],start:usize}
#[cfg(feature="wiiflash_borrowed_indices")]
impl IndexName {
 fn new(index:i32)->Self{let mut out=Self{bytes:[0;11],start:11};let mut n=index.unsigned_abs();loop{out.start-=1;out.bytes[out.start]=b'0'+(n%10)as u8;n/=10;if n==0{break;}}if index<0{out.start-=1;out.bytes[out.start]=b'-';}out}
 fn as_wstr(&self)->&WStr{WStr::from_units(&self.bytes[self.start..])}
}
#[cfg(all(test,feature="wiiflash_borrowed_indices"))]
mod index_name_tests {
 use super::*;
 #[test]fn index_name_matches_i32_decimal_boundaries_and_samples(){
  for n in [i32::MIN,i32::MAX,-100000,-10,-1,0,1,9,10,100,100000]{assert_eq!(IndexName::new(n).as_wstr(),WStr::from_units(n.to_string().as_bytes()));}
  let mut n=12345u32;for _ in 0..100000{n=n.wrapping_mul(1664525).wrapping_add(1013904223);assert_eq!(IndexName::new(n as i32).as_wstr(),WStr::from_units((n as i32).to_string().as_bytes()));}
 }
}

// Reuse only digit atoms already rooted by StringContext. All property operations,
// lookup rules and unusual/negative/multi-digit index conversions remain unchanged.
#[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
fn element_name<'gc>(activation:&mut Activation<'_, 'gc>,index:i32)->AvmString<'gc> {
    #[cfg(feature="wiiflash_small_indices")]
    if (0..=9).contains(&index) {return activation.context.strings.ascii_char(b'0'+index as u8);}
    // WiiFlash Mission 106: bounded integer-string cache (same text)
    activation.context.strings.wiiflash_int_string(index)
}

fn parse_array_index(name: AvmString<'_>) -> Option<i32> {
    let name = name.trim_start_matches(|c| match u8::try_from(c) {
        Ok(c) => c.is_ascii_whitespace(),
        Err(_) => false,
    });

    name.parse::<std::num::Wrapping<i32>>().ok().map(|i| i.0)
}
