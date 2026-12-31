//! Default AVM2 object impl

use crate::avm2::activation::Activation;
use crate::avm2::class::Class;
use crate::avm2::dynamic_map::{DynamicKey, DynamicMap};
use crate::avm2::error;
use crate::avm2::index::{ArrayIndex, parse_u32_index};
use crate::avm2::object::{ClassObject, FunctionObject, Object, TObject};
use crate::avm2::value::Value;
use crate::avm2::vtable::VTable;
use crate::avm2::{Error, Multiname, QName};
use crate::context::UpdateContext;
use crate::string::AvmString;
use gc_arena::barrier::{field, unlock};
use gc_arena::{
    Collect, DynamicRoot, Gc, GcWeak, Mutation, Rootable,
    lock::{Lock, RefLock},
};
use std::cell::{Ref, RefMut};
use std::fmt::Debug;

/// A class instance allocator that allocates `ScriptObject`s.
pub fn scriptobject_allocator<'gc>(
    class: ClassObject<'gc>,
    activation: &mut Activation<'_, 'gc>,
) -> Result<Object<'gc>, Error<'gc>> {
    let base = ScriptObjectData::new(class);

    Ok(ScriptObject(Gc::new(activation.gc(), base)).into())
}

/// Default implementation of `avm2::Object`.
#[derive(Clone, Collect, Copy)]
#[collect(no_drop)]
pub struct ScriptObject<'gc>(pub Gc<'gc, ScriptObjectData<'gc>>);

#[derive(Clone, Collect, Copy, Debug)]
#[collect(no_drop)]
pub struct ScriptObjectWeak<'gc>(pub GcWeak<'gc, ScriptObjectData<'gc>>);

#[derive(Clone)]
pub struct ScriptObjectHandle(DynamicRoot<Rootable![ScriptObjectData<'_>]>);

impl ScriptObjectHandle {
    pub fn stash<'gc>(context: &UpdateContext<'gc>, this: ScriptObject<'gc>) -> Self {
        Self(context.dynamic_root.stash(context.gc(), this.0))
    }

    pub fn fetch<'gc>(&self, context: &UpdateContext<'gc>) -> ScriptObject<'gc> {
        ScriptObject(context.dynamic_root.fetch(&self.0))
    }
}

/// Base data common to all `TObject` implementations.
///
/// Host implementations of `TObject` should embed `ScriptObjectData` and
/// forward any trait method implementations it does not overwrite to this
/// struct.
#[derive(Clone, Collect)]
#[collect(no_drop)]
#[repr(align(8))]
pub struct ScriptObjectData<'gc> {
    /// Values stored on this object.
    #[cfg(not(feature = "wiiflash_compact_objects"))]
    values: RefLock<DynamicMap<DynamicKey<'gc>, Value<'gc>>>,
    /// WiiFlash Mission 130 (C1, feature wiiflash_compact_objects): the dynamic values and the bound methods, in one box
    /// made at the first insert / bound method (4 bytes on the Wii until then instead of 2 x 8).
    #[cfg(feature = "wiiflash_compact_objects")]
    cold: M130ColdCell<'gc>,

    /// Slots stored on this object.
    /// WiiFlash Mission 130 (B3, feature wiiflash_compact_slots): 8-byte packed values on the Wii (16 B Value before).
    #[cfg(not(any(feature = "wiiflash_compact_slots", feature = "wiiflash_split_slots")))]
    slots: Box<[Lock<Value<'gc>>]>,
    /// WiiFlash Mission 156 (F1): type bytes apart from the payloads, 9 bytes per slot.
    #[cfg(feature = "wiiflash_split_slots")]
    slots: crate::avm2::m156_slots::Slots<'gc>,
    #[cfg(feature = "wiiflash_compact_slots")]
    slots: Box<[Lock<crate::avm2::packed_value::PackedValue<'gc>>]>,

    /// Methods stored on this object.
    /// WiiFlash Mission 120 (A5): allocated at the first bound method (4 bytes until then instead of a 12-byte Vec).
    #[cfg(not(feature = "wiiflash_compact_objects"))]
    bound_methods: RefLock<Option<Box<Vec<(u32, FunctionObject<'gc>)>>>>,

    /// Implicit prototype of this script object.
    /// WiiFlash Mission 156 (E1): with compact objects it stands once in the vtable (`VTable::shared_proto`); an object
    /// whose prototype is another one keeps it in its cold box (`OwnProto`). 8 bytes less per object on the Wii.
    #[cfg(not(feature = "wiiflash_compact_objects"))]
    proto: Lock<Option<Object<'gc>>>,

    /// The `Class` that this is an instance of.
    instance_class: Class<'gc>,

    /// The table used for non-dynamic property lookups.
    vtable: Lock<VTable<'gc>>,
}

type M130Bound<'gc> = Option<Box<Vec<(u32, FunctionObject<'gc>)>>>;

/// WiiFlash Mission 130 (C1): the rarely present parts of an AS3 object. Each keeps its own lock, exactly as when they
/// were fields of ScriptObjectData.
#[cfg(feature = "wiiflash_compact_objects")]
#[derive(Clone, Collect, Default)]
#[collect(no_drop)]
pub struct M130Cold<'gc> {
    values: RefLock<DynamicMap<DynamicKey<'gc>, Value<'gc>>>,
    bound_methods: RefLock<M130Bound<'gc>>,
    /// Mission 156 (E1)
    proto: Lock<OwnProto<'gc>>,
}

