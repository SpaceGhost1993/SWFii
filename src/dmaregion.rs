//! Mission 57: GX DMA region glue (see dmaregion_core.rs for why and how).
//!
//! The global allocator (CountingAlloc, unchanged accounting, budget and FATAL diagnostics) calls `alloc`,
//! `dealloc` and `realloc` here instead of `System`: 32-byte aligned requests of at least `MIN` bytes (in this program:
//! the GX DMA buffers of `AlignedBuf`: cache textures, bitmap textures, vertex buffers) go to the region while it is
//! installed and has room; everything else, and every request the region declines, goes to `System` (newlib) exactly
//! as before. The region's bookkeeping is a fixed table in a static (allocation-free); every operation runs inside the
//! platform's critical section (Wii: interrupts off, as libogc's sbrk does when it moves Arena2Lo).
//!
//! Ownership test without the lock: newlib's blocks always lie below Arena2Lo, and the region only grows into
//! [Arena2Lo + MARGIN, its low end), so at every moment newlib block < region low end <= region block. The low and
//! high ends are mirrored in atomics for that test.
//!
//! On the PC the region is off unless the harness installs a simulated arena (WIIFLASH_M57_PCREGION), which runs the
//! same code against a reserved buffer; addresses are then offsets from that buffer.
use crate::dmaregion_core::{Arena, Region, SmallRefusal, ALIGN, MIN};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};

/// Platform hooks: arena bounds and the critical section.
pub struct Hooks {
    pub arena_lo: fn() -> u32,
    pub arena_hi: fn() -> u32,
    pub set_arena_hi: fn(u32),
    pub enter: fn() -> u32,
    pub exit: fn(u32),
}

struct Shared(UnsafeCell<Region>, UnsafeCell<Option<Hooks>>);
// SAFETY: the Region is only touched inside the hooks' critical section; Hooks are written once before ON is set.
unsafe impl Sync for Shared {}
static SHARED: Shared = Shared(UnsafeCell::new(Region::new()), UnsafeCell::new(None));
static ON: AtomicBool = AtomicBool::new(false);
/// Added to region addresses to make pointers (0 on the Wii; the simulated arena's start on the PC).
static BASE: AtomicUsize = AtomicUsize::new(0);
static LO: AtomicU32 = AtomicU32::new(0);
static HI: AtomicU32 = AtomicU32::new(0);
/// Largest request the region declined (diagnostics).
static DECLINED_MAX: AtomicU32 = AtomicU32::new(0);

struct HookArena<'a>(&'a Hooks);
impl Arena for HookArena<'_> {
    fn lo(&self) -> u32 {
        (self.0.arena_lo)()
    }
    fn hi(&self) -> u32 {
        (self.0.arena_hi)()
    }
    fn set_hi(&mut self, v: u32) {
        if v > (self.0.arena_hi)() {
            MEMO.store(usize::MAX, Relaxed); // Mission 153 (B6): newlib can grow again
        }
        (self.0.set_arena_hi)(v)
    }
}

/// Install the region (once, before the program allocates GX buffers). `base` is added to region addresses.
/// # Safety
/// The hooks must describe an arena nothing else allocates from above Arena2Hi, and must be callable from any thread.
pub unsafe fn install(hooks: Hooks, base: usize) {
    if ON.load(Acquire) {
        return;
    }
    unsafe { *SHARED.1.get() = Some(hooks) };
    BASE.store(base, Relaxed);
    ON.store(true, Release);
    let _ = wiiflash_gx::device::M138_SPANS.set(m138_free_spans); // Mission 138 (A): window eviction
}

/// Mission 138 (A, window eviction): the region's free blocks as host addresses (start, size) in address order, for the
/// renderer's contiguity-aware texture eviction (gx device::M138_SPANS). 0 when the region is not installed. No allocation.
pub fn m138_free_spans(out: &mut [(usize, usize)]) -> usize {
    if !ON.load(Acquire) {
        return 0;
    }
    let mut t = [(0u32, 0u32); crate::dmaregion_core::NFREE];
    let n = with(|r, _| r.free_spans(&mut t)).min(out.len());
    let base = BASE.load(Relaxed);
    for i in 0..n {
        out[i] = (base + t[i].0 as usize, t[i].1 as usize);
    }
    n
}

pub fn installed() -> bool {
    ON.load(Acquire)
}

#[inline]
fn hooks() -> &'static Hooks {
    // SAFETY: written once before ON was set (Release), read after ON (Acquire).
    unsafe { (*SHARED.1.get()).as_ref().unwrap_unchecked() }
}

/// Run `f` on the region inside the critical section.
fn with<R>(f: impl FnOnce(&mut Region, &Hooks) -> R) -> R {
    let h = hooks();
    let lv = (h.enter)();
    // SAFETY: exclusive inside the critical section.
    let r = unsafe { &mut *SHARED.0.get() };
    let out = f(r, h);
    LO.store(r.lo, Relaxed);
    HI.store(r.hi, Relaxed);
    (h.exit)(lv);
    out
}

#[inline]
fn wants(l: &Layout, size: usize) -> bool {
    l.align() == ALIGN as usize && size >= MIN as usize && size <= u32::MAX as usize / 2 && ON.load(Acquire)
}

/// True when `p` is a region block.
#[inline]
pub fn owns(p: *mut u8) -> bool {
    if !ON.load(Acquire) {
        return false;
    }
    let base = BASE.load(Relaxed);
    let a = (p as usize).wrapping_sub(base);
    let (lo, hi) = (LO.load(Relaxed) as usize, HI.load(Relaxed) as usize);
    hi != 0 && a >= lo && a < hi
}

/// # Safety
/// As `GlobalAlloc::alloc` / `alloc_zeroed`.
#[inline]
pub unsafe fn alloc(l: Layout, zero: bool) -> *mut u8 {
    #[cfg(windows)]
    if let Some(p) = crate::m101_trace::take_alloc(&l) {
        return p; // Mission 101 (PC trace): VirtualAlloc memory is already zeroed
    }
    if wants(&l, l.size()) {
        let size = l.size() as u32;
        if let Ok(a) = with(|r, h| r.alloc(size, &mut HookArena(h))) {
            let p = (BASE.load(Relaxed) + a as usize) as *mut u8;
            if zero {
                unsafe { std::ptr::write_bytes(p, 0, l.size()) };
            }
            return p;
        }
        DECLINED_MAX.fetch_max(size, Relaxed);
    }
    // Mission 124 (D): small requests from the small-object pool (pages from newlib); declined = newlib as before
    if crate::m124pool::ON.load(Relaxed) {
        let p = unsafe { crate::m124pool::alloc(&l, zero, pool_page, pool_page_free) };
        if !p.is_null() {
            return p;
        }
    }
    // Mission 153 (B6): newlib refused a request of this size and has had nothing back since: the region first
    if memo_hopeless(l.size()) {
        let q = unsafe { overflow(l, zero) };
        if !q.is_null() {
            M153_N[m153n::MEMO_HELD].fetch_add(1, Relaxed);
            return q;
        }
    }
    let p = unsafe { sys::alloc(l, zero) };
    if p.is_null() {
        memo_note(l.size());
        return unsafe { rescue(l, zero) };
    }
    p
}

/// newlib refused `l`: the overflow tiers, the emergency reserve, its pieces, then (Mission 153) the critical pass. One
/// chain for `alloc` and `realloc` (before M153 a refused realloc only had the overflow tiers).
#[cold]
#[inline(never)]
unsafe fn rescue(l: Layout, zero: bool) -> *mut u8 {
    let q = unsafe { overflow(l, zero) };
    if !q.is_null() {
        return q;
    }
    // Mission 131 (R1): refused by newlib and every overflow tier: free the emergency reserve, try once more
    if reserve_release() {
        let r = unsafe { sys::alloc(l, zero) };
        if !r.is_null() {
            RES_STATS[3].fetch_add(1, Relaxed);
            return r;
        }
        let r = unsafe { overflow(l, zero) };
        if !r.is_null() || !M153_SHARE.load(Relaxed) {
            return r;
        }
    } else {
        // Mission 134 (C1): no whole reserve, but pieces: free one piece at a time and try again after each
        while piece_release() {
            let r = unsafe { sys::alloc(l, zero) };
            if !r.is_null() {
                PIECE_STATS[3].fetch_add(1, Relaxed);
                return r;
            }
        }
    }
    // Mission 153 (C1): the caller may be infallible (a NULL here ends the program): any gap of the region that fits,
    // without the rules that keep room for graphics (a refused texture is shown later or smaller, never fatal)
    if M153_SHARE.load(Relaxed) && l.size() < OVERFLOW_MIN {
        let r = unsafe { shared(l, zero, true) };
        if !r.is_null() {
            M153_N[m153n::CRITICAL].fetch_add(1, Relaxed);
            LAST_OVF.store(0, Relaxed);
        }
        return r;
    }
    std::ptr::null_mut()
}

