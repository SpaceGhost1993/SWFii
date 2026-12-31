use crate::avm2::activation::Activation;
use crate::avm2::error::{Error, make_error_1107};
use crate::avm2::metadata::Metadata;
use crate::avm2::method::Method;
use crate::avm2::object::{ClassObject, FunctionObject, Object};
use crate::avm2::property::{Property, PropertyClass};
use crate::avm2::property_map::{FrozenTraits, PropertyMap};
use crate::avm2::scope::ScopeChain;
use crate::avm2::traits::{Trait, TraitKind};
use crate::avm2::value::Value;
use crate::avm2::{Class, Multiname, Namespace, QName};
use crate::context::UpdateContext;
use crate::string::{AvmString, StringContext};
use gc_arena::barrier::{field, unlock};
use gc_arena::lock::Lock;
use gc_arena::{Collect, Gc, Mutation};
use std::collections::HashMap;

#[derive(Collect, Clone, Copy)]
#[collect(no_drop)]
pub struct VTable<'gc>(Gc<'gc, VTableData<'gc>>);

#[derive(Collect)]
#[collect(no_drop)]
struct VTableData<'gc> {
    scope: Option<ScopeChain<'gc>>,

    protected_namespace: Option<Namespace<'gc>>,

    /// WiiFlash Mission 120 (A3): shared (read-only after construction) between vtables whose maps are identical
    /// entry for entry and in iteration order (a class object and its class; a class that adds no traits and its
    /// superclass). Ruffle: one map per vtable.
    /// Mission 156 (E1): packed entries + a small index instead of a hash table with room to grow.
    resolved_traits: Gc<'gc, FrozenTraits<'gc>>,

    /// Metadata is rare on traits: [slots, methods], one pointer until a trait has some (Mission 156, E1).
    metadata: Option<Box<[MetaTable<'gc>; 2]>>,

    /// WiiFlash Mission 156 (E1): the prototype the objects with this vtable share. Set at most once (the class's prototype
    /// when it is linked); an object made earlier, or with another prototype, keeps its own.
    shared_proto: Lock<SharedProto<'gc>>,

    /// slot_table is indexed by `slot_id`
    slot_table: Box<[SlotInfo<'gc>]>,

    /// method_table is indexed by `disp_id`
    method_table: MethodTable<'gc>,
}

#[derive(Collect, Clone, Copy)]
#[collect(no_drop)]
enum SharedProto<'gc> {
    NotSet,
    Set(Option<Object<'gc>>),
}
#[cfg(target_pointer_width = "32")]
const _: () = assert!(std::mem::size_of::<SharedProto<'static>>() == 8 && std::mem::size_of::<VTableData<'static>>() <= 52);

/// WiiFlash Mission 155.2 (B1): the methods of a vtable in groups of `GROUP`, never changed once built. A group whose
/// entries equal the superclass's group (or the class's own vtable's) is that same group. Ruffle: one flat copy per
/// vtable (Run 3: about 3 MB, most of it inherited entries). The last group is filled up with its last entry.
#[derive(Collect)]
#[collect(no_drop)]
struct MethodTable<'gc> {
    len: usize,
    /// In the vtable itself (h19 had it behind one more Gc: one more dependent read per method call, Crossover +1 % cycles).
    groups: Box<[Lock<Group<'gc>>]>,
}
const GROUP: usize = 8;
type Group<'gc> = Gc<'gc, [ClassBoundMethod<'gc>; GROUP]>;

impl<'gc> MethodTable<'gc> {
    #[inline]
    fn get(&self, i: usize) -> Option<&'gc ClassBoundMethod<'gc>> {
        if i >= self.len {
            return None;
        }
        self.groups.get(i / GROUP).map(|g| &Gc::as_ref(g.get())[i % GROUP])
    }
    fn build(v: &[ClassBoundMethod<'gc>], share: &[Option<VTable<'gc>>], mc: &Mutation<'gc>) -> Result<Self, VTableInitError> {
        use std::sync::atomic::Ordering::Relaxed;
        let on = crate::wiiflash_m1552::ON.load(Relaxed);
        let mut groups: Vec<Lock<Group<'gc>>> = Vec::new();
        groups.try_reserve_exact(v.len().div_ceil(GROUP)).map_err(|_| VTableInitError::OutOfMemory)?;
        for (k, c) in v.chunks(GROUP).enumerate() {
            let found = share.iter().flatten().filter(|_| on).find_map(|t| {
                let g = Gc::as_ref(t.0).method_table.groups.get(k)?.get();
                (0..GROUP).all(|i| g[i].same(&c[i.min(c.len() - 1)])).then_some(g)
            });
            crate::wiiflash_m1552::VT_GROUPS[found.is_some() as usize].fetch_add(1, Relaxed);
            groups.push(Lock::new(found.unwrap_or_else(|| Gc::new(mc, std::array::from_fn(|i| c[i.min(c.len() - 1)].clone())))));
        }
        Ok(MethodTable { len: v.len(), groups: groups.into_boxed_slice() })
    }
}

/// WiiFlash Mission 130 (census): one vtable's out-of-line tables: (slot entries, slot entry bytes, method entries,
/// method entry bytes, slot metadata entries + capacity, method metadata entries + capacity, metadata table entry bytes)
#[cfg(feature = "wiiflash_census")]
pub unsafe fn m130_vtable_stats(ptr: *const ()) -> [usize; 7] {
    let d = unsafe { &*(ptr as *const VTableData<'static>) };
    [
        d.slot_table.len(),
        std::mem::size_of::<SlotInfo<'static>>(),
        d.method_table.len,
        std::mem::size_of::<ClassBoundMethod<'static>>(),
        d.metadata.as_ref().map_or(0, |m| m[0].0.capacity()),
        d.metadata.as_ref().map_or(0, |m| m[1].0.capacity()),
        std::mem::size_of::<(usize, Box<[Metadata<'static>]>)>(),
    ]
}

/// WiiFlash Mission 130 (census): the GC type name of vtable data.
#[cfg(feature = "wiiflash_census")]
pub fn m130_vtable_type_name() -> &'static str {
    core::any::type_name::<VTableData<'static>>()
}

impl PartialEq for VTable<'_> {
    fn eq(&self, other: &Self) -> bool {
        Gc::ptr_eq(self.0, other.0)
    }
}

#[derive(Collect, Clone)]
#[collect(no_drop)]
pub struct SlotInfo<'gc> {
    property_class: Lock<PropertyClass<'gc>>,
    /// WiiFlash Mission 130 (B3): with packed slots only the packed default is kept (8 B instead of 16 + 8).
    #[cfg(not(feature = "wiiflash_compact_slots"))]
    pub default_value: Value<'gc>,
    /// WiiFlash Mission 130 (B3): `default_value` packed (made where the vtable is built, so an exotic NaN default is
    /// boxed once per vtable and shared: boxes are immutable and Numbers have no identity).
    #[cfg(feature = "wiiflash_compact_slots")]
    pub m130_packed: crate::avm2::packed_value::PackedValue<'gc>,
}

// TODO: it would be nice to remove the Option-ness from `scope` field for this
// to be more intuitive and cheaper
#[derive(Collect, Clone)]
#[collect(no_drop)]
pub struct ClassBoundMethod<'gc> {
    pub super_class_obj: Option<ClassObject<'gc>>,
    scope: Option<ScopeChain<'gc>>,
    pub method: Method<'gc>,
}

impl<'gc> ClassBoundMethod<'gc> {
    /// WiiFlash Mission 155.2: the same method bound to the same class and scope.
    fn same(&self, o: &Self) -> bool {
        self.method == o.method
            && self.super_class_obj == o.super_class_obj
            && match (self.scope, o.scope) {
                (None, None) => true,
                (Some(a), Some(b)) => a.m1552_same(b),
                _ => false,
            }
    }
}

impl<'gc> ClassBoundMethod<'gc> {
    pub fn scope(&self) -> ScopeChain<'gc> {
        self.scope.expect("Scope should exists here")
    }
}

impl<'gc> VTable<'gc> {
    pub fn empty(mc: &Mutation<'gc>) -> Self {
        VTable(Gc::new(
            mc,
            VTableData {
                scope: None,
                protected_namespace: None,
                resolved_traits: Gc::new(mc, FrozenTraits::empty()),
                metadata: None,
                shared_proto: Lock::new(SharedProto::NotSet),
                slot_table: Box::new([]),
                method_table: MethodTable { len: 0, groups: Box::new([]) },
            },
        ))
    }

    /// Builds a new vtable by calculating the flattened list of instance traits
    /// that this class maintains.
    pub fn new(
        defining_class_def: Class<'gc>,
        super_class_obj: Option<ClassObject<'gc>>,
        scope: Option<ScopeChain<'gc>>,
        superclass_vtable: Option<Self>,
        mc: &Mutation<'gc>,
    ) -> Result<Self, VTableInitError> {
        let _m91 = crate::memtag::scope(crate::memtag::AVM2_VTABLE);
        let this = Self::init_vtable(
            defining_class_def,
            super_class_obj,
            scope,
            superclass_vtable,
            None,
            mc,
        )?;
        Ok(VTable(Gc::new(mc, this)))
    }

    /// WiiFlash Mission 144 (J1): `new_with_interface_properties`; when an inherited table could not be copied
    /// (memory refused), the renderer reclaims memory and the vtable is built once more (exact recovery).
    pub fn m144_new_retry(
        defining_class_def: Class<'gc>,
        super_class_obj: Option<ClassObject<'gc>>,
        scope: Option<ScopeChain<'gc>>,
        superclass_vtable: Option<Self>,
        context: &mut UpdateContext<'gc>,
    ) -> Result<Self, VTableInitError> {
        match Self::new_with_interface_properties(defining_class_def, super_class_obj, scope, superclass_vtable, context) {
            Err(VTableInitError::OutOfMemory) => {
                let want = superclass_vtable.map(|v| v.m144_bytes()).unwrap_or(0);
                context.renderer.wiiflash_reclaim(want.max(64 * 1024));
                let r = Self::new_with_interface_properties(defining_class_def, super_class_obj, scope, superclass_vtable, context);
                if r.is_ok() {
                    crate::wiiflash_m142::VERIFY_RETRY_OK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                r
            }
            r => r,
        }
    }
    /// WiiFlash Mission 144 (J1): rough size of the inherited tables (reclaim request).
    fn m144_bytes(self) -> usize {
        // (the copy is a hash table again: about 40 bytes per name)
        self.resolved_traits().stats().0 * 48 + (self.0.slot_table.len() + self.0.method_table.len) * 32
    }

    /// Like `VTable::new`, but also copies properties from the defining class' interfaces.
    pub fn new_with_interface_properties(
        defining_class_def: Class<'gc>,
        super_class_obj: Option<ClassObject<'gc>>,
        scope: Option<ScopeChain<'gc>>,
        superclass_vtable: Option<Self>,
        context: &UpdateContext<'gc>,
    ) -> Result<Self, VTableInitError> {
        // WiiFlash Mission 120: own memtag (memprof builds; before M120 these were counted under the caller's tag)
        let _m120 = crate::memtag::scope(crate::memtag::AVM2_VTABLE);
        // The interface properties are copied inside init_vtable (same order as before: after the class's own traits)
        let this = Self::init_vtable(
            defining_class_def,
            super_class_obj,
            scope,
            superclass_vtable,
            Some(context.avm2.namespaces.public_vm_internal()),
            context.gc(),
        )?;

        Ok(VTable(Gc::new(context.gc(), this)))
    }

    /// WiiFlash Mission 120 (A3): the finished map, or an existing identical one (superclass vtable or the defining
    /// class's own vtable): same entries in the same iteration order, so every lookup and every iteration gives the
    /// same result. Vtable maps are never changed after construction.
    fn wiiflash_share_map(
        map: PropertyMap<'gc, Property>,
        defining_class_def: Class<'gc>,
        superclass_vtable: Option<Self>,
        mc: &Mutation<'gc>,
    ) -> Result<Gc<'gc, FrozenTraits<'gc>>, VTableInitError> {
        if crate::wiiflash_m120::vtable_share() {
            let own = defining_class_def.wiiflash_vtable_if_set();
            for cand in [superclass_vtable, own].into_iter().flatten() {
                let c = cand.0.resolved_traits;
                if wiiflash_same_map(&c, &map) {
                    crate::wiiflash_m120::note_vtable_share(true);
                    return Ok(c);
                }
            }
            crate::wiiflash_m120::note_vtable_share(false);
        }
        Ok(Gc::new(mc, FrozenTraits::build(&map).ok_or(VTableInitError::OutOfMemory)?))
    }

    /// WiiFlash Mission 156 (E1): the prototype shared by the objects of this vtable; None = not set yet.
    #[inline]
    pub fn shared_proto(self) -> Option<Option<Object<'gc>>> {
        match self.0.shared_proto.get() {
            SharedProto::NotSet => None,
            SharedProto::Set(p) => Some(p),
        }
    }

    /// WiiFlash Mission 156 (E1): sets the shared prototype when none is set yet (never changed afterwards: the objects
    /// made since rely on it).
    pub fn share_proto(self, mc: &Mutation<'gc>, proto: Option<Object<'gc>>) {
        if matches!(self.0.shared_proto.get(), SharedProto::NotSet) {
            unlock!(Gc::write(mc, self.0), VTableData, shared_proto).set(SharedProto::Set(proto));
        }
    }

    pub fn resolved_traits(self) -> &'gc FrozenTraits<'gc> {
        Gc::as_ref(Gc::as_ref(self.0).resolved_traits)
    }

    pub fn get_metadata_for_slot(self, slot_id: usize) -> Option<&'gc [Metadata<'gc>]> {
        Gc::as_ref(self.0)
            .metadata
            .as_ref()?[0]
            .get(&slot_id)
            .map(|v| &**v)
    }

    pub fn get_metadata_for_disp(self, disp_id: usize) -> Option<&'gc [Metadata<'gc>]> {
        Gc::as_ref(self.0)
            .metadata
            .as_ref()?[1]
            .get(&disp_id)
            .map(|v| &**v)
    }

    pub fn slot_class_name(
        self,
        context: &mut StringContext<'gc>,
        slot_id: usize,
    ) -> AvmString<'gc> {
        self.0
            .slot_table
            .get(slot_id)
            .expect("Invalid slot ID")
            .property_class
            .get()
            .get_name(context)
    }

    pub fn get_trait(self, name: &Multiname<'gc>) -> Option<Property> {
        if name.is_attribute() {
            return None;
        }

        self.resolved_traits().get_for_multiname(name)
    }

    /// Coerces `value` to the type of the slot with id `slot_id`
    pub fn coerce_trait_value(
        self,
        slot_id: usize,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let mut slot_class = self.0.slot_table[slot_id].property_class.get();

        let (value, changed) = slot_class.coerce(activation, value)?;

        // Calling coerce modified `PropertyClass` to cache the class lookup,
        // so store the new value back in the vtable.
        if changed {
            self.set_slot_class(activation.gc(), slot_id, slot_class);
        }
        Ok(value)
    }

    pub fn has_trait(self, name: &Multiname<'gc>) -> bool {
        self.resolved_traits().get_for_multiname(name).is_some()
    }

    pub fn get_method(self, disp_id: usize) -> Option<Method<'gc>> {
        self.get_full_method(disp_id).map(|x| x.method)
    }

    pub fn get_full_method(self, disp_id: usize) -> Option<&'gc ClassBoundMethod<'gc>> {
        Gc::as_ref(self.0).method_table.get(disp_id)
    }

    pub fn slot_count(self) -> usize {
        self.0.slot_table.len()
    }

    pub fn slot_table(&self) -> &[SlotInfo<'gc>] {
        &self.0.slot_table
    }

    pub fn slot_class(self, slot_id: usize) -> Option<PropertyClass<'gc>> {
        self.0
            .slot_table
            .get(slot_id)
            .map(|e| e.property_class.get())
    }

    pub fn set_slot_class(self, mc: &Mutation<'gc>, slot_id: usize, value: PropertyClass<'gc>) {
        let slots = field!(Gc::write(mc, self.0), VTableData, slot_table).as_deref();
        let slot = &slots[slot_id];
        let slot = unlock!(slot, SlotInfo, property_class);

        slot.set(value);
    }

    pub fn replace_scopes_with(self, mc: &Mutation<'gc>, new_scope: ScopeChain<'gc>) {
        // Mission 155.2: new groups (the old ones may be shared; vtables that inherited them keep the old scopes, as with
        // the flat copies)
        let table = field!(Gc::write(mc, self.0), VTableData, method_table);
        let groups = field!(table, MethodTable, groups).as_deref();
        for k in 0..groups.len() {
            let g = groups[k].get();
            let new = Gc::new(mc, std::array::from_fn(|i| ClassBoundMethod { scope: Some(new_scope), ..g[i].clone() }));
            groups[k].unlock().set(new);
        }
    }

    fn init_vtable(
        defining_class_def: Class<'gc>,
        super_class_obj: Option<ClassObject<'gc>>,
        scope: Option<ScopeChain<'gc>>,
        superclass_vtable: Option<Self>,
        interface_ns: Option<Namespace<'gc>>,
        mc: &Mutation<'gc>,
    ) -> Result<VTableData<'gc>, VTableInitError> {
        // Let's talk about slot_ids and disp_ids.
        // Specification is one thing, but reality is another.

        // disp_id in FP:
        // It appears that FP completely ignores it and assigns values on its own.
        // Any attempt to use `callmethod` opcode to observe the disp_id fails
        // with VerifyError.
        //
        // disp_id in Ruffle:
        // Let's just do the same. We could go the easy way and always-increment,
        // but reusing same disp_id for overriding virtual methods is a nice idea,
        // both for space savings and lets us still use call_method() internally
        // for virtual dispatch when it's safe to do so.
        // And let's error on every `callmethod` opcode and hope it never ever happens.

        // slot_id in FP:
        // It's a bit more complex here.
        //
        // If class and superclass come from the same ABC (constant pool) or superclass has no slots,
        // then slot_ids are respected; conflicts result in VerifyError.
        // You are only allowed to call `getslot` on the object if calling method,
        // callee's class and all subclasses come from the same ABC (constant pool).
        // (or class has no slots, but then `getslot` fails verification anyway as it's out-of-range)
        //
        // If class and superclass come from different ABC (constant pool) and superclass has slots,
        // then subclass's slot_ids are ignored and assigned automatically.
        // ignored, as in: even if trait's slot_id conflicts, it's not verified at all.
        //
        // In practice, this all means that compiler is allowed to use `getslot`
        // or affect/observe slots in any other way only on classes
        // it had 100% control over slot layout of, on the entire class hierarchy.
        //
        // (*in particular, trying to use `getslot` in script initializer
        //   on class defined in same script also throws VerifyError;
        //   not sure why it's treated as "different constant pool")

        // slot_id in Ruffle:
        // Currently we don't really have ability to "compare abc between
        // methods/activations/traits/etc", so let's do something simpler.
        // We try to respect slot_id whenever possible, but if a conflict arises,
        // let's just auto-assign a higher one.
        // The logic is that if we ever see a conflict, either it's a class that
        // wouldn't have passed verification in the first place, or trying to observe
        // such slot with `getslot` wouldn't have passed verification in the first place.
        // So such SWFs shouldn't be encountered in the wild.
        //
        // Worst-case is that someone can hand-craft such an SWF specifically for Ruffle
        // and be able to access private class members with `getslot/setslot,
        // so long-term it's still something we should verify.
        // (and it's far from the only verification check we lack anyway)

        let mut resolved_traits = PropertyMap::new();
        let mut slot_metadata_table = MetaTable::default();
        let mut disp_metadata_table = MetaTable::default();
        let mut slot_table = Vec::new();
        let mut method_table = Vec::new();

        // Subclasses cannot "override" slots in superclasses, so we only
        // maintain the list of slots that were declared by the subclass. At the
        // end of this method, we will append this list to `slot_table`.
        let mut new_slots = Vec::new();
        let mut first_slot_offset = 0;
        let mut force_auto_assign_slots = false;

        if let Some(superclass_vtable) = superclass_vtable {
            // WiiFlash Mission 144 (J1, PC site injection found these infallible): the inherited tables are copied
            // with fallible reservations; a refusal is Flash's Error #1000 (class not initialised, nothing stored).
            let oom = VTableInitError::OutOfMemory;
            resolved_traits = superclass_vtable.resolved_traits().try_thaw().ok_or(oom)?;
            if let Some(m) = &superclass_vtable.0.metadata {
                slot_metadata_table = m[0].try_clone().ok_or(oom)?;
                disp_metadata_table = m[1].try_clone().ok_or(oom)?;
            }
            slot_table.try_reserve(superclass_vtable.0.slot_table.len()).map_err(|_| oom)?;
            slot_table.extend_from_slice(&superclass_vtable.0.slot_table);
            let inherited = &Gc::as_ref(superclass_vtable.0).method_table;
            method_table.try_reserve(inherited.len).map_err(|_| oom)?;
            method_table.extend((0..inherited.len).filter_map(|i| inherited.get(i)).cloned());

            first_slot_offset = superclass_vtable.slot_count();

            if let Some(protected_namespace) = defining_class_def.protected_namespace()
                && let Some(super_protected_namespace) = superclass_vtable.0.protected_namespace
            {
                // Copy all protected traits from superclass
                // but with this class's protected namespace
                for (local_name, ns, prop) in superclass_vtable.resolved_traits().iter() {
                    if ns.exact_version_match(super_protected_namespace) {
                        let new_name = QName::new(protected_namespace, local_name);
                        resolved_traits.insert(new_name, prop);
                    }
                }
            }
        }

        if let Some(defining_tunit) = defining_class_def.translation_unit() {
            let mut current_super_class = defining_class_def.super_class();
            while let Some(super_class) = current_super_class {
                if let Some(super_tunit) = super_class.translation_unit()
                    && !defining_tunit.same_abc(super_tunit)
                    && super_class.vtable().slot_count() != 0
                {
                    // If the superclass of this class comes from a
                    // different ABC, and it has a non-zero slot count,
                    // the slots for this vtable are auto-assigned.
                    force_auto_assign_slots = true;
                    break;
                }
                current_super_class = super_class.super_class();
            }
        }

        // WiiFlash Mission 155.2 (H): the map and the lists grow below by at most this class's own traits. The room for one
        // growth step of each is made sure of here (only checked: reserving would change the map's iteration order).
        {
            let add = defining_class_def.traits().len();
            let (n, cap, per, _) = resolved_traits.m130_stats();
            let map = if n + add > cap { (n + add).next_power_of_two() * 2 * per } else { 0 };
            let list = |len: usize, cap: usize, size: usize| if len + add > cap { (len + add).max(cap * 2) * size } else { 0 };
            let need = [
                map,
                list(method_table.len(), method_table.capacity(), size_of::<ClassBoundMethod<'gc>>()),
                list(new_slots.len(), new_slots.capacity(), 32),
            ];
            if need.iter().any(|&b| b >= 2048) && !crate::wiiflash_m1552::blocks_ok(&need) {
                return Err(VTableInitError::OutOfMemory);
            }
        }

        for trait_data in defining_class_def.traits() {
            match trait_data.kind() {
                TraitKind::Method { method, .. } => {
                    let entry = ClassBoundMethod {
                        super_class_obj,
                        scope,
                        method: *method,
                    };
                    match resolved_traits.get(trait_data.name()) {
                        Some(Property::Method { disp_id, .. }) => {
                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(*disp_id, metadata);
                            }

                            method_table[*disp_id] = entry;
                        }
                        // note: ideally overwriting other property types
                        // should be a VerifyError
                        None => {
                            let disp_id = method_table.len();
                            method_table.push(entry);
                            resolved_traits
                                .insert(trait_data.name(), Property::new_method(disp_id));

                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }
                        }
                        _ => unreachable!(
                            "`Class::validate_class` ensures overridden trait is correct"
                        ),
                    }
                }
                TraitKind::Getter { method, .. } => {
                    let entry = ClassBoundMethod {
                        super_class_obj,
                        scope,
                        method: *method,
                    };
                    match resolved_traits.get_mut(trait_data.name()) {
                        Some(Property::Virtual {
                            get: Some(disp_id), ..
                        }) => {
                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(*disp_id, metadata);
                            }

                            method_table[*disp_id] = entry;
                        }
                        Some(Property::Virtual { get, .. }) => {
                            let disp_id = method_table.len();
                            *get = Some(disp_id);
                            method_table.push(entry);

                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }
                        }
                        None => {
                            let disp_id = method_table.len();
                            method_table.push(entry);
                            resolved_traits
                                .insert(trait_data.name(), Property::new_getter(disp_id));

                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }
                        }
                        _ => unreachable!(
                            "`Class::validate_class` ensures overridden trait is correct"
                        ),
                    }
                }
                TraitKind::Setter { method, .. } => {
                    let entry = ClassBoundMethod {
                        super_class_obj,
                        scope,
                        method: *method,
                    };
                    match resolved_traits.get_mut(trait_data.name()) {
                        Some(Property::Virtual {
                            set: Some(disp_id), ..
                        }) => {
                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(*disp_id, metadata);
                            }

                            method_table[*disp_id] = entry;
                        }
                        Some(Property::Virtual { set, .. }) => {
                            let disp_id = method_table.len();
                            method_table.push(entry);
                            *set = Some(disp_id);

                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }
                        }
                        None => {
                            let disp_id = method_table.len();
                            method_table.push(entry);
                            resolved_traits
                                .insert(trait_data.name(), Property::new_setter(disp_id));

                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }
                        }
                        _ => unreachable!(
                            "`Class::validate_class` ensures overridden trait is correct"
                        ),
                    }
                }
                TraitKind::Slot { slot_id, .. }
                | TraitKind::Const { slot_id, .. }
                | TraitKind::Class { slot_id, .. } => {
                    let slot_id = *slot_id;

                    let default_value = trait_to_default_value(trait_data);

                    let prop_class = match trait_data.kind() {
                        TraitKind::Slot { slot_type, .. } | TraitKind::Const { slot_type, .. } => {
                            *slot_type
                        }
                        TraitKind::Class { class, .. } => PropertyClass::Class(
                            class.c_class().expect("Trait should hold an i_class"),
                        ),
                        _ => unreachable!(),
                    };

                    let slot_info = SlotInfo {
                        property_class: Lock::new(prop_class),
                        #[cfg(not(feature = "wiiflash_compact_slots"))]
                        default_value,
                        #[cfg(feature = "wiiflash_compact_slots")]
                        m130_packed: crate::avm2::packed_value::PackedValue::pack(default_value, mc),
                    };

                    let new_slot_id = if slot_id == 0 || force_auto_assign_slots {
                        new_slots.push(Some(slot_info));
                        new_slots.len() - 1
                    } else {
                        // it's non-zero, so let's turn it from 1-based to 0-based.
                        let slot_id = slot_id - 1;
                        if slot_id < first_slot_offset {
                            // Conflict: subclass attempted to use slot id of
                            // slot in superclass
                            return Err(VTableInitError::SlotConflict);
                        }

                        // now make the slot id relative to the start of this
                        // subclass's slots
                        let slot_id = slot_id - first_slot_offset;

                        if let Some(Some(_)) = new_slots.get(slot_id) {
                            // Conflict: subclass attempted to use slot id that
                            // it already used
                            return Err(VTableInitError::SlotConflict);
                        } else {
                            if slot_id >= new_slots.len() {
                                new_slots.resize(slot_id + 1, None);
                            }
                            new_slots[slot_id] = Some(slot_info);

                            slot_id
                        }
                    };

                    // Convert new_slot_id to an absolute slot id
                    let new_slot_id = new_slot_id + first_slot_offset;

                    if let Some(metadata) = trait_data.metadata() {
                        slot_metadata_table.insert(new_slot_id, metadata);
                    }

                    let property = match trait_data.kind() {
                        TraitKind::Slot { .. } => Property::new_slot(new_slot_id),
                        TraitKind::Const { .. } | TraitKind::Class { .. } => {
                            Property::new_const_slot(new_slot_id)
                        }
                        _ => unreachable!(),
                    };

                    resolved_traits.insert(trait_data.name(), property);
                }
            }
        }

        // Append the new slots to the slot table now.
        for slot in new_slots {
            if let Some(slot) = slot {
                slot_table.push(slot);
            } else {
                // Gaps in the slot numbering are filled with a default
                // `*`-typed slot, matching avmplus behavior.
                slot_table.push(SlotInfo {
                    property_class: Lock::new(PropertyClass::Any),
                    #[cfg(not(feature = "wiiflash_compact_slots"))]
                    default_value: Value::Undefined,
                    #[cfg(feature = "wiiflash_compact_slots")]
                    m130_packed: crate::avm2::packed_value::PackedValue::pack(Value::Undefined, mc),
                });
            }
        }

        // WiiFlash Mission 120: interface properties here (before: right after init_vtable, same order)
        if let Some(internal_ns) = interface_ns {
            Self::copy_interface_properties(&mut resolved_traits, defining_class_def, internal_ns);
        }
        let resolved_traits = Self::wiiflash_share_map(resolved_traits, defining_class_def, superclass_vtable, mc)?;

        Ok(VTableData {
            scope,
            protected_namespace: defining_class_def.protected_namespace(),
            resolved_traits,
            metadata: (!slot_metadata_table.0.is_empty() || !disp_metadata_table.0.is_empty()).then(|| Box::new([slot_metadata_table, disp_metadata_table])),
            shared_proto: Lock::new(SharedProto::NotSet),
            slot_table: slot_table.into_boxed_slice(),
            method_table: MethodTable::build(&method_table, &[superclass_vtable, defining_class_def.wiiflash_vtable_if_set()], mc)?,
        })
    }

    fn copy_interface_properties(
        resolved_traits: &mut PropertyMap<'gc, Property>,
        class: Class<'gc>,
        internal_ns: Namespace<'gc>,
    ) {
        // FIXME - we should only be copying properties for newly-implemented
        // interfaces (i.e. those that were not already implemented by the superclass)
        // Otherwise, our behavior diverges from Flash Player in certain cases.
        // See the ignored test 'tests/tests/swfs/avm2/weird_superinterface_properties/'
        for interface in class.all_interfaces() {
            for interface_trait in interface.traits() {
                let interface_name = interface_trait.name();
                if !interface_name.namespace().is_public() {
                    let public_name = QName::new(internal_ns, interface_name.local_name());
                    if let Some(prop) = resolved_traits.get(public_name).copied() {
                        resolved_traits.insert(interface_name, prop);
                    }
                }
            }
        }
    }

    /// Retrieve a bound instance method suitable for use as a value.
    ///
    /// This returns the bound method object itself, as well as its dispatch
    /// ID. You will need the additional properties in order to install the
    /// method into your object.
    ///
    /// You should only call this method once per receiver/name pair, and cache
    /// the result. Otherwise, code that relies on bound methods having stable
    /// object identitities (e.g. `EventDispatcher.removeEventListener`) will
    /// fail.
    ///
    /// It is the caller's responsibility to ensure that the `receiver` passed
    /// to this method is not Value::Null or Value::Undefined.
    pub fn make_bound_method(
        self,
        context: &mut UpdateContext<'gc>,
        receiver: Value<'gc>,
        disp_id: usize,
    ) -> Option<FunctionObject<'gc>> {
        self.get_full_method(disp_id)
            .map(|method| Self::bind_method(context, receiver, method))
    }

    /// Bind an instance method to a receiver, allowing it to be used as a value. See `VTable::make_bound_method`
    ///
    /// It is the caller's responsibility to ensure that the `receiver` passed
    /// to this method is not Value::Null or Value::Undefined.
    pub fn bind_method(
        context: &mut UpdateContext<'gc>,
        receiver: Value<'gc>,
        method: &ClassBoundMethod<'gc>,
    ) -> FunctionObject<'gc> {
        FunctionObject::from_method(
            context,
            method.method,
            method.scope(),
            Some(receiver),
            method.super_class_obj,
        )
    }

    pub fn public_properties(self) -> impl Iterator<Item = (AvmString<'gc>, Property)> {
        self.resolved_traits()
            .iter()
            .filter(|(_, ns, _)| ns.is_public())
            .map(|(name, _, prop)| (name, prop))
    }
}

