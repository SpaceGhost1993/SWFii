//! The map of property names to values used by the ActionScript VM.
//! This allows for dynamically choosing case-sensitivity at runtime,
//! because SWFv6 and below is case-insensitive. This also maintains
//! the insertion order of properties, which is necessary for accurate
//! enumeration order.

use crate::string::{AvmString, WStr, utils as string_utils};
use gc_arena::Collect;
use indexmap::{Equivalent, IndexMap, map::RawEntryApiV1};
use std::hash::{Hash, Hasher};

/// WiiFlash Mission 64: FNV-1a keeping only the low 32 bits of the 64-bit state (the bits IndexMap keeps on the
/// 32-bit Wii). Same byte input as `fnv::FnvHasher`; same 32-bit result as its low half.
pub(crate) struct WiiflashFnv32(u32);

impl Default for WiiflashFnv32 {
    #[inline]
    fn default() -> Self {
        Self(0x8422_2325)
    }
}

impl Hasher for WiiflashFnv32 {
    #[inline]
    fn finish(&self) -> u64 {
        (u64::from(self.0) << 32) | u64::from(self.0)
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h = (h ^ u32::from(b)).wrapping_mul(0x1b3);
        }
        self.0 = h;
    }
}

type FnvIndexMap<K, V> = IndexMap<K, V, std::hash::BuildHasherDefault<WiiflashFnv32>>;

/// WiiFlash Mission 67: one slot of the identity lookup cache (see `PropertyMap::wiiflash_m67_index`).
/// Only addresses and an index are stored; nothing is ever dereferenced through a slot.
struct WiiflashM67Slot {
    map: std::sync::atomic::AtomicUsize,
    name: std::sync::atomic::AtomicUsize,
    index: std::sync::atomic::AtomicUsize,
}
const WIIFLASH_M67_BITS: u32 = 11;
#[allow(clippy::declare_interior_mutable_const)]
const WIIFLASH_M67_EMPTY: WiiflashM67Slot = WiiflashM67Slot {
    map: std::sync::atomic::AtomicUsize::new(0),
    name: std::sync::atomic::AtomicUsize::new(0),
    index: std::sync::atomic::AtomicUsize::new(0),
};
static WIIFLASH_M67_CACHE: [WiiflashM67Slot; 1 << WIIFLASH_M67_BITS] = [WIIFLASH_M67_EMPTY; 1 << WIIFLASH_M67_BITS];

/// WiiFlash Mission 72: one slot of the number-key cache (see `PropertyMap::wiiflash_m72_get_int`).
/// Only an address, an integer key and an index are stored; nothing is ever dereferenced through a slot.
struct WiiflashM72Slot {
    map: std::sync::atomic::AtomicUsize,
    key: std::sync::atomic::AtomicU32,
    index: std::sync::atomic::AtomicUsize,
}
const WIIFLASH_M72_BITS: u32 = 9;
#[allow(clippy::declare_interior_mutable_const)]
const WIIFLASH_M72_EMPTY: WiiflashM72Slot = WiiflashM72Slot {
    map: std::sync::atomic::AtomicUsize::new(0),
    key: std::sync::atomic::AtomicU32::new(0),
    index: std::sync::atomic::AtomicUsize::new(0),
};
static WIIFLASH_M72_CACHE: [WiiflashM72Slot; 1 << WIIFLASH_M72_BITS] = [WIIFLASH_M72_EMPTY; 1 << WIIFLASH_M72_BITS];

/// A map from property names to values.
#[derive(Debug, Collect)]
#[collect(no_drop)]
pub struct PropertyMap<'gc, V>(
    FnvIndexMap<PropertyName<'gc>, V>,
    /// Mission 19: set when a key that could equal a button handler name was ever added.
    /// Never cleared, so `false` proves that no such key is present now.
    #[cfg(feature = "wiiflash_handler_filter")]
    #[collect(require_static)]
    bool,
    /// WiiFlash Mission 112: layout version, unique across all maps and all time (`wiiflash_m112::next_version`):
    /// a new value at creation (also for clones and defaults) and at every change except a plain data write to a key
    /// other than `__proto__`/`__resolve` (any case): key added/removed/cleared, property replaced, attributes/getters
    /// changed, any `get_mut`/`iter_mut` access. A map at a reused address therefore never shows an old version.
    #[collect(require_static)]
    u32,
    /// WiiFlash Mission 146 (H): set (never cleared) once a button-handler filter walk read this map; only changes to
    /// such maps can change a cached "no handler" answer, so only they bump the handler epoch (fits in padding).
    #[collect(require_static)]
    std::cell::Cell<bool>,
);

