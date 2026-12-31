//! WiiFlash Mission 156 (F1/E1): AS3 object slots with the type bytes apart from the values: 9 bytes per slot instead of
//! 16 (a `Value` is one type byte, 7 unused bytes and 8 bytes of payload).
//!
//! One block, 8-byte aligned: `[padding][type of slot n-1 .. type of slot 0][n: u32][payload 0] .. [payload n-1]`.
//! `at` (the only field: 4 bytes on the Wii) points at payload 0, so n is at `at - 4`, slot i's type byte at `at - 5 - i`
//! and its payload at `at + 8 * i`: constant offsets for a known i. No slots: `at` points into a static block with n = 0. Nothing is encoded or decoded (the packed 8-byte values of Mission 130 needed ~28 instructions
//! per read): every Number bit pattern, int, string, object, null and undefined is kept as it is.
//!
//! The Wii (32-bit): `Value` is `repr(C, u8)`, so byte 0 is the type and bytes 8..16 are the whole payload (an `Object`
//! is kind + pointer = 8 bytes); a slot is those 9 bytes copied. 64-bit (PC harness): an `Object` needs 16 bytes, so its
//! kind goes into the type byte and the pointer into the payload. Same block, same offsets, same barrier and tracing.
use crate::avm2::Value;
use gc_arena::Collect;
use std::alloc::Layout;
use std::marker::PhantomData;
use std::ptr::NonNull;

/// Offset of the type byte of slot 0 (slot i: `TAG0 - i`) and of the count, from `at`.
pub const TAG0: i32 = -5;
pub const COUNT: i32 = -4;
#[repr(C, align(8))]
struct NoSlots([u32; 2], u64);
static NO_SLOTS: NoSlots = NoSlots([0; 2], 0);

#[repr(transparent)]
pub struct Slots<'gc> {
    at: NonNull<u8>,
    _gc: PhantomData<std::cell::Cell<Value<'gc>>>,
}

/// A payload as it lies in memory (a payload shorter than 8 bytes has unused bytes, copied but never read).
type Raw = std::mem::MaybeUninit<u64>;

#[cfg(target_pointer_width = "32")]
#[inline(always)]
fn split(v: Value<'_>) -> (u8, Raw) {
    const { assert!(std::mem::size_of::<Value<'static>>() == 16 && std::mem::align_of::<Value<'static>>() == 8) };
    let p = &v as *const Value<'_> as *const u8;
    // SAFETY: Value is repr(C, u8) here: type byte at 0, payload at 8..16
    unsafe { (*p, std::ptr::read(p.add(8) as *const Raw)) }
}
/// SAFETY: (t, p) came from `split` of a value that is still alive.
#[cfg(target_pointer_width = "32")]
#[inline(always)]
unsafe fn join<'gc>(t: u8, p: Raw) -> Value<'gc> {
    let mut b = std::mem::MaybeUninit::<Value<'gc>>::uninit();
    unsafe {
        let q = b.as_mut_ptr() as *mut u8;
        *q = t;
        std::ptr::write(q.add(8) as *mut Raw, p);
        b.assume_init()
    }
}

#[cfg(not(target_pointer_width = "32"))]
#[inline(always)]
fn split(v: Value<'_>) -> (u8, Raw) {
    let (t, p) = match v {
        Value::Undefined => (0, 0),
        Value::Null => (1, 0),
        Value::Bool(b) => (2, b as u64),
        Value::Number(n) => (3, n.to_bits()),
        Value::Integer(i) => (4, i as u32 as u64),
        Value::String(s) => (5, s.m130_raw() as usize as u64),
        Value::Object(o) => {
            let (kind, p) = o.m130_pack();
            debug_assert!(kind < 250);
            (6 + kind as u8, p as usize as u64)
        }
    };
    (t, Raw::new(p))
}
/// SAFETY: (t, p) came from `split` of a value that is still alive.
#[cfg(not(target_pointer_width = "32"))]
#[inline(always)]
unsafe fn join<'gc>(t: u8, p: Raw) -> Value<'gc> {
    let p = unsafe { p.assume_init() };
    match t {
        0 => Value::Undefined,
        1 => Value::Null,
        2 => Value::Bool(p != 0),
        3 => Value::Number(f64::from_bits(p)),
        4 => Value::Integer(p as u32 as i32),
        5 => Value::String(unsafe { crate::string::AvmString::m130_from_raw(p as usize as *const ()) }),
        k => Value::Object(unsafe { crate::avm2::object::Object::m130_unpack((k - 6) as u16, p as usize as *const ()) }),
    }
}

