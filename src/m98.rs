//! Mission 98: game-session memory.
//!
//! 1. Trim (switch `m98-session-off.txt`). The owner's M97 Wii refused Super Smash Flash after Super Mario 63:
//!    "needs a single 24047 KiB block, the largest free block is 22875 KiB"; layout: 19,051 KiB free at the start of
//!    MEM2 (SM63's freed SWF body and its neighbours), one in-use 16 B chunk, then top 22,876 KiB, then 11,083 KiB of
//!    MEM2 sbrk had not handed out. newlib (dlmalloc 2.6, mallocr.c) asks sbrk for the WHOLE request when top is too
//!    small, so top and the room cannot serve one request together (M52), and WiiFlash turned newlib's automatic trim
//!    off at startup (M46 `mem1_claim`: M_TRIM_THRESHOLD 0x7fffffff), so the top a game grew is never given back.
//!    Mission 98 calls newlib's own `malloc_trim` (host.c `wiiflash_m98_trim`) after a game's unload and before every
//!    load: top's whole pages go back to MEM2 (libogc sbrk with a negative increment lowers Arena2Lo), so the next game
//!    gets top + room as ONE sbrk (here 22,876 + 11,083 = 33,959 KiB > 24,047). Nothing is moved or bypassed: the
//!    pre-load check is unchanged and now sees the joined room. Wii heap model (tools/newlib_replay_m98.rs, the M57
//!    line-by-line port of newlib + libogc sbrk, plus malloc_trim): the owner's layout refuses SSF without the trim and
//!    loads it with it.
//! 2. Blocks left behind (always on, one heap walk at unload): in-use chunks directly above a free chunk of >= 1 MiB
//!    after the trim are what still splits free memory (the owner's 16 B chunk). The model shows the trim alone is not
//!    enough when every session leaves one (the 4th of 6 alternating SM63/SSF loads is refused), so they are reported:
//!    address and size on the load-failure screen and in the session line.
//! 3. Optional caller trace (`m98-pin-trace.txt`, off by default): Rust allocations of at most 12 bytes (newlib 16 B
//!    chunks) made while a game is loaded are kept in a fixed table (4096 entries, 96 KiB taken from the heap at
//!    startup only when the file exists) with five return addresses, removed when freed; at unload a left block found
//!    by (2) is looked up there. Not found = C side (newlib FILE, libfat, wiiuse), or allocated before the session.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};

/// Trim at session end and before a load (default on).
pub static TRIM: AtomicBool = AtomicBool::new(true);
/// Trims that released something, bytes released by the last one, and in all.
pub static TRIMS: AtomicU32 = AtomicU32::new(0);
pub static TRIM_LAST: AtomicU32 = AtomicU32::new(0);
pub static TRIM_TOTAL: AtomicU32 = AtomicU32::new(0);
/// Sessions ended (unloads).
pub static SESSIONS: AtomicU32 = AtomicU32::new(0);

/// Hooks given by the Wii (host.c); the PC tests give their own.
#[derive(Clone, Copy)]
pub struct Hooks {
    /// malloc_trim(pad); returns the bytes MEM2's arena got back.
    pub trim: fn(u32) -> u32,
    /// interrupts off / restore (the table is shared by the player and audio threads).
    pub enter: fn() -> u32,
    pub exit: fn(u32),
    /// five return addresses of the current call (from the allocator upwards).
    pub callers: fn(&mut [u32; 5]),
}
static HOOKS: AtomicUsize = AtomicUsize::new(0);

pub fn install(h: Hooks) {
    HOOKS.store(Box::into_raw(Box::new(h)) as usize, Relaxed);
}
fn hooks() -> Option<&'static Hooks> {
    let p = HOOKS.load(Relaxed);
    // SAFETY: set once from a leaked Box in `install`.
    (p != 0).then(|| unsafe { &*(p as *const Hooks) })
}

/// Trims if on; `why` 1 = after an unload, 2 = before a load. Returns the bytes released.
pub fn trim(why: u32) -> u32 {
    if !TRIM.load(Relaxed) {
        return 0;
    }
    let Some(h) = hooks() else { return 0 };
    let r = (h.trim)(4096);
    if r > 0 {
        TRIMS.fetch_add(1, Relaxed);
        TRIM_LAST.store(r, Relaxed);
        TRIM_TOTAL.fetch_add(r, Relaxed);
    }
    let _ = why;
    r
}