// ------------------------------------------------------------------------------- Mission 131 (R1) emergency reserve
/// One newlib block held while a game runs. When a request is refused by newlib AND every overflow tier, the block is
/// freed and the request tried once more: a contiguous hole of RESERVE bytes among fragmented free pieces. (Run 3 route,
/// update 3020: ByteArray.compress -> miniz HashBuffers, 64 KiB zeroed, refused with 1.8 MB free in 11,876 pieces,
/// largest 54 KiB; every build is within ~100 KiB of that point.) Taken back at the game loop's memory safe point when
/// the Rust heap has RESERVE_ROOM below its limit. A sys (newlib) block: not in the Rust heap count, so the heap limit
/// and every heap reading are unchanged. m131-reserve-off.txt = no reserve.
pub const RESERVE: usize = 384 << 10;
pub const RESERVE_ROOM: usize = 2 << 20;
const RESERVE_LAYOUT: Layout = unsafe { Layout::from_size_align_unchecked(RESERVE, 8) };
static RES_PTR: AtomicUsize = AtomicUsize::new(0);
static RES_ON: AtomicBool = AtomicBool::new(true);
/// Safe points to skip after a refused refill (no contiguous RESERVE bytes then: a refused newlib request every frame
/// helps nobody).
const RES_BACKOFF: u32 = 120;
static RES_WAIT: AtomicU32 = AtomicU32::new(0);
/// taken / released on a refusal / refill attempts refused / retried requests served after a release
pub static RES_STATS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
pub fn m131_reserve_set(on: bool) {
    RES_ON.store(on, Relaxed);
}
pub fn m131_reserve_on() -> bool {
    RES_ON.load(Relaxed)
}
pub fn m131_reserve_held() -> bool {
    RES_PTR.load(Relaxed) != 0
}
/// Frees the reserve (true = there was one).
fn reserve_release() -> bool {
    let p = RES_PTR.swap(0, AcqRel);
    if p == 0 {
        return false;
    }
    // SAFETY: the block m131_reserve_tick took with the same layout, freed once (swap)
    unsafe { sys::dealloc(p as *mut u8, RESERVE_LAYOUT) };
    RES_STATS[1].fetch_add(1, Relaxed);
    true
}
/// At the game loop's memory safe point: (re)takes the reserve when it is on, not held and `room` (the Rust heap is
/// at least RESERVE_ROOM below its limit); releases it when switched off.
pub fn m131_reserve_tick(room: bool) {
    if !RES_ON.load(Relaxed) {
        reserve_release();
        return;
    }
    if RES_PTR.load(Relaxed) != 0 || !room {
        return;
    }
    let w = RES_WAIT.load(Relaxed);
    if w > 0 {
        RES_WAIT.store(w - 1, Relaxed);
        return;
    }
    // SAFETY: plain newlib allocation (freed by reserve_release)
    let p = unsafe { sys::alloc(RESERVE_LAYOUT, false) };
    if p.is_null() {
        RES_STATS[2].fetch_add(1, Relaxed);
        RES_WAIT.store(RES_BACKOFF, Relaxed);
        return;
    }
    if RES_PTR.compare_exchange(0, p as usize, AcqRel, Relaxed).is_err() {
        // SAFETY: just allocated, never published
        unsafe { sys::dealloc(p, RESERVE_LAYOUT) };
        return;
    }
    RES_STATS[0].fetch_add(1, Relaxed);
}

/// Mission 144 (A4): the reserve and its pieces belong to the game session ("held while a game runs") but were only
/// released on a refusal, so the last one taken stayed wherever the game's heap had a hole: physical Wii beta 1.43,
/// SM63 -> game list: the 393,224-byte reserve block at 0x910ba278 (17 MB into MEM2) split MEM2 and the largest
/// obtainable block was 35,495 KiB of 53,007 (the automatic restart that then froze). Released at session end, before
/// the trim; the next game's loop takes them again at its first safe point. m144-sessionreserve-off.txt = M143.
pub static M144_SESSION_RELEASE: AtomicBool = AtomicBool::new(true);
/// sessions that released the reserve / pieces released at session end
pub static M144_RELEASED: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
pub fn m144_session_release() {
    if !M144_SESSION_RELEASE.load(Relaxed) {
        return;
    }
    if reserve_release() {
        M144_RELEASED[0].fetch_add(1, Relaxed);
    }
    let n = m134_pieces_held() as u32;
    pieces_release_all();
    M144_RELEASED[1].fetch_add(n, Relaxed);
    RES_WAIT.store(0, Relaxed);
    PIECE_WAIT.store(0, Relaxed);
}

// ------------------------------------------------------------------------------- Mission 134 (C1) reserve pieces
/// When the whole RESERVE block cannot be taken back (fragmented heap: Wii export 19, Super Mario 63: "refill refused",
/// then a 64 KiB zeroed request in the renderer was fatal with 63 KiB the largest free piece), up to PIECES blocks of
/// PIECE bytes are held instead (never more than RESERVE in all, never while the whole block is held). A refused request
/// frees them one at a time and is tried again after each: every piece is a contiguous hole of PIECE bytes.
/// m134-pieces-off.txt (or m131-reserve-off.txt) = no pieces.
pub const PIECE: usize = 96 << 10;
pub const PIECES: usize = 4;
const PIECE_LAYOUT: Layout = unsafe { Layout::from_size_align_unchecked(PIECE, 8) };
static PIECE_PTR: [AtomicUsize; PIECES] = [const { AtomicUsize::new(0) }; PIECES];
static PIECE_ON: AtomicBool = AtomicBool::new(true);
static PIECE_WAIT: AtomicU32 = AtomicU32::new(0);
/// pieces taken / released on a refusal / piece refills refused / retried requests served after a piece release
pub static PIECE_STATS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

pub fn m134_pieces_set(on: bool) {
    PIECE_ON.store(on, Relaxed);
}
pub fn m134_pieces_held() -> usize {
    PIECE_PTR.iter().filter(|p| p.load(Relaxed) != 0).count()
}
/// Frees one held piece (true = there was one).
fn piece_release() -> bool {
    for s in PIECE_PTR.iter().rev() {
        let p = s.swap(0, AcqRel);
        if p != 0 {
            // SAFETY: a block piece_tick took with PIECE_LAYOUT, freed once (swap)
            unsafe { sys::dealloc(p as *mut u8, PIECE_LAYOUT) };
            PIECE_STATS[1].fetch_add(1, Relaxed);
            return true;
        }
    }
    false
}
fn pieces_release_all() {
    while piece_release() {}
}
/// At the memory safe point, after m131_reserve_tick: with the whole reserve held, pieces are given back; without it
/// (refused), one missing piece is taken per safe point while `room` holds (backoff after a refused piece).
pub fn m134_piece_tick(room: bool) {
    if !PIECE_ON.load(Relaxed) || !RES_ON.load(Relaxed) || RES_PTR.load(Relaxed) != 0 {
        pieces_release_all();
        return;
    }
    if !room {
        return;
    }
    let w = PIECE_WAIT.load(Relaxed);
    if w > 0 {
        PIECE_WAIT.store(w - 1, Relaxed);
        return;
    }
    let Some(slot) = PIECE_PTR.iter().find(|p| p.load(Relaxed) == 0) else { return };
    // SAFETY: plain newlib allocation (freed by piece_release)
    let p = unsafe { sys::alloc(PIECE_LAYOUT, false) };
    if p.is_null() {
        PIECE_STATS[2].fetch_add(1, Relaxed);
        PIECE_WAIT.store(RES_BACKOFF, Relaxed);
        return;
    }
    if slot.compare_exchange(0, p as usize, AcqRel, Relaxed).is_err() {
        // SAFETY: just allocated, never published
        unsafe { sys::dealloc(p, PIECE_LAYOUT) };
        return;
    }
    PIECE_STATS[0].fetch_add(1, Relaxed);
}
pub fn m134_pieces_line() -> String {
    format!("pieces {} (held {} of {} x {} KiB, taken {}, released {}, refill refused {}, served {})", PIECE_ON.load(Relaxed) as u8,
        m134_pieces_held(), PIECES, PIECE >> 10, PIECE_STATS[0].load(Relaxed), PIECE_STATS[1].load(Relaxed),
        PIECE_STATS[2].load(Relaxed), PIECE_STATS[3].load(Relaxed))
}

