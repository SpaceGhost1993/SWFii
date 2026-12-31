//! Mission 124 (D): small-object pool in front of newlib's malloc.
//!
//! Why: Dolphin heap walks of Run 3 show ~290,000 in-use chunks of at most 1 KiB spread through the whole newlib heap;
//! each one pins the free space around it, so the largest free block stays small (M123 simulation: 127 KB with the
//! current allocator, 342 KB when the blocks up to 256 B live in a separate pool, 843 KB up to 1 KiB), and every one of
//! them carries newlib's 8-byte chunk header.
//!
//! What: requests of at most `limit()` bytes (configurable 64..1024, default `DEFAULT_LIMIT`) with alignment <= 8 are
//! served from 16 KiB pages that hold blocks of ONE size class each (segregated size classes; 8-byte steps to 128 B,
//! 16 to 256, 32 to 512, 64 to 1024). A page comes from newlib (one ordinary malloc of 16 KiB) and goes back to newlib
//! as soon as its last block is freed (at most `SPARE_MAX` empty pages are kept, for allocate/free bursts). A freed
//! block goes on its page's free list (a 16-bit offset stored inside the freed block). No page header inside the page:
//! the bookkeeping is a fixed static table (no allocation, bounded: `PAGES_MAX` pages = 32 MiB), the pages sorted by
//! address for the ownership test of `free`. Live blocks never move.
//!
//! Safety: every operation runs in a critical section (Wii: interrupts off, as the M57 region and libogc's sbrk; PC: a
//! spin lock). When the pool is off, full (table), or newlib refuses a page, the request goes to newlib exactly as
//! before; `free` of a block that is not in a pool page returns false and the caller frees it as before. Turning the
//! pool off at run time only stops new pool blocks; existing ones are still freed into their pages.
//! Rollback: sd:/wiiflash/m124-allocator-off.txt (m124-off.txt); threshold sd:/wiiflash/m124-pool-<N>.txt.
use std::alloc::Layout;
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};

pub const PAGE: usize = 16 << 10;
pub const PAGES_MAX: usize = 2048;
pub const MAX_LIMIT: usize = 1024;
pub const DEFAULT_LIMIT: usize = 256;
pub const SPARE_MAX: u32 = 4;
const NONE: u16 = u16::MAX;
const NCLASS: usize = 40;

/// The global allocator uses the pool (crate::dmaregion checks this; the pool functions themselves only check the
/// threshold, so tests can drive their own pages without the program's allocations joining in).
pub static ON: AtomicBool = AtomicBool::new(false);
static LIMIT: AtomicUsize = AtomicUsize::new(DEFAULT_LIMIT);

/// Counters: blocks served, blocks freed, pages taken, pages returned, page refusals (newlib had none), table full,
/// live pages, peak pages, live blocks, live bytes requested, empty pages kept.
pub static C: [AtomicU32; 11] = [const { AtomicU32::new(0) }; 11];
pub mod c {
    pub const SERVED: usize = 0;
    pub const FREED: usize = 1;
    pub const PAGES_TAKEN: usize = 2;
    pub const PAGES_RETURNED: usize = 3;
    pub const PAGE_REFUSED: usize = 4;
    pub const TABLE_FULL: usize = 5;
    pub const LIVE_PAGES: usize = 6;
    pub const PEAK_PAGES: usize = 7;
    pub const LIVE_BLOCKS: usize = 8;
    pub const LIVE_BYTES: usize = 9;
    pub const SPARE: usize = 10;
}

/// Switch for the global allocator and the threshold.
pub fn set(on: bool, limit: usize) {
    LIMIT.store(limit.clamp(8, MAX_LIMIT), Relaxed);
    ON.store(on, Release);
}
#[cfg(test)]
fn set_limit(limit: usize) {
    LIMIT.store(limit.clamp(8, MAX_LIMIT), Relaxed);
}
pub fn limit() -> usize {
    LIMIT.load(Relaxed)
}

/// Size class of `n` bytes (n <= MAX_LIMIT): index and block size.
#[inline]
pub fn class(n: usize) -> (usize, usize) {
    let n = n.max(1);
    if n <= 128 {
        let k = (n + 7) >> 3; // 1..16
        (k - 1, k << 3)
    } else if n <= 256 {
        let k = (n - 128 + 15) >> 4; // 1..8
        (15 + k, 128 + (k << 4))
    } else if n <= 512 {
        let k = (n - 256 + 31) >> 5;
        (23 + k, 256 + (k << 5))
    } else {
        let k = (n - 512 + 63) >> 6;
        (31 + k, 512 + (k << 6))
    }
}

#[derive(Clone, Copy)]
struct Page {
    start: usize,
    class: u8,
    block: u16,
    live: u16,
    bump: u16,
    free: u16,
    /// partial list of its class (pages with a free block)
    prev: u16,
    next: u16,
    in_list: bool,
    /// an empty page kept for the next burst
    spare: bool,
    /// Mission 140 (A1): session generation (`GEN`) when the page was taken
    sgen: u16,
    /// Mission 155.1 (B2): 0 = SWFii's own pages, 1 = the running game's
    kind: u8,
}
const EMPTY: Page = Page { start: 0, class: 0, block: 0, live: 0, bump: 0, free: NONE, prev: NONE, next: NONE, in_list: false, spare: false, sgen: 0, kind: 0 };

/// Mission 140 (A1): session generation, stamped on each new page (0 = before the first game; the harness / wii.rs
/// increments it at each game start). Diagnostics only.
pub static GEN: AtomicU32 = AtomicU32::new(0);

