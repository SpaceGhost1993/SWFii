//! WiiFlash Mission 110 (O2: the non-script half of the tick; O3: GC-timing-dependent output). Switches (all default
//! on; m110-off.txt / the per-change m110-<name>-off.txt files, PC WIIFLASH_M110_<NAME>_OFF) and counters.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use crate::display_object::{DisplayObject, TDisplayObject};
use crate::display_object::TDisplayObjectContainer;

/// Switch names (the file is m110-<lower-case name>-off.txt) and their flags, in the same order.
pub static NAMES: &[&str] = &["GC", "HIT", "PENDING"];
pub static SWITCHES: [AtomicBool; 3] = [const { AtomicBool::new(true) }; 3];
/// O3: release the cacheAsBitmap/filter cache textures of AVM1 objects when they leave the display list, instead of when
/// the garbage collector frees them (m110-gc-off.txt).
pub const GC: usize = 0;
/// O2: hitTest bounds written into a caller-owned array (m110-hit-off.txt).
pub const HIT: usize = 1;
/// O2: skip the per-frame AVM1 pending-removal walk while no display object has ever been marked pending removal
/// (m110-pending-off.txt).
pub const PENDING: usize = 2;

#[inline(always)]
pub fn on(i: usize) -> bool {
    SWITCHES[i].load(Relaxed)
}

/// Set (never cleared) the first time any display object is marked pending removal (DisplayObjectBase setter, the only
/// place the flag is set). While false, no object can carry the flag, so the walk would find nothing.
pub static EVER_PENDING: AtomicBool = AtomicBool::new(false);
pub static PENDING_WALKS: AtomicU32 = AtomicU32::new(0);
pub static PENDING_SKIPS: AtomicU32 = AtomicU32::new(0);

/// Sets every M110 core switch from `on(<NAME>)` (true = the change is on).
pub fn set(on: &dyn Fn(&str) -> bool) {
    for (n, s) in NAMES.iter().zip(SWITCHES.iter()) {
        s.store(on(n), Relaxed);
    }
}

/// O3 diagnostics (PC: WIIFLASH_M110_GC_DIAG): count the detached clips the reference cache would have returned.
pub static GC_DIAG: AtomicBool = AtomicBool::new(false);
pub static DETACHED_HITS: AtomicU32 = AtomicU32::new(0);
pub static CACHE_HITS_CHECKED: AtomicU32 = AtomicU32::new(0);

#[inline(always)]
pub fn gc_fix() -> bool {
    SWITCHES[GC].load(Relaxed)
}
#[inline(always)]
pub fn gc_check() -> bool {
    gc_fix() || GC_DIAG.load(Relaxed)
}

/// True if `d` is not attached to the stage: following its parents does not end at the stage.
#[inline]
pub fn detached<'gc>(d: DisplayObject<'gc>, stage: DisplayObject<'gc>) -> bool {
    let mut top = d;
    while let Some(p) = top.parent() {
        top = p;
    }
    let r = !DisplayObject::ptr_eq(top, stage);
    if GC_DIAG.load(Relaxed) {
        CACHE_HITS_CHECKED.fetch_add(1, Relaxed);
        if r {
            DETACHED_HITS.fetch_add(1, Relaxed);
        }
    }
    r
}

pub static CACHES_RELEASED: AtomicU32 = AtomicU32::new(0);

/// O3: release the cache textures of `d` and of everything below it (it has just been taken off the display list).
pub fn release_caches<'gc>(d: DisplayObject<'gc>) {
    if d.base().wiiflash_m110_release_cache() {
        CACHES_RELEASED.fetch_add(1, Relaxed);
    }
    if let Some(c) = d.as_container() {
        for child in c.iter_render_list() {
            release_caches(child);
        }
    }
}