const POOL_PAGE: Layout = unsafe { Layout::from_size_align_unchecked(crate::m124pool::PAGE, 8) };
unsafe fn pool_page() -> *mut u8 {
    // Mission 140 (PC fault injection only): pages bypass the global allocator's refusal hook; WIIFLASH_M138_EXACT=<POOL_PAGE>
    #[cfg(not(target_os = "rvl-ios"))]
    if crate::m138_refuse(crate::m124pool::PAGE, 8) {
        return std::ptr::null_mut();
    }
    // Mission 139 (C2/C3): pages carved from chunks (src/m139pool.rs) when switched on
    if crate::m139pool::CHUNK_PAGES.load(Relaxed) != 0 || crate::m139pool::C[4].load(Relaxed) != 0 {
        return unsafe { crate::m139pool::page(m139_sys_alloc) };
    }
    // Mission 153 (B3/B6): a page newlib cannot give comes from a gap of the region. Before, every small request of a full
    // heap asked newlib for a page in vain (one failed sbrk each) and then took a loose piece of the fragmented heap.
    let share = M153_POOLPAGES.load(Relaxed) && M153_SHARE.load(Relaxed);
    if share && memo_hopeless(crate::m124pool::PAGE) {
        let q = region_page();
        if !q.is_null() {
            return q;
        }
    }
    let p = unsafe { sys::alloc(POOL_PAGE, false) };
    if p.is_null() && share {
        memo_note(crate::m124pool::PAGE);
        return region_page();
    }
    p
}
/// Mission 153 (B3): a pool page from a gap of the region (never grows it, keeps the last large gap), or null.
fn region_page() -> *mut u8 {
    if !ON.load(Acquire) || shared_live() + crate::m124pool::PAGE > SHARE_MAX {
        return std::ptr::null_mut();
    }
    match with(|r, _| {
        if !r.may_lend(LEND_SPARE) {
            return Err(SmallRefusal::Table);
        }
        r.alloc_in_gap(crate::m124pool::PAGE as u32, SMALL_KEEP_LARGEST, SMALL_TABLE_STOP).map(|a| (a, calm(r)))
    }) {
        Ok((a, c)) => {
            M153_N[m153n::POOL_PAGES].fetch_add(1, Relaxed);
            let n = RG_PAGES.fetch_add(1, Relaxed) + 1;
            RG_PAGES_PEAK.fetch_max(n, Relaxed);
            if !c {
                M153_HARD.fetch_add(1, Relaxed);
            }
            (BASE.load(Relaxed) + a as usize) as *mut u8
        }
        Err(_) => std::ptr::null_mut(),
    }
}
unsafe fn pool_page_free(p: *mut u8) {
    if owns(p) {
        RG_PAGES.fetch_sub(1, Relaxed);
        let a = (p as usize - BASE.load(Relaxed)) as u32;
        with(|r, h| r.free(a, crate::m124pool::PAGE as u32, &mut HookArena(h)));
        return;
    }
    memo_freed(crate::m124pool::PAGE);
    if crate::m139pool::C[0].load(Relaxed) != 0 {
        return unsafe { crate::m139pool::page_free(p, m139_sys_free) };
    }
    unsafe { sys::dealloc(p, POOL_PAGE) }
}
unsafe fn m139_sys_alloc(l: Layout) -> *mut u8 {
    unsafe { sys::alloc(l, false) }
}
/// Mission 139: newlib free (for src/m139pool.rs).
pub unsafe fn m139_sys_free(p: *mut u8, l: Layout) {
    unsafe { sys::dealloc(p, l) }
}
/// Mission 124 (D): gives the pool's kept empty pages back to newlib.
pub fn pool_release_spare() -> usize {
    // Mission 153: and the tessellation's kept slot pages
    ruffle_render::tessellator::wiiflash_m153_scratch::release();
    crate::m124pool::release_spare(pool_page_free)
}

/// Mission 100: why the overflow tiers declined the last request (crate::m100 OVF_* codes; 0 = held or not tried).
static LAST_OVF: AtomicUsize = AtomicUsize::new(0);
/// Read and clear (m45::failed, after a malloc refusal).
pub fn take_last_ovf() -> usize {
    LAST_OVF.swap(0, Relaxed)
}

/// Mission 92: blocks newlib refused that the region then held (count, bytes, largest), and refusals it also declined.
static OVF_N: AtomicU32 = AtomicU32::new(0);
static OVF_BYTES: AtomicUsize = AtomicUsize::new(0);
static OVF_MAX: AtomicU32 = AtomicU32::new(0);
static OVF_DECLINED: AtomicU32 = AtomicU32::new(0);
/// Mission 92: smallest newlib refusal worth retrying in the region.
pub const OVERFLOW_MIN: usize = 64 << 10;
static OVF_ON: AtomicBool = AtomicBool::new(true);
/// Mission 92: switch the overflow off (m92-overflow-off.txt) = M91 behaviour.
pub fn set_overflow(on: bool) {
    OVF_ON.store(on, Relaxed);
}

/// Mission 92: newlib refused a large request (heap fragmented or full): try the region, whose free holes (freed GX
/// textures) and room below Arena2Hi newlib cannot use. Any alignment up to 32 is satisfied by its 32-byte blocks.
/// Ownership stays address-based (`owns`), so dealloc/realloc need no change. Null when the region declines too.
#[cold]
#[inline(never)]
unsafe fn overflow(l: Layout, zero: bool) -> *mut u8 {
    if l.size() < OVERFLOW_MIN {
        return unsafe { small_overflow(l, zero) };
    }
    if !OVF_ON.load(Relaxed) || !ON.load(Acquire) {
        LAST_OVF.store(crate::m100::OVF_TIER_LARGE | 1, Relaxed);
        return std::ptr::null_mut();
    }
    if l.align() > ALIGN as usize || l.size() > u32::MAX as usize / 2 {
        LAST_OVF.store(crate::m100::OVF_TIER_LARGE | 2, Relaxed);
        return std::ptr::null_mut();
    }
    let size = l.size() as u32;
    match with(|r, h| r.alloc(size, &mut HookArena(h))) {
        Ok(a) => {
            let p = (BASE.load(Relaxed) + a as usize) as *mut u8;
            if zero {
                unsafe { std::ptr::write_bytes(p, 0, l.size()) };
            }
            OVF_N.fetch_add(1, Relaxed);
            OVF_BYTES.fetch_add(l.size(), Relaxed);
            OVF_MAX.fetch_max(size, Relaxed);
            p
        }
        Err(_) => {
            OVF_DECLINED.fetch_add(1, Relaxed);
            LAST_OVF.store(crate::m100::OVF_TIER_LARGE | 3, Relaxed);
            std::ptr::null_mut()
        }
    }
}

// ------------------------------------------------------------------------------------------- Mission 94 small tier
/// Mission 94: newlib refusals of SMALL_MIN..OVERFLOW_MIN bytes (M92 never retried them: the M93 SM63 crash was a
/// 43,380-byte request refused by newlib while the region had a 951 KiB gap). Such a block may only take an existing
/// free gap (best fit; the region never grows for it), at most SMALL_CAP bytes of them live at once, never while the
/// free table holds SMALL_TABLE_STOP entries (the rest are kept for graphics blocks), and never by cutting the region's
/// only gap of SMALL_KEEP_LARGEST bytes or more below that size. Every request reaching it was refused by newlib first
/// (genuine pressure); smaller requests and over-aligned ones are left to fail as before.
pub const SMALL_MIN: usize = 16 << 10;
pub const SMALL_CAP: usize = 2 << 20;
pub const SMALL_TABLE_STOP: usize = 384;
pub const SMALL_KEEP_LARGEST: u32 = 512 << 10;
static SMALL_ON: AtomicBool = AtomicBool::new(true);
/// Mission 96: the small tier also takes newlib refusals of TINY_MIN..SMALL_MIN bytes (same rules: existing gaps only,
/// best fit, SMALL_CAP live, table stop, last large gap kept). The M95 SM63 FATAL was a 9,632-byte request (Vec<Command>
/// copy in render submit) refused by newlib (largest free piece 8 KiB) while the region had 3,562 KiB free in 24 gaps
/// (largest 1,062 KiB): M94 left everything below 16 KiB to fail. A held request also counts as a newlib refusal, so
/// the pressure controller's hard pass (textures idle >= 30 frames, parsed-shape cache halved) runs after this render.
/// Below TINY_MIN newlib's exact small bins nearly always have a piece and the region's 32-byte rounding would waste
/// up to half of the block. m96-small-off.txt = M95 (16 KiB minimum).
pub const TINY_MIN: usize = 256;
static TINY_ON: AtomicBool = AtomicBool::new(true);
static TINY_N: AtomicU32 = AtomicU32::new(0);
static TINY_BYTES: AtomicUsize = AtomicUsize::new(0);
pub fn set_tiny(on: bool) {
    TINY_ON.store(on, Relaxed);
}
pub fn tiny_on() -> bool {
    TINY_ON.load(Relaxed)
}
/// Mission 96: (requests below SMALL_MIN held by the small tier, their bytes) cumulative.
pub fn tiny_stats() -> (u32, usize) {
    (TINY_N.load(Relaxed), TINY_BYTES.load(Relaxed))
}
/// Mission 94: switch the small tier off (m94-off.txt / m94-overflow-off.txt) = M93 behaviour.
pub fn set_small_overflow(on: bool) {
    SMALL_ON.store(on, Relaxed);
}
pub fn small_overflow_on() -> bool {
    SMALL_ON.load(Relaxed)
}
/// held (count), held bytes (cumulative), live bytes now, live peak, refusals: [below SMALL_MIN, over-aligned, cap,
/// no gap, table, last large gap, region off]
static SM_N: AtomicU32 = AtomicU32::new(0);
static SM_BYTES: AtomicUsize = AtomicUsize::new(0);
static SM_LIVE: AtomicUsize = AtomicUsize::new(0);
static SM_PEAK: AtomicUsize = AtomicUsize::new(0);
pub const SMR_N: usize = 7;
static SM_REFUSED: [AtomicU32; SMR_N] = [const { AtomicU32::new(0) }; SMR_N];

/// A block the small tier accounts for (same test at allocation and at free: the layout is the same).
#[inline]
fn small_tier(l: &Layout) -> bool {
    l.size() < OVERFLOW_MIN && !(l.align() == ALIGN as usize && l.size() >= MIN as usize)
}