/// Mission 155.1 (B2): whose pages small requests come from. Every page used to hold whatever came along, so one string of
/// SWFii itself written while a game ran ("Closed ...", the controls file's name, the saves note) kept a 16 KiB page in
/// the middle of that game's freed heap, and with it 10 to 30 MB in pieces (beta 1.55, physical and Dolphin). Now a
/// game's small blocks have pages of their own (`GAME`); everything else goes to SWFii's pages, made at start-up low in
/// the heap: when no page of the size class has room, a free block of a bigger class is taken before a new page is made.
/// `free` finds the page by address as before. m1551-pages-off.txt = one kind of page (beta 1.55).
pub static KINDS: AtomicBool = AtomicBool::new(true);
static NOW: AtomicUsize = AtomicUsize::new(0);
/// > 0: what is allocated now outlives any game, whatever `NOW` says (std's lock boxes: the rust-src-wii-m1551 overlay's
/// once_box.rs). A counter, because several threads can be here at once.
static LASTING: AtomicU32 = AtomicU32::new(0);
#[cfg(target_os = "rvl-ios")]
#[unsafe(no_mangle)]
pub extern "C" fn wiiflash_m1551_lasting(by: i32) {
    LASTING.fetch_add(by as u32, Relaxed);
}
pub const SHELL: usize = 0;
pub const GAME: usize = 1;
/// Mission 156 (E1, K1): a game's pages lend blocks too. Run 3, level 11 (Dolphin): after a burst of garbage the 64 B pages were
/// half empty for good, 1,380 KiB no other size could use, while the game died for want of 640 bytes. When a class has no
/// room, a free block at most a quarter bigger is taken before a new page, and any bigger one when a page is refused.
/// m156-lend-off.txt = a game's request always makes a page of its own class (beta 1.55.2).
pub static LEND: AtomicBool = AtomicBool::new(true);
/// A free block for a game's request of class `cl` in the pages of bigger classes of at most `most` bytes.
#[inline]
fn lend(t: &mut Table, cl: usize, most: usize) -> Option<usize> {
    for c in cl + 1..NCLASS {
        let h = t.head[GAME][c];
        if h != NONE {
            if t.pages[h as usize].block as usize > most {
                return None;
            }
            KSTATS[1].fetch_add(1, Relaxed);
            return take(t, h);
        }
    }
    None
}
/// [requests of SWFii served from a bigger class, requests of a game served from a bigger class,
///  a game's requests served from SWFii's pages because no new page could be had]
pub static KSTATS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
/// From now on small blocks belong to `kind`; returns the kind before.
pub fn set_kind(kind: usize) -> usize {
    NOW.swap(if KINDS.load(Relaxed) { kind & 1 } else { SHELL }, Relaxed)
}
/// A game's session on the player thread: its small blocks go to its own pages until `end` (or the drop of this value).
pub struct GameBlocks(());
impl GameBlocks {
    pub fn begin() -> Self {
        set_kind(GAME);
        Self(())
    }
    pub fn end(self) {}
}
impl Drop for GameBlocks {
    fn drop(&mut self) {
        set_kind(SHELL);
    }
}
/// [SWFii pages, live blocks in them, game pages, live blocks in them]
pub fn kind_counts() -> [u32; 4] {
    with(|t| {
        let mut o = [0u32; 4];
        for i in 0..t.n {
            let e = &t.pages[t.sorted[i] as usize];
            o[e.kind as usize * 2] += 1;
            o[e.kind as usize * 2 + 1] += e.live as u32;
        }
        o
    })
}

/// Mission 140 (A): empty pages are kept as spares (`SPARE_MAX`) only while this is set (during a game session). Outside
/// a session an emptied page goes straight back to newlib: before M140 the spare pages made by the unload's own frees
/// (after `release_spare`) and by the game list stayed wherever they were and split the freed heap.
pub static KEEP_SPARE: AtomicBool = AtomicBool::new(true);

/// Mission 140 (A1): one live page for the ownership census.
#[derive(Clone, Copy, Default)]
pub struct CensusPage {
    pub start: usize,
    pub block: u16,
    pub live: u16,
    pub sgen: u16,
    /// offsets of up to 6 live blocks
    pub samples: [u16; 6],
    pub nsamp: u8,
}

/// Mission 140 (A1): copies every page with live blocks (address order) into `out`, with sample live blocks (the free
/// list is walked inside the critical section; nothing is allocated). Returns the number written.
pub fn census(out: &mut [CensusPage]) -> usize {
    with(|t| {
        let mut n = 0;
        for i in 0..t.n {
            if n == out.len() {
                break;
            }
            let e = t.pages[t.sorted[i] as usize];
            let mut freebits = [0u64; PAGE / 8 / 64];
            let mut f = e.free;
            let mut guard = 0;
            while f != NONE && guard < PAGE / 8 {
                let k = (f as usize) >> 3;
                freebits[k >> 6] |= 1 << (k & 63);
                // SAFETY: a free block of this page holds the next free offset
                f = unsafe { std::ptr::read_unaligned((e.start + f as usize) as *const u16) };
                guard += 1;
            }
            let mut c = CensusPage { start: e.start, block: e.block, live: e.live, sgen: e.sgen, ..Default::default() };
            let mut off = 0usize;
            while off + e.block as usize <= e.bump as usize && (c.nsamp as usize) < c.samples.len() {
                let k = off >> 3;
                if freebits[k >> 6] & (1 << (k & 63)) == 0 {
                    c.samples[c.nsamp as usize] = off as u16;
                    c.nsamp += 1;
                }
                off += e.block as usize;
            }
            out[n] = c;
            n += 1;
        }
        n
    })
}

