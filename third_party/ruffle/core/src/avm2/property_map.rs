//! Property map

use crate::avm2::AvmString;
use crate::avm2::Multiname;
use crate::avm2::Namespace;
use crate::avm2::QName;
use crate::avm2::property::Property;
use fnv::FnvBuildHasher;
use gc_arena::Collect;
use smallvec::SmallVec;
use std::collections::HashMap;

/// Type which represents named properties on an object.
///
/// This type exposes interfaces akin to `HashMap<QName<'gc>, V>`, and is
/// intended to serve as a drop-in replacement optimized for objects where few
/// properties have overlapping local names. However, we have made slight
/// changes to the API in the following cases:
///
///  * Iterators return tuples of namespace, local-name, and value; rather than
///    a qualified name and value pair.
///  * Only `HashMap` methods and traits that we need are implemented.
///
/// The internal structure of the `PropertyMap` technically allows storage of
/// multiple values per `QName`. It's implementation enforces the invariant
/// that each `QName` only have one associated `V`.
#[derive(Clone, Debug, Collect)]
#[collect(no_drop)]
pub struct PropertyMap<'gc, V>(
    // WiiFlash Mission 120 (A3): one inline (namespace, value) pair per name instead of two (almost every name has
    // one namespace; a second one moves the list to its own allocation, same order and same lookups). Ruffle: 2.
    HashMap<AvmString<'gc>, SmallVec<[(Namespace<'gc>, V); 1]>, FnvBuildHasher>,
);

impl<V> Default for PropertyMap<'_, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'gc, V> PropertyMap<'gc, V> {
    /// Mission 130 (census): (names, table capacity, bytes per table entry, out-of-line namespace lists).
    pub fn m130_stats(&self) -> (usize, usize, usize, usize) {
        let spilled = self.0.values().filter(|v| v.spilled()).count();
        (self.0.len(), self.0.capacity(), std::mem::size_of::<(AvmString<'gc>, SmallVec<[(Namespace<'gc>, V); 1]>)>(), spilled)
    }
    pub fn new() -> Self {
        Self(Default::default())
    }
    /// WiiFlash Mission 144 (J1): `clone` with the table reserved fallibly (None = memory refused, nothing kept).
    pub fn m144_try_clone(&self) -> Option<Self>
    where
        V: Clone,
    {
        let mut m: HashMap<AvmString<'gc>, SmallVec<[(Namespace<'gc>, V); 1]>, FnvBuildHasher> = Default::default();
        m.try_reserve(self.0.len()).ok()?;
        for (k, v) in self.0.iter() {
            m.insert(*k, v.clone());
        }
        Some(Self(m))
    }

    pub fn get(&self, name: QName<'gc>) -> Option<&V> {
        self.0.get(&name.local_name()).iter().find_map(|v| {
            v.iter()
                .filter(|(n, _)| n.matches_ns(name.namespace()))
                .map(|(_, v)| v)
                .next()
        })
    }

    pub fn get_for_multiname(&self, name: &Multiname<'gc>) -> Option<&V> {
        if name.has_lazy_component() {
            unreachable!("Lookup on lazy Multiname should never happen ({:?})", name);
        }
        if let Some(local_name) = name.local_name() {
            self.0.get(&local_name).iter().find_map(|v| {
                v.iter()
                    .filter(|(n, _)| name.namespace_set().iter().any(|ns| n.matches_ns(*ns)))
                    .map(|(_, v)| v)
                    .next()
            })
        } else {
            None
        }
    }

    pub fn get_with_ns_for_multiname(&self, name: &Multiname<'gc>) -> Option<(Namespace<'gc>, &V)> {
        if name.has_lazy_component() {
            unreachable!("Lookup on lazy Multiname should never happen ({:?})", name);
        }
        if let Some(local_name) = name.local_name() {
            self.0.get(&local_name).iter().find_map(|v| {
                v.iter()
                    .filter(|(n, _)| name.namespace_set().iter().any(|ns| n.matches_ns(*ns)))
                    .map(|(ns, v)| (*ns, v))
                    .next()
            })
        } else {
            None
        }
    }

    pub fn get_mut(&mut self, name: QName<'gc>) -> Option<&mut V> {
        if let Some(bucket) = self.0.get_mut(&name.local_name())
            && let Some((_, old_value)) = bucket
                .iter_mut()
                .find(|(n, _)| n.matches_ns(name.namespace()))
        {
            return Some(old_value);
        }

        None
    }

    pub fn contains_key(&self, name: QName<'gc>) -> bool {
        self.0
            .get(&name.local_name())
            .iter()
            .any(|v| v.iter().any(|(n, _)| n.matches_ns(name.namespace())))
    }

    pub fn iter(&self) -> impl Iterator<Item = (AvmString<'gc>, Namespace<'gc>, &V)> {
        self.0
            .iter()
            .flat_map(|(k, vs)| vs.iter().map(|(ns, v)| (*k, *ns, v)))
    }

    pub fn insert(&mut self, name: QName<'gc>, value: V) -> Option<V> {
        let bucket = self.0.entry(name.local_name()).or_default();

        if let Some(position) = bucket
            .iter()
            .position(|(n, _)| n.matches_ns(name.namespace()))
        {
            let (_, old_value) = bucket.remove(position);
            bucket.insert(0, (name.namespace(), value));

            Some(old_value)
        } else {
            bucket.insert(0, (name.namespace(), value));

            None
        }
    }

    /// Preserves Flash Player ordering in scope caches and application domains.
    pub fn insert_at_end(&mut self, name: QName<'gc>, value: V) -> Option<V> {
        let bucket = self.0.entry(name.local_name()).or_default();

        if let Some((_, old_value)) = bucket
            .iter_mut()
            .find(|(n, _)| n.matches_ns(name.namespace()))
        {
            Some(std::mem::replace(old_value, value))
        } else {
            bucket.push((name.namespace(), value));
            None
        }
    }

    pub fn remove(&mut self, name: QName<'gc>) -> Option<V> {
        let bucket = self.0.get_mut(&name.local_name());

        if let Some(bucket) = bucket {
            let position = bucket
                .iter_mut()
                .enumerate()
                .find(|(_, (n, _))| n.matches_ns(name.namespace()));
            if let Some((position, _)) = position {
                return Some(bucket.remove(position).1);
            }
        }

        None
    }
}

