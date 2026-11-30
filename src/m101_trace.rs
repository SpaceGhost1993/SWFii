//! Mission 101 (A3, PC harness only, Windows only): page-access trace of the SWF body.
//!
//! When `WIIFLASH_M101_TRACE=<file>` is set, the streamed loader announces the body allocation (`expect_body`); the
//! allocator hands that one allocation out of its own VirtualAlloc region (`take_alloc`), placed so that every 4 KiB
//! page of the region holds exactly one 4 KiB page of the SWF FILE (the shift `WIIFLASH_M101_TRACE_ALIGN` = file
//! offset of body byte 0 = 8 + header rect/rate/count bytes, given by the driver; Ruffle drops those header bytes from
//! the front of its buffer). After loading, `arm` makes the region PAGE_NOACCESS and installs a vectored exception
//! handler: the first touch of a page records (frame, file page, thread, time) and gives the page back (read/write),
//! so the instruction is retried and the program runs unchanged. `frame` re-arms the whole region every
//! `WIIFLASH_M101_TRACE_REARM` frames (default 1), which models the MMU's Referenced bits being cleared: a page shows
//! up once per re-arm period in which it was used. Nothing here changes what the player computes; only timing.
//! The handler does not allocate or lock: events go into a buffer reserved at `arm`; overflow is counted.
#![cfg(windows)]

use std::alloc::Layout;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};

const PAGE: usize = 4096;
const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_RELEASE: u32 = 0x8000;
const PAGE_NOACCESS: u32 = 0x01;
const PAGE_READWRITE: u32 = 0x04;
const ACCESS_VIOLATION: u32 = 0xC000_0005;
const CONTINUE_EXECUTION: i32 = -1;
const CONTINUE_SEARCH: i32 = 0;

#[repr(C)]
struct ExceptionRecord {
    code: u32,
    flags: u32,
    record: *mut ExceptionRecord,
    address: *mut c_void,
    nparams: u32,
    info: [usize; 15],
}
#[repr(C)]
struct ExceptionPointers {
    record: *mut ExceptionRecord,
    context: *mut c_void,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(addr: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut c_void;
    fn VirtualFree(addr: *mut c_void, size: usize, kind: u32) -> i32;
    fn VirtualProtect(addr: *mut c_void, size: usize, protect: u32, old: *mut u32) -> i32;
    fn AddVectoredExceptionHandler(first: u32, f: unsafe extern "system" fn(*mut ExceptionPointers) -> i32) -> *mut c_void;
    fn GetCurrentThreadId() -> u32;
    fn QueryPerformanceCounter(t: *mut i64) -> i32;
    fn QueryPerformanceFrequency(t: *mut i64) -> i32;
}

/// One recorded first touch. `page` = FILE page index (file offset / 4096); bit 31 = the access was a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Event {
    pub frame: u32,
    pub page: u32,
    pub thread: u16,
    pub pad: u16,
    pub t_us: u32,
}

static REQ: AtomicUsize = AtomicUsize::new(0); // size of the body allocation to take (0 = none pending)
static REGION: AtomicUsize = AtomicUsize::new(0); // VirtualAlloc base
static REGION_LEN: AtomicUsize = AtomicUsize::new(0);
static PTR: AtomicUsize = AtomicUsize::new(0); // pointer handed out (region + shift)
static SHIFT: AtomicUsize = AtomicUsize::new(0); // file offset of body byte 0, modulo 4096
static FILE_OFF0: AtomicUsize = AtomicUsize::new(0); // file offset of body byte 0
static ARMED: AtomicBool = AtomicBool::new(false);
static FRAME: AtomicU32 = AtomicU32::new(0);
static EV: AtomicUsize = AtomicUsize::new(0); // event buffer
static EV_CAP: AtomicUsize = AtomicUsize::new(0);
static EV_N: AtomicUsize = AtomicUsize::new(0);
static EV_LOST: AtomicUsize = AtomicUsize::new(0);
static OTHER_FAULTS: AtomicUsize = AtomicUsize::new(0);
static THREADS: [AtomicU32; 64] = [const { AtomicU32::new(0) }; 64];
static T0: AtomicUsize = AtomicUsize::new(0);
static FREQ: AtomicUsize = AtomicUsize::new(1);
static REARM: AtomicU32 = AtomicU32::new(1);

