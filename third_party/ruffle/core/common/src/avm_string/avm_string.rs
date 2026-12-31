use super::context::StringContext;
use super::interner::AvmAtom;
use super::repr::AvmStringRepr;

use gc_arena::{Collect, Gc, Mutation};
use ruffle_wstr::{Pattern, WStr, WString, wstr_impl_traits};
use std::borrow::Cow;
use std::ops::Deref;

#[derive(Clone, Copy, Collect)]
#[collect(no_drop)]
pub struct AvmString<'gc>(Gc<'gc, AvmStringRepr<'gc>>);

impl<'gc> AvmString<'gc> {
    /// WiiFlash Mission 130 (B3): the GC pointer (for packed slot values).
    #[inline(always)]
    pub fn m130_raw(self) -> *const () {
        Gc::as_ptr(self.0) as *const ()
    }

    /// WiiFlash Mission 130 (B3): rebuilds the string from `m130_raw`.
    ///
    /// # Safety
    /// `p` must come from `m130_raw` of a string that is still alive (reachable through a traced holder).
    #[inline(always)]
    pub unsafe fn m130_from_raw(p: *const ()) -> Self {
        Self(unsafe { Gc::from_ptr(p as *const AvmStringRepr<'gc>) })
    }

    /// Turns a string to a fully owned (non-dependent) managed string.
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub(super) fn to_fully_owned(self, mc: &Mutation<'gc>) -> Gc<'gc, AvmStringRepr<'gc>> {
        if self.0.is_dependent() {
            let repr = AvmStringRepr::from_raw(WString::from(self.as_wstr()), false);
            Gc::new(mc, repr)
        } else {
            self.0
        }
    }

    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn new_ascii_static(gc_context: &Mutation<'gc>, bytes: &'static [u8]) -> Self {
        let repr = AvmStringRepr::from_raw_static(WStr::from_units(bytes), false);
        Self(Gc::new(gc_context, repr))
    }

    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn new_utf8<'s, S: Into<Cow<'s, str>>>(gc_context: &Mutation<'gc>, string: S) -> Self {
        let buf = match string.into() {
            Cow::Owned(utf8) => WString::from_utf8_owned(utf8),
            Cow::Borrowed(utf8) => WString::from_utf8(utf8),
        };
        let repr = AvmStringRepr::from_raw(buf, false);
        Self(Gc::new(gc_context, repr))
    }

    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn new_utf8_bytes(gc_context: &Mutation<'gc>, bytes: &[u8]) -> Self {
        let buf = WString::from_utf8_bytes(bytes.to_vec());
        Self::new(gc_context, buf)
    }

    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn new<S: Into<WString>>(gc_context: &Mutation<'gc>, string: S) -> Self {
        let repr = AvmStringRepr::from_raw(string.into(), false);
        Self(Gc::new(gc_context, repr))
    }

    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn substring(mc: &Mutation<'gc>, string: AvmString<'gc>, start: usize, end: usize) -> Self {
        let repr = AvmStringRepr::new_dependent(string.0, start, end);
        Self(Gc::new(mc, repr))
    }

    pub fn is_dependent(&self) -> bool {
        self.0.is_dependent()
    }

    /// WiiFlash Mission 68: `compute(self.as_wstr())`, memoised by this string's address. Strings never change
    /// content and never move, and a freed string clears its slot (`AvmStringRepr::drop`), so a slot holding this
    /// address holds `compute` of this string (`compute` must be a pure function of the content).
    #[inline]
    pub fn wiiflash_m68_hash(self, compute: impl FnOnce(&WStr) -> u32) -> u32 {
        use std::sync::atomic::Ordering::Relaxed;
        let addr = Gc::as_ptr(self.0) as usize;
        let slot = super::repr::wiiflash_m68_slot(addr);
        if slot.addr.load(Relaxed) == addr {
            return slot.hash.load(Relaxed);
        }
        let hash = compute(self.as_wstr());
        slot.hash.store(hash, Relaxed);
        slot.addr.store(addr, Relaxed);
        hash
    }

    pub fn as_wstr(&self) -> &'gc WStr {
        Gc::as_ref(self.0).as_wstr()
    }

    pub fn as_interned(&self) -> Option<AvmAtom<'gc>> {
        if self.0.is_interned() {
            Some(AvmAtom(self.0))
        } else {
            None
        }
    }

    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn concat(
        mc: &Mutation<'gc>,
        left: AvmString<'gc>,
        right: AvmString<'gc>,
    ) -> AvmString<'gc> {
        Self::wiiflash_try_concat(mc, left, right).unwrap_or_else(|| {
            let mut out = WString::with_capacity(left.len() + right.len(), left.is_wide() || right.is_wide());
            out.push_str(&left);
            out.push_str(&right);
            Self::new(mc, out)
        })
    }