/// WiiFlash Mission 156 (E1): the prototype of an object with a cold box.
#[cfg(feature = "wiiflash_compact_objects")]
#[derive(Clone, Copy, Collect, Default)]
#[collect(no_drop)]
enum OwnProto<'gc> {
    /// The vtable's shared prototype.
    #[default]
    Shared,
    /// Its own (`None` = no prototype).
    Own(Option<Object<'gc>>),
}

/// WiiFlash Mission 130 (C1): the cold box, made once and never removed (4 bytes on the Wii).
#[cfg(feature = "wiiflash_compact_objects")]
#[derive(Default)]
pub struct M130ColdCell<'gc>(std::cell::OnceCell<Box<M130Cold<'gc>>>);

#[cfg(feature = "wiiflash_compact_objects")]
impl Clone for M130ColdCell<'_> {
    fn clone(&self) -> Self {
        let c = std::cell::OnceCell::new();
        if let Some(b) = self.0.get() {
            let _ = c.set(b.clone());
        }
        M130ColdCell(c)
    }
}

// SAFETY: traces the box when it exists. The box is made empty (nothing to trace) and GC pointers only enter it through
// `values_mut` / `bound_methods_mut`, which run the owner's write barrier first (as for the former fields).
#[cfg(feature = "wiiflash_compact_objects")]
unsafe impl<'gc> Collect<'gc> for M130ColdCell<'gc> {
    #[inline]
    fn trace<C: gc_arena::collect::Trace<'gc>>(&self, cc: &mut C) {
        if let Some(b) = self.0.get() {
            cc.trace(&**b);
        }
    }
}