#[cold]
#[inline(never)]
unsafe fn small_overflow(l: Layout, zero: bool) -> *mut u8 {
    let refuse = |i: usize| {
        SM_REFUSED[i].fetch_add(1, Relaxed);
        LAST_OVF.store(crate::m100::OVF_TIER_SMALL | i, Relaxed);
        std::ptr::null_mut()
    };
    if !SMALL_ON.load(Relaxed) || !OVF_ON.load(Relaxed) || !ON.load(Acquire) {
        return refuse(6);
    }
    if M153_SHARE.load(Relaxed) {
        return unsafe { shared(l, zero, false) };
    }
    let min = if TINY_ON.load(Relaxed) { TINY_MIN } else { SMALL_MIN };
    if l.size() < TINY_MIN && SLAB_ON.load(Relaxed) {
        // Mission 116 (G10): below 256 B the slab tier serves it from 64 KiB region slabs (exact size classes)
        let q = unsafe { slab_alloc(l, zero) };
        if !q.is_null() {
            return q;
        }
    }
    if l.size() < min {
        return refuse(0);
    }
    if l.align() > ALIGN as usize {
        return refuse(1);
    }
    let counted = small_tier(&l);
    if counted && SM_LIVE.load(Relaxed) + l.size() > SMALL_CAP {
        return refuse(2);
    }
    let size = l.size() as u32;
    match with(|r, _| r.alloc_in_gap(size, SMALL_KEEP_LARGEST, SMALL_TABLE_STOP)) {
        Ok(a) => {
            let p = (BASE.load(Relaxed) + a as usize) as *mut u8;
            if zero {
                unsafe { std::ptr::write_bytes(p, 0, l.size()) };
            }
            SM_N.fetch_add(1, Relaxed);
            SM_BYTES.fetch_add(l.size(), Relaxed);
            if l.size() < SMALL_MIN {
                TINY_N.fetch_add(1, Relaxed);
                TINY_BYTES.fetch_add(l.size(), Relaxed);
            }
            if counted {
                let live = SM_LIVE.fetch_add(l.size(), Relaxed) + l.size();
                SM_PEAK.fetch_max(live, Relaxed);
            }
            p
        }
        Err(SmallRefusal::NoGap) => refuse(3),
        Err(SmallRefusal::Table) => refuse(4),
        Err(SmallRefusal::LastLargeGap) => refuse(5),
    }
}

// ------------------------------------------------------------------------------------- Mission 153 shared region memory
/// Mission 153 (B2/B3/B5): the region's free gaps are ordinary memory for every request below 64 KiB that newlib refuses.
/// Physical FATAL of beta 1.52 (FPAW2, bonus room): a 4,096-byte Vec refused with 15,913 KiB free in 25 gaps of the region
/// (largest 10,123 KiB), because the small tier stopped at a fixed 2 MiB (SMALL_CAP). Now:
/// - up to SLAB2_LIMIT bytes: blocks of one size class cut from 64 KiB slabs (one gap split per slab, not per block; a slab
///   whose last block is freed goes back to the region at once); larger ones: a gap of their own;
/// - bounded by SHARE_MAX bytes instead of 2 MiB; the last gap of 512 KiB and the free-table reserve stay for graphics;
/// - `critical` (nothing else is left and the caller may be infallible): any gap that fits;
/// - a request held while the region has plenty (`calm`) is no longer an alarm for the pressure controller (it evicted
///   textures and caches after every such request, which then had to be rebuilt).
/// Nothing is reserved in advance and live blocks never move. m153-share-off.txt = the M94/M96/M116 tiers.
pub static M153_SHARE: AtomicBool = AtomicBool::new(true);
/// Pool pages from the region (m153-poolpages-off.txt).
pub static M153_POOLPAGES: AtomicBool = AtomicBool::new(true);
/// Most bytes the region lends to requests below 64 KiB (slabs + own gaps + pool pages); the critical pass ignores it.
pub const SHARE_MAX: usize = 12 << 20;
/// "Plenty": a held request leaves at least this much free, with a gap of CALM_GAP.
const CALM_FREE: u64 = 4 << 20;
const CALM_GAP: u32 = 1 << 20;
const CRITICAL_TABLE_STOP: usize = 1000;
/// Free-table entries never used up by lent blocks (Region::may_lend); fewer for the critical pass.
const LEND_SPARE: usize = 256;
const LEND_SPARE_CRITICAL: usize = 32;
/// Region pages lent to the small-object pool now / most at once.
static RG_PAGES: AtomicU32 = AtomicU32::new(0);
static RG_PAGES_PEAK: AtomicU32 = AtomicU32::new(0);
/// Requests held although the region was short, and critical passes (crate::m94::refusals).
static M153_HARD: AtomicU32 = AtomicU32::new(0);
pub mod m153n {
    pub const HELD: usize = 0;
    pub const HELD_CALM: usize = 1;
    pub const CRITICAL: usize = 2;
    pub const POOL_PAGES: usize = 3;
    pub const MEMO_HELD: usize = 4;
    pub const MEMO_SET: usize = 5;
    pub const REFUSED: usize = 6;
    pub const INPLACE: usize = 7;
}
pub static M153_N: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];
static SHARE_PEAK: AtomicUsize = AtomicUsize::new(0);

fn calm(r: &Region) -> bool {
    r.free_bytes() >= CALM_FREE && r.largest_free() >= CALM_GAP
}
/// Region bytes lent to requests below 64 KiB now.
pub fn shared_live() -> usize {
    SM_LIVE.load(Relaxed) + SLAB_LIVE_SLABS.load(Relaxed) as usize * SLAB_SIZE as usize + RG_PAGES.load(Relaxed) as usize * crate::m124pool::PAGE
}
/// What the pressure controller counts of the held requests.
pub fn m153_hard() -> u32 {
    M153_HARD.load(Relaxed)
}
/// [lent now, most lent, pool pages now, most pool pages, slabs now, most slabs]
pub fn m153_live() -> [usize; 6] {
    [shared_live(), SHARE_PEAK.load(Relaxed), RG_PAGES.load(Relaxed) as usize, RG_PAGES_PEAK.load(Relaxed) as usize,
     SLAB_LIVE_SLABS.load(Relaxed) as usize, SLAB_PEAK.load(Relaxed) as usize]
}

/// One request below 64 KiB from the region's gaps (see M153_SHARE).
#[cold]
#[inline(never)]
unsafe fn shared(l: Layout, zero: bool, critical: bool) -> *mut u8 {
    let refuse = |i: usize| {
        SM_REFUSED[i].fetch_add(1, Relaxed);
        M153_N[m153n::REFUSED].fetch_add(1, Relaxed);
        LAST_OVF.store(crate::m100::OVF_TIER_SMALL | i, Relaxed);
        std::ptr::null_mut()
    };
    if !SMALL_ON.load(Relaxed) || !OVF_ON.load(Relaxed) || !ON.load(Acquire) {
        return refuse(6);
    }
    if l.align() > ALIGN as usize {
        return refuse(1);
    }
    let size = l.size().max(1) as u32;
    let (keep, stop) = if critical { (u32::MAX, CRITICAL_TABLE_STOP) } else { (SMALL_KEEP_LARGEST, SMALL_TABLE_STOP) };
    let spare = if critical { LEND_SPARE_CRITICAL } else { LEND_SPARE };
    let mut slab = false;
    let mut c = true;
    let mut got = None;
    if size as usize <= SLAB2_LIMIT && SLAB_ON.load(Relaxed) {
        let block = slab_class(size, l.align() as u32);
        let grow = critical || shared_live() + SLAB_SIZE as usize <= SHARE_MAX;
        got = with(|r, _| {
            // SAFETY: inside the critical section
            let t = unsafe { &mut *SLABS.0.get() };
            let a = slab_get(t, r, block, grow && r.may_lend(spare), keep, stop);
            c = calm(r);
            a
        });
        slab = got.is_some();
    }
    if got.is_none() {
        if !critical && shared_live() + size as usize > SHARE_MAX {
            return refuse(2);
        }
        match with(|r, _| {
            if !r.may_lend(spare) {
                return Err(SmallRefusal::Table);
            }
            r.alloc_in_gap(size, keep, stop).map(|a| (a, calm(r)))
        }) {
            Ok((a, k)) => {
                got = Some(a);
                c = k;
            }
            Err(SmallRefusal::NoGap) => return refuse(3),
            Err(SmallRefusal::Table) => return refuse(4),
            Err(SmallRefusal::LastLargeGap) => return refuse(5),
        }
    }
    let Some(a) = got else { return refuse(3) };
    let p = (BASE.load(Relaxed) + a as usize) as *mut u8;
    if zero {
        unsafe { std::ptr::write_bytes(p, 0, l.size()) };
    }
    SM_N.fetch_add(1, Relaxed);
    SM_BYTES.fetch_add(l.size(), Relaxed);
    if l.size() < SMALL_MIN {
        TINY_N.fetch_add(1, Relaxed);
        TINY_BYTES.fetch_add(l.size(), Relaxed);
    }
    if slab {
        SLAB_N.fetch_add(1, Relaxed);
    } else if small_tier(&l) {
        let live = SM_LIVE.fetch_add(l.size(), Relaxed) + l.size();
        SM_PEAK.fetch_max(live, Relaxed);
    }
    SHARE_PEAK.fetch_max(shared_live(), Relaxed);
    M153_N[m153n::HELD].fetch_add(1, Relaxed);
    if c && !critical {
        M153_N[m153n::HELD_CALM].fetch_add(1, Relaxed);
    } else {
        M153_HARD.fetch_add(1, Relaxed);
    }
    p
}

