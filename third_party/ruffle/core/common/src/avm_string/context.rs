use super::avm_string::AvmString;
use super::common::CommonStrings;
use super::interner::{AvmAtom, AvmStringInterner};
use super::repr::AvmStringRepr;

use gc_arena::{Gc, Mutation};
use ruffle_wstr::{WStr, WString};
use std::{borrow::Cow, ops::Range};

/// Context for managing `AvmString`s: allocating them, interning them, etc...
pub struct StringContext<'gc> {
    /// The mutation context to allocate and mutate `Gc` pointers.
    pub gc_context: &'gc Mutation<'gc>,

    /// The global string interner.
    interner: &'gc mut AvmStringInterner<'gc>,
}

impl<'gc> StringContext<'gc> {
    pub fn from_parts(
        gc_context: &'gc Mutation<'gc>,
        interner: &'gc mut AvmStringInterner<'gc>,
    ) -> Self {
        Self {
            gc_context,
            interner,
        }
    }

    #[inline(always)]
    pub fn gc(&self) -> &'gc Mutation<'gc> {
        self.gc_context
    }

    #[inline(always)]
    pub fn common(&self) -> &CommonStrings<'gc> {
        &self.interner.common
    }

    #[must_use]
    pub fn intern_wstr<'a, S>(&mut self, s: S) -> AvmAtom<'gc>
    where
        S: Into<Cow<'a, WStr>>,
    {
        let s = s.into();
        let mc = self.gc();
        self.interner.intern_inner(mc, s, |s| {
            let repr = AvmStringRepr::from_raw(s.into_owned(), true);
            Gc::new(mc, repr)
        })
    }

    #[must_use]
    pub fn intern_static(&mut self, s: &'static WStr) -> AvmAtom<'gc> {
        let mc = self.gc();
        self.interner.intern_inner(mc, s, |s| {
            let repr = AvmStringRepr::from_raw_static(s, true);
            Gc::new(mc, repr)
        })
    }

    #[must_use]
    pub fn intern(&mut self, s: AvmString<'gc>) -> AvmAtom<'gc> {
        if let Some(atom) = s.as_interned() {
            atom
        } else {
            let mc = self.gc();
            self.interner.intern_inner(mc, s, |s| {
                let repr = s.to_fully_owned(mc);
                repr.mark_interned();
                repr
            })
        }
    }

    #[must_use]
    pub fn get_interned(&mut self, s: &WStr) -> Option<AvmAtom<'gc>> {
        self.interner.get(self.gc(), s)
    }

    #[must_use]
    pub fn empty(&self) -> AvmString<'gc> {
        self.common().str_.into()
    }

    #[must_use]
    pub fn make_char(&self, c: u16) -> AvmString<'gc> {
        if let Some(s) = self.common().ascii_chars.get(c as usize) {
            (*s).into()
        } else {
            AvmString::new(self.gc(), WString::from_unit(c))
        }
    }

    /// Like `make_char`, but panics if the passed char is not ASCII.
    #[must_use]
    pub fn ascii_char(&self, c: u8) -> AvmString<'gc> {
        self.common().ascii_chars[c as usize].into()
    }

    /// WiiFlash Mission 106: the decimal string of `n` (same text as `n.to_string()`), from a bounded cache of
    /// recently converted integers when the switch is on.
    #[must_use]
    pub fn wiiflash_int_string(&mut self, n: i32) -> AvmString<'gc> {
        use std::sync::atomic::Ordering::Relaxed;
        if !super::interner::WIIFLASH_M106_INTSTR.load(Relaxed) {
            return AvmString::new_utf8(self.gc(), n.to_string());
        }
        let slot = (n as u32 & 255) as usize;
        if let Some((k, s)) = self.interner.wiiflash_m106_ints[slot] {
            if k == n {
                super::interner::WIIFLASH_M106_INTSTR_HITS.fetch_add(1, Relaxed);
                if super::interner::WIIFLASH_M106_VERIFY.load(Relaxed) {
                    super::interner::WIIFLASH_M106_VERIFY_N.fetch_add(1, Relaxed);
                    if s.as_wstr() != WStr::from_units(n.to_string().as_bytes()) {
                        super::interner::WIIFLASH_M106_VERIFY_BAD.fetch_add(1, Relaxed);
                    }
                }
                return s;
            }
        }
        let s = AvmString::new_utf8(self.gc(), n.to_string());
        self.interner.wiiflash_m106_ints[slot] = Some((n, s));
        super::interner::WIIFLASH_M106_INTSTR_FILLS.fetch_add(1, Relaxed);
        s
    }

    /// WiiFlash Mission 106: `AvmString::concat(left, right)`. A short result (<= WIIFLASH_M106_CONCAT_MAX units) of
    /// the same two operand strings is handed out again from a bounded cache: strings are immutable values (an operand
    /// is identified by its text pointer and length, and the cache keeps both operands alive, so the identity always
    /// means the same text), so the result is the same text and only the allocation is saved.
    #[must_use]
    pub fn wiiflash_concat(&mut self, left: AvmString<'gc>, right: AvmString<'gc>) -> AvmString<'gc> {
        use std::sync::atomic::Ordering::Relaxed;
        if !super::interner::WIIFLASH_M106_INTSTR.load(Relaxed) || left.is_empty() || right.is_empty()
            || left.len() + right.len() > super::interner::WIIFLASH_M106_CONCAT_MAX
        {
            return AvmString::concat(self.gc(), left, right);
        }
        let (pl, pr) = (left.as_wstr() as *const WStr as *const u8 as usize, right.as_wstr() as *const WStr as *const u8 as usize);
        let slot = ((pl >> 3) ^ (pr >> 3).wrapping_mul(0x9E37_79B9) ^ (pr >> 11)) & (super::interner::WIIFLASH_M106_CONCAT_SLOTS - 1);
        if let Some((l, r, res)) = self.interner.wiiflash_m106_concat[slot] {
            if AvmString::ptr_eq(&l, &left) && AvmString::ptr_eq(&r, &right) {
                super::interner::WIIFLASH_M106_CONCAT_HITS.fetch_add(1, Relaxed);
                if super::interner::WIIFLASH_M106_VERIFY.load(Relaxed) {
                    super::interner::WIIFLASH_M106_VERIFY_N.fetch_add(1, Relaxed);
                    let mut want = WString::from(left.as_wstr());
                    want.push_str(right.as_wstr());
                    if res.as_wstr() != &*want {
                        super::interner::WIIFLASH_M106_VERIFY_BAD.fetch_add(1, Relaxed);
                    }
                }
                return res;
            }
        }
        let res = AvmString::concat(self.gc(), left, right);
        self.interner.wiiflash_m106_concat[slot] = Some((left, right, res));
        super::interner::WIIFLASH_M106_CONCAT_FILLS.fetch_add(1, Relaxed);
        res
    }

    #[must_use]
    pub fn substring(&self, s: AvmString<'gc>, range: Range<usize>) -> AvmString<'gc> {
        self.interner
            .substring(self.gc(), s, range.start, range.end)
    }
}

pub trait HasStringContext<'gc> {
    fn strings_ref(&self) -> &StringContext<'gc>;
}

impl<'gc> HasStringContext<'gc> for StringContext<'gc> {
    #[inline(always)]
    fn strings_ref(&self) -> &StringContext<'gc> {
        self
    }
}