#[cfg(all(feature = "wiiflash_compact_objects", target_pointer_width = "32", not(feature = "wiiflash_split_slots")))]
const _: () = assert!(std::mem::size_of::<ScriptObjectData<'static>>() == 24);
#[cfg(all(feature = "wiiflash_compact_objects", target_pointer_width = "32", feature = "wiiflash_split_slots"))]
const _: () = assert!(std::mem::size_of::<ScriptObjectData<'static>>() == 16); // Mission 156 (F1, E1)

/// WiiFlash Mission 130 (C1): what an object without a cold box reads (empty, never borrowed mutably: every write goes
/// through the object's own box). Plain statics (C1b; no thread-local).
#[cfg(feature = "wiiflash_compact_objects")]
struct M130Empty<T>(T);
#[cfg(feature = "wiiflash_compact_objects")]
// SAFETY: only ever borrowed shared (never written: every write goes through an object's own box), and AVM2 objects
// are used on the player thread only; the borrow counter is the only thing that changes.
unsafe impl<T> Sync for M130Empty<T> {}
#[cfg(feature = "wiiflash_compact_objects")]
static M130_EMPTY_VALUES: M130Empty<RefLock<DynamicMap<DynamicKey<'static>, Value<'static>>>> =
    M130Empty(RefLock::new(DynamicMap::m130_empty()));
#[cfg(feature = "wiiflash_compact_objects")]
static M130_EMPTY_BOUND: M130Empty<RefLock<M130Bound<'static>>> = M130Empty(RefLock::new(None));
#[cfg(feature = "wiiflash_compact_objects")]
fn m130_empty_values<'a, 'gc>() -> &'a RefLock<DynamicMap<DynamicKey<'gc>, Value<'gc>>> {
    let p = &M130_EMPTY_VALUES.0 as *const RefLock<DynamicMap<DynamicKey<'static>, Value<'static>>>;
    // SAFETY: an empty map holds no GC pointer, so its type differs only in an unused lifetime; it lives forever
    unsafe { &*(p as *const RefLock<DynamicMap<DynamicKey<'gc>, Value<'gc>>>) }
}
#[cfg(feature = "wiiflash_compact_objects")]
fn m130_empty_bound<'a, 'gc>() -> &'a RefLock<M130Bound<'gc>> {
    let p = &M130_EMPTY_BOUND.0 as *const RefLock<M130Bound<'static>>;
    // SAFETY: as above (None)
    unsafe { &*(p as *const RefLock<M130Bound<'gc>>) }
}

#[cfg(feature = "wiiflash_compact_objects")]
impl<'gc> ScriptObjectData<'gc> {
    #[inline]
    fn m130_values(&self) -> &RefLock<DynamicMap<DynamicKey<'gc>, Value<'gc>>> {
        match self.cold.0.get() {
            Some(c) => &c.values,
            None => m130_empty_values(),
        }
    }
    #[inline]
    fn m130_bound(&self) -> &RefLock<M130Bound<'gc>> {
        match self.cold.0.get() {
            Some(c) => &c.bound_methods,
            None => m130_empty_bound(),
        }
    }
    #[inline]
    fn m130_cold(&self) -> &M130Cold<'gc> {
        self.cold.0.get_or_init(Box::default)
    }
}

impl<'gc> ScriptObjectData<'gc> {
    /// WiiFlash Mission 156 (E1): the prototype (own one first, else the vtable's shared one).
    #[cfg(feature = "wiiflash_compact_objects")]
    #[inline]
    fn m156_proto(&self) -> Option<Object<'gc>> {
        match self.cold.0.get().map(|c| c.proto.get()) {
            Some(OwnProto::Own(p)) => p,
            _ => self.vtable.get().shared_proto().unwrap_or(None),
        }
    }
    #[cfg(not(feature = "wiiflash_compact_objects"))]
    #[inline]
    fn m156_proto(&self) -> Option<Object<'gc>> {
        self.proto.get()
    }
}

/// WiiFlash Mission 129 (C6): what the AVM2 JIT's inline slot read checks its assumptions against at run time.
impl<'gc> ScriptObjectData<'gc> {
    /// Mission 130 (A1, diagnostic census): this object's storage facts (reads only).
    #[cfg(feature = "wiiflash_census")]
    pub fn m130_census(&self, c: &mut crate::wiiflash_m130_census::Census<'gc>, gc_bytes: usize, kind: &'static str) {
        for s in self.slots.iter() {
            #[cfg(feature = "wiiflash_split_slots")]
            c.slot_tags.add(&s);
            #[cfg(not(any(feature = "wiiflash_compact_slots", feature = "wiiflash_split_slots")))]
            c.slot_tags.add(&s.get());
            #[cfg(feature = "wiiflash_compact_slots")]
            c.slot_tags.add(&s.get().get());
        }
        #[cfg(not(feature = "wiiflash_compact_objects"))]
        let (bl, vl) = (&self.bound_methods, &self.values);
        #[cfg(feature = "wiiflash_compact_objects")]
        let (bl, vl) = (self.m130_bound(), self.m130_values());
        let (bound_alloc, bound_len, bound_cap) = match bl.try_borrow() {
            Ok(b) => match &*b {
                Some(v) => (true, v.len(), v.capacity()),
                None => (false, 0, 0),
            },
            Err(_) => (false, 0, 0),
        };
        let (dyn_alloc, dyn_len, dyn_cap) = match vl.try_borrow() {
            Ok(m) => {
                for (_, p) in m.iter() {
                    c.dyn_tags.add(&p.value);
                }
                (m.m130_allocated(), m.len(), m.m130_capacity())
            }
            Err(_) => (false, 0, 0),
        };
        c.object(
            crate::wiiflash_m130_census::ObjFacts {
                class: self.instance_class,
                slots: self.slots.len(),
                bound_alloc,
                bound_len,
                bound_cap,
                dyn_alloc,
                dyn_len,
                dyn_cap,
                proto_set: self.m156_proto().is_some(),
            },
            gc_bytes,
            kind,
        );
    }
    /// Byte offset of `slots` (a `Box<[Lock<Value>]>`: data pointer + length) in this struct.
    pub fn m129_slots_offset() -> usize {
        std::mem::offset_of!(ScriptObjectData<'static>, slots)
    }
    /// Mission 156 (F1): the slots are stored with their type bytes apart (`m156_slots`).
    pub const M156_SPLIT: bool = cfg!(feature = "wiiflash_split_slots");
    /// Size of one slot.
    pub fn m129_slot_size() -> usize {
        std::mem::size_of_val(&ScriptObjectData::<'static>::m130_slot_probe())
    }
    #[cfg(not(feature = "wiiflash_compact_slots"))]
    fn m130_slot_probe() -> Lock<Value<'static>> {
        Lock::new(Value::Undefined)
    }
    #[cfg(feature = "wiiflash_compact_slots")]
    fn m130_slot_probe() -> Lock<crate::avm2::packed_value::PackedValue<'static>> {
        Lock::new(crate::avm2::packed_value::PackedValue::try_pack(Value::Undefined).unwrap())
    }

