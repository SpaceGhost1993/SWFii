//! WiiFlash Mission 112: AVM1 lookup cache (GetMember results), keyed by (object, name text, case mode, SWF version).
//!
//! A slot remembers how `Object::wiiflash_m69_get` found a name and what that answer depended on:
//! * CHILD / DISPLAY (clip receivers): the receiver's property-map layout version (the name is still not an own
//!   property) and the display-list epoch (no child list, child name, parent or depth changed anywhere), so
//!   `stage_object::get_property` still takes the same branch (child `ptr[1]` / display property `index`);
//! * PROTO (found at prototype level 1 or 2) / ABSENT (no level has it, no `__resolve`): the layout version of every
//!   map on the chain (levels 0..n). A version changes on every change except a plain data write to a key other than
//!   `__proto__`/`__resolve`, so the same keys, attributes, getters and prototype links are still in place, and the
//!   value is read live from the holder (`index`).
//! Layout versions are unique across all maps and all time (`next_version`), so an object freed and replaced at the
//! same address never matches an old slot. Pointers in a slot are dereferenced only in order, each one reachable from
//! the previous one whose version was just checked: level l+1 is level l's `__proto__` value (steering key: a write
//! changes the version); a CHILD is in the receiver's child list while the display-list epoch is unchanged. The
//! receiver is the caller's live object. So no GC step has to flush the cache (the GC epoch stays for player
//! creation/drop and version wrap-around only).
//! Bounded: N slots in one heap block (56 B per slot on the Wii = 56 KiB), allocated by the Rust allocator (counted in
//! the M100 budget) on the first miss, freed at player creation/drop and under hard memory pressure (`release`, M94
//! controller; lookups then take the uncached path) and allocated again after `allow` (calm). An allocation failure
//! only leaves the cache off.
//! Switches (set once at startup): m112-off.txt / m112-ic-off.txt (PC env WIIFLASH_M112_OFF / WIIFLASH_M112_IC_OFF);
//! verify mode (PC WIIFLASH_M112_VERIFY): every hit is recomputed by the uncached lookup and compared.
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Mission 145 (C): table size in bits. M112-M145 default: 10 (1,024 slots, 56 KiB). Switch m145-lookup-big-on.txt = 12
/// (4,096 slots, 224 KiB on the Wii): SM63's lookup working set is ~3,000 (object, name) pairs (PC owner replay: misses
/// 1.22 M -> 0.72 M of 7.25 M; Dolphin -0.2 ms/loop). OPT-IN because Dolphin does not model Broadway's 256 KiB L2: a
/// 224 KiB randomly read table may evict other hot data on a real Wii (owner A/B pending).
/// `WANT_BITS` is applied when the table is (re)allocated.
pub const N_BITS_DEFAULT: u32 = 10;
pub const N_BITS_BIG: u32 = 12;
pub static WANT_BITS: AtomicU32 = AtomicU32::new(N_BITS_DEFAULT);
/// 32 - bits of the allocated table (index shift); bits of the allocated table.
static SHIFT: AtomicU32 = AtomicU32::new(32 - N_BITS_DEFAULT);
static BITS: AtomicU32 = AtomicU32::new(N_BITS_DEFAULT);
#[inline(always)]
pub fn n() -> usize {
    1 << BITS.load(Relaxed)
}

pub const NONE: u8 = 0;
pub const CHILD: u8 = 1;
pub const DISPLAY: u8 = 2;
pub const PROTO: u8 = 3;
pub const ABSENT: u8 = 4;
pub const LEVELS: usize = 3;

/// Lookup cache on/off (m112-ic-off.txt).
pub static IC: AtomicBool = AtomicBool::new(true);
/// Wii frame changes on/off (m112-frame-off.txt): cheap refusals before calling large outlined functions.
pub static FRAME: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn frame_on() -> bool { FRAME.load(Relaxed) }
/// GetVariable own-value tests through the lookup cache (opt-in m112-var-on.txt; needs the cache on). Default off:
/// exact (verify 0 differences) but 2-4% slower on PC (the slots displace GetMember entries); Wii effect unmeasured.
pub static VAR: AtomicBool = AtomicBool::new(false);
#[inline(always)]
pub fn var_on() -> bool { VAR.load(Relaxed) && IC.load(Relaxed) }
/// PC verify mode.
pub static VERIFY: AtomicBool = AtomicBool::new(false);
#[inline(always)]
pub fn ic_on() -> bool { IC.load(Relaxed) }
#[inline(always)]
pub fn verify() -> bool { cfg!(not(target_os = "rvl-ios")) && VERIFY.load(Relaxed) } // M140 (B): PC-only mode, constant false on the Wii