/// Mission 155.1 (B1): `WIIFLASH_SITES=1` at build time (development only): who allocated each small block.
pub const SITES: bool = option_env!("WIIFLASH_SITES").is_some() && option_env!("WIIFLASH_TESTER").is_none();
pub mod sites {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    pub const DEPTH: usize = 9;
    const N: usize = if super::SITES { 16384 } else { 1 };
    static T: [[AtomicU32; DEPTH]; N] = [const { [const { AtomicU32::new(0) }; DEPTH] }; N];
    /// The caller's stack as an index into a fixed table (0 = none / table full).
    #[inline(never)]
    pub fn here() -> u32 {
        let mut f = [0u32; DEPTH];
        #[cfg(target_os = "rvl-ios")]
        unsafe {
            let mut sp: u32;
            core::arch::asm!("mr {0}, 1", out(reg) sp);
            let mut skip = 3;
            let mut n = 0;
            while n < DEPTH {
                sp = core::ptr::read(sp as *const u32);
                if !(0x8000_4000..0x9400_0000).contains(&sp) || sp & 3 != 0 {
                    break;
                }
                let lr = core::ptr::read((sp + 4) as *const u32);
                if skip > 0 { skip -= 1; continue; }
                // the allocator's own frames say nothing
                f[n] = lr;
                n += 1;
            }
        }
        if f[0] == 0 {
            return 0;
        }
        let h = f.iter().fold(0x811c_9dc5u32, |h, &x| (h ^ x).wrapping_mul(0x0100_0193));
        for k in 0..64 {
            let i = ((h >> 8) as usize + k) % N;
            if i == 0 { continue; }
            let e = &T[i];
            if e[0].load(Relaxed) == 0 {
                for j in (0..DEPTH).rev() { e[j].store(f[j], Relaxed); }
                return i as u32;
            }
            if (0..DEPTH).all(|j| e[j].load(Relaxed) == f[j]) {
                return i as u32;
            }
        }
        0
    }
    const M: usize = if super::SITES { 8192 } else { 1 };
    /// newlib blocks of 257 B to 256 KiB asked for by Rust: address, site
    static BIG: [[AtomicU32; 4]; M] = [const { [const { AtomicU32::new(0) }; 4] }; M];
    pub fn big(p: *mut u8, size: usize) {
        if p.is_null() || size > 256 << 10 { return; }
        let h = (p as usize >> 3).wrapping_mul(0x9E37_79B1);
        for k in 0..32 {
            let e = &BIG[(h.wrapping_shr(12) + k) % M];
            let a = e[0].load(Relaxed);
            if a == 0 || a == p as u32 { e[1].store(here(), Relaxed); e[2].store(super::GEN.load(Relaxed), Relaxed); e[3].store(size as u32, Relaxed); e[0].store(p as u32, Relaxed); return; }
        }
    }
    pub fn big_free(p: *mut u8) {
        let h = (p as usize >> 3).wrapping_mul(0x9E37_79B1);
        for k in 0..32 {
            let e = &BIG[(h.wrapping_shr(12) + k) % M];
            if e[0].load(Relaxed) == p as u32 { e[0].store(0, Relaxed); return; }
        }
    }
    /// Every page made since the last `GEN` step that still has a live block, with the sites of its blocks.
    pub fn report() -> String {
        let mut pages = vec![super::CensusPage::default(); super::PAGES_MAX];
        let n = super::census(&mut pages);
        let mut s = String::new();
        for p in pages[..n].iter().filter(|p| p.live != 0 && p.sgen != 0) {
            s += &format!("page {:08x} block {} live {} gen {}\n", p.start, p.block, p.live, p.sgen);
            for k in 0..p.nsamp as usize {
                let a = p.start + p.samples[k] as usize;
                let b = unsafe { std::slice::from_raw_parts(a as *const u8, (p.block as usize).min(40)) };
                let i = unsafe { std::ptr::read_unaligned((a + p.block as usize - 4) as *const u32) } as usize;
                s += &format!("  {a:08x} {:?}\n   ", b.iter().map(|&c| if (32..127).contains(&c) { c as char } else { '.' }).collect::<String>());
                for x in T.get(i).into_iter().flatten() { s += &format!(" {:08x}", x.load(Relaxed)); }
                s.push('\n');
            }
        }
        for e in BIG.iter().filter(|e| e[0].load(Relaxed) != 0 && e[2].load(Relaxed) != 0) {
            s += &format!("newlib {:08x} {} B gen {}\n   ", e[0].load(Relaxed), e[3].load(Relaxed), e[2].load(Relaxed));
            for x in T.get(e[1].load(Relaxed) as usize).into_iter().flatten() { s += &format!(" {:08x}", x.load(Relaxed)); }
            s.push('\n');
        }
        #[cfg(target_os = "rvl-ios")]
        {
            unsafe extern "C" { fn wiiflash_c_site(i: i32, out: *mut u32) -> i32; }
            let (mut o, mut i) = ([0u32; 8], 0);
            loop {
                let r = unsafe { wiiflash_c_site(i, o.as_mut_ptr()) };
                if r < 0 { break; }
                if r > 0 {
                    s += &format!("newlib/C {:08x} {} B\n   ", o[0], o[1]);
                    for x in &o[2..] { s += &format!(" {x:08x}"); }
                    s.push('\n');
                }
                i += 1;
            }
        }
        s
    }
}

struct Table {
    pages: [Page; PAGES_MAX],
    /// slots sorted by page start (the first `n` entries)
    sorted: [u16; PAGES_MAX],
    n: usize,
    /// unused slots (stack)
    unused: [u16; PAGES_MAX],
    n_unused: usize,
    head: [[u16; NCLASS]; 2],
    spare: u32,
    init: bool,
}
struct Shared(UnsafeCell<Table>);
// SAFETY: only touched inside the critical section (`with`).
unsafe impl Sync for Shared {}
static T: Shared = Shared(UnsafeCell::new(Table {
    pages: [EMPTY; PAGES_MAX],
    sorted: [0; PAGES_MAX],
    n: 0,
    unused: [0; PAGES_MAX],
    n_unused: 0,
    head: [[NONE; NCLASS]; 2],
    spare: 0,
    init: false,
}));

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wiiflash_m57_irq_off() -> u32;
    fn wiiflash_m57_irq_restore(l: u32);
}
#[cfg(not(target_os = "rvl-ios"))]
static LOCK: AtomicBool = AtomicBool::new(false);