// ------------------------------------------------------------------ blocks left after an unload
/// Up to four in-use chunks directly above a free chunk of >= 1 MiB (address, chunk size), from the last unload.
pub static LEFT: [[AtomicU32; 2]; 4] = [const { [const { AtomicU32::new(0) }; 2] }; 4];
pub static LEFT_N: AtomicU32 = AtomicU32::new(0);
/// Their callers when the trace found them (5 return addresses each; 0 = not in the trace).
pub static LEFT_RA: [[AtomicU32; 5]; 4] = [const { [const { AtomicU32::new(0) }; 5] }; 4];

/// After an unload: the trim, then record what still splits free memory (from a heap walk the caller made after
/// the trim: `pins` = (chunk address, chunk size) pairs, `n` how many the walk saw in all).
pub fn record_left(pins: &[(u32, u32)], n: u32) {
    LEFT_N.store(n, Relaxed);
    for (i, slot) in LEFT.iter().enumerate() {
        let (a, s) = pins.get(i).copied().unwrap_or((0, 0));
        slot[0].store(a, Relaxed);
        slot[1].store(s, Relaxed);
        let ra = if a != 0 { lookup(a + 8) } else { [0; 5] };
        for (f, v) in LEFT_RA[i].iter().zip(ra) {
            f.store(v, Relaxed);
        }
    }
}

/// One line for the load-failure screen, the report and the game list status.
pub fn line() -> String {
    let n = LEFT_N.load(Relaxed);
    let mut s = format!(
        "M98 session memory: {} unload(s), trims {} (last {} KiB, all {} KiB back to MEM2){}; blocks above >= 1 MiB free pieces after the last unload: {}",
        SESSIONS.load(Relaxed),
        TRIMS.load(Relaxed),
        TRIM_LAST.load(Relaxed) / 1024,
        TRIM_TOTAL.load(Relaxed) / 1024,
        if TRIM.load(Relaxed) { "" } else { " [trim OFF: m98-session-off.txt]" },
        n
    );
    for i in 0..(n as usize).min(4) {
        let a = LEFT[i][0].load(Relaxed);
        let z = LEFT[i][1].load(Relaxed);
        s += &format!(" | {a:08x} {z} B");
        if PIN_TRACE.load(Relaxed) {
            let r: [u32; 5] = std::array::from_fn(|k| LEFT_RA[i][k].load(Relaxed));
            if r[0] != 0 {
                s += &format!(" by {:08x} {:08x} {:08x} {:08x} {:08x}", r[0], r[1], r[2], r[3], r[4]);
            } else {
                s += " (not a traced Rust block: C side or from before the game)";
            }
        }
    }
    s
}

// ------------------------------------------------------------------ optional caller trace
/// On when sd:/wiiflash/m98-pin-trace.txt exists at startup.
pub static PIN_TRACE: AtomicBool = AtomicBool::new(false);
/// True between the SWF body's allocation and the unload.
pub static IN_SESSION: AtomicBool = AtomicBool::new(false);
/// Entries stored, dropped because the table was full.
pub static PT_STORED: AtomicU32 = AtomicU32::new(0);
pub static PT_FULL: AtomicU32 = AtomicU32::new(0);
pub const PT_N: usize = 4096;
/// Largest traced request: newlib's 16 B chunk holds up to 12 bytes.
pub const PT_MAX: usize = 12;
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Entry {
    addr: u32,
    ra: [u32; 5],
}
static TABLE: AtomicUsize = AtomicUsize::new(0);

/// Startup, before any game: takes the table from the heap (low in memory, for the whole run).
pub fn enable_pin_trace() {
    if TABLE.load(Relaxed) != 0 {
        return;
    }
    let t: Box<[Entry]> = vec![Entry::default(); PT_N].into_boxed_slice();
    TABLE.store(Box::into_raw(t) as *mut Entry as usize, Relaxed);
    PIN_TRACE.store(true, Relaxed);
}
#[inline]
fn slot(a: u32) -> usize {
    (a.wrapping_mul(0x9E37_79B1) >> 20) as usize % PT_N
}
fn with_table<R>(f: impl FnOnce(&mut [Entry]) -> R) -> Option<R> {
    let t = TABLE.load(Relaxed);
    if t == 0 {
        return None;
    }
    let h = hooks()?;
    let l = (h.enter)();
    // SAFETY: the table is a leaked Box<[Entry; PT_N]>; interrupts are off, so no other thread touches it now.
    let r = f(unsafe { std::slice::from_raw_parts_mut(t as *mut Entry, PT_N) });
    (h.exit)(l);
    Some(r)
}