/// WiiFlash Mission 156 (E1): the finished property map of a vtable. Vtable maps are never changed once built, but each
/// kept a hash table with 33 bytes per place (Wii) for the largest number of names it might grow to. Here: the entries
/// one after another in the map's own iteration order (so that every iteration gives the same order as before; the
/// namespaces of one name stand together, in the order of its list) and a small index over the names.
/// Wii: 16 bytes per entry + 4 bytes per index place.
#[derive(Collect)]
#[collect(no_drop)]
pub struct FrozenTraits<'gc> {
    entries: Box<[FrozenEntry<'gc>]>,
    /// Open addressing, a power of two places: 0 = free, else (hash high half) << 16 | (first entry of the name + 1).
    /// Empty = too many entries for that (never seen): the names are searched one by one.
    index: Box<[u32]>,
    names: u32,
}
#[derive(Clone, Copy, Collect)]
#[collect(no_drop)]
struct FrozenEntry<'gc> {
    name: AvmString<'gc>,
    ns: Namespace<'gc>,
    prop: PackedProperty,
}

/// `Property` in 8 bytes: kind in the upper 2 bits of the first word, numbers in 30 / 32 bits (0 = none, else number + 1,
/// for the two halves of a getter/setter pair).
#[derive(Clone, Copy, Collect)]
#[collect(require_static)]
struct PackedProperty(u32, u32);
impl PackedProperty {
    fn pack(p: &Property) -> Option<Self> {
        let n = |v: usize| u32::try_from(v).ok().filter(|v| *v < (1 << 30) - 1);
        let o = |v: Option<usize>| match v {
            Some(v) => n(v).map(|v| v + 1),
            None => Some(0),
        };
        Some(match *p {
            Property::Virtual { get, set } => Self(o(get)?, o(set)?),
            Property::Method { disp_id } => Self(1 << 30, n(disp_id)?),
            Property::Slot { slot_id } => Self(2 << 30, n(slot_id)?),
            Property::ConstSlot { slot_id } => Self(3 << 30, n(slot_id)?),
        })
    }
    #[inline]
    fn get(self) -> Property {
        let o = |v: u32| (v != 0).then(|| v as usize - 1);
        match self.0 >> 30 {
            0 => Property::Virtual { get: o(self.0), set: o(self.1) },
            1 => Property::Method { disp_id: self.1 as usize },
            2 => Property::Slot { slot_id: self.1 as usize },
            _ => Property::ConstSlot { slot_id: self.1 as usize },
        }
    }
}

#[inline]
fn name_hash(name: &AvmString<'_>) -> u32 {
    use std::hash::BuildHasher;
    let h = FnvBuildHasher::default().hash_one(name);
    (h ^ (h >> 32)) as u32
}

impl<'gc> FrozenTraits<'gc> {
    pub fn empty() -> Self {
        Self { entries: Box::new([]), index: Box::new([]), names: 0 }
    }