#[inline]
fn with<R>(f: impl FnOnce(&mut Table) -> R) -> R {
    #[cfg(target_os = "rvl-ios")]
    let lv = unsafe { wiiflash_m57_irq_off() };
    #[cfg(not(target_os = "rvl-ios"))]
    while LOCK.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
        std::hint::spin_loop();
    }
    // SAFETY: exclusive inside the critical section
    let t = unsafe { &mut *T.0.get() };
    if !t.init {
        for i in 0..PAGES_MAX {
            t.unused[i] = (PAGES_MAX - 1 - i) as u16;
        }
        t.n_unused = PAGES_MAX;
        t.init = true;
    }
    let r = f(t);
    #[cfg(target_os = "rvl-ios")]
    unsafe { wiiflash_m57_irq_restore(lv) };
    #[cfg(not(target_os = "rvl-ios"))]
    LOCK.store(false, Release);
    r
}

fn unlink(t: &mut Table, s: u16) {
    let p = t.pages[s as usize];
    if !p.in_list {
        return;
    }
    if p.prev != NONE {
        t.pages[p.prev as usize].next = p.next;
    } else {
        t.head[p.kind as usize][p.class as usize] = p.next;
    }
    if p.next != NONE {
        t.pages[p.next as usize].prev = p.prev;
    }
    let e = &mut t.pages[s as usize];
    e.prev = NONE;
    e.next = NONE;
    e.in_list = false;
}
/// Mission 142 (A2): partial pages are kept in ADDRESS order (lowest first) instead of last-freed first, so each class
/// fills its lowest pages first: a small block that outlives a game (a lazily made lock, a name, a log line) lands in a
/// low page made before the game with room left instead of a page made during it high in the heap, where one live
/// block pinned a 16 KiB page and with it every byte of freed heap below the top (Dolphin, SM63 -> game list: 11.8 MB
/// of MEM2). Address-ordered fit is the classic low-fragmentation placement. The walk runs with interrupts off, so it
/// is bounded (`ORDER_WALK`); beyond it the page is inserted there (nearly sorted, counted). Off = M141 (LIFO).
pub static ORDERED: AtomicBool = AtomicBool::new(true);
pub const ORDER_WALK: u32 = 64;
/// Mission 142 (A2): ordered inserts cut short by ORDER_WALK.
pub static ORDER_CUT: AtomicU32 = AtomicU32::new(0);

fn push(t: &mut Table, s: u16) {
    let (cl, kd) = (t.pages[s as usize].class as usize, t.pages[s as usize].kind as usize);
    let h = t.head[kd][cl];
    if ORDERED.load(Relaxed) && h != NONE && t.pages[h as usize].start < t.pages[s as usize].start {
        // after the last page below `s` (bounded walk)
        let start = t.pages[s as usize].start;
        let mut at = h;
        let mut n = 0;
        loop {
            let nx = t.pages[at as usize].next;
            if nx == NONE || t.pages[nx as usize].start > start {
                break;
            }
            n += 1;
            if n >= ORDER_WALK {
                ORDER_CUT.fetch_add(1, Relaxed);
                break;
            }
            at = nx;
        }
        let nx = t.pages[at as usize].next;
        if nx != NONE {
            t.pages[nx as usize].prev = s;
        }
        t.pages[at as usize].next = s;
        let e = &mut t.pages[s as usize];
        e.prev = at;
        e.next = nx;
        e.in_list = true;
        return;
    }
    if h != NONE {
        t.pages[h as usize].prev = s;
    }
    let e = &mut t.pages[s as usize];
    e.next = h;
    e.prev = NONE;
    e.in_list = true;
    t.head[kd][cl] = s;
}

/// Takes a block from page slot `s` (free list first, then never-used space).
fn take(t: &mut Table, s: u16) -> Option<usize> {
    let e = &mut t.pages[s as usize];
    let off = if e.free != NONE {
        let off = e.free;
        // SAFETY: a freed block of this page; its first 2 bytes hold the next free offset
        e.free = unsafe { std::ptr::read_unaligned((e.start + off as usize) as *const u16) };
        off
    } else if e.bump as usize + e.block as usize <= PAGE {
        let off = e.bump;
        e.bump += e.block;
        off
    } else {
        return None;
    };
    if e.spare {
        e.spare = false;
        t.spare -= 1;
        C[c::SPARE].store(t.spare, Relaxed);
    }
    let e = &mut t.pages[s as usize];
    e.live += 1;
    let a = e.start + off as usize;
    let full = e.free == NONE && e.bump as usize + e.block as usize > PAGE;
    if full {
        unlink(t, s);
    }
    Some(a)
}

/// Serves `l` from the pool, or null (the caller then uses newlib as before).
/// # Safety
/// As GlobalAlloc::alloc; `page_alloc`/`page_free` must be newlib's malloc/free for PAGE-byte, 8-aligned blocks.
#[inline]
pub unsafe fn alloc(l: &Layout, zero: bool, page_alloc: unsafe fn() -> *mut u8, page_free: unsafe fn(*mut u8)) -> *mut u8 {
    if l.size() > LIMIT.load(Relaxed) || l.align() > 8 {
        return std::ptr::null_mut();
    }
    // Mission 155.1 (B1): development builds with WIIFLASH_SITES keep the allocation site in 8 bytes behind each block
    let p = if SITES {
        if l.size() + 8 > MAX_LIMIT {
            return std::ptr::null_mut();
        }
        let p = unsafe { alloc_slow(l.size() + 8, page_alloc, page_free) };
        if !p.is_null() {
            unsafe { std::ptr::write_unaligned(p.add(class(l.size() + 8).1 - 4) as *mut u32, sites::here()) };
        }
        p
    } else {
        unsafe { alloc_slow(l.size(), page_alloc, page_free) }
    };
    if !p.is_null() && zero {
        unsafe { std::ptr::write_bytes(p, 0, l.size()) };
    }
    p
}