fn path() -> Option<String> {
    std::env::var("WIIFLASH_M101_TRACE").ok().filter(|s| !s.is_empty())
}

/// The streamed loader is about to allocate the body (`body_len` bytes): take that allocation if tracing is on.
pub fn expect_body(body_len: usize) {
    if path().is_none() || REGION.load(Relaxed) != 0 {
        return;
    }
    let off0 = std::env::var("WIIFLASH_M101_TRACE_ALIGN").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(8);
    FILE_OFF0.store(off0, Relaxed);
    SHIFT.store(off0 % PAGE, Relaxed);
    REQ.store(body_len, Relaxed);
}

/// Allocator hook: the pending body allocation comes from a fresh VirtualAlloc region (zeroed, as alloc_zeroed needs).
pub fn take_alloc(l: &Layout) -> Option<*mut u8> {
    let want = REQ.load(Relaxed);
    if want == 0 || l.size() != want || l.align() > PAGE {
        return None;
    }
    if REQ.compare_exchange(want, 0, Relaxed, Relaxed).is_err() {
        return None;
    }
    let shift = SHIFT.load(Relaxed);
    let len = (shift + want).div_ceil(PAGE) * PAGE;
    // SAFETY: plain reservation + commit of fresh memory.
    let base = unsafe { VirtualAlloc(std::ptr::null_mut(), len, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) };
    if base.is_null() {
        return None;
    }
    REGION.store(base as usize, Relaxed);
    REGION_LEN.store(len, Relaxed);
    let p = base as usize + shift;
    PTR.store(p, Relaxed);
    Some(p as *mut u8)
}

/// Allocator hook: true if `p` was the traced body (released here).
pub fn take_dealloc(p: *mut u8) -> bool {
    if p.is_null() || p as usize != PTR.load(Relaxed) {
        return false;
    }
    finish();
    let base = REGION.swap(0, Relaxed);
    PTR.store(0, Relaxed);
    // SAFETY: the region came from VirtualAlloc in take_alloc.
    unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) };
    true
}

/// Allocator hook for realloc of the traced body (not expected: the decompressor sizes it exactly). Moves it to the
/// normal heap after ending the trace.
pub fn take_realloc(p: *mut u8, l: &Layout, new: usize) -> Option<*mut u8> {
    if p.is_null() || p as usize != PTR.load(Relaxed) {
        return None;
    }
    disarm();
    // SAFETY: the new layout keeps the old alignment; the old block is readable (disarmed).
    let q = unsafe { std::alloc::GlobalAlloc::alloc(&std::alloc::System, Layout::from_size_align_unchecked(new, l.align())) };
    if !q.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(p, q, l.size().min(new)) };
        take_dealloc(p);
    }
    Some(q)
}

fn now_us() -> u32 {
    let mut t = 0i64;
    // SAFETY: plain out-parameter.
    unsafe { QueryPerformanceCounter(&mut t) };
    let d = (t as usize).wrapping_sub(T0.load(Relaxed));
    (d as u128 * 1_000_000 / FREQ.load(Relaxed) as u128) as u32
}

fn thread_index() -> u16 {
    // SAFETY: no arguments.
    let id = unsafe { GetCurrentThreadId() };
    for (i, t) in THREADS.iter().enumerate() {
        let cur = t.load(Relaxed);
        if cur == id {
            return i as u16;
        }
        if cur == 0 && t.compare_exchange(0, id, Relaxed, Relaxed).is_ok() {
            return i as u16;
        }
        if t.load(Relaxed) == id {
            return i as u16;
        }
    }
    0xffff
}