    /// The slots' data address and length.
    #[cfg(feature = "wiiflash_split_slots")]
    pub fn m129_slots_raw(&self) -> (usize, usize) {
        self.slots.raw()
    }
    /// The slots' data address and length.
    #[cfg(not(feature = "wiiflash_split_slots"))]
    pub fn m129_slots_raw(&self) -> (usize, usize) {
        (self.slots.as_ptr() as usize, self.slots.len())
    }
}

impl<'gc> TObject<'gc> for ScriptObject<'gc> {
    fn gc_base(&self) -> Gc<'gc, ScriptObjectData<'gc>> {
        self.0
    }
}

pub fn maybe_int_property(name: AvmString<'_>) -> DynamicKey<'_> {
    // Due to a quirk in avmplus, only values that fit in 28 bits are considered
    // to be integers. Other values remain strings.
    const MAX_U28: u32 = 2u32.pow(28) - 1;

    if let Some(val) = parse_u32_index(&name, MAX_U28) {
        DynamicKey::Uint(val)
    } else {
        DynamicKey::String(name)
    }
}

impl<'gc> ScriptObject<'gc> {
    /// Creates an instance of the Object class, exactly as if `new Object()`
    /// were called, but without going through any construction or call
    /// machinery (since it's unnecessary for the Object class).
    pub fn new_object(context: &mut UpdateContext<'gc>) -> Object<'gc> {
        let object_class = context.avm2.classes().object;

        ScriptObject(Gc::new(context.gc(), ScriptObjectData::new(object_class))).into()
    }

    /// Construct an instance with a possibly-none class and proto chain.
    /// NOTE: this is a low-level function.
    /// This should *not* be used unless you really need
    /// to do something low-level, weird or lazily initialize the object.
    /// You shouldn't let scripts observe this weirdness.
    ///
    /// The proper way to create a normal empty ScriptObject (AS "Object") is to call
    /// `ScriptObject::new_object(activation.context)`.
    ///
    /// Calling `custom_object(mc, object_class, object_class.prototype()` is
    /// technically also equivalent, but not recommended outside VM initialization code
    pub fn custom_object(
        mc: &Mutation<'gc>,
        class: Class<'gc>,
        proto: Option<Object<'gc>>,
        vtable: VTable<'gc>,
    ) -> Object<'gc> {
        ScriptObject(Gc::new(
            mc,
            ScriptObjectData::custom_new(class, proto, vtable),
        ))
        .into()
    }
}

impl<'gc> ScriptObjectData<'gc> {
    /// Create new object data of a given class.
    /// This is a low-level function used to implement things like object allocators.
    pub fn new(instance_of: ClassObject<'gc>) -> Self {
        Self::custom_new(
            instance_of.inner_class_definition(),
            Some(instance_of.prototype()),
            instance_of.instance_vtable(),
        )
    }

    /// Create new custom object data of a given possibly-none class and prototype.
    /// This is a low-level function used to implement things like object allocators.
    /// This should *not* be used, unless you really need
    /// to do something weird or lazily initialize the object.
    /// You shouldn't let scripts observe this weirdness.
    pub fn custom_new(
        instance_class: Class<'gc>,
        proto: Option<Object<'gc>>,
        vtable: VTable<'gc>,
    ) -> Self {
        let slot_table = vtable.slot_table();
        if crate::wiiflash_profile::M118_CENSUS.load(std::sync::atomic::Ordering::Relaxed) {
            crate::wiiflash_profile::m118_census_note(instance_class.name().local_name().to_string(), slot_table.len());
        }

        // We use `iter` and `collect` rather than setting elements of a Box<[]>
        // or pushing to a Vec for better performance
        #[cfg(feature = "wiiflash_split_slots")]
        let slots = crate::avm2::m156_slots::Slots::from_values(slot_table.iter().map(|s| s.default_value));
        #[cfg(not(feature = "wiiflash_split_slots"))]
        let slots = slot_table
            .iter()
            .map(|slot_info| {
                #[cfg(not(feature = "wiiflash_compact_slots"))]
                let v = slot_info.default_value;
                #[cfg(feature = "wiiflash_compact_slots")]
                let v = slot_info.m130_packed;
                Lock::new(v)
            })
            .collect::<Box<_>>();

        // Mission 130 (C1): with the M120 slim switch off, the box is made at once (as the table was)
        #[cfg(feature = "wiiflash_compact_objects")]
        let cold = {
            let mut c = M130ColdCell::default();
            if !crate::wiiflash_m120::obj_slim() {
                let _ = c.0.set(Box::new(M130Cold { values: Default::default(), bound_methods: RefLock::new(Some(Box::default())), proto: Default::default() }));
            }
            // Mission 156 (E1): a prototype other than the class's shared one (or none shared yet) stays with the object
            if vtable.shared_proto() != Some(proto) {
                // the box is not part of any GC object yet: a fresh one with the prototype in it needs no barrier
                let mut b = std::cell::OnceCell::into_inner(c.0).unwrap_or_default();
                b.proto = Lock::new(OwnProto::Own(proto));
                let n = M130ColdCell::default();
                let _ = n.0.set(b);
                c = n;
            }
            c
        };
        ScriptObjectData {
            #[cfg(not(feature = "wiiflash_compact_objects"))]
            values: RefLock::new(Default::default()),
            #[cfg(feature = "wiiflash_compact_objects")]
            cold,
            slots,
            #[cfg(not(feature = "wiiflash_compact_objects"))]
            bound_methods: RefLock::new(if crate::wiiflash_m120::obj_slim() { None } else { Some(Box::default()) }),
            #[cfg(not(feature = "wiiflash_compact_objects"))]
            proto: Lock::new(proto),
            instance_class,
            vtable: Lock::new(vtable),
        }
    }
}

#[derive(Clone, Copy)]
pub struct ScriptObjectWrapper<'gc>(pub Gc<'gc, ScriptObjectData<'gc>>);

impl<'gc> ScriptObjectWrapper<'gc> {
    /// Retrieve the values stored directly on this ScriptObjectData.
    pub fn values(&self) -> Ref<'_, DynamicMap<DynamicKey<'gc>, Value<'gc>>> {
        #[cfg(not(feature = "wiiflash_compact_objects"))]
        return self.0.values.borrow();
        #[cfg(feature = "wiiflash_compact_objects")]
        return self.0.m130_values().borrow();
    }

    pub fn values_mut(
        &self,
        mc: &Mutation<'gc>,
    ) -> RefMut<'_, DynamicMap<DynamicKey<'gc>, Value<'gc>>> {
        #[cfg(not(feature = "wiiflash_compact_objects"))]
        return unlock!(Gc::write(mc, self.0), ScriptObjectData, values).borrow_mut();
        // Mission 130 (C1): the owner's write barrier first, exactly as for the field
        #[cfg(feature = "wiiflash_compact_objects")]
        {
            let _ = Gc::write(mc, self.0);
            let cold = Gc::as_ref(self.0).m130_cold();
            // SAFETY: the barrier for the object that owns (and traces) the box ran just above
            return unsafe { gc_arena::barrier::Write::assume(&cold.values) }.unlock().borrow_mut();
        }
    }

    fn bound_methods(&self) -> Ref<'_, Option<Box<Vec<(u32, FunctionObject<'gc>)>>>> {
        #[cfg(not(feature = "wiiflash_compact_objects"))]
        return self.0.bound_methods.borrow();
        #[cfg(feature = "wiiflash_compact_objects")]
        return self.0.m130_bound().borrow();
    }

    fn bound_methods_mut(
        &self,
        mc: &Mutation<'gc>,
    ) -> RefMut<'_, Option<Box<Vec<(u32, FunctionObject<'gc>)>>>> {
        #[cfg(not(feature = "wiiflash_compact_objects"))]
        return unlock!(Gc::write(mc, self.0), ScriptObjectData, bound_methods).borrow_mut();
        #[cfg(feature = "wiiflash_compact_objects")]
        {
            let _ = Gc::write(mc, self.0);
            let cold = Gc::as_ref(self.0).m130_cold();
            // SAFETY: as in values_mut
            return unsafe { gc_arena::barrier::Write::assume(&cold.bound_methods) }.unlock().borrow_mut();
        }
    }

    pub fn get_property_local(
        self,
        multiname: &Multiname<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let dynamic_lookup = get_dynamic_property(
            activation,
            multiname,
            Some(&*self.values()),
            self.proto(),
            self.instance_class(),
        )?;

        if let Some(value) = dynamic_lookup {
            Ok(value)
        } else {
            // Special case: Unresolvable properties on dynamic classes are treated
            // as dynamic properties that have not yet been set, and yield
            // `undefined`
            if self.is_sealed() {
                Err(error::make_reference_error(
                    activation,
                    error::ReferenceErrorCode::InvalidRead,
                    multiname,
                    self.instance_class(),
                ))
            } else {
                Ok(Value::Undefined)
            }
        }
    }

    pub fn set_property_local(
        self,
        multiname: &Multiname<'gc>,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        if self.is_sealed() || !multiname.valid_dynamic_name() {
            return Err(error::make_reference_error(
                activation,
                error::ReferenceErrorCode::InvalidWrite,
                multiname,
                self.instance_class(),
            ));
        }

        let Some(local_name) = multiname.local_name() else {
            return Err(error::make_reference_error(
                activation,
                error::ReferenceErrorCode::InvalidWrite,
                multiname,
                self.instance_class(),
            ));
        };

        // Unbelievably cursed special case in avmplus:
        // https://github.com/adobe/avmplus/blob/858d034a3bd3a54d9b70909386435cf4aec81d21/core/ScriptObject.cpp#L311-L315
        let key = maybe_int_property(local_name);

        let grow = self.values().wiiflash_growth(&key);
        crate::wiiflash_m1552::room_for(activation, &[grow])?; // WiiFlash Mission 156 (J1)
        self.values_mut(activation.gc()).insert(key, value);
        Ok(())
    }

    pub fn delete_property_local(self, mc: &Mutation<'gc>, multiname: &Multiname<'gc>) -> bool {
        // TODO: FP behaves differently here in interpreter mode vs JIT mode
        if !multiname.valid_dynamic_name() {
            return false;
        }

        if let Some(name) = multiname.local_name() {
            let key = maybe_int_property(name);
            self.values_mut(mc).remove(&key);
            true
        } else {
            false
        }
    }

    #[cfg(feature = "wiiflash_split_slots")]
    #[inline(always)]
    pub fn get_slot(self, id: usize) -> Value<'gc> {
        self.0.slots.get(id).expect("Slot index out of bounds")
    }
    #[cfg(not(feature = "wiiflash_split_slots"))]
    #[inline(always)]
    pub fn get_slot(self, id: usize) -> Value<'gc> {
        self.0
            .slots
            .get(id)
            .cloned()
            .map(|s| {
                #[cfg(not(feature = "wiiflash_compact_slots"))]
                let v = s.get();
                #[cfg(feature = "wiiflash_compact_slots")]
                let v = s.get().get();
                v
            })
            .expect("Slot index out of bounds")
    }

    /// Set a slot by its index.
    #[cfg(feature = "wiiflash_split_slots")]
    pub fn set_slot(self, id: usize, value: Value<'gc>, mc: &Mutation<'gc>) {
        Gc::write(mc, self.0);
        // SAFETY: the owner's write barrier just ran
        unsafe { self.0.slots.set(id, value) };
    }
    /// Set a slot by its index.
    #[cfg(not(feature = "wiiflash_split_slots"))]
    pub fn set_slot(self, id: usize, value: Value<'gc>, mc: &Mutation<'gc>) {
        let slots_write = field!(Gc::write(mc, self.0), ScriptObjectData, slots).as_deref();

        #[cfg(not(feature = "wiiflash_compact_slots"))]
        slots_write[id].unlock().set(value);
        #[cfg(feature = "wiiflash_compact_slots")]
        slots_write[id].unlock().set(crate::avm2::packed_value::PackedValue::pack(value, mc));
    }

    /// Retrieve a bound method from the method table.
    pub fn get_bound_method(self, id: usize) -> Option<FunctionObject<'gc>> {
        // Mission 130 (C1b): no box = no bound method (nothing to borrow)
        #[cfg(feature = "wiiflash_compact_objects")]
        if self.0.cold.0.get().is_none() {
            return None;
        }
        // Mission 156 (D1): sorted (method number, function) pairs
        let b = self.bound_methods();
        let b = b.as_ref()?;
        b.binary_search_by_key(&(id as u32), |e| e.0).ok().map(|k| b[k].1)
    }

    pub fn has_own_dynamic_property(self, name: &Multiname<'gc>) -> bool {
        if name.valid_dynamic_name()
            && let Some(name) = name.local_name()
        {
            let key = maybe_int_property(name);
            return self.values().contains_key(&key);
        }
        false
    }

    pub fn has_own_property(self, name: &Multiname<'gc>) -> bool {
        self.vtable().has_trait(name) || self.has_own_dynamic_property(name)
    }

    pub fn proto(self) -> Option<Object<'gc>> {
        self.0.m156_proto()
    }

    pub fn set_proto(&self, mc: &Mutation<'gc>, proto: Object<'gc>) {
        #[cfg(not(feature = "wiiflash_compact_objects"))]
        unlock!(Gc::write(mc, self.0), ScriptObjectData, proto).set(Some(proto));
        #[cfg(feature = "wiiflash_compact_objects")]
        self.m156_set_own_proto(mc, Some(proto));
    }

    #[cfg(feature = "wiiflash_compact_objects")]
    fn m156_set_own_proto(&self, mc: &Mutation<'gc>, proto: Option<Object<'gc>>) {
        let _ = Gc::write(mc, self.0);
        let data = Gc::as_ref(self.0);
        let new = if data.vtable.get().shared_proto() == Some(proto) {
            if data.cold.0.get().is_none() {
                return;
            }
            OwnProto::Shared
        } else {
            OwnProto::Own(proto)
        };
        // SAFETY: the barrier for the object that owns (and traces) the box ran just above
        unsafe { gc_arena::barrier::Write::assume(&data.m130_cold().proto) }.unlock().set(new);
    }

    pub fn get_next_enumerant(self, last_index: u32) -> u32 {
        self.values()
            .next(last_index as usize)
            .map(|val| val as u32)
            .unwrap_or(0)
    }

    pub fn get_enumerant_name(self, index: u32) -> Option<Value<'gc>> {
        self.values().key_at(index as usize).map(|key| match key {
            DynamicKey::String(name) => Value::String(*name),
            DynamicKey::Object(obj) => Value::Object(*obj),
            DynamicKey::Uint(val) => Value::Number(*val as f64),
        })
    }

    pub fn property_is_enumerable(self, name: AvmString<'gc>) -> bool {
        let key = maybe_int_property(name);
        self.values().get(&key).is_some_and(|prop| prop.enumerable)
    }

    pub fn set_local_property_is_enumerable(
        self,
        mc: &Mutation<'gc>,
        name: AvmString<'gc>,
        is_enumerable: bool,
    ) {
        let key = maybe_int_property(name);
        self.values_mut(mc).set_enumerable(&key, is_enumerable);
    }

    /// Install a method into the object.
    pub fn install_bound_method(
        self,
        mc: &Mutation<'gc>,
        disp_id: usize,
        function: FunctionObject<'gc>,
    ) {
        let mut bound_methods = self.bound_methods_mut(mc);
        let bound_methods = bound_methods.get_or_insert_with(Box::default);

        // Mission 156 (D1): only the methods that were taken, sorted by number (a table up to the number before: a Run 3
        // tile takes 1-2 of ~20 methods). The first few places are added one by one.
        match bound_methods.binary_search_by_key(&(disp_id as u32), |e| e.0) {
            Ok(k) => bound_methods[k].1 = function,
            Err(k) => {
                if bound_methods.len() < 4 {
                    bound_methods.reserve_exact(1);
                }
                bound_methods.insert(k, (disp_id as u32, function));
            }
        }
    }

    /// Get the `Class` for this object.
    pub fn instance_class(self) -> Class<'gc> {
        self.0.instance_class
    }

    /// Get the vtable for this object, if it has one.
    pub fn vtable(self) -> VTable<'gc> {
        self.0.vtable.get()
    }

    pub fn is_sealed(self) -> bool {
        self.instance_class().is_sealed()
    }

    pub fn set_vtable(&self, mc: &Mutation<'gc>, vtable: VTable<'gc>) {
        // Make sure both vtables have the same number of slots
        assert_eq!(self.vtable().slot_count(), vtable.slot_count());

        // Mission 156 (E1): the object keeps its prototype
        #[cfg(feature = "wiiflash_compact_objects")]
        let proto = self.proto();
        unlock!(Gc::write(mc, self.0), ScriptObjectData, vtable).set(vtable);
        #[cfg(feature = "wiiflash_compact_objects")]
        if self.proto() != proto {
            self.m156_set_own_proto(mc, proto);
        }
    }

    /// WiiFlash Mission 156 (E1): `set_vtable` + `set_proto` in one step (no cold box for a prototype the vtable shares).
    pub fn set_vtable_and_proto(&self, mc: &Mutation<'gc>, vtable: VTable<'gc>, proto: Object<'gc>) {
        assert_eq!(self.vtable().slot_count(), vtable.slot_count());
        unlock!(Gc::write(mc, self.0), ScriptObjectData, vtable).set(vtable);
        self.set_proto(mc, proto);
    }

    pub fn class_name(self) -> QName<'gc> {
        self.instance_class().name()
    }
}