/// Test only (PC env WIIFLASH_M112_STRESS): the cache key ignores the name's address (only object, length and mode), so
/// different names of the same length share slots and every hit depends on the name-text checks.
pub static STRESS: AtomicBool = AtomicBool::new(false);
#[inline(always)]
pub fn stress() -> bool {
    cfg!(not(target_os = "rvl-ios")) && STRESS.load(Relaxed) // M140 (B): test-only, constant false on the Wii
}

#[derive(Clone, Copy)]
pub struct Slot {
    pub epoch: u32,
    pub obj: usize,
    pub name: usize,
    pub nlen: u32,
    pub mode: u16,
    pub kind: u8,
    pub n: u8,
    /// The receiver is a clip: every kind also depends on the display-list epoch.
    pub clip: bool,
    pub ptr: [usize; LEVELS],
    pub ver: [u32; LEVELS],
    pub dl: u32,
    pub index: u32,
}
const EMPTY: Slot = Slot { epoch: 0, obj: 0, name: 0, nlen: 0, mode: 0, kind: NONE, n: 0, clip: false, ptr: [0; LEVELS], ver: [0; LEVELS], dl: 0, index: 0 };

/// Counters (wrapping u32, plain load + store).
pub const C_N: usize = 24;
pub const NAMES: [&str; C_N] = [
    "lookups", "hits child", "hits display", "hits proto", "hits absent", "misses (empty/other key)", "misses (stale version/epoch)",
    "fills", "not cacheable", "verify compared", "verify differences", "GC epochs", "display-list epochs", "GC steps that freed objects", "table releases", "not cacheable: deeper than LEVELS", "not cacheable: absent/getter/resolve", "not cacheable: other", "push records (PC)", "push records refused inline (PC)", "variable own hits", "variable own misses", "variable own fills", "variable verify differences",
];
pub const LOOKUPS: usize = 0; pub const HIT_CHILD: usize = 1; pub const HIT_DISPLAY: usize = 2; pub const HIT_PROTO: usize = 3;
pub const HIT_ABSENT: usize = 4; pub const MISS_EMPTY: usize = 5; pub const MISS_STALE: usize = 6; pub const FILLS: usize = 7;
pub const NOT_CACHEABLE: usize = 8; pub const VERIFY_N: usize = 9; pub const VERIFY_DIFF: usize = 10; pub const GC_EPOCHS: usize = 11;
pub const DL_EPOCHS: usize = 12; pub const GC_FREES: usize = 13; pub const RELEASES: usize = 14; pub const NC_DEEP: usize = 15; pub const NC_NONE: usize = 16; pub const NC_OTHER: usize = 17; pub const PUSH_SEEN: usize = 18; pub const PUSH_INLINE_REFUSED: usize = 19; pub const VAR_HIT: usize = 20; pub const VAR_MISS: usize = 21; pub const VAR_FILL: usize = 22; pub const VAR_DIFF: usize = 23;

pub struct State {
    /// Free epoch: changes after every GC step that freed something (ABSENT slots are valid within one).
    pub fe: u32,
    pub gc: u32,
    pub dl: u32,
    pub c: [u32; C_N],
    /// The slot table (N slots) or null (not allocated yet, released, or the allocation failed).
    pub slots: *mut Slot,
    /// Released under memory pressure: not allocated again until `allow`.
    pub hold: bool,
}

#[cfg(not(target_os = "rvl-ios"))]
impl Drop for State {
    fn drop(&mut self) {
        free_table(self);
    }
}

fn layout() -> std::alloc::Layout {
    std::alloc::Layout::array::<Slot>(n()).expect("slot table layout")
}

/// Bytes of the slot table when allocated.
pub fn table_bytes() -> usize {
    std::mem::size_of::<Slot>() * n()
}