/// Allocator hook (Wii): a block of `size` bytes at `p` was allocated.
#[inline]
pub fn on_alloc(p: usize, size: usize) {
    if size <= PT_MAX && PIN_TRACE.load(Relaxed) && IN_SESSION.load(Relaxed) {
        store(p as u32);
    }
}
/// Allocator hook (Wii): the block at `p` of `size` bytes is freed.
#[inline]
pub fn on_free(p: usize, size: usize) {
    if size <= PT_MAX && PIN_TRACE.load(Relaxed) {
        remove(p as u32);
    }
}
#[cold]
#[inline(never)]
fn store(a: u32) {
    let Some(h) = hooks() else { return };
    let mut ra = [0u32; 5];
    (h.callers)(&mut ra);
    let ok = with_table(|t| {
        let mut i = slot(a);
        for _ in 0..PT_N {
            if t[i].addr == 0 || t[i].addr == a {
                t[i] = Entry { addr: a, ra };
                return true;
            }
            i = (i + 1) % PT_N;
        }
        false
    });
    match ok {
        Some(true) => {
            PT_STORED.fetch_add(1, Relaxed);
        }
        Some(false) => {
            PT_FULL.fetch_add(1, Relaxed);
        }
        None => {}
    }
}
#[cold]
#[inline(never)]
fn remove(a: u32) {
    with_table(|t| {
        let mut i = slot(a);
        for _ in 0..PT_N {
            if t[i].addr == 0 {
                return;
            }
            if t[i].addr == a {
                // backward-shift deletion keeps every other entry reachable from its home slot
                let mut hole = i;
                let mut j = (i + 1) % PT_N;
                loop {
                    if t[j].addr == 0 {
                        break;
                    }
                    let home = slot(t[j].addr);
                    let dist_j = (j + PT_N - home) % PT_N;
                    let dist_hole = (hole + PT_N - home) % PT_N;
                    if dist_hole <= dist_j {
                        t[hole] = t[j];
                        hole = j;
                    }
                    j = (j + 1) % PT_N;
                }
                t[hole] = Entry::default();
                return;
            }
            i = (i + 1) % PT_N;
        }
    });
}
fn lookup(a: u32) -> [u32; 5] {
    with_table(|t| {
        let mut i = slot(a);
        for _ in 0..PT_N {
            if t[i].addr == 0 {
                return [0; 5];
            }
            if t[i].addr == a {
                return t[i].ra;
            }
            i = (i + 1) % PT_N;
        }
        [0; 5]
    })
    .unwrap_or([0; 5])
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_hooks() {
        if hooks().is_none() {
            install(Hooks { trim: |_| 0, enter: || 0, exit: |_| {}, callers: |r| *r = [1, 2, 3, 4, 5] });
        }
    }
    #[test]
    fn pin_table_store_remove_lookup() {
        test_hooks();
        enable_pin_trace();
        IN_SESSION.store(true, Relaxed);
        // many colliding and non-colliding addresses
        let addrs: Vec<u32> = (0..3000u32).map(|i| 0x9000_0010 + i * 16).collect();
        for &a in &addrs {
            on_alloc(a as usize, 12);
        }
        on_alloc(0x9100_0000, 13); // too large: not traced
        assert_eq!(lookup(0x9100_0000), [0; 5]);
        for &a in addrs.iter().step_by(2) {
            on_free(a as usize, 12);
        }
        for (i, &a) in addrs.iter().enumerate() {
            let r = lookup(a);
            if i % 2 == 0 { assert_eq!(r, [0; 5], "freed {a:08x}") } else { assert_eq!(r, [1, 2, 3, 4, 5], "live {a:08x}") }
        }
        for &a in addrs.iter().skip(1).step_by(2) {
            on_free(a as usize, 12);
        }
        let empty = with_table(|t| t.iter().all(|e| e.addr == 0)).unwrap();
        assert!(empty);
        IN_SESSION.store(false, Relaxed);
        PIN_TRACE.store(false, Relaxed);
    }
}