/// Mission 145 (D): set (never cleared) when a display object is named like a button handler (see
/// `DisplayObjectBase::set_name`); `Object::wiiflash_may_have_button_handler` skips its child scan while false.
#[cfg(feature = "wiiflash_handler_filter")]
pub static M145_HANDLER_NAMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// For names of child clips, which share the same test.
#[cfg(feature = "wiiflash_handler_filter")]
pub(crate) fn may_be_button_handler_name(key: &WStr) -> bool {
    may_be_button_handler(key)
}

/// Mission 19: could this key match a button handler name, in either case mode?
/// Any non-ASCII unit answers yes, so case folding cannot produce a false "no".
#[cfg(feature = "wiiflash_handler_filter")]
fn may_be_button_handler(key: &WStr) -> bool {
    const NAMES: [&[u8]; 7] = [b"ondragover", b"ondragout", b"onpress", b"onrelease",
        b"onreleaseoutside", b"onrollout", b"onrollover"];
    NAMES.iter().any(|name| {
        name.len() == key.len()
            && key.iter().zip(name.iter()).all(|(unit, expected)| {
                unit >= 0x80 || (unit as u8).to_ascii_lowercase() == *expected
            })
    })
}

impl<V> Default for PropertyMap<'_, V> {
    fn default() -> Self {
        Self::new()
    }
}

/// WiiFlash Mission 112: a clone is a new map with its own layout version.
impl<V: Clone> Clone for PropertyMap<'_, V> {
    fn clone(&self) -> Self {
        Self(
            self.0.clone(),
            #[cfg(feature = "wiiflash_handler_filter")]
            self.1,
            crate::wiiflash_m112::next_version(),
            std::cell::Cell::new(false),
        )
    }
}

impl<'gc, V> PropertyMap<'gc, V> {
    /// WiiFlash Mission 109: an empty map with room for `n` entries (iteration order is insertion order either way).
    pub fn wiiflash_m109_with_capacity(n: usize) -> Self {
        let mut map = Self::new();
        map.0.reserve(n);
        map
    }

    pub fn new() -> Self {
        Self(
            FnvIndexMap::default(),
            #[cfg(feature = "wiiflash_handler_filter")]
            false,
            crate::wiiflash_m112::next_version(),
            std::cell::Cell::new(false),
        )
    }

    /// WiiFlash Mission 112: the layout version (see the field).
    #[inline(always)]
    pub(crate) fn wiiflash_m112_version(&self) -> u32 {
        self.2
    }

    #[inline(always)]
    fn m112_bump(&mut self) {
        self.2 = crate::wiiflash_m112::next_version();
    }

    /// Mission 146 (H): a filter walk read this map.
    #[inline(always)]
    pub(crate) fn wiiflash_m146_mark(&self) {
        self.3.set(true);
    }

    /// Mission 146 (H): bump the handler epoch if a filter walk ever read this map.
    #[inline(always)]
    fn m146_bump(&self) {
        if self.3.get() {
            crate::wiiflash_m146::handler_epoch_bump();
        }
    }

    /// WiiFlash Mission 112: something outside the map that steers lookups changed (e.g. the object's native part).
    pub(crate) fn wiiflash_m112_touch(&mut self) {
        self.m112_bump();
    }

    /// WiiFlash Mission 112: `wiiflash_m75_get_name` that also gives the entry's index (same lookup, same answer).
    #[inline(always)]
    pub(crate) fn wiiflash_m112_get_name_index(&self, name: AvmString<'gc>, case_sensitive: bool) -> Option<(usize, &V)> {
        let index = if case_sensitive && crate::wiiflash_profile::m68_fast() {
            if crate::wiiflash_profile::m67_fast() {
                self.wiiflash_m67_index(name.as_wstr(), Some(name))
            } else {
                self.wiiflash_m68_lookup(name)
            }
        } else if case_sensitive {
            self.0.get_index_of(&CaseSensitive(name.as_wstr()))
        } else {
            self.0.get_index_of(&CaseInsensitive(name.as_wstr()))
        }?;
        self.0.get_index(index).map(|(_, v)| (index, v))
    }