fn free_table(s: &mut State) {
    if !s.slots.is_null() {
        // SAFETY: allocated by `ensure_table` with the same layout.
        unsafe { std::alloc::dealloc(s.slots as *mut u8, layout()) };
        s.slots = std::ptr::null_mut();
    }
}

/// The slot table, allocated (all slots empty) when missing and not held; null when unavailable.
#[cold]
#[inline(never)]
pub fn ensure_table() -> *mut Slot {
    unsafe {
        let s = &mut *st();
        if s.slots.is_null() && !s.hold {
            // SAFETY: non-zero size; an all-zero Slot is EMPTY (kind NONE never hits).
            // Mission 145 (C): the wanted size applies to a new table only (the index shift changes with it)
            let b = WANT_BITS.load(Relaxed).clamp(8, 14);
            BITS.store(b, Relaxed);
            SHIFT.store(32 - b, Relaxed);
            s.slots = std::alloc::alloc_zeroed(layout()) as *mut Slot;
        }
        s.slots
    }
}

/// Free the table and keep it freed until `allow` (hard memory pressure). Returns the bytes freed.
pub fn release() -> usize {
    unsafe {
        let s = &mut *st();
        s.hold = true;
        if s.slots.is_null() {
            return 0;
        }
        free_table(s);
        s.c[RELEASES] = s.c[RELEASES].wrapping_add(1);
        table_bytes()
    }
}

/// Memory is calm again: the next miss may allocate the table.
pub fn allow() {
    unsafe { (*st()).hold = false };
}

/// True while the table is allocated.
pub fn table_live() -> bool {
    unsafe { !(*st()).slots.is_null() }
}

/// Player created or dropped: forget every slot and return the table's memory (allocated again on the next miss).
pub fn reset() {
    bump_gc();
    unsafe {
        let s = &mut *st();
        free_table(s);
        s.hold = false;
    }
}

pub struct Cell(UnsafeCell<State>);
// Wii: one player thread runs ActionScript; the PC build keeps one state per thread (tests run players in parallel).
unsafe impl Sync for Cell {}
const INIT: State = State { fe: 1, gc: 1, dl: 1, c: [0; C_N], slots: std::ptr::null_mut(), hold: false };

#[cfg(target_os = "rvl-ios")]
static ST: Cell = Cell(UnsafeCell::new(INIT));
#[cfg(target_os = "rvl-ios")]
#[inline(always)]
pub fn st() -> *mut State { ST.0.get() }

#[cfg(not(target_os = "rvl-ios"))]
thread_local! { static ST: Cell = const { Cell(UnsafeCell::new(INIT)) }; }
#[cfg(not(target_os = "rvl-ios"))]
#[inline(always)]
pub fn st() -> *mut State { ST.with(|c| c.0.get()) }

/// PC-only diagnostic count (nothing on the Wii).
#[inline(always)]
pub fn diag(i: usize) {
    #[cfg(not(target_os = "rvl-ios"))]
    count(i);
    #[cfg(target_os = "rvl-ios")]
    let _ = i;
}

#[inline(always)]
pub fn count(i: usize) {
    unsafe { let s = &mut *st(); s.c[i] = s.c[i].wrapping_add(1); }
}

/// Global layout-version counter (see the module comment). On wrap-around every slot is forgotten.
static NEXT_VERSION: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
#[inline(always)]
pub fn next_version() -> u32 {
    // Mission 140 (B): on the Wii a plain load + store (AVM1 objects are only made on the player thread): the atomic
    // fetch_add is a lwarx/stwcx. loop there, run for every new AVM1 object (twice) and every new property.
    #[cfg(target_os = "rvl-ios")]
    let v = {
        let v = NEXT_VERSION.load(Relaxed);
        NEXT_VERSION.store(v.wrapping_add(1), Relaxed);
        v
    };
    #[cfg(not(target_os = "rvl-ios"))]
    let v = NEXT_VERSION.fetch_add(1, Relaxed);
    if v == u32::MAX {
        wrapped();
    }
    v
}
#[cold]
#[inline(never)]
fn wrapped() {
    NEXT_VERSION.store(1, Relaxed);
    bump_gc();
}