impl<'gc> Slots<'gc> {
    #[inline]
    fn head(n: usize) -> usize {
        (n + 4 + 7) & !7
    }
    #[inline]
    fn layout(n: usize) -> Layout {
        Layout::from_size_align(Self::head(n) + n * 8, 8).expect("slot count")
    }
    pub fn from_values(it: impl ExactSizeIterator<Item = Value<'gc>>) -> Self {
        let n = it.len();
        if n == 0 {
            // SAFETY: inside NO_SLOTS (its count, 0, is the word before); never written: every index is out of range
            return Slots { at: unsafe { NonNull::from(&NO_SLOTS).cast::<u8>().add(8) }, _gc: PhantomData };
        }
        let l = Self::layout(n);
        // SAFETY: l is not empty; every slot is written below before anything can read it (`it` may not end early: checked)
        let base = unsafe { std::alloc::alloc(l) };
        let Some(base) = NonNull::new(base) else { std::alloc::handle_alloc_error(l) };
        let s = Slots { at: unsafe { base.add(Self::head(n)) }, _gc: PhantomData };
        // SAFETY: head(n) >= 4 bytes lie before `at`
        unsafe { std::ptr::write(s.at.as_ptr().offset(COUNT as isize) as *mut u32, u32::try_from(n).expect("slot count")) };
        let mut k = 0;
        for v in it.take(n) {
            // SAFETY: k < n
            unsafe { s.put(k, v) };
            k += 1;
        }
        while k < n {
            unsafe { s.put(k, Value::Undefined) };
            k += 1;
        }
        s
    }
    #[inline(always)]
    unsafe fn put(&self, i: usize, v: Value<'gc>) {
        let (t, p) = split(v);
        unsafe {
            *self.at.as_ptr().sub(5 + i) = t;
            std::ptr::write(self.at.as_ptr().add(8 * i) as *mut Raw, p);
        }
    }
    #[inline(always)]
    pub fn len(&self) -> usize {
        // SAFETY: the count stands before payload 0 in every block and in NO_SLOTS
        unsafe { *(self.at.as_ptr().offset(COUNT as isize) as *const u32) as usize }
    }
    #[inline(always)]
    pub fn get(&self, i: usize) -> Option<Value<'gc>> {
        if i < self.len() {
            // SAFETY: slot i was written by `put`; its pointers are alive (traced with the owner)
            Some(unsafe { join(*self.at.as_ptr().sub(5 + i), std::ptr::read(self.at.as_ptr().add(8 * i) as *const Raw)) })
        } else {
            None
        }
    }
    /// Panics when `i` is out of range (as the indexing before).
    ///
    /// # Safety
    /// The owner's write barrier must have run (`Gc::write` on the object that holds this) since the last collection step.
    #[inline(always)]
    pub unsafe fn set(&self, i: usize, v: Value<'gc>) {
        assert!(i < self.len(), "Slot index out of bounds");
        unsafe { self.put(i, v) }
    }
    pub fn iter(&self) -> impl Iterator<Item = Value<'gc>> + '_ {
        (0..self.len()).map(|i| self.get(i).unwrap())
    }
    /// Address of payload 0 and the number of slots, as they stand in this struct (the JIT's inline read).
    pub fn raw(&self) -> (usize, usize) {
        (self.at.as_ptr() as usize, self.len())
    }
    /// Bytes of the block (census).
    pub fn bytes(n: usize) -> usize {
        Self::head(n) + n * 8
    }
}
impl Drop for Slots<'_> {
    fn drop(&mut self) {
        let n = self.len();
        if n > 0 {
            // SAFETY: made by from_values with the same layout
            unsafe { std::alloc::dealloc(self.at.as_ptr().sub(Self::head(n)), Self::layout(n)) }
        }
    }
}
impl Clone for Slots<'_> {
    fn clone(&self) -> Self {
        Self::from_values((0..self.len()).map(|i| self.get(i).unwrap()))
    }
}
// SAFETY: every slot is traced; values only enter through from_values (a new object) and set (after the owner's barrier).
unsafe impl<'gc> Collect<'gc> for Slots<'gc> {
    #[inline]
    fn trace<C: gc_arena::collect::Trace<'gc>>(&self, cc: &mut C) {
        for v in self.iter() {
            cc.trace(&v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m15_m156_slots_keep_every_scalar_bit() {
        let nums = [0.0, -0.0, 1.5, f64::INFINITY, f64::NEG_INFINITY, f64::NAN, f64::from_bits(0xFFFE_0001_8000_1234),
            f64::from_bits(0x7FF0_0000_0000_0001), f64::from_bits(1), f64::MIN, f64::MAX];
        for n in 0..70usize {
            let mk = |i: usize| match i % 5 {
                0 => Value::Number(nums[i % nums.len()]),
                1 => Value::Integer([0, -1, i32::MIN, i32::MAX, 77][i % 5]),
                2 => Value::Bool(i % 2 == 0),
                3 => Value::Null,
                _ => Value::Undefined,
            };
            let same = |a: Value<'_>, b: Value<'_>| match (a, b) {
                (Value::Number(x), Value::Number(y)) => x.to_bits() == y.to_bits(),
                (Value::Integer(x), Value::Integer(y)) => x == y,
                (Value::Bool(x), Value::Bool(y)) => x == y,
                (Value::Null, Value::Null) | (Value::Undefined, Value::Undefined) => true,
                _ => false,
            };
            let s = Slots::from_values((0..n).map(mk));
            assert_eq!((s.len(), s.raw().0 % 8), (n, 0));
            for i in 0..n {
                assert!(same(s.get(i).unwrap(), mk(i)), "{n} {i}");
            }
            assert!(s.get(n).is_none());
            for i in 0..n {
                unsafe { s.set(i, mk(i + 3)) }; // scalars only: no barrier needed
                assert!(same(s.get(i).unwrap(), mk(i + 3)));
                if i + 1 < n {
                    assert!(same(s.get(i + 1).unwrap(), mk(i + 1)), "the neighbour changed");
                }
            }
            let c = s.clone();
            drop(s);
            for i in 0..n {
                assert!(same(c.get(i).unwrap(), mk(i + 3)));
            }
        }
    }
}
