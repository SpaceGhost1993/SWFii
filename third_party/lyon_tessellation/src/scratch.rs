//! WiiFlash Mission 153 (B4/C2): the working storage of a tessellation: 4 KiB slots, reused from shape to shape.
//!
//! The event queue, the kept vertices and the remap entries of one long outline (FPAW2: 34,123 commands) are some hundred
//! blocks that live for one shape only. As ordinary allocations they were taken from the general heap between long-lived
//! blocks and given back for every shape: on the Wii that heap ended as 8,556 free pieces with no piece of 4 KiB.
//! Here every such block is one slot of SLOT bytes, cut from pages of PAGE bytes. Pages are asked for with 32-byte
//! alignment, which SWFii's allocator serves from its graphics region, not from the general heap. A page none of whose slots
//! is in use stays for the next shape while at most KEEP_PAGES are kept, else it is given back at once; `release` gives the
//! kept ones back. A refused page falls back to one ordinary allocation of a slot; when that is refused too, `take` returns
//! None: the caller leaves the path out and the shape is tried again later.
//!
//! The page table is a fixed static under a spin lock (one thread tessellates; the lock is for the tests' threads).
use alloc::alloc::{alloc, dealloc};
use core::alloc::Layout;
use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};

pub const SLOT: usize = 4096;
pub const PAGE: usize = 64 << 10;
const SLOTS: usize = PAGE / SLOT;
/// Most pages at once (6 MiB); beyond it slots are ordinary allocations.
const PAGES: usize = 96;
pub const KEEP_PAGES: usize = 2;
/// m153-scratch-off.txt = every slot is an ordinary allocation.
pub static ON: AtomicBool = AtomicBool::new(true);
/// slots taken / of these: from a page already there / pages taken / pages given back / page refused / slot refused /
/// pages now / most pages
pub static N: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];
/// Tests: the k-th take from now is refused (0 = off).
#[doc(hidden)]
pub static TEST_REFUSE: AtomicU32 = AtomicU32::new(0);

struct Table {
    /// page addresses in ascending order, and their used slots
    p: [(usize, u16); PAGES],
    n: usize,
}
struct Shared(UnsafeCell<Table>);
// SAFETY: only touched under LOCK.
unsafe impl Sync for Shared {}
static T: Shared = Shared(UnsafeCell::new(Table { p: [(0, 0); PAGES], n: 0 }));
static LOCK: AtomicBool = AtomicBool::new(false);
fn with<R>(f: impl FnOnce(&mut Table) -> R) -> R {
    while LOCK.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: exclusive under LOCK
    let r = f(unsafe { &mut *T.0.get() });
    LOCK.store(false, Release);
    r
}
const PAGE_LAYOUT: Layout = unsafe { Layout::from_size_align_unchecked(PAGE, 32) };
const SLOT_LAYOUT: Layout = unsafe { Layout::from_size_align_unchecked(SLOT, 8) };

fn take_slot(t: &mut Table) -> Option<usize> {
    let e = t.p[..t.n].iter_mut().find(|e| e.1 != u16::MAX)?;
    let i = (!e.1).trailing_zeros() as usize;
    e.1 |= 1 << i;
    Some(e.0 + i * SLOT)
}

/// A slot (SLOT bytes, aligned to 8 at least), or None when memory is refused.
pub fn take() -> Option<NonNull<u8>> {
    if TEST_REFUSE.load(Relaxed) != 0 && TEST_REFUSE.fetch_sub(1, Relaxed) == 1 {
        N[5].fetch_add(1, Relaxed);
        return None;
    }
    N[0].fetch_add(1, Relaxed);
    if ON.load(Relaxed) {
        let (got, room) = with(|t| (take_slot(t), t.n < PAGES));
        if let Some(a) = got {
            N[1].fetch_add(1, Relaxed);
            return NonNull::new(a as *mut u8);
        }
        if room {
            // SAFETY: PAGE_LAYOUT is not empty; the allocator is called outside the lock
            let page = unsafe { alloc(PAGE_LAYOUT) } as usize;
            if page == 0 {
                N[4].fetch_add(1, Relaxed);
            } else {
                let got = with(|t| {
                    if t.n == PAGES {
                        return None;
                    }
                    let i = t.p[..t.n].partition_point(|e| e.0 < page);
                    t.p.copy_within(i..t.n, i + 1);
                    t.p[i] = (page, 1);
                    t.n += 1;
                    N[2].fetch_add(1, Relaxed);
                    N[6].store(t.n as u32, Relaxed);
                    N[7].fetch_max(t.n as u32, Relaxed);
                    Some(page)
                });
                match got {
                    Some(a) => return NonNull::new(a as *mut u8),
                    // SAFETY: just allocated, never published
                    None => unsafe { dealloc(page as *mut u8, PAGE_LAYOUT) },
                }
            }
        }
    }
    // SAFETY: SLOT_LAYOUT is not empty
    let p = NonNull::new(unsafe { alloc(SLOT_LAYOUT) });
    if p.is_none() {
        N[5].fetch_add(1, Relaxed);
    }
    p
}