    /// WiiFlash Mission 112: the value at `index` when its key is `name` (case-sensitive: same text; otherwise equal
    /// ignoring case, as the lookup compares). A hit validated by the layout version still checks the name text: the
    /// cache key holds only the name's address, which a runtime string can reuse after a GC.
    #[inline(always)]
    pub(crate) fn wiiflash_m112_index_named(&self, index: usize, name: AvmString<'gc>, case_sensitive: bool) -> Option<&V> {
        let (k, v) = self.0.get_index(index)?;
        let (a, b): (&WStr, &WStr) = (k.0.as_wstr(), name.as_wstr());
        if std::ptr::eq(a, b) || if case_sensitive { a == b } else { CaseInsensitive(b).equivalent(k) } {
            Some(v)
        } else {
            None
        }
    }

    /// WiiFlash Mission 146 (B2): the value at `index` when its key is exactly `name` (same text, case-sensitive).
    #[inline(always)]
    pub(crate) fn wiiflash_m146_index_exact(&self, index: usize, name: AvmString<'gc>) -> Option<&V> {
        let (k, v) = self.0.get_index(index)?;
        let (a, b): (&WStr, &WStr) = (k.0.as_wstr(), name.as_wstr());
        if std::ptr::eq(a, b) || a == b { Some(v) } else { None }
    }

    /// WiiFlash Mission 112: true when the key at `index` is exactly `name` (same text, case-sensitive).
    #[inline]
    pub(crate) fn wiiflash_m112_key_is(&self, index: usize, name: AvmString<'gc>) -> bool {
        self.0.get_index(index).is_some_and(|(k, _)| k.0.as_wstr() == name.as_wstr())
    }

    /// WiiFlash Mission 112 (verify diagnostics): the key at `index` and the entry count.
    pub(crate) fn wiiflash_m112_key_at(&self, index: usize) -> (Option<AvmString<'gc>>, usize) {
        (self.0.get_index(index).map(|(k, _)| k.0), self.0.len())
    }

    /// WiiFlash Mission 112: the index `get(key, case_sensitive)` finds (cache fills only).
    pub(crate) fn wiiflash_m112_index_of(&self, key: AvmString<'gc>, case_sensitive: bool) -> Option<usize> {
        if case_sensitive {
            self.0.get_index_of(&CaseSensitive(key.as_wstr()))
        } else {
            self.0.get_index_of(&CaseInsensitive(key.as_wstr()))
        }
    }

    /// WiiFlash Mission 112: the value at `index` with its key (for a cache hit validated by the layout version).
    #[inline(always)]
    pub(crate) fn wiiflash_m112_index(&self, index: usize) -> Option<&V> {
        self.0.get_index(index).map(|(_, v)| v)
    }

    /// WiiFlash Mission 112: `get_mut` for a plain data write (`set_data`): the layout version changes only when the
    /// stored key is `__proto__` or `__resolve` (any case), whose values steer lookups.
    pub(crate) fn wiiflash_m112_get_mut_data<T: AsRef<WStr>>(&mut self, key: T, case_sensitive: bool) -> Option<&mut V> {
        let index = if case_sensitive {
            self.0.get_index_of(&CaseSensitive(key.as_ref()))?
        } else {
            self.0.get_index_of(&CaseInsensitive(key.as_ref()))?
        };
        if m112_steering_key(self.0.get_index(index)?.0.0.as_wstr()) {
            self.m112_bump();
            self.m146_bump();
        }
        self.0.get_index_mut(index).map(|(_, v)| v)
    }

    /// Mission 19: `false` proves no key here equals a button handler name.
    #[cfg(feature = "wiiflash_handler_filter")]
    pub(crate) fn may_have_button_handler(&self) -> bool {
        self.1
    }

    /// Mission 19, for `Array.shift`: if the last `n` entries are the keys `is_key(0..n)` in
    /// order and all pass `plain`, move each value down one key and return true.
    /// The first value ends up under the last key.
    #[cfg(feature = "wiiflash_fast_shift")]
    pub(crate) fn wiiflash_rotate_tail(
        &mut self,
        n: usize,
        is_key: impl Fn(usize, &WStr) -> bool,
        plain: impl Fn(&V) -> bool,
    ) -> bool {
        let Some(start) = self.0.len().checked_sub(n) else {
            return false;
        };
        for i in 0..n {
            let Some((key, value)) = self.0.get_index(start + i) else {
                return false;
            };
            if !is_key(i, key.0.as_wstr()) || !plain(value) {
                return false;
            }
        }
        self.m112_bump();
        let mut values = self.0.values_mut().skip(start);
        if let Some(mut previous) = values.next() {
            for value in values {
                std::mem::swap(previous, value);
                previous = value;
            }
        }
        true
    }