#[inline(never)]
unsafe fn alloc_slow(size: usize, page_alloc: unsafe fn() -> *mut u8, _page_free: unsafe fn(*mut u8)) -> *mut u8 {
    let (cl, block) = class(size);
    let kd = if LASTING.load(Relaxed) == 0 { NOW.load(Relaxed) } else { SHELL };
    let got = with(|t| {
        let h = t.head[kd][cl];
        if h != NONE {
            return take(t, h);
        }
        if kd == SHELL && KINDS.load(Relaxed) {
            // Mission 155.1 (B2): a bigger block of a page that is there anyway, before a new page
            if let Some(&h) = t.head[SHELL][cl..].iter().find(|&&h| h != NONE) {
                KSTATS[0].fetch_add(1, Relaxed);
                return take(t, h);
            }
        }
        if kd == GAME && LEND.load(Relaxed) {
            return lend(t, cl, block + block / 4);
        }
        None
    });
    let a = match got {
        Some(a) => a,
        None => {
            // a new page: newlib's malloc outside the critical section (it has its own lock)
            let pg = unsafe { page_alloc() };
            if pg.is_null() {
                C[c::PAGE_REFUSED].fetch_add(1, Relaxed);
                // Mission 155.1 (B2): room in SWFii's pages before the refusal
                // (Mission 156: only for a game's request, whose own bigger blocks come first; the block taken for a request
                // of SWFii used to be lost here, since the caller got a null)
                if kd != GAME {
                    return std::ptr::null_mut();
                }
                let p = with(|t| {
                    if LEND.load(Relaxed) && let Some(a) = lend(t, cl, usize::MAX) {
                        return Some(a);
                    }
                    let h = t.head[SHELL][cl..].iter().find(|&&h| h != NONE).copied()?;
                    KSTATS[2].fetch_add(1, Relaxed);
                    take(t, h)
                });
                let Some(a) = p else { return std::ptr::null_mut() };
                C[c::SERVED].fetch_add(1, Relaxed);
                C[c::LIVE_BLOCKS].fetch_add(1, Relaxed);
                C[c::LIVE_BYTES].fetch_add(size as u32, Relaxed);
                return a as *mut u8;
            }
            let r = with(|t| {
                if t.n_unused == 0 {
                    return Err(());
                }
                t.n_unused -= 1;
                let s = t.unused[t.n_unused];
                t.pages[s as usize] = Page { start: pg as usize, class: cl as u8, block: block as u16, sgen: GEN.load(Relaxed) as u16, kind: kd as u8, ..EMPTY };
                // insert into the sorted index
                let pos = t.sorted[..t.n].partition_point(|&k| t.pages[k as usize].start < pg as usize);
                t.sorted.copy_within(pos..t.n, pos + 1);
                t.sorted[pos] = s;
                t.n += 1;
                push(t, s);
                let n = C[c::LIVE_PAGES].fetch_add(1, Relaxed) + 1;
                C[c::PEAK_PAGES].fetch_max(n, Relaxed);
                C[c::PAGES_TAKEN].fetch_add(1, Relaxed);
                // the new page's first block (its class may have gained a page from another thread meanwhile: fine)
                Ok(take(t, s))
            });
            match r {
                Ok(Some(a)) => a,
                Ok(None) => unreachable!(),
                Err(()) => {
                    C[c::TABLE_FULL].fetch_add(1, Relaxed);
                    unsafe { _page_free(pg) };
                    return std::ptr::null_mut();
                }
            }
        }
    };
    C[c::SERVED].fetch_add(1, Relaxed);
    C[c::LIVE_BLOCKS].fetch_add(1, Relaxed);
    C[c::LIVE_BYTES].fetch_add(size as u32, Relaxed);
    a as *mut u8
}

/// The page slot holding address `a` (inside the critical section).
#[inline]
fn find(t: &Table, a: usize) -> Option<u16> {
    let i = t.sorted[..t.n].partition_point(|&k| t.pages[k as usize].start <= a);
    if i == 0 {
        return None;
    }
    let s = t.sorted[i - 1];
    let st = t.pages[s as usize].start;
    if a < st + PAGE { Some(s) } else { None }
}

/// True when `p` is a pool block (it is freed); false = not ours, the caller frees it as before.
/// # Safety
/// As GlobalAlloc::dealloc.
#[inline]
pub unsafe fn free(p: *mut u8, size: usize, page_free: unsafe fn(*mut u8)) -> bool {
    if size > MAX_LIMIT || C[c::LIVE_PAGES].load(Relaxed) == 0 {
        return false;
    }
    unsafe { free_slow(p, size, page_free) }
}

#[inline(never)]
unsafe fn free_slow(p: *mut u8, size: usize, page_free: unsafe fn(*mut u8)) -> bool {
    let a = p as usize;
    let ret = with(|t| {
        let s = find(t, a)?;
        let e = &mut t.pages[s as usize];
        let off = (a - e.start) as u16;
        debug_assert!(off % e.block == 0 && e.live > 0);
        let was_full = !e.in_list;
        // SAFETY: the block is ours again; its first 2 bytes hold the free-list link (blocks are >= 8 B)
        unsafe { std::ptr::write_unaligned(p as *mut u16, e.free) };
        e.free = off;
        e.live -= 1;
        let empty = e.live == 0;
        if was_full {
            push(t, s);
        }
        if empty {
            if t.spare < SPARE_MAX && KEEP_SPARE.load(Relaxed) {
                // kept (on its class list) for the next burst
                t.spare += 1;
                t.pages[s as usize].spare = true;
                C[c::SPARE].store(t.spare, Relaxed);
                return Some(None);
            }
            unlink(t, s);
            let start = t.pages[s as usize].start;
            let pos = t.sorted[..t.n].iter().position(|&k| k == s).unwrap();
            t.sorted.copy_within(pos + 1..t.n, pos);
            t.n -= 1;
            t.pages[s as usize] = EMPTY;
            t.unused[t.n_unused] = s;
            t.n_unused += 1;
            C[c::LIVE_PAGES].fetch_sub(1, Relaxed);
            C[c::PAGES_RETURNED].fetch_add(1, Relaxed);
            return Some(Some(start));
        }
        Some(None)
    });
    match ret {
        None => false,
        Some(back) => {
            if let Some(pg) = back {
                unsafe { page_free(pg as *mut u8) };
            }
            C[c::FREED].fetch_add(1, Relaxed);
            C[c::LIVE_BLOCKS].fetch_sub(1, Relaxed);
            C[c::LIVE_BYTES].fetch_sub(size as u32, Relaxed);
            true
        }
    }
}

