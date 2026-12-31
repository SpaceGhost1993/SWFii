//! WiiFlash Mission 127 (C3): moderated growth of large AVM2 Vector/Array backing stores.
//!
//! A Rust `Vec` doubles its capacity when full, so a 15 KiB Vector asks the allocator for ONE contiguous 30 KiB block
//! at its next push. On the Wii (fragmented 24 MiB MEM1 + MEM2 heap) such a request failed in the owner's Run 3 crash
//! (Vector realloc of ~29 KiB, largest free block 26 KiB). From `LARGE` bytes of capacity on, `grow` reserves 25 %
//! more instead (at least what is needed): the request is 1.25x the old block instead of 2x (that crash: ~18 KiB).
//! Below `LARGE` nothing changes. Amortised cost stays O(1) per element (geometric growth); only large stores copy
//! more often. Contents, lengths and semantics are unchanged (capacity only).
//! Switch: m127-vgrow-off.txt (WIIFLASH_M127_VGROW_OFF on the PC).
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static VGROW: AtomicBool = AtomicBool::new(true);
/// Capacity in bytes from which growth is moderated.
pub const LARGE: usize = 8 * 1024;
/// Moderated grows, and KiB not requested compared with doubling (sum over grows).
pub static GROWS: AtomicU32 = AtomicU32::new(0);
pub static SAVED_KIB: AtomicU32 = AtomicU32::new(0);
/// Largest single backing-store request seen by `grow` (bytes, any size; for the memory report).
pub static LARGEST: AtomicU32 = AtomicU32::new(0);

/// Before a push/resize that needs `additional` more elements: reserves capacity under the M127 policy.
#[inline]
pub fn grow<T>(v: &mut Vec<T>, additional: usize) {
    let need = v.len().saturating_add(additional);
    let cap = v.capacity();
    if need <= cap {
        return;
    }
    let target = target::<T>(cap, need);
    v.reserve_exact(target - v.len());
    note::<T>(cap, need, target);
}

/// The capacity the policy asks for when `need` elements do not fit into `cap` (Mission 155.2: shared with try_grow).
#[inline]
pub fn target<T>(cap: usize, need: usize) -> usize {
    let sz = std::mem::size_of::<T>().max(1);
    if VGROW.load(Relaxed) && cap.saturating_mul(sz) >= LARGE { (cap + cap / 4).max(need) } else { cap.saturating_mul(2).max(need).max(4) }
}

/// Counts one granted growth.
#[inline]
pub fn note<T>(cap: usize, need: usize, target: usize) {
    let sz = std::mem::size_of::<T>().max(1);
    LARGEST.fetch_max(target.saturating_mul(sz).min(u32::MAX as usize) as u32, Relaxed);
    let doubled = cap.saturating_mul(2).max(need).max(4);
    if target < doubled {
        GROWS.fetch_add(1, Relaxed);
        SAVED_KIB.fetch_add(((doubled - target).saturating_mul(sz) / 1024) as u32, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m127_grow_policy() {
        let mut v: Vec<[u8; 16]> = Vec::new();
        for _ in 0..10_000 {
            grow(&mut v, 1);
            let before = v.capacity();
            v.push([1; 16]);
            assert_eq!(v.capacity(), before); // never grows again inside push
        }
        assert_eq!(v.len(), 10_000);
        // from 8 KiB (512 x 16 B) on, the capacity grows by about a quarter, never doubles
        let mut w: Vec<[u8; 16]> = Vec::with_capacity(1024);
        w.resize(1024, [0; 16]);
        grow(&mut w, 1);
        assert_eq!(w.capacity(), 1280);
        let mut s: Vec<u8> = Vec::with_capacity(16);
        s.resize(16, 0);
        grow(&mut s, 1);
        assert!(s.capacity() >= 32); // small stores: doubling as before
    }
}
