//! Mission 139 (C2/C3): where the M124 small-object pool's 16 KiB pages come from.
//!
//! Before M139 every pool page was one newlib malloc of 16 KiB. The PC Wii memory model (tools/frag_m139.sh) shows those
//! pages scattered through the whole newlib heap: after a game is unloaded, single in-use 16 KiB chunks sit between
//! free blocks of several MiB and at the top of the MEM2 heap (so it cannot shrink), and the largest free block of a
//! long in-process session falls from 53 MB to about 25 MB. Owner export 23 (beta 1.37, SM63): 975 pool pages taken and
//! 489 given back during one session, each one carving a 16 KiB hole somewhere in the heap.
//!
//! With `CHUNK_PAGES` > 0 the pages are carved from chunks of `CHUNK_PAGES` pages (one newlib malloc per chunk). A new
//! page is always taken from the LOWEST-address chunk that has a free page, so live pages gather in the oldest chunks
//! and chunks at higher addresses empty out; a chunk goes back to newlib as soon as its last page is freed. Fewer,
//! larger pool blocks in newlib = fewer splits of the free space. If newlib refuses a chunk, a single page is taken as
//! before (a "loose" page, freed as before).
//!
//! Safety: the chunk table is a fixed static (no allocation), changed only inside a critical section (Wii: interrupts
//! off, as the M124 pool and the M57 region; PC: a spin lock). newlib is called outside it. Pages are 8-byte aligned
//! like the old 16 KiB mallocs (chunks are 32-byte aligned).
//! Switch: WIIFLASH_M139_POOLCHUNK=<pages> (PC harness only; the Wii build keeps 0 = the M124 page source).
use std::alloc::Layout;
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*};

use crate::m124pool::PAGE;

/// Pages per chunk (0 = off: one newlib malloc per page, as in M124). At most 32.
pub static CHUNK_PAGES: AtomicUsize = AtomicUsize::new(0);
const MAX_CHUNKS: usize = 256;

/// chunks taken, chunks returned, chunk refusals (loose page instead), loose pages, live chunks, peak chunks,
/// pages served from chunks
pub static C: [AtomicU32; 7] = [const { AtomicU32::new(0) }; 7];

#[derive(Clone, Copy)]
struct Chunk {
    base: usize,
    pages: u8,
    used: u32,
}
const NO_CHUNK: Chunk = Chunk { base: 0, pages: 0, used: 0 };

struct Table {
    /// sorted by base address, `n` entries
    c: [Chunk; MAX_CHUNKS],
    n: usize,
}
struct Shared(UnsafeCell<Table>);
// SAFETY: only used inside `with` (critical section)
unsafe impl Sync for Shared {}
static T: Shared = Shared(UnsafeCell::new(Table { c: [NO_CHUNK; MAX_CHUNKS], n: 0 }));

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wiiflash_m57_irq_off() -> u32;
    fn wiiflash_m57_irq_restore(l: u32);
}
#[cfg(not(target_os = "rvl-ios"))]
static LOCK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn with<R>(f: impl FnOnce(&mut Table) -> R) -> R {
    #[cfg(target_os = "rvl-ios")]
    let lv = unsafe { wiiflash_m57_irq_off() };
    #[cfg(not(target_os = "rvl-ios"))]
    while LOCK.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
        std::hint::spin_loop();
    }
    // SAFETY: exclusive inside the critical section
    let r = f(unsafe { &mut *T.0.get() });
    #[cfg(target_os = "rvl-ios")]
    unsafe { wiiflash_m57_irq_restore(lv) };
    #[cfg(not(target_os = "rvl-ios"))]
    LOCK.store(false, Release);
    r
}

fn chunk_layout(pages: usize) -> Layout {
    // SAFETY: pages <= 32, PAGE = 16 KiB: at most 512 KiB, align 32
    unsafe { Layout::from_size_align_unchecked(pages * PAGE, 32) }
}

fn take_free(t: &mut Table) -> Option<usize> {
    for c in t.c[..t.n].iter_mut() {
        let full = if c.pages >= 32 { u32::MAX } else { (1u32 << c.pages) - 1 };
        if c.used != full {
            let i = (!c.used).trailing_zeros();
            c.used |= 1 << i;
            return Some(c.base + i as usize * PAGE);
        }
    }
    None
}

/// A pool page (`page_alloc` for crate::m124pool), or null. `sys_alloc` = newlib.
pub unsafe fn page(sys_alloc: unsafe fn(Layout) -> *mut u8) -> *mut u8 {
    let pages = CHUNK_PAGES.load(Relaxed).min(32);
    if let Some(p) = with(take_free) {
        C[6].fetch_add(1, Relaxed);
        return p as *mut u8;
    }
    // a new chunk (newlib outside the critical section)
    let full = with(|t| t.n >= MAX_CHUNKS);
    if !full && pages > 0 {
        let base = unsafe { sys_alloc(chunk_layout(pages)) };
        if !base.is_null() {
            let placed = with(|t| {
                if t.n >= MAX_CHUNKS {
                    return false;
                }
                let pos = t.c[..t.n].partition_point(|c| c.base < base as usize);
                t.c.copy_within(pos..t.n, pos + 1);
                t.c[pos] = Chunk { base: base as usize, pages: pages as u8, used: 1 };
                t.n += 1;
                C[4].store(t.n as u32, Relaxed);
                C[5].fetch_max(t.n as u32, Relaxed);
                true
            });
            if placed {
                C[0].fetch_add(1, Relaxed);
                C[6].fetch_add(1, Relaxed);
                return base;
            }
            // table filled meanwhile: give the chunk back, a loose page below
            unsafe { crate::dmaregion::m139_sys_free(base, chunk_layout(pages)) };
        } else {
            C[2].fetch_add(1, Relaxed);
        }
    }
    C[3].fetch_add(1, Relaxed);
    // SAFETY: as the M124 page source
    unsafe { sys_alloc(Layout::from_size_align_unchecked(PAGE, 8)) }
}

/// Frees a pool page (`page_free` for crate::m124pool). `sys_free` = newlib.
pub unsafe fn page_free(p: *mut u8, sys_free: unsafe fn(*mut u8, Layout)) {
    let a = p as usize;
    let empty = with(|t| {
        let i = t.c[..t.n].partition_point(|c| c.base <= a);
        if i == 0 {
            return None;
        }
        let c = &mut t.c[i - 1];
        if a >= c.base + c.pages as usize * PAGE {
            return None;
        }
        c.used &= !(1u32 << ((a - c.base) / PAGE));
        if c.used != 0 {
            return Some(None);
        }
        let gone = *c;
        t.c.copy_within(i..t.n, i - 1);
        t.n -= 1;
        C[4].store(t.n as u32, Relaxed);
        Some(Some(gone))
    });
    match empty {
        None => unsafe { sys_free(p, Layout::from_size_align_unchecked(PAGE, 8)) }, // a loose page
        Some(None) => {}
        Some(Some(c)) => {
            C[1].fetch_add(1, Relaxed);
            unsafe { sys_free(c.base as *mut u8, chunk_layout(c.pages as usize)) };
        }
    }
}

pub fn line() -> String {
    format!(
        "pool chunks {} pages (taken {}, returned {}, refused {}, loose pages {}, live {}, peak {}, pages from chunks {})",
        CHUNK_PAGES.load(Relaxed),
        C[0].load(Relaxed),
        C[1].load(Relaxed),
        C[2].load(Relaxed),
        C[3].load(Relaxed),
        C[4].load(Relaxed),
        C[5].load(Relaxed),
        C[6].load(Relaxed)
    )
}