/// Block size of a pool block of `size` requested bytes when `p` is in the pool (for realloc in place), else None.
pub fn owns(p: *mut u8, size: usize) -> Option<usize> {
    if size > MAX_LIMIT || C[c::LIVE_PAGES].load(Relaxed) == 0 {
        return None;
    }
    with(|t| find(t, p as usize).map(|s| t.pages[s as usize].block as usize)).map(|b| if SITES { b - 8 } else { b })
}

/// A pool block resized in place (realloc): the live byte count follows.
pub fn note_resize(old: usize, new: usize) {
    C[c::LIVE_BYTES].fetch_add(new as u32, Relaxed);
    C[c::LIVE_BYTES].fetch_sub(old as u32, Relaxed);
}

/// Frees every kept empty page (after a game, before a big load).
pub fn release_spare(page_free: unsafe fn(*mut u8)) -> usize {
    let mut n = 0;
    loop {
        let pg = with(|t| {
            let pos = t.sorted[..t.n].iter().position(|&k| t.pages[k as usize].spare)?;
            let s = t.sorted[pos];
            unlink(t, s);
            let start = t.pages[s as usize].start;
            t.sorted.copy_within(pos + 1..t.n, pos);
            t.n -= 1;
            t.pages[s as usize] = EMPTY;
            t.unused[t.n_unused] = s;
            t.n_unused += 1;
            t.spare = t.spare.saturating_sub(1);
            C[c::SPARE].store(t.spare, Relaxed);
            C[c::LIVE_PAGES].fetch_sub(1, Relaxed);
            C[c::PAGES_RETURNED].fetch_add(1, Relaxed);
            Some(start)
        });
        match pg {
            Some(pg) => {
                unsafe { page_free(pg as *mut u8) };
                n += 1;
            }
            None => return n,
        }
    }
}

/// Mission 130 (A1/A3, census builds): live blocks and bytes per size class, read from the page table.
#[cfg(feature = "census")]
pub fn m130_classes() -> String {
    let mut live = [0u64; NCLASS];
    let mut pages = [0u64; NCLASS];
    let mut block = [0u64; NCLASS];
    with(|t| {
        for &k in t.sorted[..t.n].iter() {
            let pg = &t.pages[k as usize];
            let c = pg.class as usize;
            live[c] += pg.live as u64;
            pages[c] += 1;
            block[c] = pg.block as u64;
        }
    });
    let mut s = String::from("pool classes (block bytes: live blocks, live bytes, pages):");
    for c in 0..NCLASS {
        if pages[c] > 0 {
            s += &format!(" {}: {} {} {};", block[c], live[c], live[c] * block[c], pages[c]);
        }
    }
    s
}