    /// WiiFlash Mission 63: true while this map has never stored a key (removals keep the capacity).
    /// WiiFlash Mission 109: the keys in order (case-sensitive text) are exactly `names`.
    pub(crate) fn wiiflash_m109_keys_are(&self, names: &[AvmString<'gc>]) -> bool {
        self.0.len() == names.len() && self.0.keys().zip(names).all(|(k, n)| k.0.as_wstr() == n.as_wstr())
    }

    /// WiiFlash Mission 109: remove every entry (the capacity is kept).
    pub(crate) fn wiiflash_m109_clear(&mut self) {
        self.m112_bump();
        self.0.clear();
    }

    pub(crate) fn wiiflash_never_stored(&self) -> bool {
        self.0.capacity() == 0
    }

    pub fn contains_key<T: AsRef<WStr>>(&self, key: T, case_sensitive: bool) -> bool {
        if case_sensitive {
            if crate::wiiflash_profile::m67_fast() {
                return self.wiiflash_m67_index(key.as_ref(), None).is_some();
            }
            self.0.contains_key(&CaseSensitive(key.as_ref()))
        } else {
            self.0.contains_key(&CaseInsensitive(key.as_ref()))
        }
    }

    pub fn entry<'a>(&'a mut self, key: AvmString<'gc>, case_sensitive: bool) -> Entry<'gc, 'a, V> {
        if case_sensitive {
            match self.0.get_index_of(&CaseSensitive(key.as_ref())) {
                Some(index) => Entry::Occupied(OccupiedEntry {
                    map: &mut self.0,
                    index,
                    version: &mut self.2,
                    seen: self.3.get(),
                }),
                None => Entry::Vacant(VacantEntry {
                    map: &mut self.0,
                    #[cfg(feature = "wiiflash_handler_filter")]
                    flag: &mut self.1,
                    key,
                    version: &mut self.2,
                    seen: self.3.get(),
                }),
            }
        } else {
            match self.0.get_index_of(&CaseInsensitive(key.as_ref())) {
                Some(index) => Entry::Occupied(OccupiedEntry {
                    map: &mut self.0,
                    index,
                    version: &mut self.2,
                    seen: self.3.get(),
                }),
                None => Entry::Vacant(VacantEntry {
                    map: &mut self.0,
                    #[cfg(feature = "wiiflash_handler_filter")]
                    flag: &mut self.1,
                    key,
                    version: &mut self.2,
                    seen: self.3.get(),
                }),
            }
        }
    }

    /// Gets the value for the specified property.
    pub fn get<T: AsRef<WStr>>(&self, key: T, case_sensitive: bool) -> Option<&V> {
        if case_sensitive {
            if crate::wiiflash_profile::m67_fast() {
                return self.wiiflash_m67_index(key.as_ref(), None).and_then(|i| self.0.get_index(i)).map(|(_, v)| v);
            }
            self.0.get(&CaseSensitive(key.as_ref()))
        } else {
            self.0.get(&CaseInsensitive(key.as_ref()))
        }
    }

    /// WiiFlash Mission 109 (m109-member-off.txt): `get(name, false)` with the memoised name hash (the M68 memo is the
    /// same `swf_hash_string_ignore_case` + `WiiflashFnv32` value the map hashes keys with) and the same
    /// case-insensitive equality; maps with fewer than two entries keep IndexMap's hash-free path. Same result.
    #[inline]
    pub(crate) fn wiiflash_m109_get_ci(&self, name: AvmString<'gc>) -> Option<&V> {
        let key: &WStr = name.as_wstr();
        if !crate::wiiflash_m109::member_on() || self.0.len() < 2 {
            return self.0.get(&CaseInsensitive(key));
        }
        let h = name.wiiflash_m68_hash(|s| {
            let mut state = WiiflashFnv32::default();
            swf_hash_string_ignore_case(s, &mut state);
            state.0
        });
        let hash = (u64::from(h) << 32) | u64::from(h);
        self.0.raw_entry_v1().index_from_hash(hash, |k| CaseInsensitive(key).equivalent(k)).and_then(|i| self.0.get_index(i)).map(|(_, v)| v)
    }

