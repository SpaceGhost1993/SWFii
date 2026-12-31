use crate::avm2::object::TObject; // WiiFlash Mission 118 (Object::as_ptr for the key hash)
use crate::avm2::object::Object;
use crate::string::AvmString;
use fnv::FnvBuildHasher;
use gc_arena::Collect;
use hashbrown::HashTable;
use hashbrown::hash_table::Entry;
use std::cell::Cell;
use std::hash::{BuildHasher, Hash};

#[derive(Debug, Collect, Copy, Clone)]
#[collect(no_drop)]
pub struct DynamicProperty<V> {
    pub value: V,
    pub enumerable: bool,
}

#[derive(Eq, PartialEq, Copy, Clone, Collect)]
#[collect(no_drop)]
pub enum DynamicKey<'gc> {
    String(AvmString<'gc>),
    // When the name parses as a non-negative integer, we use that integer as the key
    // See `ScriptObject::get_property_local` and `ScriptObject::set_property_local`.
    // This is observable when iterating over the object keys, as the key
    // can be `number`
    Uint(u32),
    Object(Object<'gc>),
}

/// WiiFlash Mission 118: platform-independent hashing of dynamic property keys (switch m118-hashorder-off.txt).
/// The iteration order of a `DynamicMap` (for..in, Haxe `Reflect.fields` / StringMap keys) is its bucket order, which
/// follows the keys' hash values. `#[derive(Hash)]` fed the hasher native-endian, pointer-sized integers (the enum
/// discriminant as `isize`, a string's length and wide units through `write_u32`/`write_u16`), so the big-endian 32-bit
/// Wii got other hash values, hence another property order, than Ruffle on a 64-bit little-endian desktop: Run 3's
/// shader builder then put the shader parts in another order and its AGAL assembler failed ("Bad opcode"), so Play did
/// nothing. With the switch on, every platform feeds the bytes an x86-64 desktop feeds (little-endian, 64-bit
/// discriminant and object address), so the desktop's hash values (bit-identical there) and its order are reproduced.
/// (Remaining difference: hashbrown places colliding keys with 16-wide SSE2 groups on the desktop and 4-wide groups on
/// the Wii, which can still reorder keys after runs of 5+ occupied buckets.)
pub static WIIFLASH_M118_HASH_ORDER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

impl Hash for DynamicKey<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !WIIFLASH_M118_HASH_ORDER.load(std::sync::atomic::Ordering::Relaxed) {
            // what #[derive(Hash)] does (native byte order and pointer width)
            let d: isize = match self {
                DynamicKey::String(_) => 0,
                DynamicKey::Uint(_) => 1,
                DynamicKey::Object(_) => 2,
            };
            d.hash(state);
            match self {
                DynamicKey::String(s) => s.hash(state),
                DynamicKey::Uint(n) => n.hash(state),
                DynamicKey::Object(o) => o.hash(state),
            }
            return;
        }
        match self {
            DynamicKey::String(s) => {
                state.write(&0u64.to_le_bytes());
                let w = s.as_wstr();
                // ruffle_wstr::ops::str_hash with little-endian integers
                state.write(&(w.len() as u32).to_le_bytes());
                match w.units() {
                    ruffle_wstr::Units::Bytes(us) => us.iter().for_each(|u| state.write(&[*u])),
                    ruffle_wstr::Units::Wide(us) => us.iter().for_each(|u| {
                        if *u <= 0xFF {
                            state.write(&[*u as u8])
                        } else {
                            state.write(&u.to_le_bytes())
                        }
                    }),
                }
            }
            DynamicKey::Uint(n) => {
                state.write(&1u64.to_le_bytes());
                state.write(&n.to_le_bytes());
            }
            DynamicKey::Object(o) => {
                state.write(&2u64.to_le_bytes());
                state.write(&(o.as_ptr() as usize as u64).to_le_bytes());
            }
        }
    }
}

/// A HashMap designed for dynamic properties on an object.
///
/// Uses `HashTable` directly to expose stable bucket indices, which are
/// needed for correct iteration when entries are added or removed mid-iteration.
#[derive(Debug, Clone, Collect)]
#[collect(no_drop)]
pub struct DynamicMap<K, V> {
    /// WiiFlash Mission 120 (A5): the table and its enumeration state, allocated at the first insert (never freed
    /// again). Until then the map behaves exactly like an empty table with both indices 0. Saves ~20 bytes in every
    /// AS3 object that never gets a dynamic property (sealed class instances). Switch m120-objslim-off.txt = allocated
    /// at construction.
    inner: Option<Box<DynamicMapInner<K, V>>>,
}