/// Mission 153 (B6): the smallest size newlib refused since it last had memory back (usize::MAX = none), and the bytes
/// freed to it since. A request of that size or more goes to the region first; if the region declines, newlib is asked as
/// always: nothing is ever refused because of this note. Progress = as many bytes freed to newlib as were refused.
/// (Physical FATAL of beta 1.52: 2,735 of 3,121 sbrk calls had failed.) m153-memo-off.txt = every request asks newlib first.
pub static M153_MEMO: AtomicBool = AtomicBool::new(true);
static MEMO: AtomicUsize = AtomicUsize::new(usize::MAX);
static MEMO_FREED: AtomicUsize = AtomicUsize::new(0);
#[inline]
fn memo_hopeless(size: usize) -> bool {
    size >= MEMO.load(Relaxed)
}
#[cold]
fn memo_note(size: usize) {
    if M153_MEMO.load(Relaxed) && M153_SHARE.load(Relaxed) {
        MEMO.fetch_min(size, Relaxed);
        MEMO_FREED.store(0, Relaxed);
        M153_N[m153n::MEMO_SET].fetch_add(1, Relaxed);
    }
}
/// `size` bytes went back to newlib.
#[inline]
fn memo_freed(size: usize) {
    let m = MEMO.load(Relaxed);
    if m != usize::MAX && MEMO_FREED.fetch_add(size, Relaxed) + size >= m {
        MEMO.store(usize::MAX, Relaxed);
    }
}
/// Memory went back by another way (a trim, the end of a game).
pub fn m153_memo_clear() {
    MEMO.store(usize::MAX, Relaxed);
}

/// Largest request served from slabs, and the block size for `n` bytes: 16-byte steps to 256, then four steps per
/// doubling (at most a fifth of a block unused); blocks above 256 bytes are multiples of 64, so aligned to 32.
pub const SLAB2_LIMIT: usize = 8 << 10;
fn slab_class(n: u32, align: u32) -> u32 {
    if n <= 256 {
        return ((n + 15) & !15).next_multiple_of(align.max(16));
    }
    let k = 31 - (n - 1).leading_zeros();
    let step = 1u32 << (k - 2);
    (n + step - 1) & !(step - 1)
}
/// A block of class `block`: from the slab with room at the highest address (the region gives memory back at its low
/// end), else from a new slab (`grow`).
fn slab_get(t: &mut Slabs2, r: &mut Region, block: u32, grow: bool, keep: u32, stop: usize) -> Option<u32> {
    let base = BASE.load(Relaxed);
    for e in t.s[..t.n].iter_mut().rev() {
        if e.block == block && let Some(a) = slab_take(e, base) {
            return Some(a);
        }
    }
    if !grow || t.n == SLAB_MAX {
        return None;
    }
    let start = r.alloc_in_gap(SLAB_SIZE, keep, stop).ok()?;
    let i = t.s[..t.n].partition_point(|e| e.start < start);
    t.s.copy_within(i..t.n, i + 1);
    t.s[i] = Slab { start, block, live: 0, bump: 0, free: SLAB_NONE };
    t.n += 1;
    SLAB_TAKEN.fetch_add(1, Relaxed);
    let n = SLAB_LIVE_SLABS.fetch_add(1, Relaxed) + 1;
    SLAB_PEAK.fetch_max(n, Relaxed);
    slab_take(&mut t.s[i], base)
}
/// Index of the slab holding region address `a`.
fn slab_find(t: &Slabs2, a: u32) -> Option<usize> {
    let i = t.s[..t.n].partition_point(|e| e.start <= a);
    (i > 0 && a < t.s[i - 1].start + SLAB_SIZE).then(|| i - 1)
}
/// Block size of `p` when it is a slab block.
#[cold]
#[inline(never)]
fn slab_block(p: *mut u8) -> Option<usize> {
    let a = (p as usize - BASE.load(Relaxed)) as u32;
    // SAFETY: inside the critical section
    with(|_, _| unsafe { let t = &*SLABS.0.get(); slab_find(t, a).map(|i| t.s[i].block as usize) })
}

// ------------------------------------------------------------------------------------------ Mission 116 slab tier
/// Mission 116 (G10): newlib refusals below TINY_MIN bytes (AVM1 objects, strings, small Vecs: the SM63 attract-demo
/// FATAL was a 168-byte request while the region had ~6 MB free and newlib had no piece left) are served from slabs:
/// 64 KiB region blocks taken only from existing gaps (alloc_in_gap: same keep-largest and table-stop rules as the small
/// tier), each cut into blocks of one 16-byte size class (16..256 B, 16-byte aligned; slabs start 32-byte aligned). A
/// freed block goes on its slab's free list (intrusive, inside the freed block); a slab whose last block is freed goes
/// back to the region at once. At most SLAB_MAX slabs (3 MiB) live. The table is a static touched only inside the
/// region's critical section (no allocation). Every request reaching it was refused by newlib first. Off switch:
/// sd:/wiiflash/m116-slab-off.txt / m116-off.txt = M115 (refused below 256 B).
pub const SLAB_SIZE: u32 = 64 << 10;
/// (Mission 153: 192 entries = the 12 MiB of SHARE_MAX, kept in address order; the M116 limit of 48 with m153-share-off.txt)
pub const SLAB_MAX: usize = 192;
const SLAB_MAX_M116: usize = 48;
const SLAB_NONE: u32 = u32::MAX;
static SLAB_ON: AtomicBool = AtomicBool::new(true);
pub fn set_slab(on: bool) {
    SLAB_ON.store(on, Relaxed);
}
static SLAB_N: AtomicU32 = AtomicU32::new(0);
static SLAB_TAKEN: AtomicU32 = AtomicU32::new(0);
static SLAB_RETURNED: AtomicU32 = AtomicU32::new(0);
static SLAB_REFUSED: AtomicU32 = AtomicU32::new(0);
static SLAB_LIVE_SLABS: AtomicU32 = AtomicU32::new(0);
static SLAB_PEAK: AtomicU32 = AtomicU32::new(0);
/// Mission 116: (blocks served, slabs taken, slabs returned, refusals, live slabs, peak live slabs).
pub fn slab_stats() -> (u32, u32, u32, u32, u32, u32) {
    (SLAB_N.load(Relaxed), SLAB_TAKEN.load(Relaxed), SLAB_RETURNED.load(Relaxed), SLAB_REFUSED.load(Relaxed),
     SLAB_LIVE_SLABS.load(Relaxed), SLAB_PEAK.load(Relaxed))
}

#[derive(Clone, Copy)]
struct Slab {
    /// region address of the slab (SLAB_NONE = unused entry)
    start: u32,
    /// block size (16..256, multiple of 16)
    block: u32,
    /// blocks handed out now
    live: u32,
    /// blocks never handed out yet start at `start + bump`
    bump: u32,
    /// free list head (region address of a freed block; its first 4 bytes hold the next one)
    free: u32,
}
struct Slabs2 {
    s: [Slab; SLAB_MAX],
    n: usize,
}
struct Slabs(UnsafeCell<Slabs2>);
// SAFETY: only touched inside the region's critical section (`with`).
unsafe impl Sync for Slabs {}
static SLABS: Slabs = Slabs(UnsafeCell::new(Slabs2 { s: [Slab { start: SLAB_NONE, block: 0, live: 0, bump: 0, free: SLAB_NONE }; SLAB_MAX], n: 0 }));

/// Takes one block from `e` (free list first, then never-used space).
fn slab_take(e: &mut Slab, base: usize) -> Option<u32> {
    if e.free != SLAB_NONE {
        let a = e.free;
        // SAFETY: a freed block of this slab; its first 4 bytes hold the next free block
        e.free = unsafe { std::ptr::read((base + a as usize) as *const u32) };
        e.live += 1;
        Some(a)
    } else if e.bump + e.block <= SLAB_SIZE {
        let a = e.start + e.bump;
        e.bump += e.block;
        e.live += 1;
        Some(a)
    } else {
        None
    }
}

#[cold]
#[inline(never)]
unsafe fn slab_alloc(l: Layout, zero: bool) -> *mut u8 {
    if l.align() > 16 || !ON.load(Acquire) {
        SLAB_REFUSED.fetch_add(1, Relaxed);
        return std::ptr::null_mut();
    }
    let block = ((l.size().max(1) + 15) & !15) as u32;
    let base = BASE.load(Relaxed);
    let got = with(|r, _| {
        // SAFETY: inside the critical section
        let t = unsafe { &mut *SLABS.0.get() };
        let grow = t.n < SLAB_MAX_M116;
        slab_get(t, r, block, grow, SMALL_KEEP_LARGEST, SMALL_TABLE_STOP)
    });
    match got {
        Some(a) => {
            let p = (base + a as usize) as *mut u8;
            if zero {
                unsafe { std::ptr::write_bytes(p, 0, l.size()) };
            }
            SLAB_N.fetch_add(1, Relaxed);
            p
        }
        None => {
            SLAB_REFUSED.fetch_add(1, Relaxed);
            std::ptr::null_mut()
        }
    }
}