    /// WiiFlash Mission 140 (B): the index of key `name` (the entry `entry` and `wiiflash_get_name` find).
    #[inline(always)]
    pub(crate) fn wiiflash_m140_index(&self, name: AvmString<'gc>, case_sensitive: bool) -> Option<usize> {
        if case_sensitive && crate::wiiflash_profile::m68_fast() {
            return if crate::wiiflash_profile::m67_fast() {
                self.wiiflash_m67_index(name.as_wstr(), Some(name))
            } else {
                self.wiiflash_m68_lookup(name)
            };
        }
        if case_sensitive {
            self.0.get_index_of(&CaseSensitive(name.as_ref()))
        } else {
            self.0.get_index_of(&CaseInsensitive(name.as_ref()))
        }
    }

    /// WiiFlash Mission 140 (B): the value at `index`.
    #[inline(always)]
    pub(crate) fn wiiflash_m140_at(&self, index: usize) -> Option<&V> {
        self.0.get_index(index).map(|(_, v)| v)
    }

    /// WiiFlash Mission 140 (B): `OccupiedEntry::wiiflash_m112_data_mut` for the entry at `index` (same version rule).
    #[inline(always)]
    pub(crate) fn wiiflash_m140_data_mut(&mut self, index: usize) -> &mut V {
        if m112_steering_key(self.0.get_index(index).unwrap().0.0.as_wstr()) {
            self.2 = crate::wiiflash_m112::next_version();
            self.m146_bump();
        }
        self.0.get_index_mut(index).unwrap().1
    }

    /// WiiFlash Mission 140 (B).
    #[inline(always)]
    pub(crate) fn wiiflash_m140_is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// WiiFlash Mission 68: `get(name, case_sensitive)` for an `AvmString` name; case-sensitive lookups use the
    /// memoised name hash (same result, see `wiiflash_m68_lookup`).
    #[inline]
    pub fn wiiflash_get_name(&self, name: AvmString<'gc>, case_sensitive: bool) -> Option<&V> {
        self.wiiflash_m75_get_name(name, case_sensitive)
    }

    /// WiiFlash Mission 75: the body of `wiiflash_get_name`, always compiled into the caller (hot lookups).
    #[inline(always)]
    pub(crate) fn wiiflash_m75_get_name(&self, name: AvmString<'gc>, case_sensitive: bool) -> Option<&V> {
        if case_sensitive && crate::wiiflash_profile::m68_fast() {
            let index = if crate::wiiflash_profile::m67_fast() {
                self.wiiflash_m67_index(name.as_wstr(), Some(name))
            } else {
                self.wiiflash_m68_lookup(name)
            };
            return index.and_then(|i| self.0.get_index(i)).map(|(_, v)| v);
        }
        self.get(name, case_sensitive)
    }

    /// WiiFlash Mission 68: `get_index_of(&CaseSensitive(name))`. Maps with fewer than two entries take IndexMap's
    /// hash-free path; otherwise the probe uses the memoised hash: the same `swf_hash_string_ignore_case` +
    /// `WiiflashFnv32` value (and `finish()` widening) the map's hasher gives, and the same equality test.
    #[inline]
    fn wiiflash_m68_lookup(&self, name: AvmString<'gc>) -> Option<usize> {
        let key: &WStr = name.as_wstr();
        if self.0.len() < 2 {
            return self.0.get_index_of(&CaseSensitive(key));
        }
        let h = name.wiiflash_m68_hash(|s| {
            let mut state = WiiflashFnv32::default();
            swf_hash_string_ignore_case(s, &mut state);
            state.0
        });
        let hash = (u64::from(h) << 32) | u64::from(h);
        self.0.raw_entry_v1().index_from_hash(hash, |k| CaseSensitive(key).equivalent(k))
    }

    /// Gets a mutable reference to the value for the specified property.
    pub fn get_mut<T: AsRef<WStr>>(&mut self, key: T, case_sensitive: bool) -> Option<&mut V> {
        self.m112_bump();
        if m112_steering_key(key.as_ref()) {
            self.m146_bump(); // Mission 146 (H)
        }
        if case_sensitive {
            if crate::wiiflash_profile::m67_fast() {
                return match self.wiiflash_m67_index(key.as_ref(), None) {
                    Some(i) => self.0.get_index_mut(i).map(|(_, v)| v),
                    None => None,
                };
            }
            self.0.get_mut(&CaseSensitive(key.as_ref()))
        } else {
            self.0.get_mut(&CaseInsensitive(key.as_ref()))
        }
    }