unsafe extern "system" fn handler(x: *mut ExceptionPointers) -> i32 {
    // SAFETY: Windows passes valid pointers for the duration of the call.
    let r = unsafe { &*(*x).record };
    if r.code != ACCESS_VIOLATION || r.nparams < 2 {
        return CONTINUE_SEARCH;
    }
    let addr = r.info[1];
    let base = REGION.load(Relaxed);
    let len = REGION_LEN.load(Relaxed);
    if base == 0 || addr < base || addr >= base + len {
        return CONTINUE_SEARCH;
    }
    if !ARMED.load(Relaxed) {
        // a re-arm raced with this access: open the page and retry
        OTHER_FAULTS.fetch_add(1, Relaxed);
    }
    let pg = (addr - base) / PAGE;
    let mut old = 0u32;
    // SAFETY: the page lies inside our committed region.
    if unsafe { VirtualProtect((base + pg * PAGE) as *mut c_void, PAGE, PAGE_READWRITE, &mut old) } == 0 {
        return CONTINUE_SEARCH;
    }
    // region page pg holds file bytes [FILE_OFF0 - shift + pg*4096, +4096): one whole file page
    let file_page = (FILE_OFF0.load(Relaxed) - SHIFT.load(Relaxed)) / PAGE + pg;
    let i = EV_N.fetch_add(1, Relaxed);
    if i < EV_CAP.load(Relaxed) {
        let e = Event {
            frame: FRAME.load(Relaxed),
            page: file_page as u32 | if r.info[0] == 1 { 1 << 31 } else { 0 },
            thread: thread_index(),
            pad: 0,
            t_us: now_us(),
        };
        // SAFETY: i < capacity of the buffer reserved in arm().
        unsafe { (EV.load(Relaxed) as *mut Event).add(i).write(e) };
    } else {
        EV_LOST.fetch_add(1, Relaxed);
    }
    CONTINUE_EXECUTION
}

fn protect_all(p: u32) {
    let base = REGION.load(Relaxed);
    if base == 0 {
        return;
    }
    let mut old = 0u32;
    // SAFETY: our committed region.
    unsafe { VirtualProtect(base as *mut c_void, REGION_LEN.load(Relaxed), p, &mut old) };
}

/// After loading: check that `data` is the traced body and start recording (frame 0 = load / preload).
pub fn arm(data: *const u8, len: usize) {
    if path().is_none() || REGION.load(Relaxed) == 0 {
        return;
    }
    if data as usize != PTR.load(Relaxed) {
        eprintln!("m101 trace: body pointer {:#x} is not the traced region {:#x}; trace off", data as usize, PTR.load(Relaxed));
        return;
    }
    let cap: usize = std::env::var("WIIFLASH_M101_TRACE_CAP").ok().and_then(|v| v.parse().ok()).unwrap_or(24 << 20);
    // the event buffer comes straight from VirtualAlloc, so the harness's heap accounting (and the M94 pressure
    // controller that reads it) sees exactly what it sees without tracing
    // SAFETY: fresh reservation + commit; never freed (process lifetime).
    let buf = unsafe { VirtualAlloc(std::ptr::null_mut(), cap * std::mem::size_of::<Event>(), MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) };
    if buf.is_null() {
        eprintln!("m101 trace: cannot reserve the event buffer; trace off");
        return;
    }
    EV.store(buf as usize, Relaxed);
    EV_CAP.store(cap, Relaxed);
    let (mut t, mut f) = (0i64, 0i64);
    // SAFETY: out-parameters.
    unsafe {
        QueryPerformanceFrequency(&mut f);
        QueryPerformanceCounter(&mut t);
    }
    FREQ.store(f.max(1) as usize, Relaxed);
    T0.store(t as usize, Relaxed);
    REARM.store(std::env::var("WIIFLASH_M101_TRACE_REARM").ok().and_then(|v| v.parse().ok()).unwrap_or(1).max(1), Relaxed);
    BODY_LEN.store(len, Relaxed);
    // SAFETY: installs a handler that only acts on faults inside our region.
    unsafe { AddVectoredExceptionHandler(1, handler) };
    ARMED.store(true, Relaxed);
    protect_all(PAGE_NOACCESS);
}
static BODY_LEN: AtomicUsize = AtomicUsize::new(0);

/// Start of harness frame `f`: re-arm every REARM frames (models clearing the Referenced bits).
pub fn frame(f: u32) {
    if !ARMED.load(Relaxed) {
        return;
    }
    FRAME.store(f, Relaxed);
    if f % REARM.load(Relaxed) == 0 {
        protect_all(PAGE_NOACCESS);
    }
}

fn disarm() {
    if ARMED.swap(false, Relaxed) {
        protect_all(PAGE_READWRITE);
    }
}

static DONE: AtomicBool = AtomicBool::new(false);