/// Gives a slot back.
/// # Safety
/// `p` came from `take` and is given back once.
pub unsafe fn give(p: NonNull<u8>) {
    let a = p.as_ptr() as usize;
    let r = with(|t| {
        let i = t.p[..t.n].partition_point(|e| e.0 <= a);
        if i == 0 || a >= t.p[i - 1].0 + PAGE {
            return None; // an ordinary allocation
        }
        let e = &mut t.p[i - 1];
        let bit = 1u16 << ((a - e.0) / SLOT);
        debug_assert!(e.1 & bit != 0);
        e.1 &= !bit;
        if e.1 != 0 || (ON.load(Relaxed) && t.p[..t.n].iter().filter(|e| e.1 == 0).count() <= KEEP_PAGES) {
            return Some(0);
        }
        Some(remove(t, i - 1))
    });
    match r {
        // SAFETY: allocated with SLOT_LAYOUT by `take`
        None => unsafe { dealloc(p.as_ptr(), SLOT_LAYOUT) },
        Some(0) => {}
        // SAFETY: an unused page, out of the table
        Some(page) => unsafe { dealloc(page as *mut u8, PAGE_LAYOUT) },
    }
}
fn remove(t: &mut Table, i: usize) -> usize {
    let page = t.p[i].0;
    t.p.copy_within(i + 1..t.n, i);
    t.n -= 1;
    N[3].fetch_add(1, Relaxed);
    N[6].store(t.n as u32, Relaxed);
    page
}

/// Gives every unused page back; returns the bytes.
pub fn release() -> usize {
    let mut n = 0;
    while let Some(page) = with(|t| t.p[..t.n].iter().position(|e| e.1 == 0).map(|i| remove(t, i))) {
        // SAFETY: an unused page, out of the table
        unsafe { dealloc(page as *mut u8, PAGE_LAYOUT) };
        n += PAGE;
    }
    n
}

/// A growable list of plain values in slots: the same elements at the same indices as a `Vec`, no block above SLOT bytes
/// (the slot list itself: one pointer per slot) and no copy on growth.
pub struct Slots<T> {
    s: alloc::vec::Vec<NonNull<T>>,
    len: usize,
}
// SAFETY: owns its slots like a Vec<T>.
unsafe impl<T: Send> Send for Slots<T> {}
unsafe impl<T: Sync> Sync for Slots<T> {}

impl<T> Slots<T> {
    /// log2 of the elements per slot
    pub const SHIFT: u32 = {
        // plain values only: nothing is dropped
        assert!(!core::mem::needs_drop::<T>());
        assert!(core::mem::size_of::<T>() > 0 && core::mem::size_of::<T>() <= SLOT && core::mem::align_of::<T>() <= 8);
        (SLOT / core::mem::size_of::<T>()).ilog2()
    };
    pub const PER: usize = 1 << Self::SHIFT;
    pub const fn new() -> Self {
        Slots { s: alloc::vec::Vec::new(), len: 0 }
    }
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.len
    }
    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    #[inline(always)]
    pub fn capacity(&self) -> usize {
        self.s.len() << Self::SHIFT
    }
    /// Room for `extra` more elements, or false (nothing is lost).
    pub fn try_reserve(&mut self, extra: usize) -> bool {
        let Some(want) = self.len.checked_add(extra) else { return false };
        while self.capacity() < want {
            if self.s.len() == self.s.capacity() && self.s.try_reserve(1).is_err() {
                return false;
            }
            let Some(p) = take() else { return false };
            self.s.push(p.cast());
        }
        true
    }
    /// Appends `v`; false when memory is refused.
    #[inline]
    pub fn try_push(&mut self, v: T) -> bool {
        if self.len == self.capacity() && !self.try_reserve(1) {
            return false;
        }
        // SAFETY: slot len >> SHIFT exists and has PER elements
        unsafe { self.s[self.len >> Self::SHIFT].as_ptr().add(self.len & (Self::PER - 1)).write(v) };
        self.len += 1;
        true
    }
    /// Empties the list and gives every slot back.
    pub fn clear_free(&mut self) {
        self.len = 0;
        for p in self.s.drain(..) {
            // SAFETY: taken by try_reserve, given back once
            unsafe { give(p.cast()) };
        }
        self.s = alloc::vec::Vec::new();
    }
    /// Empties the list and keeps its slots.
    pub fn clear(&mut self) {
        self.len = 0;
    }
    /// Empties the list and keeps at most its first slot.
    pub fn trim(&mut self) {
        self.len = 0;
        while self.s.len() > 1 {
            if let Some(p) = self.s.pop() {
                // SAFETY: taken by try_reserve, given back once
                unsafe { give(p.cast()) };
            }
        }
    }
    /// One more element fits without asking for memory.
    #[inline(always)]
    pub fn has_room(&self) -> bool {
        self.len < self.capacity()
    }
    /// Room for `extra` more or the allocation-failure handler (only where the sweep has reserved before).
    pub fn reserve(&mut self, extra: usize) {
        if !self.try_reserve(extra) {
            alloc::alloc::handle_alloc_error(SLOT_LAYOUT);
        }
    }
    /// `try_push`, or the allocation-failure handler.
    #[inline]
    pub fn push(&mut self, v: T) {
        if !self.has_room() {
            self.reserve(1);
        }
        self.try_push(v);
    }
    pub fn held_bytes(&self) -> usize {
        self.s.len() * SLOT + self.s.capacity() * core::mem::size_of::<NonNull<T>>()
    }
}
impl<T> Drop for Slots<T> {
    fn drop(&mut self) {
        self.clear_free();
    }
}
impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> core::ops::Index<usize> for Slots<T> {
    type Output = T;
    #[inline(always)]
    fn index(&self, i: usize) -> &T {
        assert!(i < self.len);
        // SAFETY: element i was written (i < len)
        unsafe { &*self.s.get_unchecked(i >> Self::SHIFT).as_ptr().add(i & (Self::PER - 1)) }
    }
}
impl<T> core::ops::IndexMut<usize> for Slots<T> {
    #[inline(always)]
    fn index_mut(&mut self, i: usize) -> &mut T {
        assert!(i < self.len);
        // SAFETY: as index; &mut self
        unsafe { &mut *self.s.get_unchecked(i >> Self::SHIFT).as_ptr().add(i & (Self::PER - 1)) }
    }
}