/// Frees `p` if it is a slab block (true); false = not a slab block (the caller frees it as before).
#[cold]
#[inline(never)]
unsafe fn slab_free(p: *mut u8) -> bool {
    let base = BASE.load(Relaxed);
    let a = (p as usize - base) as u32;
    with(|r, h| {
        // SAFETY: inside the critical section
        let t = unsafe { &mut *SLABS.0.get() };
        let Some(i) = slab_find(t, a) else { return false };
        let e = &mut t.s[i];
        debug_assert!((a - e.start) % e.block == 0 && e.live > 0);
        e.live -= 1;
        if e.live == 0 {
            let start = e.start;
            t.s.copy_within(i + 1..t.n, i);
            t.n -= 1;
            r.free(start, SLAB_SIZE, &mut HookArena(h));
            SLAB_RETURNED.fetch_add(1, Relaxed);
            SLAB_LIVE_SLABS.fetch_sub(1, Relaxed);
        } else {
            // SAFETY: the block is ours again; its first 4 bytes hold the list link (blocks are >= 16 B, aligned)
            unsafe { std::ptr::write(p as *mut u32, e.free) };
            e.free = a;
        }
        true
    })
}

/// Mission 94: (blocks held, bytes held cumulative, live bytes now, live peak, refusals by reason: below 16 KiB,
/// over-aligned, cap, no gap, table, last large gap, tier off).
pub fn small_stats() -> (u32, usize, usize, usize, [u32; SMR_N]) {
    (SM_N.load(Relaxed), SM_BYTES.load(Relaxed), SM_LIVE.load(Relaxed), SM_PEAK.load(Relaxed),
     std::array::from_fn(|i| SM_REFUSED[i].load(Relaxed)))
}

/// Mission 92: (blocks moved to the region after a newlib refusal, their bytes, the largest, region refusals too).
pub fn overflow_stats() -> (u32, usize, u32, u32) {
    (OVF_N.load(Relaxed), OVF_BYTES.load(Relaxed), OVF_MAX.load(Relaxed), OVF_DECLINED.load(Relaxed))
}

/// # Safety
/// As `GlobalAlloc::dealloc`.
#[inline]
pub unsafe fn dealloc(p: *mut u8, l: Layout) {
    #[cfg(windows)]
    if crate::m101_trace::take_dealloc(p) {
        return; // Mission 101 (PC trace): the traced SWF body's own VirtualAlloc region
    }
    if unsafe { crate::m124pool::free(p, l.size(), pool_page_free) } {
        return;
    }
    if owns(p) {
        // Mission 116 (G10): a slab block (only blocks below TINY_MIN can be; the table says for sure)
        // (Mission 153: up to SLAB2_LIMIT)
        if l.size() <= SLAB2_LIMIT && SLAB_LIVE_SLABS.load(Relaxed) != 0 && unsafe { slab_free(p) } {
            return;
        }
        if small_tier(&l) {
            SM_LIVE.fetch_sub(l.size(), Relaxed);
        }
        let a = (p as usize - BASE.load(Relaxed)) as u32;
        with(|r, h| r.free(a, l.size() as u32, &mut HookArena(h)));
        return;
    }
    unsafe { sys::dealloc(p, l) };
    memo_freed(l.size());
}

/// # Safety
/// As `GlobalAlloc::realloc`.
#[inline]
pub unsafe fn realloc(p: *mut u8, l: Layout, new: usize) -> *mut u8 {
    #[cfg(windows)]
    if let Some(q) = crate::m101_trace::take_realloc(p, &l, new) {
        return q;
    }
    // Mission 124 (D): a pool block stays where it is while the new size fits its block; else move (alloc, copy, free)
    if let Some(block) = crate::m124pool::owns(p, l.size()) {
        if new <= block && new <= crate::m124pool::MAX_LIMIT && (new * 2 > block || new < 8) {
            crate::m124pool::note_resize(l.size(), new);
            return p;
        }
        let nl = unsafe { Layout::from_size_align_unchecked(new, l.align()) };
        let q = unsafe { alloc(nl, false) };
        if !q.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(p, q, l.size().min(new));
                dealloc(p, l);
            }
        }
        return q;
    }
    // Mission 153: a slab block stays while the new size fits it (and uses more than half of it)
    if l.size() <= SLAB2_LIMIT && new <= SLAB2_LIMIT && SLAB_LIVE_SLABS.load(Relaxed) != 0 && owns(p)
        && let Some(b) = slab_block(p) && new <= b && new * 2 > b
    {
        M153_N[m153n::INPLACE].fetch_add(1, Relaxed);
        return p;
    }
    if owns(p) || wants(&l, new) {
        // region involved: allocate, copy, free (what std does for over-aligned layouts anyway)
        let nl = unsafe { Layout::from_size_align_unchecked(new, l.align()) };
        let q = unsafe { alloc(nl, false) };
        if !q.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(p, q, l.size().min(new));
                dealloc(p, l);
            }
        }
        return q;
    }
    let q = unsafe { sys::realloc(p, l, new) };
    if q.is_null() && new > l.size() {
        // Mission 92: newlib could not grow it (p is still valid): move it into the region if that has room.
        let nl = unsafe { Layout::from_size_align_unchecked(new, l.align()) };
        memo_note(new);
        let r = unsafe { if M153_SHARE.load(Relaxed) { rescue(nl, false) } else { overflow(nl, false) } };
        if !r.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(p, r, l.size());
                sys::dealloc(p, l);
            }
        }
        return r;
    }
    q
}

/// Mission 58: adopt downward Arena2Hi moves (default on; off = M57 behaviour). Safe to call at any time.
pub fn set_adopt(on: bool) {
    if ON.load(Acquire) {
        with(|r, _| r.adopt = on);
    }
}

/// Diagnostics: [span, live, blocks, free bytes, free blocks, largest free, peak span, allocs, frees,
/// fallback arena-moved, no-room, cap, table, returned, lost, largest declined request, foreign bytes (M58),
/// adopted moves (M58)]; zeros when not installed.
pub fn stats() -> [u64; 18] {
    if !ON.load(Acquire) {
        return [0; 18];
    }
    with(|r, _| {
        [r.span() as u64, r.live as u64, r.blocks as u64, r.free_bytes(), r.free_count() as u64, r.largest_free() as u64,
         r.peak_span as u64, r.allocs, r.frees, r.fallbacks[0], r.fallbacks[1], r.fallbacks[2], r.fallbacks[3], r.returned,
         r.lost, DECLINED_MAX.load(Relaxed) as u64, r.foreign, r.adopted]
    })
}

/// Mission 141 (A2 census): [lo, hi, lowest live block address (0 = empty), live, blocks, free bytes inside]. The
/// region can give memory back to newlib only down to its lowest live block: everything below that block's end and
/// above newlib's top is the "arena left" part of the largest obtainable block.
pub fn m141_census() -> [u32; 6] {
    if !ON.load(Acquire) {
        return [0; 6];
    }
    with(|r, _| {
        let mut f = [(0u32, 0u32); 1];
        let n = r.free_spans(&mut f);
        let lowest = if r.blocks == 0 { 0 } else if n == 1 && f[0].0 == r.lo { f[0].0 + f[0].1 } else { r.lo };
        [r.lo, r.hi, lowest, r.live, r.blocks, r.free_bytes().min(u32::MAX as u64) as u32]
    })
}

/// One report line (Performance report, PC harness).
pub fn report_line() -> String {
    let s = stats();
    if !installed() {
        return "M57 GX DMA region: not installed".to_string();
    }
    format!(
        "M57 GX DMA region (32-byte aligned blocks >= {} KiB): {} blocks, live {} KiB | span {} KiB (peak {}) | free inside {} KiB in {} (largest {} KiB) | allocs {} frees {} | to newlib: arena moved {} no room {} cap {} table {} (largest {} KiB) | returned {} KiB | lost {} KiB | M58 adopted arena moves {} (foreign {} KiB)",
        MIN / 1024, s[2], s[1] / 1024, s[0] / 1024, s[6] / 1024, s[3] / 1024, s[4], s[5] / 1024, s[7], s[8], s[9], s[10], s[11], s[12],
        s[15] / 1024, s[13] / 1024, s[14] / 1024, s[17], s[16] / 1024)
        + &{
            let o = overflow_stats();
            format!(" | M92 overflow (newlib refused, region held): {} blocks {} KiB, largest {} KiB, region refused too {}", o.0, o.1 / 1024, o.2 / 1024, o.3)
        }
        + &{
            let (n, b, live, peak, r) = small_stats();
            format!(" | M94 small tier ({}-{} KiB): {} blocks {} KiB, live {} KiB (peak {}) | refused: below {} KiB {}, over-aligned {}, cap {}, no gap {}, table {}, last large gap {}, tier off {}",
                SMALL_MIN / 1024, OVERFLOW_MIN / 1024, n, b / 1024, live / 1024, peak / 1024, SMALL_MIN / 1024, r[0], r[1], r[2], r[3], r[4], r[5], r[6])
        }
}