/// Stop recording and write the trace file (once). Format (little endian): b"M101PGT1", u32 page size, u32 file
/// offset of body byte 0, u32 body length, u32 events, u32 lost events, u32 re-arm period, u32 thread ids[64], then
/// `events` x 16-byte records {u32 frame, u32 file_page | write<<31, u16 thread index, u16 0, u32 microseconds}.
pub fn finish() {
    if DONE.load(Relaxed) || EV.load(Relaxed) == 0 {
        return;
    }
    disarm();
    DONE.store(true, Relaxed);
    let Some(p) = path() else { return };
    let n = EV_N.load(Relaxed).min(EV_CAP.load(Relaxed));
    // SAFETY: the first n records were written by the handler.
    let ev = unsafe { std::slice::from_raw_parts(EV.load(Relaxed) as *const Event, n) };
    let mut o = Vec::with_capacity(64 + 256 + n * 16);
    o.extend_from_slice(b"M101PGT1");
    for v in [PAGE as u32, FILE_OFF0.load(Relaxed) as u32, BODY_LEN.load(Relaxed) as u32, n as u32, EV_LOST.load(Relaxed) as u32, REARM.load(Relaxed)] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    for t in THREADS.iter() {
        o.extend_from_slice(&t.load(Relaxed).to_le_bytes());
    }
    for e in ev {
        o.extend_from_slice(&e.frame.to_le_bytes());
        o.extend_from_slice(&e.page.to_le_bytes());
        o.extend_from_slice(&e.thread.to_le_bytes());
        o.extend_from_slice(&e.pad.to_le_bytes());
        o.extend_from_slice(&e.t_us.to_le_bytes());
    }
    match std::fs::write(&p, &o) {
        Ok(()) => eprintln!("m101 trace: {n} events ({} lost, {} raced) -> {p}", EV_LOST.load(Relaxed), OTHER_FAULTS.load(Relaxed)),
        Err(e) => eprintln!("m101 trace: cannot write {p}: {e}"),
    }
}

// Mission 106 (O5): this test arms the GLOBAL allocator take (any thread's next allocation of that size), page protection
// and a process-wide exception handler; under load in the parallel test process it failed (no events recorded). It is
// compiled only into the isolated single-threaded binary (feature region-tests; tools/run_tests_m106.py --region).
#[cfg(all(test, feature = "region-tests"))]
mod tests {
    use super::*;

    /// The handler, protection and re-arm logic on a synthetic "body": known accesses give known events.
    #[test]
    fn records_first_touch_per_rearm_period() {
        // SAFETY: test-only global setup (single test touches these statics).
        unsafe { std::env::set_var("WIIFLASH_M101_TRACE", std::env::temp_dir().join("m101_trace_unit.bin")) };
        unsafe { std::env::set_var("WIIFLASH_M101_TRACE_ALIGN", "21") };
        expect_body(5 * PAGE);
        let l = Layout::from_size_align(5 * PAGE, 1).unwrap();
        let p = take_alloc(&l).expect("taken");
        assert_eq!(p as usize % PAGE, 21);
        assert!(take_alloc(&l).is_none(), "only one allocation is taken");
        let body = unsafe { std::slice::from_raw_parts_mut(p, 5 * PAGE) };
        for (i, b) in body.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        arm(p, 5 * PAGE);
        frame(1);
        // body byte 0 = file offset 21 (file page 0); byte 4075 = file offset 4096 (file page 1)
        let a = unsafe { std::ptr::read_volatile(p) };
        let b = unsafe { std::ptr::read_volatile(p.add(4075)) };
        let c = unsafe { std::ptr::read_volatile(p.add(10)) }; // same page again: no event
        assert_eq!((a, b, c), (0, (4075 % 251) as u8, 10));
        frame(2);
        let d = unsafe { std::ptr::read_volatile(p.add(4074)) }; // file page 0 again in a new period
        assert_eq!(d, (4074 % 251) as u8);
        let n = EV_N.load(Relaxed);
        let ev = unsafe { std::slice::from_raw_parts(EV.load(Relaxed) as *const Event, n) };
        let got: Vec<(u32, u32)> = ev.iter().map(|e| (e.frame, e.page)).collect();
        assert_eq!(got, vec![(1, 0), (1, 1), (2, 0)]);
        assert!(take_dealloc(p));
        assert!(std::fs::metadata(std::env::temp_dir().join("m101_trace_unit.bin")).unwrap().len() >= 32 + 256 + 3 * 16);
    }
}