    /// Mission 19: the first entry's value, if its key is this very string.
    #[cfg(feature = "wiiflash_proto_first")]
    #[inline]
    pub(crate) fn first_if_key(&self, key: AvmString<'gc>) -> Option<&V> {
        self.0
            .first()
            .filter(|(k, _)| AvmString::ptr_eq(&k.0, &key))
            .map(|(_, v)| v)
    }

    /// WiiFlash Mission 67: the index `get_index_of(&CaseSensitive(key))` returns, through the identity cache.
    /// A hit needs the entry at the cached index to have a key `ptr::eq` to `key` (same data, length and width,
    /// hence same content; keys are unique by content), so it is that lookup's answer. Slots are filled only
    /// with such entries; anything else falls back to the IndexMap lookup.
    #[inline(always)]
    /// Mission 68: with `memo_name` (whose content is `key`), the miss path uses `wiiflash_m68_lookup`.
    fn wiiflash_m67_index(&self, key: &WStr, memo_name: Option<AvmString<'gc>>) -> Option<usize> {
        use std::sync::atomic::Ordering::Relaxed;
        // Mission 71: an empty map has no key (the lookup below would return None after the slot work).
        if crate::wiiflash_profile::m71_on(1) && self.0.is_empty() {
            return None;
        }
        let map = &self.0 as *const _ as *const u8 as usize;
        let name = key as *const WStr as *const u8 as usize;
        // Mission 71: all name bits (static one-character names are one byte apart).
        let h = ((map >> 4) ^ if crate::wiiflash_profile::m71_on(0) { name } else { name >> 2 }).wrapping_mul(0x9E37_79B1) as u32;
        let slot = &WIIFLASH_M67_CACHE[(h >> (32 - WIIFLASH_M67_BITS)) as usize];
        if slot.map.load(Relaxed) == map && slot.name.load(Relaxed) == name {
            let index = slot.index.load(Relaxed);
            if let Some((k, _)) = self.0.get_index(index) {
                let k: &WStr = k.0.as_ref();
                if std::ptr::eq(k, key) {
                    crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_M67_HIT);
                    return Some(index);
                }
            }
        }
        let index = match memo_name {
            Some(memo_name) => self.wiiflash_m68_lookup(memo_name)?,
            None => self.0.get_index_of(&CaseSensitive(key))?,
        };
        let (k, _) = self.0.get_index(index)?;
        let k: &WStr = k.0.as_ref();
        if std::ptr::eq(k, key) {
            slot.map.store(map, Relaxed);
            slot.name.store(name, Relaxed);
            slot.index.store(index, Relaxed);
            crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_M67_FILL);
        } else {
            crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_M67_OTHER);
        }
        Some(index)
    }

    /// WiiFlash Mission 72: `get(digits, case_sensitive)` where `digits` is the decimal text of `key` (M63 int key).
    /// A cache hit needs the entry at the cached index to have exactly the text `digits`: keys are unique by exact
    /// text, a case-sensitive lookup finds exactly that key, and a case-insensitive one finds the key whose lowercase
    /// equals `digits`, which only `digits` itself does (digits and `-` have no case and nothing lowercases to them).
    /// So a hit is that lookup's answer. Absent keys are never cached.
    #[inline]
    pub(crate) fn wiiflash_m72_get_int(&self, key: i32, digits: &WStr, case_sensitive: bool) -> Option<&V> {
        use std::sync::atomic::Ordering::Relaxed;
        if self.0.is_empty() {
            return None;
        }
        let map = &self.0 as *const _ as *const u8 as usize;
        let h = ((map >> 4) as u32 ^ (key as u32).wrapping_mul(0x85EB_CA6B)).wrapping_mul(0x9E37_79B1);
        let slot = &WIIFLASH_M72_CACHE[(h >> (32 - WIIFLASH_M72_BITS)) as usize];
        if slot.map.load(Relaxed) == map && slot.key.load(Relaxed) == key as u32 {
            if let Some((k, v)) = self.0.get_index(slot.index.load(Relaxed)) {
                let k: &WStr = k.0.as_ref();
                if k == digits {
                    crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_M72_HIT);
                    return Some(v);
                }
            }
        }
        let index = if case_sensitive {
            self.0.get_index_of(&CaseSensitive(digits))?
        } else {
            self.0.get_index_of(&CaseInsensitive(digits))?
        };
        let (k, v) = self.0.get_index(index)?;
        let k: &WStr = k.0.as_ref();
        if k == digits {
            slot.map.store(map, Relaxed);
            slot.key.store(key as u32, Relaxed);
            slot.index.store(index, Relaxed);
            crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_M72_FILL);
        }
        Some(v)
    }

    /// WiiFlash Mission 71: no entries.
    #[inline]
    pub(crate) fn wiiflash_m71_is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Gets a value by index, based on insertion order.
    pub fn get_index(&self, index: usize) -> Option<&V> {
        self.0.get_index(index).map(|(_, v)| v)
    }

    pub fn insert(&mut self, key: AvmString<'gc>, value: V, case_sensitive: bool) -> Option<V> {
        match self.entry(key, case_sensitive) {
            Entry::Occupied(entry) => Some(entry.insert(value)),
            Entry::Vacant(entry) => {
                entry.insert(value);
                None
            }
        }
    }

    /// Returns the value tuples in Flash's iteration order (most recently added first).
    pub fn iter(&self) -> impl Iterator<Item = (AvmString<'gc>, &V)> {
        self.0.iter().rev().map(|(k, v)| (k.0, v))
    }

    /// Returns the key-value tuples in Flash's iteration order (most recently added first).
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (AvmString<'gc>, &mut V)> {
        self.m112_bump();
        self.m146_bump(); // Mission 146 (H): any entry may change
        self.0.iter_mut().rev().map(|(k, v)| (k.0, v))
    }

    pub fn remove<T: AsRef<WStr>>(&mut self, key: T, case_sensitive: bool) -> Option<V> {
        self.m112_bump();
        if m112_steering_key(key.as_ref()) {
            self.m146_bump(); // Mission 146 (H)
        }
        // Note that we must use shift_remove to maintain order in case this object is enumerated.
        if case_sensitive {
            self.0.shift_remove(&CaseSensitive(key.as_ref()))
        } else {
            self.0.shift_remove(&CaseInsensitive(key.as_ref()))
        }
    }
}