    /// WiiFlash Mission 156 (J1): `concat`, but the room to grow (as much again as the text) is only taken when it can be
    /// had, else the exact size; None = not even that (nothing done). Texts below 4 KiB are not checked.
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn wiiflash_try_concat(
        mc: &Mutation<'gc>,
        left: AvmString<'gc>,
        right: AvmString<'gc>,
    ) -> Option<AvmString<'gc>> {
        Some(if left.is_empty() {
            right
        } else if right.is_empty() {
            left
        } else if let Some(repr) = AvmStringRepr::try_append_inline(left.0, &right) {
            Self(Gc::new(mc, repr))
        } else {
            // When doing a non-in-place append,
            // Overallocate a bit so that further appends can be in-place.
            // (Note that this means that all first-time appends will happen here and
            // overallocate, even if done only once)
            // This growth logic should be equivalent to AVM's, except I capped the growth at 1MB instead of 4MB.
            let new_size = left.len() + right.len();
            let new_capacity = if new_size < 32 {
                32
            } else if new_size > 1024 * 1024 {
                new_size + 1024 * 1024
            } else {
                new_size * 2
            };
            let wide = left.is_wide() || right.is_wide();
            let room = |n: usize| {
                let bytes = n << wide as usize;
                bytes < 4096 || Vec::<u8>::new().try_reserve_exact(bytes).is_ok()
            };
            let new_capacity = if room(new_capacity) {
                new_capacity
            } else if room(new_size) {
                new_size
            } else {
                return None;
            };

            let mut out = WString::with_capacity(new_capacity, wide);
            out.push_str(&left);
            out.push_str(&right);
            Self::new(mc, out)
        })
    }

    #[inline]
    pub fn ptr_eq(this: &Self, other: &Self) -> bool {
        std::ptr::eq(this.as_wstr(), other.as_wstr())
    }

    /// Like [`WStr::split`], but yields dependent `AvmString`s
    pub fn split_dependent<'a, P>(
        self,
        context: &'a StringContext<'gc>,
        pattern: P,
    ) -> impl Iterator<Item = AvmString<'gc>> + 'a
    where
        P: Pattern<'gc> + 'a,
    {
        self.as_wstr()
            .split_indices(pattern)
            .map(move |range| context.substring(self, range))
    }
}

impl<'gc> From<AvmAtom<'gc>> for AvmString<'gc> {
    #[inline]
    fn from(atom: AvmAtom<'gc>) -> Self {
        Self(atom.0)
    }
}

impl<'gc> From<Gc<'gc, AvmStringRepr<'gc>>> for AvmString<'gc> {
    #[inline]
    fn from(repr: Gc<'gc, AvmStringRepr<'gc>>) -> Self {
        Self(repr)
    }
}

impl Deref for AvmString<'_> {
    type Target = WStr;
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_wstr()
    }
}

// Manual equality implementation with fast paths for owned strings.
impl PartialEq for AvmString<'_> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        if Gc::ptr_eq(self.0, other.0) {
            // Fast accept for identical strings.
            true
        } else if self.0.is_interned() && other.0.is_interned() {
            // Fast reject for distinct interned strings.
            false
        } else {
            // Fallback case.
            self.as_wstr() == other.as_wstr()
        }
    }
}

impl<'gc> PartialEq<AvmString<'gc>> for AvmAtom<'gc> {
    fn eq(&self, other: &AvmString<'gc>) -> bool {
        if let Some(atom) = other.as_interned() {
            *self == atom
        } else {
            self.as_wstr() == other.as_wstr()
        }
    }
}

impl<'gc> PartialEq<AvmAtom<'gc>> for AvmString<'gc> {
    #[inline(always)]
    fn eq(&self, other: &AvmAtom<'gc>) -> bool {
        PartialEq::eq(other, self)
    }
}

impl Eq for AvmString<'_> {}

wstr_impl_traits!(impl['gc] manual_eq for AvmString<'gc>);