#[derive(Debug, Clone, Collect)]
#[collect(no_drop)]
struct DynamicMapInner<K, V> {
    table: HashTable<(K, DynamicProperty<V>)>,
    #[collect(require_static)]
    hasher: FnvBuildHasher,
    // The last index that was given back to flash
    #[collect(require_static)]
    public_index: Cell<usize>,
    // The actual bucket index that represents where an item is in the table
    #[collect(require_static)]
    real_index: Cell<usize>,
}

impl<K, V> DynamicMap<K, V> {
    /// WiiFlash Mission 130 (C1b): the empty map (no table), usable in a static.
    pub const fn m130_empty() -> Self {
        Self { inner: None }
    }
}

impl<K: Eq + Hash, V> Default for DynamicMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Eq + Hash, V> DynamicMapInner<K, V> {
    fn new() -> Self {
        Self {
            table: HashTable::new(),
            hasher: FnvBuildHasher::default(),
            public_index: Cell::new(0),
            real_index: Cell::new(0),
        }
    }
}

impl<K: Eq + Hash, V> DynamicMap<K, V> {
    pub fn new() -> Self {
        Self {
            inner: if crate::wiiflash_m120::obj_slim() { None } else { Some(Box::new(DynamicMapInner::new())) },
        }
    }

    pub fn get(&self, key: &K) -> Option<&DynamicProperty<V>> {
        self.inner.as_ref()?.get(key)
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.inner.as_ref().is_some_and(|i| i.contains_key(key))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &DynamicProperty<V>)> {
        self.inner.iter().flat_map(|i| i.table.iter().map(|(k, v)| (k, v)))
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.inner.iter().flat_map(|i| i.table.iter().map(|(k, _)| k))
    }

    /// Mission 130 (census): the table exists (M120 objslim allocates it at the first insert).
    pub fn m130_allocated(&self) -> bool {
        self.inner.is_some()
    }
    /// Mission 130 (census): table capacity in entries (0 = no table).
    pub fn m130_capacity(&self) -> usize {
        self.inner.as_ref().map_or(0, |i| i.table.capacity())
    }

    pub fn len(&self) -> usize {
        self.inner.as_ref().map_or(0, |i| i.table.len())
    }

    pub fn is_empty(&self) -> bool {
        self.inner.as_ref().is_none_or(|i| i.table.is_empty())
    }

    /// WiiFlash Mission 156 (J1): bytes of the table that adding `key` needs now (0 = there is room, or the key exists).
    pub fn wiiflash_growth(&self, key: &K) -> usize {
        match &self.inner {
            Some(i) if i.table.len() == i.table.capacity() && !i.contains_key(key) => {
                ((i.table.capacity() + 1) * 8 / 7).next_power_of_two() * (std::mem::size_of::<(K, DynamicProperty<V>)>() + 1)
            }
            _ => 0,
        }
    }

    pub fn insert(&mut self, key: K, new_value: V) {
        self.inner.get_or_insert_with(|| Box::new(DynamicMapInner::new())).insert(key, new_value)
    }

    pub fn remove(&mut self, key: &K) -> Option<DynamicProperty<V>> {
        self.inner.as_mut()?.remove(key)
    }

    /// An empty, never-allocated map: `next` of an empty table returns None (and leaves both indices 0).
    pub fn next(&self, index: usize) -> Option<usize> {
        self.inner.as_ref()?.next(index)
    }

    pub fn pair_at(&self, index: usize) -> Option<&(K, DynamicProperty<V>)> {
        self.inner.as_ref()?.pair_at(index)
    }

    pub fn key_at(&self, index: usize) -> Option<&K> {
        self.pair_at(index).map(|(k, _)| k)
    }

    pub fn value_at(&self, index: usize) -> Option<&V> {
        self.pair_at(index).map(|(_, p)| &p.value)
    }

    pub fn set_enumerable(&mut self, key: &K, enumerable: bool) {
        if let Some(i) = self.inner.as_mut() {
            i.set_enumerable(key, enumerable);
        }
    }
}

impl<K: Eq + Hash, V> DynamicMapInner<K, V> {
    fn hash_key(&self, key: &K) -> u64 {
        self.hasher.hash_one(key)
    }

    fn get(&self, key: &K) -> Option<&DynamicProperty<V>> {
        let hash = self.hash_key(key);

        self.table.find(hash, |(k, _)| k == key).map(|(_, v)| v)
    }

    fn contains_key(&self, key: &K) -> bool {
        let hash = self.hash_key(key);

        self.table.find(hash, |(k, _)| k == key).is_some()
    }