impl Debug for ScriptObject<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> Result<(), std::fmt::Error> {
        f.debug_struct("ScriptObject")
            .field("name", &ScriptObjectWrapper(self.0).class_name())
            .field("ptr", &Gc::as_ptr(self.0))
            .finish()
    }
}

/// General-purpose function for looking up dynamic properties on an object. This
/// is used in `ScriptObject::get_property_local`, `Value::get_property`,
/// `Value::call_property`, and `VectorObject::get_property_local`. This method
/// returns `None` when the property is found on neither the local values nor
/// the prototype.
pub fn get_dynamic_property<'gc>(
    activation: &mut Activation<'_, 'gc>,
    multiname: &Multiname<'gc>,
    local_values: Option<&DynamicMap<DynamicKey<'gc>, Value<'gc>>>,
    prototype: Option<Object<'gc>>,
    instance_class: Class<'gc>,
) -> Result<Option<Value<'gc>>, Error<'gc>> {
    if !multiname.valid_dynamic_name() {
        let error_code = if multiname.has_multiple_ns() {
            error::ReferenceErrorCode::InvalidNsRead
        } else {
            error::ReferenceErrorCode::InvalidRead
        };

        return Err(error::make_reference_error(
            activation,
            error_code,
            multiname,
            instance_class,
        ));
    }

    let Some(local_name) = multiname.local_name() else {
        // This happens for wildcard (*) multinames - they have name: `None`.
        // Flash throws #1081 for wildcards on objects, #1069 for primitives.
        // `local_values` is always `Some` for object lookups and always `None` for primitive lookups
        let error_code = if local_values.is_some() {
            error::ReferenceErrorCode::InvalidNsRead
        } else {
            error::ReferenceErrorCode::InvalidRead
        };

        return Err(error::make_reference_error(
            activation,
            error_code,
            multiname,
            instance_class,
        ));
    };

    // Unbelievably cursed special case in avmplus:
    // https://github.com/adobe/avmplus/blob/858d034a3bd3a54d9b70909386435cf4aec81d21/core/ScriptObject.cpp#L195-L199
    let key = maybe_int_property(local_name);

    if let Some(values) = local_values {
        let value = values.get(&key);

        if let Some(value) = value {
            return Ok(Some(value.value));
        }
    }

    // follow the prototype chain
    let mut proto = prototype;
    while let Some(this_proto) = proto {
        // First search dynamic properties
        let obj = this_proto.base();
        let values = obj.values();
        let value = values.get(&key);

        if let Some(value) = value {
            return Ok(Some(value.value));
        }

        // Special-case: `Array.prototype` is an instance of `Array`, so to make
        // sure that property lookups work correctly it, also check dynamic
        // array elements (if this prototype is an `Array`).
        //
        // This special-case doesn't apply to anything else (e.g. Vector elements).
        if let Some(array) = this_proto.as_array_object()
            && let Some(index) = ArrayIndex::from_wstr(&local_name)
            && let Some(value) = array.get_index_property(index)
        {
            return Ok(Some(value));
        }

        proto = this_proto.proto();
    }

    Ok(None)
}