/// WiiFlash Mission 120 (A3): same entries in the same iteration order (names by content, namespaces and properties
/// exactly).
fn wiiflash_same_map<'gc>(a: &FrozenTraits<'gc>, b: &PropertyMap<'gc, Property>) -> bool {
    let (mut x, mut y) = (a.iter(), b.iter());
    loop {
        match (x.next(), y.next()) {
            (None, None) => return true,
            (Some((n1, ns1, p1)), Some((n2, ns2, p2))) => {
                if n1 != n2 || ns1 != ns2 || !wiiflash_same_prop(&p1, p2) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn wiiflash_same_prop(a: &Property, b: &Property) -> bool {
    match (a, b) {
        (Property::Virtual { get: g1, set: s1 }, Property::Virtual { get: g2, set: s2 }) => g1 == g2 && s1 == s2,
        (Property::Method { disp_id: d1 }, Property::Method { disp_id: d2 }) => d1 == d2,
        (Property::Slot { slot_id: d1 }, Property::Slot { slot_id: d2 }) => d1 == d2,
        (Property::ConstSlot { slot_id: d1 }, Property::ConstSlot { slot_id: d2 }) => d1 == d2,
        _ => false,
    }
}

#[derive(Debug, Clone, Copy)]
pub enum VTableInitError {
    SlotConflict,
    /// WiiFlash Mission 144 (J1): an inherited table could not be copied (memory refused)
    OutOfMemory,
}

/// WiiFlash Mission 156 (E1): the metadata of a vtable's slots or methods, sorted by number. Nearly every vtable has none;
/// Ruffle's two `HashMap`s cost 2 x 32 bytes in each of them (Run 3: 7,500 vtables). Only `get` and `insert` are used.
#[derive(Collect, Default)]
#[collect(no_drop)]
struct MetaTable<'gc>(Vec<(usize, Box<[Metadata<'gc>]>)>);
impl<'gc> MetaTable<'gc> {
    fn get(&self, id: &usize) -> Option<&Box<[Metadata<'gc>]>> {
        self.0.binary_search_by_key(id, |e| e.0).ok().map(|k| &self.0[k].1)
    }
    fn insert(&mut self, id: usize, m: Box<[Metadata<'gc>]>) {
        match self.0.binary_search_by_key(&id, |e| e.0) {
            Ok(k) => self.0[k].1 = m,
            Err(k) => self.0.insert(k, (id, m)),
        }
    }
    /// None = memory refused (as the hash table's copy since Mission 144).
    fn try_clone(&self) -> Option<Self> {
        let mut v = Vec::new();
        v.try_reserve_exact(self.0.len()).ok()?;
        v.extend(self.0.iter().cloned());
        Some(Self(v))
    }
}

impl VTableInitError {
    pub fn into_avm<'gc>(self, activation: &mut Activation<'_, 'gc>) -> Error<'gc> {
        match self {
            VTableInitError::SlotConflict => make_error_1107(activation),
            VTableInitError::OutOfMemory => {
                crate::wiiflash_m142::VERIFY_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                crate::avm2::error::make_error_1000(activation)
            }
        }
    }
}

fn trait_to_default_value<'gc>(trait_data: &Trait<'gc>) -> Value<'gc> {
    match trait_data.kind() {
        TraitKind::Slot { default_value, .. } => *default_value,
        TraitKind::Const { default_value, .. } => *default_value,
        TraitKind::Class { .. } => Value::Null,
        _ => unreachable!(),
    }
}
