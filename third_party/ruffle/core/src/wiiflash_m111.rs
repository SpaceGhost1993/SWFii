//! WiiFlash Mission 111 (O3: Super Mario 63 speed). Switches (all default on; m111-off.txt = all off = M110 behaviour,
//! one m111-<lower-case name>-off.txt per change; PC WIIFLASH_M111_OFF / WIIFLASH_M111_<NAME>_OFF) and counters.
//!
//! HITINIT: MovieClip.hitTest(x, y, shapeFlag) no longer initialises a 512-byte bounds array per call (only the entries
//! it writes are read).
//! HITCACHE: the world bounds of a hit-tested clip and of its children (what the M42 bounds test computes before the
//! shape test) are remembered per (clip, matrix) while nothing that can change any bounds has happened. "Anything" is
//! one global epoch, advanced by: every DisplayObjectBase matrix write, every render-list change (render_list_mut),
//! every cacheAsBitmap invalidation (text, bitmap, video, filters, scroll rect, masks, blend ...), morph ratio, shape /
//! text / clip replacement, drawing-API access, scroll-rect setters, every GC collection step, and the start of every
//! frame and render. The cached values are the same numbers the bounds test computes (PC verify mode:
//! WIIFLASH_M111_VERIFY recomputes on every hit and counts differences, which must stay 0).
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use ruffle_render::matrix::Matrix;
use swf::{Rectangle, Twips};

pub static NAMES: &[&str] = &["HITINIT", "HITCACHE", "HITSCOPE"];
pub static SWITCHES: [AtomicBool; 3] = [const { AtomicBool::new(true) }; 3];
pub const HITINIT: usize = 0;
pub const HITCACHE: usize = 1;
/// HITSCOPE: a transform or content change invalidates only the cached entries of the changed object and its ancestors
/// (a clip's cached bounds depend only on its own subtree; the clip's own matrix is part of the key). Off: every such
/// change advances the global epoch (all entries invalid).
pub const HITSCOPE: usize = 2;

#[inline(always)]
pub fn on(i: usize) -> bool {
    SWITCHES[i].load(Relaxed)
}
/// Sets every M111 core switch from `on(<NAME>)` (true = the change is on).
pub fn set(on: &dyn Fn(&str) -> bool) {
    for (n, s) in NAMES.iter().zip(SWITCHES.iter()) {
        s.store(on(n), Relaxed);
    }
}

/// The bounds epoch. Only the player thread changes display objects, so a plain load and store is enough. 0 is never
/// used (an empty cache slot has epoch 0).
pub static EPOCH: AtomicU32 = AtomicU32::new(1);
#[inline(always)]
pub fn bump() {
    let n = EPOCH.load(Relaxed).wrapping_add(1);
    EPOCH.store(if n == 0 { 1 } else { n }, Relaxed);
}

pub static VERIFY: AtomicBool = AtomicBool::new(false);
pub static HITS: AtomicU32 = AtomicU32::new(0);
pub static MISSES: AtomicU32 = AtomicU32::new(0);
pub static VERIFIED: AtomicU32 = AtomicU32::new(0);
pub static BAD: AtomicU32 = AtomicU32::new(0);
#[inline(always)]
pub fn count(c: &AtomicU32) {
    c.store(c.load(Relaxed).wrapping_add(1), Relaxed);
}

/// Children whose bounds are kept (the same limit as the M42 bounds test).
pub const MAX: usize = 32;
const SLOTS: usize = 8;

#[derive(Clone, Copy)]
struct Entry {
    epoch: u32,
    key: usize,
    matrix: Matrix,
    world: Rectangle<Twips>,
    n: usize,
    bounds: [Rectangle<Twips>; MAX],
}
const EMPTY: Entry = Entry { epoch: 0, key: 0, matrix: Matrix::IDENTITY, world: Rectangle::INVALID, n: 0, bounds: [Rectangle::INVALID; MAX] };

/// 8 slots (~4.6 KiB, fixed). Busy flag: a re-entrant use (never expected: lookups and stores do not call out) simply
/// bypasses the cache.
struct Cache {
    busy: AtomicBool,
    slots: UnsafeCell<[Entry; SLOTS]>,
}
// Safety: every access holds `busy` (acquired with a swap); the player thread is the only user.
unsafe impl Sync for Cache {}
static CACHE: Cache = Cache { busy: AtomicBool::new(false), slots: UnsafeCell::new([EMPTY; SLOTS]) };

