//! SWFii Mission 152 (C3): thread-local values live in a fixed area instead of on the heap.
//!
//! A `thread_local!` value is allocated at its first use and freed when its thread ends. The Wii program's main thread
//! never ends, so a value first used in the middle of a game stayed for ever wherever the heap was at that moment: 16 to 32
//! byte blocks that split the free memory left after the game (Dolphin heap walk after Fancy Pants Adventure World 2).
//! First fit over 32-byte units. No lock: each unit is claimed on its own and given back if the run is not free, so a
//! high-priority thread never waits for a low-priority one.
use crate::cell::UnsafeCell;
use crate::sync::atomic::{AtomicBool, Ordering};

const UNIT: usize = 32;
const UNITS: usize = 384; // 12 KiB

#[repr(C, align(32))]
struct Area(UnsafeCell<[u8; UNIT * UNITS]>);
// SAFETY: a byte range is only handed out after all its units were claimed atomically.
unsafe impl Sync for Area {}

static AREA: Area = Area(UnsafeCell::new([0; UNIT * UNITS]));
static USED: [AtomicBool; UNITS] = [const { AtomicBool::new(false) }; UNITS];

fn units(size: usize) -> usize {
    size.div_ceil(UNIT).max(1)
}

/// None = does not fit (the caller uses the heap as before).
pub fn alloc(size: usize, align: usize) -> Option<*mut u8> {
    let n = units(size);
    if align > UNIT || n > UNITS {
        return None;
    }
    let mut at = 0;
    'next: while at + n <= UNITS {
        for k in 0..n {
            if USED[at + k].swap(true, Ordering::Acquire) {
                for u in &USED[at..at + k] {
                    u.store(false, Ordering::Release);
                }
                at += k + 1;
                continue 'next;
            }
        }
        // SAFETY: at + n <= UNITS
        return Some(unsafe { (AREA.0.get() as *mut u8).add(at * UNIT) });
    }
    None
}

/// Gives back a block of `alloc`; false = not from the area (a heap block).
pub fn free(ptr: *mut u8, size: usize) -> bool {
    let off = ptr.addr().wrapping_sub(AREA.0.get().addr());
    if off >= UNIT * UNITS {
        return false;
    }
    for u in &USED[off / UNIT..off / UNIT + units(size)] {
        u.store(false, Ordering::Release);
    }
    true
}