    /// None = memory refused (nothing kept).
    pub fn build(map: &PropertyMap<'gc, Property>) -> Option<Self> {
        let names = map.0.len();
        let n: usize = map.0.values().map(|v| v.len()).sum();
        let mut entries = Vec::new();
        entries.try_reserve_exact(n).ok()?;
        let mut index = Vec::new();
        if n > 0 && n < 0xffff {
            let places = (names + names / 3 + 1).next_power_of_two();
            index.try_reserve_exact(places).ok()?;
            index.resize(places, 0u32);
        }
        for (name, list) in map.0.iter() {
            if list.is_empty() {
                continue; // (every pair of this name was removed)
            }
            if !index.is_empty() {
                let h = name_hash(name);
                let mask = index.len() - 1;
                let mut i = h as usize & mask;
                while index[i] != 0 {
                    i = (i + 1) & mask;
                }
                index[i] = (h & 0xffff_0000) | (entries.len() as u32 + 1);
            }
            for (ns, prop) in list.iter() {
                entries.push(FrozenEntry { name: *name, ns: *ns, prop: PackedProperty::pack(prop)? });
            }
        }
        let t = Self { entries: entries.into_boxed_slice(), index: index.into_boxed_slice(), names: names as u32 };
        use std::sync::atomic::Ordering::Relaxed;
        for (c, v) in crate::wiiflash_m156::TRAITS.iter().zip([1, t.entries.len(), t.stats().2]) {
            c.fetch_add(v as u32, Relaxed);
        }
        #[cfg(not(target_os = "rvl-ios"))] // PC: WIIFLASH_M156_CHECK compares every name's list with the map
        if std::env::var_os("WIIFLASH_M156_CHECK").is_some() {
            for (name, list) in map.0.iter() {
                let same = t.list(name).count() == list.len()
                    && t.list(name).zip(list.iter()).all(|(e, (ns, p))| e.ns == *ns && format!("{:?}", e.prop.get()) == format!("{p:?}"));
                assert!(same, "frozen traits: {name}");
            }
            crate::wiiflash_m156::TRAITS[3].fetch_add(1, Relaxed);
        }
        Some(t)
    }

    /// A map that can be changed, exactly as `PropertyMap::m144_try_clone` of the map this was built from.
    pub fn try_thaw(&self) -> Option<PropertyMap<'gc, Property>> {
        let mut m: HashMap<AvmString<'gc>, SmallVec<[(Namespace<'gc>, Property); 1]>, FnvBuildHasher> = Default::default();
        m.try_reserve(self.names as usize).ok()?;
        for e in self.entries.iter() {
            m.entry(e.name).or_default().push((e.ns, e.prop.get()));
        }
        Some(PropertyMap(m))
    }

    /// The entries of one name, in the order of the map's list.
    #[inline]
    fn list(&self, name: &AvmString<'gc>) -> impl Iterator<Item = &FrozenEntry<'gc>> {
        let mut at = usize::MAX;
        if !self.index.is_empty() {
            let h = name_hash(name);
            let mask = self.index.len() - 1;
            let mut i = h as usize & mask;
            loop {
                let e = self.index[i];
                if e == 0 {
                    break;
                }
                let k = (e & 0xffff) as usize - 1;
                if (e ^ h) & 0xffff_0000 == 0 && self.entries[k].name == *name {
                    at = k;
                    break;
                }
                i = (i + 1) & mask;
            }
        } else if let Some(k) = self.entries.iter().position(|e| e.name == *name) {
            at = k;
        }
        let rest = self.entries.get(at..).unwrap_or(&[]);
        // (the entries of one name hold the same string object; the next name is another one)
        let first = rest.first().map(|e| e.name);
        rest.iter().take_while(move |e| first.as_ref().is_some_and(|f| AvmString::ptr_eq(f, &e.name)))
    }

    pub fn get_for_multiname(&self, name: &Multiname<'gc>) -> Option<Property> {
        if name.has_lazy_component() {
            unreachable!("Lookup on lazy Multiname should never happen ({:?})", name);
        }
        let local_name = name.local_name()?;
        self.list(&local_name)
            .find(|e| name.namespace_set().iter().any(|ns| e.ns.matches_ns(*ns)))
            .map(|e| e.prop.get())
    }

    pub fn iter(&self) -> impl Iterator<Item = (AvmString<'gc>, Namespace<'gc>, Property)> {
        self.entries.iter().map(|e| (e.name, e.ns, e.prop.get()))
    }

    /// (names, entries, bytes)
    pub fn stats(&self) -> (usize, usize, usize) {
        let b = self.entries.len() * std::mem::size_of::<FrozenEntry<'gc>>() + self.index.len() * 4;
        (self.names as usize, self.entries.len(), b)
    }
}