    /// Gets the bucket index from the current public index.
    /// Returns `None` if the index is out of bounds.
    fn public_to_real_index(&self, index: usize) -> Option<usize> {
        let mut count = 0;
        let num_buckets = self.table.num_buckets();

        for i in 0..num_buckets {
            if let Some((_, v)) = self.table.get_bucket(i)
                && v.enumerable
            {
                count += 1;

                if count >= index {
                    return Some(i);
                }
            }
        }

        None
    }

    fn insert(&mut self, key: K, new_value: V) {
        let hash = self.hash_key(&key);

        match self
            .table
            .entry(hash, |(k, _)| *k == key, |(k, _)| self.hasher.hash_one(k))
        {
            Entry::Occupied(mut occupied) => {
                // NOTE: When inserting a new value into an already-occupied entry,
                // the value of the `enumerable` field isn't reset to `true`
                occupied.get_mut().1.value = new_value;
            }
            Entry::Vacant(vacant) => {
                vacant.insert((
                    key,
                    DynamicProperty {
                        value: new_value,
                        enumerable: true,
                    },
                ));
            }
        }
    }

    fn remove(&mut self, key: &K) -> Option<DynamicProperty<V>> {
        let hash = self.hash_key(key);

        match self.table.find_entry(hash, |(k, _)| k == key) {
            Ok(occupied) => Some(occupied.remove().0.1),
            Err(_) => None,
        }
    }

    // NOTE: Per the docs on `HashTable::find_bucket_index`, bucket indices are
    // "only meaningful as long as the table is not resized and no entries are
    // added or removed". The current implementation uses tombstones and never
    // moves elements, so indices of other entries are preserved on removal in
    // practice, but this is not a guaranteed API contract and should not be
    // relied on long-term.
    // https://docs.rs/hashbrown/0.16.1/hashbrown/struct.HashTable.html#method.find_bucket_index
    fn next(&self, index: usize) -> Option<usize> {
        // Start iteration from the beginning
        if index == 0 {
            if let Some(real) = self.public_to_real_index(1) {
                self.real_index.set(real);
                self.public_index.set(1);
                return Some(1);
            } else {
                self.public_index.set(0);
                self.real_index.set(0);
                return None;
            }
        }
        // If the public index is zero than this is the first time this is being enumerated,
        // if index != self.public_index, then we are enumerating twice OR we mutated while enumerating.
        //
        // Regardless of the reason, we just need to sync the supplied index to the real index.
        if self.public_index.get() == 0 || index != self.public_index.get() {
            if let Some(real) = self.public_to_real_index(index) {
                // Pick up where we left off in the iteration
                // See https://github.com/adobe/avmplus/blob/858d034a3bd3a54d9b70909386435cf4aec81d21/core/avmplusHashtable.cpp#L395
                self.real_index.set(real);
                self.public_index.set(index);
            } else {
                self.public_index.set(0);
                self.real_index.set(0);
                return None;
            }
        }

        let real = self.real_index.get() + 1;
        let num_buckets = self.table.num_buckets();

        if !self.table.is_empty() && real < num_buckets {
            for i in real..num_buckets {
                if let Some((_, v)) = self.table.get_bucket(i)
                    && v.enumerable
                {
                    self.real_index.set(i);
                    self.public_index.set(self.public_index.get() + 1);
                    return Some(self.public_index.get());
                }
            }
        }

        None
    }

    fn pair_at(&self, index: usize) -> Option<&(K, DynamicProperty<V>)> {
        let real_index = if self.public_index.get() == 0 || self.public_index.get() != index {
            self.public_to_real_index(index)?
        } else {
            self.real_index.get()
        };

        self.table.get_bucket(real_index)
    }

    fn set_enumerable(&mut self, key: &K, enumerable: bool) {
        let hash = self.hash_key(key);

        if let Some((_, prop)) = self.table.find_mut(hash, |(k, _)| k == key) {
            prop.enumerable = enumerable;
        }
    }
}

#[cfg(test)]
mod tests {

    use super::DynamicMap;

    #[test]
    fn test_dynamic_map() {
        let mut map: DynamicMap<&'static str, i32> = DynamicMap::new();
        map.insert("a", 0);
        map.insert("b", 0);
        map.insert("c", 0);
        map.insert("d", 0);
        let mut current = 0;
        while let Some(next) = map.next(current) {
            if current == 2 {
                map.insert("e", 0);
                map.insert("f", 0);
            }
            println!("{}", map.key_at(current).unwrap());
            current = next;
        }
        println!("next");
        current = 0;
        while let Some(next) = map.next(current) {
            println!("{}", map.key_at(current).unwrap());
            current = next;
        }
    }
}