/// Forget every slot (player created or dropped, version counter wrapped).
#[inline]
pub fn bump_gc() {
    unsafe {
        let s = &mut *st();
        s.gc = s.gc.wrapping_add(1);
        if s.gc == 0 {
            // Wrapped: slots from 2^32 epochs ago would look current again; clear them.
            if !s.slots.is_null() {
                // SAFETY: the table holds N slots; all-zero = EMPTY.
                unsafe { std::ptr::write_bytes(s.slots, 0, n()) };
            }
            s.gc = 1;
        }
        s.c[GC_EPOCHS] = s.c[GC_EPOCHS].wrapping_add(1);
    }
}

/// A GC step freed objects (strings among them): ABSENT slots of earlier free epochs no longer hit.
#[inline]
pub fn freed() {
    crate::display_object::m155_walk::roots::stale(); // Mission 155.1: orphans may be among the freed objects
    unsafe {
        let s = &mut *st();
        s.fe = s.fe.wrapping_add(1);
        s.c[GC_FREES] = s.c[GC_FREES].wrapping_add(1);
        if s.fe == 0 {
            // Wrap-around: an old ABSENT slot could show the same epoch again.
            s.fe = 1;
            bump_gc();
        }
    }
}

/// A child list, child name, parent or depth changed somewhere.
#[inline(always)]
pub fn bump_dl() {
    unsafe {
        let s = &mut *st();
        s.dl = s.dl.wrapping_add(1);
        s.c[DL_EPOCHS] = s.c[DL_EPOCHS].wrapping_add(1);
        if s.dl == 0 {
            // Wrap-around: an old slot could show the same epoch again.
            bump_gc();
        }
    }
}

#[inline(always)]
pub fn mode(case_sensitive: bool, swf_version: u8) -> u16 {
    (case_sensitive as u16) | ((swf_version as u16) << 1)
}

#[inline(always)]
pub fn index(obj: usize, name: usize) -> usize {
    let h = ((obj >> 3) as u32 ^ ((name >> 1) as u32).rotate_left(13)).wrapping_mul(0x9E37_79B1);
    (h >> SHIFT.load(Relaxed)) as usize
}

/// Recording of one uncached lookup (filled by the M69 walk when `REC`).
pub struct Rec {
    pub deep: bool,
    pub clip: bool,
    pub kind: u8,
    pub n: u8,
    pub ok: bool,
    pub ptr: [usize; LEVELS],
    pub ver: [u32; LEVELS],
    pub index: u32,
}
impl Rec {
    pub const fn new() -> Self { Rec { deep: false, clip: false, kind: NONE, n: 0, ok: true, ptr: [0; LEVELS], ver: [0; LEVELS], index: 0 } }
    #[inline(always)]
    pub fn level(&mut self, ptr: usize, ver: u32) {
        let n = self.n as usize;
        if n < LEVELS {
            self.ptr[n] = ptr;
            self.ver[n] = ver;
            self.n += 1;
        } else {
            self.ok = false;
            self.deep = true;
        }
    }
}

pub fn take() -> [u32; C_N] { unsafe { let s = &mut *st(); let c = s.c; s.c = [0; C_N]; c } }
pub fn peek() -> [u32; C_N] { unsafe { (*st()).c } }

/// Measure Gameplay line.
pub fn line() -> String {
    let c = peek();
    let hits = c[HIT_CHILD] as u64 + c[HIT_DISPLAY] as u64 + c[HIT_PROTO] as u64 + c[HIT_ABSENT] as u64;
    let lookups = hits + c[MISS_EMPTY] as u64 + c[MISS_STALE] as u64;
    let pct = if lookups > 0 { hits * 100 / lookups } else { 0 };
    format!(
        "lookup cache {}: lookups {}, hits {} ({}%: child {}, display {}, proto {}, absent {}), misses {} + stale {}, fills {}, not cacheable {}, epochs GC {} display {}{}",
        if ic_on() { "on" } else { "off" }, lookups, hits, pct, c[HIT_CHILD], c[HIT_DISPLAY], c[HIT_PROTO], c[HIT_ABSENT],
        c[MISS_EMPTY], c[MISS_STALE], c[FILLS], c[NOT_CACHEABLE], c[GC_EPOCHS], c[DL_EPOCHS],
        if verify() { format!(", verify {} compared {} differences", c[VERIFY_N], c[VERIFY_DIFF]) } else { String::new() },
    )
}