#[inline(always)]
fn slot_of(key: usize) -> usize {
    (key >> 4 ^ key >> 9) & (SLOTS - 1)
}

/// The cached (world bounds, number of children) for `key` with exactly `matrix`, copying the first min(n, MAX)
/// child bounds into `out`. None: not cached (or the cache is busy).
pub fn lookup(key: usize, matrix: &Matrix, out: &mut [std::mem::MaybeUninit<Rectangle<Twips>>; MAX]) -> Option<(Rectangle<Twips>, usize)> {
    if CACHE.busy.swap(true, Relaxed) {
        return None;
    }
    // Safety: `busy` is held.
    let slots = unsafe { &*CACHE.slots.get() };
    let e = &slots[slot_of(key)];
    let r = if e.epoch == EPOCH.load(Relaxed) && e.key == key && e.matrix == *matrix {
        let k = e.n.min(MAX);
        for i in 0..k {
            out[i].write(e.bounds[i]);
        }
        Some((e.world, e.n))
    } else {
        None
    };
    CACHE.busy.store(false, Relaxed);
    r
}

/// Remember the full bounds of `key` (all `n` children; the first min(n, MAX) in `b`, initialised by the caller).
pub fn store(key: usize, matrix: &Matrix, world: Rectangle<Twips>, n: usize, b: &[std::mem::MaybeUninit<Rectangle<Twips>>; MAX]) {
    if CACHE.busy.swap(true, Relaxed) {
        return;
    }
    // Safety: `busy` is held; b[..min(n, MAX)] are initialised (caller's contract).
    let slots = unsafe { &mut *CACHE.slots.get() };
    let e = &mut slots[slot_of(key)];
    e.epoch = EPOCH.load(Relaxed);
    e.key = key;
    e.matrix = *matrix;
    e.world = world;
    e.n = n;
    for i in 0..n.min(MAX) {
        e.bounds[i] = unsafe { b[i].assume_init() };
    }
    CACHE.busy.store(false, Relaxed);
}

/// Mission 111 (HITSCOPE): `start` and every ancestor of it lose their cached entries. Rare changes still use bump().
pub fn invalidate_chain<'gc>(start: Option<crate::display_object::DisplayObject<'gc>>) {
    use crate::display_object::TDisplayObject;
    if !on(HITSCOPE) {
        bump();
        return;
    }
    if CACHE.busy.swap(true, Relaxed) {
        bump(); // never expected; stay safe
        return;
    }
    // Safety: `busy` is held.
    let slots = unsafe { &mut *CACHE.slots.get() };
    let now = EPOCH.load(Relaxed);
    let mut live = 0u32;
    for (i, e) in slots.iter().enumerate() {
        if e.epoch == now {
            live |= 1 << i;
        }
    }
    let mut d = start;
    while live != 0 {
        let Some(o) = d else { break };
        let k = o.as_ptr() as usize;
        let mut m = live;
        while m != 0 {
            let i = m.trailing_zeros() as usize;
            m &= m - 1;
            if slots[i].key == k {
                slots[i].epoch = 0;
                live &= !(1 << i);
            }
        }
        d = o.parent();
    }
    CACHE.busy.store(false, Relaxed);
}

/// Counters for the Measure Gameplay "M111" line: (hits, misses, verified, differences).
pub fn counters() -> [u32; 4] {
    [HITS.load(Relaxed), MISSES.load(Relaxed), VERIFIED.load(Relaxed), BAD.load(Relaxed)]
}

/// Mission 111 PC probe (WIIFLASH_M111_CHILD_PROBE): child-name scans by list length (0..15, 16+) and found/missed.
pub static CHILD_PROBE: AtomicBool = AtomicBool::new(false);
pub static CHILD_LEN: [AtomicU32; 17] = [const { AtomicU32::new(0) }; 17];
pub static CHILD_FOUND: AtomicU32 = AtomicU32::new(0);
pub static CHILD_PENDING: AtomicU32 = AtomicU32::new(0);
pub static CHILD_CASE_INSENSITIVE: AtomicU32 = AtomicU32::new(0);