// ------------------------------------------------------------------------------------- PC simulated arena
/// PC harness only: run the region against a buffer of `bytes` reserved from the system allocator, so that the PC
/// exercises the same placement code as the Wii (pixels must not change). The buffer's start plays Arena2Lo (fixed),
/// its end the initial Arena2Hi.
#[cfg(not(target_os = "rvl-ios"))]
pub fn install_pc_simulation(bytes: usize) -> bool {
    static PC_HI: AtomicU32 = AtomicU32::new(0);
    static PC_LOCK: AtomicBool = AtomicBool::new(false);
    let bytes = bytes.min(1 << 30) & !(ALIGN as usize - 1);
    let Ok(l) = Layout::from_size_align(bytes, 4096) else { return false };
    let p = unsafe { System.alloc(l) };
    if p.is_null() {
        return false;
    }
    PC_HI.store(bytes as u32, Relaxed);
    let hooks = Hooks {
        arena_lo: || 0,
        arena_hi: || PC_HI.load(Relaxed),
        set_arena_hi: |v| PC_HI.store(v, Relaxed),
        enter: || {
            while PC_LOCK.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
                std::hint::spin_loop();
            }
            0
        },
        exit: |_| PC_LOCK.store(false, Release),
    };
    unsafe { install(hooks, p as usize) };
    true
}

// Mission 106 (O5): only in the separate `region-tests` test binary (own process, one thread): the region hook is global,
// so concurrent tests in the same process allocated into (and freed out of) the simulated region (M105 O5 flake).
#[cfg(all(test, feature = "region-tests"))]
mod m92_overflow_tests {
    use super::*;
    /// The region is global: tests that use it run one at a time.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    /// Mission 153: these tests describe the 1.52 tiers (now the m153-share-off path).
    struct Old152(bool, bool);
    impl Old152 {
        fn on() -> Self {
            Self(M153_SHARE.swap(false, Relaxed), M153_MEMO.swap(false, Relaxed))
        }
    }
    impl Drop for Old152 {
        fn drop(&mut self) {
            M153_SHARE.store(self.0, Relaxed);
            M153_MEMO.store(self.1, Relaxed);
        }
    }