/// One report line.
pub fn line() -> String {
    let g = |i: usize| C[i].load(Relaxed);
    format!(
        "M124 small-object pool: {} (up to {} B, {} KiB pages) | live {} blocks {} KiB in {} pages = {} KiB (peak {} pages, {} empty kept) | served {} freed {} | pages taken {} returned {} | newlib refused a page {} | table full {}",
        if ON.load(Relaxed) { "on" } else { "off" }, limit(), PAGE >> 10, g(c::LIVE_BLOCKS), g(c::LIVE_BYTES) >> 10, g(c::LIVE_PAGES),
        g(c::LIVE_PAGES) as usize * PAGE >> 10, g(c::PEAK_PAGES), g(c::SPARE), g(c::SERVED), g(c::FREED), g(c::PAGES_TAKEN),
        g(c::PAGES_RETURNED), g(c::PAGE_REFUSED), g(c::TABLE_FULL))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::alloc::{GlobalAlloc, System};
    /// Mission 126: also taken by m124::tests::switches (it sets the global limit through m124pool::set).
    pub(crate) static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static PAGES_OUT: AtomicUsize = AtomicUsize::new(0);
    unsafe fn pa() -> *mut u8 {
        PAGES_OUT.fetch_add(1, Relaxed);
        unsafe { System.alloc(Layout::from_size_align(PAGE, 8).unwrap()) }
    }
    unsafe fn pf(p: *mut u8) {
        PAGES_OUT.fetch_sub(1, Relaxed);
        unsafe { System.dealloc(p, Layout::from_size_align(PAGE, 8).unwrap()) }
    }
    struct Rng(u64);
    impl Rng {
        fn n(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// Mission 142 (A2): a block is served from the lowest-address page of its class that has room (ordered), not from
    /// the page that was freed into last (M141 LIFO, `ORDERED` off).
    #[test]
    fn m142_pool_serves_lowest_page_first() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        set_limit(256);
        let l = Layout::from_size_align(24, 8).unwrap();
        let per_page = PAGE / class(24).1;
        for ordered in [true, false] {
            ORDERED.store(ordered, Relaxed);
            // three full pages: blocks are handed out page by page, so a page's first block is its start
            let mut v: Vec<*mut u8> = (0..per_page * 3).map(|_| unsafe { alloc(&l, false, pa, pf) }).collect();
            assert!(v.iter().all(|p| !p.is_null()));
            let mut starts: Vec<usize> = (0..3).map(|g| v[g * per_page] as usize).collect();
            starts.sort();
            let (lo, hi) = (starts[0], starts[2]);
            // free a block of the LOW page first, then one of the HIGH page
            let pl = v.swap_remove(v.iter().position(|&p| p as usize == lo + 24usize.next_multiple_of(8) * 3).unwrap());
            assert!(unsafe { free(pl, 24, pf) });
            let ph = v.swap_remove(v.iter().position(|&p| p as usize == hi + 24usize.next_multiple_of(8) * 3).unwrap());
            assert!(unsafe { free(ph, 24, pf) });
            let q = unsafe { alloc(&l, false, pa, pf) };
            if ordered {
                assert_eq!(q, pl, "ordered: the lowest page with room");
            } else {
                assert_eq!(q, ph, "LIFO (M141): the page freed into last");
            }
            v.push(q);
            for p in v.drain(..) {
                assert!(unsafe { free(p, 24, pf) });
            }
            release_spare(pf);
            assert_eq!(C[c::LIVE_PAGES].load(Relaxed), 0);
        }
        ORDERED.store(true, Relaxed);
    }

    /// Mission 155.1 (B2): what SWFii allocates never lands in a game's page, so all pages of a game are given back at its
    /// end, also when blocks of SWFii made during the game live on; a refused page falls back to SWFii's pages.
    #[test]
    fn m1551_pool_game_pages_all_returned() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe fn none() -> *mut u8 {
            std::ptr::null_mut()
        }
        set_limit(256);
        let l = |n: usize| Layout::from_size_align(n, 8).unwrap();
        let get = |n: usize| unsafe { alloc(&l(n), false, pa, pf) };
        for on in [true, false] {
            KINDS.store(on, Relaxed);
            let game = GameBlocks::begin();
            let (mut g, mut s) = (Vec::new(), Vec::new());
            for i in 0..6000usize {
                let n = 8 + (i * 37) % 240;
                g.push((get(n), n));
                if i % 500 == 0 {
                    LASTING.fetch_add(1, Relaxed);
                    let n = 200 - (i / 500) * 16; // each a size class of its own, the biggest first
                    s.push((get(n), n));
                    LASTING.fetch_sub(1, Relaxed);
                }
            }
            assert!(g.iter().chain(&s).all(|b| !b.0.is_null()));
            game.end();
            assert_eq!(NOW.load(Relaxed), SHELL);
            for (p, n) in g.drain(..) {
                assert!(unsafe { free(p, n, pf) });
            }
            release_spare(pf);
            let k = kind_counts();
            if on {
                assert_eq!((k[2], k[3]), (0, 0), "a game page stayed");
                assert_eq!((k[0], k[1] as usize), (1, s.len()), "SWFii's blocks share one page");
                // a bigger SWFii block with room serves a smaller request instead of a new page
                let big = get(248);
                let pages = PAGES_OUT.load(Relaxed);
                let small = get(200);
                assert_eq!(PAGES_OUT.load(Relaxed), pages);
                // a game's request without a page of its own and none to be had
                set_kind(GAME);
                let q = unsafe { alloc(&l(240), false, none, pf) };
                set_kind(SHELL);
                assert!(!q.is_null());
                s.extend([(big, 248), (small, 200), (q, 240)]);
            } else {
                assert_eq!(k[2], 0, "one kind of page with the switch off");
                assert!(k[0] > 1, "beta 1.55: the blocks lie in several of the game's pages");
            }
            for (p, n) in s.drain(..) {
                assert!(unsafe { free(p, n, pf) });
            }
            release_spare(pf);
            assert_eq!(C[c::LIVE_PAGES].load(Relaxed), 0);
        }
        KINDS.store(true, Relaxed);
    }

    #[test]
    fn m124_pool_classes() {
        let mut last = 0;
        for n in 0..=MAX_LIMIT {
            let (k, b) = class(n);
            assert!(b >= n.max(1) && k < NCLASS && b % 8 == 0 && b <= PAGE);
            assert!(k >= last);
            last = k;
            if n > 0 {
                // waste below one step of the class grid
                let step = if n <= 128 { 8 } else if n <= 256 { 16 } else if n <= 512 { 32 } else { 64 };
                assert!(b - n < step);
            }
        }
        assert_eq!(class(MAX_LIMIT).0, NCLASS - 1);
    }

    /// Randomised stress against a model: alloc/free/realloc-style mixes at every threshold, contents checked (no
    /// overlap, no use-after-free), alignment, zeroing, pages all returned at the end except the kept spares, which
    /// release_spare gives back.
    #[test]
    fn m124_pool_stress_model() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        for &lim in &[64usize, 128, 256, 512, 1024] {
            set_limit(lim);
            let mut g = Rng(0x1234_5678_9abc_def1 ^ lim as u64);
            let mut live: Vec<(*mut u8, usize, u8)> = Vec::new();
            for step in 0..200_000u32 {
                let r = g.n();
                if live.is_empty() || r % 100 < 55 {
                    let size = 1 + (g.n() as usize % lim);
                    let align = [1usize, 2, 4, 8][(g.n() % 4) as usize];
                    let l = Layout::from_size_align(size, align).unwrap();
                    let zero = step % 7 == 0;
                    let p = unsafe { alloc(&l, zero, pa, pf) };
                    assert!(!p.is_null());
                    assert_eq!(p as usize % align, 0);
                    assert_eq!(owns(p, size).map(|b| b >= size), Some(true));
                    if zero {
                        assert!(unsafe { std::slice::from_raw_parts(p, size) }.iter().all(|&b| b == 0));
                    }
                    let tag = (step % 251) as u8;
                    unsafe { std::ptr::write_bytes(p, tag, size) };
                    live.push((p, size, tag));
                } else {
                    let i = g.n() as usize % live.len();
                    let (p, size, tag) = live.swap_remove(i);
                    assert!(unsafe { std::slice::from_raw_parts(p, size) }.iter().all(|&b| b == tag), "block overwritten");
                    assert!(unsafe { free(p, size, pf) });
                }
            }
            // every live block still intact, no two overlap
            let mut v: Vec<(usize, usize)> = live.iter().map(|&(p, s, _)| (p as usize, s)).collect();
            v.sort();
            assert!(v.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0));
            for (p, size, tag) in live.drain(..) {
                assert!(unsafe { std::slice::from_raw_parts(p, size) }.iter().all(|&b| b == tag));
                assert!(unsafe { free(p, size, pf) });
            }
            assert_eq!(C[c::LIVE_BLOCKS].load(Relaxed), 0);
            assert!(C[c::LIVE_PAGES].load(Relaxed) <= SPARE_MAX);
            release_spare(pf);
            assert_eq!(C[c::LIVE_PAGES].load(Relaxed), 0);
            assert_eq!(PAGES_OUT.load(Relaxed), 0);
        }
        // not ours: foreign pointer, too large, too aligned
        let x = unsafe { System.alloc(Layout::from_size_align(64, 8).unwrap()) };
        let l = Layout::from_size_align(64, 8).unwrap();
        let q = unsafe { alloc(&l, false, pa, pf) };
        assert!(!unsafe { free(x, 64, pf) });
        assert!(unsafe { alloc(&Layout::from_size_align(2048, 8).unwrap(), false, pa, pf) }.is_null());
        assert!(unsafe { alloc(&Layout::from_size_align(64, 16).unwrap(), false, pa, pf) }.is_null());
        // a lower threshold: new requests above it are declined; existing blocks are still freed into the pool
        set_limit(32);
        assert!(unsafe { alloc(&l, false, pa, pf) }.is_null());
        assert!(unsafe { free(q, 64, pf) });
        release_spare(pf);
        unsafe { System.dealloc(x, l) };
        assert_eq!(PAGES_OUT.load(Relaxed), 0);
    }

    /// Page refusal (newlib has no 16 KiB block) and a full table fall back (null), nothing leaks.
    /// Mission 156: a game's request takes a free block at most a quarter bigger before a new page, any bigger one when a
    /// page is refused; every block goes back to its own page.
    #[test]
    fn m156_pool_game_pages_lend() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe fn none() -> *mut u8 {
            std::ptr::null_mut()
        }
        set_limit(256);
        let l = |n: usize| Layout::from_size_align(n, 8).unwrap();
        let game = GameBlocks::begin();
        let mut held: Vec<(*mut u8, usize)> = (0..4 * (PAGE / 64)).map(|_| (unsafe { alloc(&l(64), false, pa, pf) }, 64)).collect();
        for i in (0..held.len()).rev().filter(|i| i % 2 == 0).collect::<Vec<_>>() {
            let (p, n) = held.swap_remove(i);
            assert!(unsafe { free(p, n, pf) });
        }
        let pages = PAGES_OUT.load(Relaxed);
        for i in 0..200usize {
            held.push((unsafe { alloc(&l(56), false, pa, pf) }, 56));
            unsafe { std::ptr::write_bytes(held.last().unwrap().0, i as u8, 56) };
        }
        assert_eq!(PAGES_OUT.load(Relaxed), pages, "half-empty 64 B pages serve 56 B");
        held.push((unsafe { alloc(&l(24), false, pa, pf) }, 24));
        assert_eq!(PAGES_OUT.load(Relaxed), pages + 1, "24 B is too small for a 64 B block while pages can be had");
        let q = unsafe { alloc(&l(40), false, none, pf) };
        assert!(!q.is_null(), "no page: any bigger block");
        held.push((q, 40));
        let mut a: Vec<usize> = held.iter().map(|h| h.0 as usize).collect();
        a.sort();
        a.dedup();
        assert_eq!(a.len(), held.len());
        LEND.store(false, Relaxed);
        assert!(unsafe { alloc(&l(40), false, none, pf) }.is_null(), "switch off: refused as before");
        LEND.store(true, Relaxed);
        game.end();
        for (p, n) in held {
            assert!(unsafe { free(p, n, pf) });
        }
        release_spare(pf);
        assert_eq!(C[c::LIVE_PAGES].load(Relaxed), 0);
    }

    #[test]
    fn m124_pool_refusal_falls_back() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe fn none() -> *mut u8 {
            std::ptr::null_mut()
        }
        set_limit(256);
        let before = C[c::PAGE_REFUSED].load(Relaxed);
        // a class with no page yet
        assert!(unsafe { alloc(&Layout::from_size_align(200, 8).unwrap(), false, none, pf) }.is_null());
        assert_eq!(C[c::PAGE_REFUSED].load(Relaxed), before + 1);
    }

    /// Several threads at once (the audio thread allocates on the Wii too).
    #[test]
    fn m124_pool_threads() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        set_limit(512);
        let hs: Vec<_> = (0..4u64)
            .map(|k| {
                std::thread::spawn(move || {
                    let mut g = Rng(0x9e37_79b9 + k);
                    let mut live: Vec<(usize, usize, u8)> = Vec::new();
                    for i in 0..50_000u32 {
                        if live.len() < 500 && g.n() % 2 == 0 {
                            let size = 1 + g.n() as usize % 512;
                            let p = unsafe { alloc(&Layout::from_size_align(size, 8).unwrap(), false, pa, pf) };
                            assert!(!p.is_null());
                            let tag = (i as u8) ^ (k as u8);
                            unsafe { std::ptr::write_bytes(p, tag, size) };
                            live.push((p as usize, size, tag));
                        } else if let Some((p, size, tag)) = live.pop() {
                            assert!(unsafe { std::slice::from_raw_parts(p as *const u8, size) }.iter().all(|&b| b == tag));
                            assert!(unsafe { free(p as *mut u8, size, pf) });
                        }
                    }
                    for (p, size, _) in live {
                        assert!(unsafe { free(p as *mut u8, size, pf) });
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        release_spare(pf);
        assert_eq!(C[c::LIVE_BLOCKS].load(Relaxed), 0);
        assert_eq!(PAGES_OUT.load(Relaxed), 0);
    }
}