pub enum Entry<'gc, 'a, V> {
    Occupied(OccupiedEntry<'gc, 'a, V>),
    Vacant(VacantEntry<'gc, 'a, V>),
}

pub struct OccupiedEntry<'gc, 'a, V> {
    map: &'a mut FnvIndexMap<PropertyName<'gc>, V>,
    index: usize,
    version: &'a mut u32,
    /// Mission 146 (H): the map's filter-walk mark.
    seen: bool,
}

impl<'gc, V> OccupiedEntry<'gc, '_, V> {
    pub fn remove_entry(&mut self) -> (AvmString<'gc>, V) {
        *self.version = crate::wiiflash_m112::next_version();
        if self.seen && m112_steering_key(self.map.get_index(self.index).unwrap().0.0.as_wstr()) {
            if self.seen { crate::wiiflash_m146::handler_epoch_bump(); } // Mission 146 (H)
        }
        let (k, v) = self.map.shift_remove_index(self.index).unwrap();
        (k.0, v)
    }

    pub fn get(&self) -> &V {
        self.map.get_index(self.index).unwrap().1
    }

    pub fn get_mut(&mut self) -> &mut V {
        *self.version = crate::wiiflash_m112::next_version();
        if self.seen && m112_steering_key(self.map.get_index(self.index).unwrap().0.0.as_wstr()) {
            if self.seen { crate::wiiflash_m146::handler_epoch_bump(); } // Mission 146 (H)
        }
        self.map.get_index_mut(self.index).unwrap().1
    }

    /// WiiFlash Mission 112: `get_mut` for a plain data write (see `PropertyMap::wiiflash_m112_get_mut_data`).
    pub fn wiiflash_m112_data_mut(&mut self) -> &mut V {
        if m112_steering_key(self.map.get_index(self.index).unwrap().0.0.as_wstr()) {
            *self.version = crate::wiiflash_m112::next_version();
            if self.seen { crate::wiiflash_m146::handler_epoch_bump(); } // Mission 146 (H)
        }
        self.map.get_index_mut(self.index).unwrap().1
    }

    pub fn insert(self, value: V) -> V {
        *self.version = crate::wiiflash_m112::next_version();
        if self.seen && m112_steering_key(self.map.get_index(self.index).unwrap().0.0.as_wstr()) {
            if self.seen { crate::wiiflash_m146::handler_epoch_bump(); } // Mission 146 (H)
        }
        std::mem::replace(self.map.get_index_mut(self.index).unwrap().1, value)
    }
}