    #[test]
    fn m94_small_tier_holds_refused_small_blocks_in_existing_gaps() {
        let _l = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _old = Old152::on();
        if !installed() {
            assert!(install_pc_simulation(8 << 20));
        }
        set_small_overflow(true);
        let l32 = |n: usize| Layout::from_size_align(n, 32).unwrap();
        // three region blocks; free the middle one: a 256 KiB gap (below the 512 KiB kept-gap size)
        let (a, b, c) = unsafe { (alloc(l32(256 << 10), false), alloc(l32(256 << 10), false), alloc(l32(256 << 10), false)) };
        assert!(owns(a) && owns(b) && owns(c));
        unsafe { dealloc(b, l32(256 << 10)) };
        let (n0, _, live0, _, r0) = small_stats();
        // alignments 4, 8 (zeroed) and 32; the M93 SM63 size first
        let la = Layout::from_size_align(43_380, 4).unwrap();
        let pa = unsafe { overflow(la, false) };
        assert!(!pa.is_null() && owns(pa) && pa as usize % 4 == 0);
        unsafe { std::ptr::write_bytes(pa, 0xAB, la.size()) };
        let lb = Layout::from_size_align(30_000, 8).unwrap();
        let pb = unsafe { overflow(lb, true) };
        assert!(!pb.is_null() && owns(pb) && pb as usize % 8 == 0);
        assert!(unsafe { std::slice::from_raw_parts(pb, lb.size()) }.iter().all(|&v| v == 0));
        let lc = Layout::from_size_align(20_000, 32).unwrap();
        let pc = unsafe { overflow(lc, false) };
        assert!(!pc.is_null() && owns(pc) && pc as usize % 32 == 0);
        // no overlap between the three
        let mut v = [(pa as usize, la.size()), (pb as usize, lb.size()), (pc as usize, lc.size())];
        v.sort();
        assert!(v.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0));
        let (n1, _, live1, _, _) = small_stats();
        assert_eq!(n1 - n0, 3);
        assert_eq!(live1 - live0, la.size() + lb.size() + lc.size());
        // refused: below 16 KiB (Mission 96: only with the M96 tiny tier off = M95 rule), over-aligned
        set_tiny(false);
        assert!(unsafe { overflow(Layout::from_size_align(8 << 10, 4).unwrap(), false) }.is_null());
        set_tiny(true);
        assert!(unsafe { overflow(Layout::from_size_align(20_000, 64).unwrap(), false) }.is_null());
        let r1 = small_stats().4;
        assert_eq!((r1[0] - r0[0], r1[1] - r0[1]), (1, 1));
        // realloc moves a tier block out (bytes kept) and its live bytes leave the tier account
        let q = unsafe { realloc(pa, la, 50_000) };
        assert!(!q.is_null() && !owns(q));
        assert!(unsafe { std::slice::from_raw_parts(q, la.size()) }.iter().all(|&v| v == 0xAB));
        unsafe { System.dealloc(q, Layout::from_size_align(50_000, 4).unwrap()) };
        unsafe { dealloc(pb, lb) };
        unsafe { dealloc(pc, lc) };
        assert_eq!(small_stats().2, live0);
        // switched off = M93: declined
        set_small_overflow(false);
        assert!(unsafe { overflow(la, false) }.is_null());
        set_small_overflow(true);
        unsafe { dealloc(a, l32(256 << 10)) };
        unsafe { dealloc(c, l32(256 << 10)) };
    }

    /// Mission 96: refusals of 256 B .. 16 KiB are held in existing gaps (the M95 SM63 FATAL size first); 255 B is
    /// refused; zeroing, alignment, no overlap, realloc out of the region, free back; tier off = M95 (refused).
    #[test]
    fn m96_tiny_tier_holds_refused_requests_below_16k() {
        let _l = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _old = Old152::on();
        if !installed() {
            assert!(install_pc_simulation(8 << 20));
        }
        set_small_overflow(true);
        set_tiny(true);
        let l32 = |n: usize| Layout::from_size_align(n, 32).unwrap();
        let (a, b, c) = unsafe { (alloc(l32(256 << 10), false), alloc(l32(256 << 10), false), alloc(l32(256 << 10), false)) };
        unsafe { dealloc(b, l32(256 << 10)) };
        let (t0, tb0) = tiny_stats();
        let (_, _, live0, _, r0) = small_stats();
        let sizes = [(9_632usize, 8usize, false), (256, 4, true), (4_000, 1, false), (16_383, 32, true)];
        let mut got = Vec::new();
        for &(n, al, z) in &sizes {
            let l = Layout::from_size_align(n, al).unwrap();
            let p = unsafe { overflow(l, z) };
            assert!(!p.is_null() && owns(p) && p as usize % al == 0, "{n}");
            if z {
                assert!(unsafe { std::slice::from_raw_parts(p, n) }.iter().all(|&v| v == 0));
            }
            unsafe { std::ptr::write_bytes(p, 0x5A, n) };
            got.push((p, l));
        }
        let mut v: Vec<(usize, usize)> = got.iter().map(|(p, l)| (*p as usize, l.size())).collect();
        v.sort();
        assert!(v.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0));
        let (t1, tb1) = tiny_stats();
        assert_eq!((t1 - t0, tb1 - tb0), (4, sizes.iter().map(|s| s.0).sum::<usize>()));
        assert_eq!(small_stats().2 - live0, sizes.iter().map(|s| s.0).sum::<usize>());
        // 255 B: below TINY_MIN, refused (counted under "below the minimum") when the M116 slab tier is off
        set_slab(false);
        assert!(unsafe { overflow(Layout::from_size_align(255, 4).unwrap(), false) }.is_null());
        set_slab(true);
        assert_eq!(small_stats().4[0] - r0[0], 1);
        // realloc of a held block to a size newlib serves: moves out with its bytes, tier account drops it
        let (p0, l0) = got.remove(0);
        let q = unsafe { realloc(p0, l0, 20_000) };
        assert!(!q.is_null() && !owns(q));
        assert!(unsafe { std::slice::from_raw_parts(q, l0.size()) }.iter().all(|&v| v == 0x5A));
        unsafe { System.dealloc(q, Layout::from_size_align(20_000, 8).unwrap()) };
        for (p, l) in got {
            unsafe { dealloc(p, l) };
        }
        assert_eq!(small_stats().2, live0);
        // M95 rule (tier off): the FATAL size is refused again
        set_tiny(false);
        assert!(unsafe { overflow(Layout::from_size_align(9_632, 8).unwrap(), false) }.is_null());
        set_tiny(true);
        unsafe { dealloc(a, l32(256 << 10)) };
        unsafe { dealloc(c, l32(256 << 10)) };
    }

    /// Mission 116 (G10): refusals below 256 B come from region slabs: classes, alignment, zeroing, no overlap, reuse of
    /// freed blocks, slab returned when empty, realloc out, switch off = refused (M115).
    #[test]
    fn m116_slab_tier_serves_refused_tiny_requests() {
        let _l = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _old = Old152::on();
        if !installed() {
            assert!(install_pc_simulation(8 << 20));
        }
        set_small_overflow(true);
        set_tiny(true);
        set_slab(true);
        let l32 = |n: usize| Layout::from_size_align(n, 32).unwrap();
        // a 1 MiB gap (the slab may not cut the last gap of >= 512 KiB below that size, so a second big gap exists)
        let a = unsafe { alloc(l32(1 << 20), false) };
        let b = unsafe { alloc(l32(64 << 10), false) };
        let c = unsafe { alloc(l32(2 << 20), false) };
        let d = unsafe { alloc(l32(64 << 10), false) };
        assert!([a, b, c, d].iter().all(|&p| owns(p)));
        unsafe { dealloc(a, l32(1 << 20)) };
        unsafe { dealloc(c, l32(2 << 20)) };
        let s0 = slab_stats();
        let mut got = Vec::new();
        for i in 0..5000usize {
            let n = [1usize, 24, 100, 168, 255][(i / 5) % 5];
            let al = [1usize, 2, 4, 8, 16][i % 5];
            let l = Layout::from_size_align(n, al).unwrap();
            let z = i % 3 == 0;
            let p = unsafe { overflow(l, z) };
            assert!(!p.is_null() && owns(p) && p as usize % al == 0, "{i} {n}");
            if z {
                assert!(unsafe { std::slice::from_raw_parts(p, n) }.iter().all(|&v| v == 0));
            }
            unsafe { std::ptr::write_bytes(p, (i % 251) as u8, n) };
            got.push((p, l, (i % 251) as u8));
        }
        let mut v: Vec<(usize, usize)> = got.iter().map(|(p, l, _)| (*p as usize, l.size())).collect();
        v.sort();
        assert!(v.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0), "overlap");
        assert!(got.iter().all(|(p, l, b)| unsafe { std::slice::from_raw_parts(*p, l.size()) }.iter().all(|v| v == b)));
        let s1 = slab_stats();
        assert_eq!(s1.0 - s0.0, 5000);
        assert!(s1.4 > s0.4);
        // over-aligned: refused
        assert!(unsafe { overflow(Layout::from_size_align(64, 32).unwrap(), false) }.is_null());
        // free every other block, allocate again: freed blocks are reused (no new slab)
        let taken = slab_stats().1;
        let mut keep = Vec::new();
        for (i, (p, l, b)) in got.into_iter().enumerate() {
            if i % 2 == 0 {
                unsafe { dealloc(p, l) }
            } else {
                keep.push((p, l, b))
            }
        }
        let mut again = Vec::new();
        for (_, l, _) in keep.iter().take(1000) {
            let p = unsafe { overflow(*l, false) };
            assert!(!p.is_null());
            again.push((p, *l));
        }
        assert_eq!(slab_stats().1, taken);
        assert!(keep.iter().all(|(p, l, b)| unsafe { std::slice::from_raw_parts(*p, l.size()) }.iter().all(|v| v == b)));
        // realloc out of a slab keeps the bytes
        let (p0, l0, b0) = keep.remove(0);
        let q = unsafe { realloc(p0, l0, 20_000) };
        assert!(!q.is_null() && !owns(q));
        assert!(unsafe { std::slice::from_raw_parts(q, l0.size()) }.iter().all(|&v| v == b0));
        unsafe { System.dealloc(q, Layout::from_size_align(20_000, l0.align()).unwrap()) };
        for (p, l, _) in keep {
            unsafe { dealloc(p, l) }
        }
        for (p, l) in again {
            unsafe { dealloc(p, l) }
        }
        let s2 = slab_stats();
        assert_eq!(s2.4, s0.4, "every slab returned");
        assert_eq!(s2.2 - s0.2, s2.1 - s0.1);
        // off = M115: refused
        set_slab(false);
        assert!(unsafe { overflow(Layout::from_size_align(100, 4).unwrap(), false) }.is_null());
        set_slab(true);
        unsafe { dealloc(b, l32(64 << 10)) };
        unsafe { dealloc(d, l32(64 << 10)) };
    }

    #[test]
    fn m94_small_tier_live_cap() {
        let _l = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _old = Old152::on();
        if !installed() {
            assert!(install_pc_simulation(8 << 20));
        }
        set_small_overflow(true);
        let l32 = |n: usize| Layout::from_size_align(n, 32).unwrap();
        // two 3 MiB gaps (each stays above 512 KiB: the cap is what refuses)
        let blocks: Vec<*mut u8> = (0..4).map(|i| unsafe { alloc(l32(if i % 2 == 0 { 3 << 20 } else { 64 << 10 }), false) }).collect();
        assert!(blocks.iter().all(|&p| owns(p)));
        unsafe { dealloc(blocks[0], l32(3 << 20)) };
        unsafe { dealloc(blocks[2], l32(3 << 20)) };
        let r0 = small_stats().4[2];
        let live0 = small_stats().2;
        let l = Layout::from_size_align(60_000, 4).unwrap();
        let mut held = Vec::new();
        loop {
            let p = unsafe { overflow(l, false) };
            if p.is_null() {
                break;
            }
            held.push(p);
            assert!(held.len() < 100);
        }
        assert_eq!(held.len(), (SMALL_CAP - live0) / 60_000);
        assert_eq!(small_stats().4[2] - r0, 1);
        for p in held {
            unsafe { dealloc(p, l) };
        }
        unsafe { dealloc(blocks[1], l32(64 << 10)) };
        unsafe { dealloc(blocks[3], l32(64 << 10)) };
    }

    #[test]
    fn m92_overflow_holds_refused_large_blocks_in_the_region() {
        let _l = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // not installed / small / over-aligned: declined (null), nothing counted as held
        let n0 = overflow_stats().0;
        if !installed() {
            assert!(unsafe { overflow(Layout::from_size_align(256 << 10, 1).unwrap(), false) }.is_null());
            assert!(install_pc_simulation(8 << 20));
        }
        set_small_overflow(false); // Mission 94: the small tier would hold it if a gap existed; this is the M92 rule
        assert!(unsafe { overflow(Layout::from_size_align(OVERFLOW_MIN - 1, 1).unwrap(), false) }.is_null());
        set_small_overflow(true);
        assert!(unsafe { overflow(Layout::from_size_align(256 << 10, 64).unwrap(), false) }.is_null());
        // a byte-aligned 2,377,700 B request (the M91 SSF failure size) fits: region block, zeroed when asked
        let l = Layout::from_size_align(2_377_700, 1).unwrap();
        let p = unsafe { overflow(l, true) };
        assert!(!p.is_null() && owns(p));
        assert!(unsafe { std::slice::from_raw_parts(p, l.size()) }.iter().all(|&b| b == 0));
        assert!(overflow_stats().0 > n0);
        // freeing goes back to the region (address-based ownership), realloc moves it with its bytes
        unsafe { p.write(42) };
        let q = unsafe { realloc(p, l, 3 << 20) };
        assert!(!q.is_null() && unsafe { q.read() } == 42);
        unsafe { dealloc(q, Layout::from_size_align(3 << 20, 1).unwrap()) };
        // switched off = M91: declined
        set_overflow(false);
        assert!(unsafe { overflow(l, false) }.is_null());
        set_overflow(true);
    }
}

/// Mission 115: newlib's malloc. On the Wii it is System; on the PC it is the Wii memory model when
/// WIIFLASH_M115_MODEL is set (src/wiimodel.rs), else the PC allocator.
mod sys {
    use std::alloc::Layout;
    #[cfg(target_os = "rvl-ios")]
    use std::alloc::{GlobalAlloc, System};
    #[inline]
    pub unsafe fn alloc(l: Layout, zero: bool) -> *mut u8 {
        #[cfg(target_os = "rvl-ios")]
        {
            let p = unsafe { if zero { System.alloc_zeroed(l) } else { System.alloc(l) } };
            if crate::m124pool::SITES { crate::m124pool::sites::big(p, l.size()); }
            return p;
        }
        #[cfg(not(target_os = "rvl-ios"))]
        return unsafe { crate::wiimodel::alloc(l, zero) };
    }
    #[inline]
    pub unsafe fn dealloc(p: *mut u8, l: Layout) {
        #[cfg(target_os = "rvl-ios")]
        {
            if crate::m124pool::SITES { crate::m124pool::sites::big_free(p); }
            unsafe { System.dealloc(p, l) };
        }
        #[cfg(not(target_os = "rvl-ios"))]
        unsafe { crate::wiimodel::dealloc(p, l) };
    }
    #[inline]
    pub unsafe fn realloc(p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        #[cfg(target_os = "rvl-ios")]
        {
            let q = unsafe { System.realloc(p, l, new) };
            if crate::m124pool::SITES && !q.is_null() { crate::m124pool::sites::big_free(p); crate::m124pool::sites::big(q, new); }
            return q;
        }
        #[cfg(not(target_os = "rvl-ios"))]
        return unsafe { crate::wiimodel::realloc(p, l, new) };
    }
}