/// A list whose first HEAD elements are a small `Vec` and the rest slots: the per-span lists of the sweep are usually a
/// few elements and sometimes many thousands (one contiguous block of several hundred KiB before Mission 153).
pub(crate) struct List<T> {
    head: alloc::vec::Vec<T>,
    rest: Slots<T>,
}
const HEAD: usize = 64;
impl<T: Copy> List<T> {
    pub const fn new() -> Self {
        List { head: alloc::vec::Vec::new(), rest: Slots::new() }
    }
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.head.len() + self.rest.len
    }
    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.head.is_empty()
    }
    /// false when memory is refused (nothing is added).
    #[inline]
    pub fn try_push(&mut self, v: T) -> bool {
        if self.head.len() == HEAD {
            return self.rest.try_push(v);
        }
        if self.head.len() == self.head.capacity() {
            let to = (self.head.capacity() * 2).clamp(16, HEAD);
            if self.head.try_reserve_exact(to - self.head.len()).is_err() {
                return false;
            }
        }
        self.head.push(v);
        true
    }
    #[inline]
    pub fn pop(&mut self) -> Option<T> {
        if self.rest.len != 0 {
            let v = self.rest[self.rest.len - 1];
            self.rest.len -= 1;
            return Some(v);
        }
        self.head.pop()
    }
    #[inline]
    pub fn last(&self) -> Option<&T> {
        if self.rest.len != 0 { Some(&self.rest[self.rest.len - 1]) } else { self.head.last() }
    }
    /// Empties the list; the slots go back, the head stays.
    #[inline]
    pub fn clear(&mut self) {
        self.head.clear();
        if self.rest.capacity() != 0 {
            self.rest.clear_free();
        }
    }
}
impl<T: Copy> core::ops::Index<usize> for List<T> {
    type Output = T;
    #[inline(always)]
    fn index(&self, i: usize) -> &T {
        if i < HEAD { &self.head[i] } else { &self.rest[i - HEAD] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_is_a_stack() {
        let mut a: List<u32> = List::new();
        let mut b = alloc::vec::Vec::new();
        for i in 0..5000u32 {
            assert!(a.try_push(i));
            b.push(i);
            if i % 3 == 0 {
                assert_eq!(a.pop(), b.pop());
            }
            assert_eq!((a.len(), a.last()), (b.len(), b.last()));
        }
        assert!((0..b.len()).all(|i| a[i] == b[i]));
        while let Some(v) = b.pop() {
            assert_eq!(a.pop(), Some(v));
        }
        assert!(a.is_empty() && a.pop().is_none());
    }
    #[test]
    fn slots_hold_what_a_vec_holds() {
        let mut a: Slots<[u32; 7]> = Slots::new();
        let mut b = alloc::vec::Vec::new();
        assert_eq!(Slots::<[u32; 7]>::PER, 128);
        for r in 0..3u32 {
            for i in 0..1000u32 {
                assert!(a.try_push([i ^ r; 7]));
                b.push([i ^ r; 7]);
            }
            a[130][3] = 9;
            b[130][3] = 9;
            assert!((0..1000).all(|i| a[i] == b[i]));
            if r == 1 { a.clear_free() } else { a.clear() }
            b.clear();
        }
    }
}