pub struct VacantEntry<'gc, 'a, V> {
    map: &'a mut FnvIndexMap<PropertyName<'gc>, V>,
    #[cfg(feature = "wiiflash_handler_filter")]
    flag: &'a mut bool,
    key: AvmString<'gc>,
    version: &'a mut u32,
    /// Mission 146 (H): the map's filter-walk mark.
    seen: bool,
}

impl<V> VacantEntry<'_, '_, V> {
    pub fn insert(self, value: V) {
        *self.version = crate::wiiflash_m112::next_version();
        #[cfg(feature = "wiiflash_handler_filter")]
        if may_be_button_handler(self.key.as_wstr()) {
            *self.flag = true;
            if self.seen { crate::wiiflash_m146::handler_epoch_bump(); } // Mission 146 (H)
        }
        if m112_steering_key(self.key.as_wstr()) {
            if self.seen { crate::wiiflash_m146::handler_epoch_bump(); } // Mission 146 (H)
        }
        self.map.insert(PropertyName(self.key), value);
    }
}

/// Wraps a str-like type, causing the hash map to use a case insensitive hash and equality.
struct CaseInsensitive<T>(T);

impl Hash for CaseInsensitive<&WStr> {
    #[inline(always)]
    fn hash<H: Hasher>(&self, state: &mut H) {
        swf_hash_string_ignore_case(self.0, state);
    }
}

impl<'gc> Equivalent<PropertyName<'gc>> for CaseInsensitive<&WStr> {
    fn equivalent(&self, key: &PropertyName<'gc>) -> bool {
        // WiiFlash Mission 64: same result as `eq_ignore_case` (equal length and equal lowercased units).
        let (a, b): (&WStr, &WStr) = (key.0.as_ref(), self.0);
        a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x == y || wiiflash_lower(x) == wiiflash_lower(y))
    }
}

/// Wraps an str-like type, causing the property map to use a case insensitive hash lookup,
/// but case sensitive equality.
struct CaseSensitive<T>(T);

impl Hash for CaseSensitive<&WStr> {
    #[inline(always)]
    fn hash<H: Hasher>(&self, state: &mut H) {
        swf_hash_string_ignore_case(self.0, state);
    }
}

impl<'gc> Equivalent<PropertyName<'gc>> for CaseSensitive<&WStr> {
    fn equivalent(&self, key: &PropertyName<'gc>) -> bool {
        key.0 == self.0
    }
}

/// The property keys stored in the property map.
/// This uses a case insensitive hash to ensure that properties can be found in
/// SWFv6, which is case insensitive. The equality check is handled by the `Equivalent`
/// impls above, which allow it to be either case-sensitive or insensitive.
/// Note that the property of if key1 == key2 -> hash(key1) == hash(key2) still holds.
#[derive(Debug, Clone, PartialEq, Eq, Collect)]
#[collect(no_drop)]
struct PropertyName<'gc>(AvmString<'gc>);

impl Hash for PropertyName<'_> {
    #[inline(always)]
    fn hash<H: Hasher>(&self, state: &mut H) {
        swf_hash_string_ignore_case(self.0.as_ref(), state);
    }
}

/// WiiFlash Mission 64: `swf_to_lowercase` with its ASCII branch inlined (identical results).
#[inline(always)]
fn wiiflash_lower(c: u16) -> u16 {
    if c < 0x80 {
        c | (u16::from(c.wrapping_sub(0x41) < 26) << 5)
    } else {
        string_utils::swf_to_lowercase(c)
    }
}

#[inline(always)]
fn swf_hash_string_ignore_case<H: Hasher>(s: &WStr, state: &mut H) {
    // WiiFlash Mission 64: hashes the same u16 sequence as `s.iter().map(swf_to_lowercase)`.
    match s.units() {
        crate::string::Units::Bytes(units) => units.iter().for_each(|&c| wiiflash_lower(c as u16).hash(state)),
        crate::string::Units::Wide(units) => units.iter().for_each(|&c| wiiflash_lower(c).hash(state)),
    }
    state.write_u8(0xff);
}

/// WiiFlash Mission 112: keys whose plain data writes still change the layout version (their values steer lookups:
/// the prototype chain and the `__resolve` fallback). Case-insensitive, as SWF6 lookups are.
#[inline]
fn m112_steering_key(key: &WStr) -> bool {
    key.len() >= 9 && (key.eq_ignore_case(WStr::from_units(b"__proto__")) || key.eq_ignore_case(WStr::from_units(b"__resolve")))
}
