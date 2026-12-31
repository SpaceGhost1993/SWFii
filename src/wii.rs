//! The Wii application: game selector (text console), play loop on the GX
//! renderer, controller profiles/menus, native keys, diagnostics and clean unload.
use super::*;
use core::ffi::c_char;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32};
use wiiflash_gx::ogc::OgcDevice;
use wiiflash_gx::device::GxDevice as _;

unsafe extern "C" {
    fn wiiflash_host_controller(index:u32,out:*mut i32);
    // Mission 89: controllers masked from menu buttons / IR (bit 0 Wii Remote 1, 1-4 GameCube ports, 5 Classic on
    // Wii Remote 1) and every controller's HOME / Start+Z (same bits, 7 Wii Remote 2, 8 Classic on Wii Remote 2).
    fn wiiflash_host_set_menu_exclude(mask:u32);
    fn wiiflash_host_system_buttons()->u32;
    fn wiiflash_host_keyboard_init() -> i32;
    fn wiiflash_host_keyboard_event(out:*mut u32) -> i32;
    fn wiiflash_host_keyboard_connected() -> i32;
    fn wiiflash_host_keyboard_flush();
    fn wiiflash_host_write_new_file(path:*const c_char,data:*const u8,len:u32)->i32;
    fn wgx_reject_kinds(out:*mut u32);
    fn wgx_video_mode(out:*mut u32);
    fn wgx_frame_info(out:*mut u32);
    fn wiiflash_host_puts(s: *const c_char);
    fn wiiflash_host_input(down: *mut u32, held: *mut u32, ir: *mut f32) -> i32;
    fn wiiflash_host_set_vres(w: u32, h: u32);
    fn wiiflash_host_mem(out: *mut u32);
    fn wiiflash_host_mem_fast(out: *mut u32);
    fn wiiflash_host_mem_tracked(out: *mut u32);
    fn wiiflash_host_mem_raw(out: *mut u32);
    fn wiiflash_host_largest_block() -> u32;
    fn wiiflash_host_fatal() -> !;
    #[link_name = "wiiflash_host_vsync"]
    fn wiiflash_host_vsync_c();
    fn wiiflash_host_audio_start() -> i32;
    fn wiiflash_host_audio_stop();
    fn wiiflash_host_audio_thread_prio();
    fn wgx_present_times(out: *mut u32);
    fn wgx_set_async_present(on: i32);
    fn wgx_retrace_info(count: *mut u32) -> i32;
    fn wiiflash_pmc_start();
    fn wiiflash_pmc_read(out: *mut u32);
    fn wgx_console_redraw_begin();
    fn wiiflash_host_watchdog_prio();
    fn wgx_debug_stage() -> u32;
    fn wgx_debug_frames() -> u32;
    fn wgx_debug_snapshot(out: *mut u32);
    fn wgx_show_console(show: i32);
    fn wgx_console_redraw_end();
    fn wiiflash_malloc_lock();
    fn wiiflash_malloc_unlock();
    fn wiiflash_heap_bounds(out: *mut u32);
    fn wiiflash_host_mem1_claimed() -> u32;
    fn wiiflash_host_thread() -> u32;
    fn wiiflash_backtrace(out: *mut u32, n: u32) -> u32;
    fn wiiflash_trace_totals(out: *mut u32);
    fn wiiflash_trace_sbrk(out: *mut u32, max: u32) -> u32;
    fn wiiflash_trace_threads(out: *mut u32, max: u32) -> u32;
    fn wiiflash_m57_a2lo() -> u32;
    fn wiiflash_m57_a2hi() -> u32;
    fn wiiflash_m57_set_a2hi(v: u32);
    fn wiiflash_m57_irq_off() -> u32;
    fn wiiflash_m57_irq_restore(level: u32);
    fn wiiflash_m98_trim(pad: u32) -> u32;
    fn wiiflash_m98_stack_paint(on: u32);
    fn wiiflash_m98_stacks(out: *mut u32, n: u32) -> u32;
}

/// Mission 144 (B4): every menu, picker, prompt and game-list loop waits here once per retrace: each wait counts as
/// start-up progress for the restart watchdog (a person choosing a controller after an automatic restart submits no GX
/// frame and allocates nothing; physical beta 1.43: the watchdog called that a stall after 20 s).
unsafe fn wiiflash_host_vsync() {
    crate::m1161::ACT.fetch_add(1, Relaxed);
    unsafe { wiiflash_host_vsync_c() }
}

/// Mission 98: thread stacks and how much of each was ever used (an upper bound: the top ~1 KiB and a 4 KiB margin at
/// the low end are not measured), from the stack fill in host.c. No allocation besides the returned text; scans the
/// unused part of every measured stack (read only). Empty when the fill is off.
pub fn m98_stack_line() -> String {
    let mut b = [0u32; 32];
    let n = unsafe { wiiflash_m98_stacks(b.as_mut_ptr(), 8) } as usize;
    if n == 0 {
        return String::new();
    }
    // Mission 99 prefix (short: this line is also a FATAL screen row): player stack 1 MiB with guard, g = calls the
    // guard stopped; "4M off" = m99-stack-off.txt.
    let mut s = if M99_STACK_ON.load(Relaxed) {
        format!("M99 1M g{} a{}K:", ruffle_core::wiiflash_profile::M99_STACK_TRIPS.load(Relaxed),
            ruffle_core::wiiflash_profile::m99_stack_deepest().div_ceil(1024))
    } else {
        String::from("M99 4M off:")
    };
    s += " stacks used at most (M98):";
    for e in b.chunks(4).take(n) {
        let used = e[0].saturating_sub(e[1]);
        s += &format!(" {}K:{}K{}", e[0] / 1024, used.div_ceil(1024), if e[2] == 1 { "" } else { " (ended)" });
    }
    s
}

/// Mission 47: play loop (since boot) and stage for host.c's sbrk / thread-creation trace. Atomics only: it runs
/// inside newlib's malloc (sbrk) and inside thread creation, so it must not allocate or lock.
#[unsafe(no_mangle)]
pub extern "C" fn wiiflash_mem_context(out: *mut u32) {
    unsafe {
        out.write(HB_LOOPS.load(Relaxed));
        out.add(1).write(crate::current_stage() as u32);
    }
}
/// Mission 47: return addresses above the allocator at the last failure (map them with the ELF's symbol table).
/// Mission 150 (D1): 24 return addresses (was 8: the Raze 3 failure's 8 ended inside core::fmt, its caller unknown).
static FAIL_RA: [AtomicU32; 24] = [const { AtomicU32::new(0) }; 24];
/// sbrk event: seq, incr, ret, A1Lo, A2Lo, thread, loop, stage, 5 return addresses. Thread event: seq, stack, ok,
/// thread, loop, stage, 5 return addresses.
const SBRK_W: usize = 13;
const THR_W: usize = 11;
fn trace_totals() -> [u32; 4] {
    let mut t = [0u32; 4];
    unsafe { wiiflash_trace_totals(t.as_mut_ptr()) };
    t
}
/// Mission 47: the heap-growth and thread-creation records as text (performance recorder). Allocates (normal context).
pub fn trace_text() -> String {
    let t = trace_totals();
    let mut s = format!("  Threads created (M47): {} (libogc stack + control blocks {} KiB; detached ones are never freed) | sbrk calls {} (failed {})\n",
                        t[2], t[3] / 1024, t[0], t[1]);
    s += &format!("  {}
", m98_stack_line()); // Mission 98
    let mut b = [0u32; THR_W * 24];
    let n = unsafe { wiiflash_trace_threads(b.as_mut_ptr(), 24) } as usize;
    for e in b.chunks(THR_W).take(n) {
        s += &format!("    thread #{} stack {} B ok {} by thread {:08x} loop {} stage {} | callers {:08x} {:08x} {:08x} {:08x} {:08x}\n",
                      e[0], e[1], e[2], e[3], e[4], e[5], e[6], e[7], e[8], e[9], e[10]);
    }
    let mut b = [0u32; SBRK_W * 48];
    let n = unsafe { wiiflash_trace_sbrk(b.as_mut_ptr(), 48) } as usize;
    for e in b.chunks(SBRK_W).take(n) {
        let pool = if e[2] == u32::MAX { "FAILED" } else if e[2] >= 0x9000_0000 { "MEM2" } else { "MEM1" };
        s += &format!("    sbrk #{} {:+} B -> {:08x} {} (MEM1 left lo {:08x}, MEM2 lo {:08x}) thread {:08x} loop {} stage {} | callers {:08x} {:08x} {:08x} {:08x} {:08x}\n",
                      e[0], e[1] as i32, e[2], pool, e[3], e[4], e[5], e[6], e[7], e[8], e[9], e[10], e[11], e[12]);
    }
    s
}

static AUTO_OSK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 18: watchdog no-progress reports this session (read by the recorder).
static WD_REPORTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static KEYBOARD_STATUS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-99);

static CPU_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn audio_prio() {
    unsafe { wiiflash_host_audio_thread_prio() }
}

/// Audio state for the whole session (set once at startup).
static AUDIO_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) static AUDIO_NOTE: Mutex<String> = Mutex::new(String::new());
fn audio_on() -> bool {
    AUDIO_ON.load(Relaxed)
}
fn audio_note() -> String {
    AUDIO_NOTE.lock().map(|s| s.clone()).unwrap_or_default()
}

pub const GAME_ROOTS: [(&str, &str); 2] = [("SD", "sd:/wiiflash/games"), ("USB", "usb:/wiiflash/games")];
pub const SAVES_DIR: &str = "sd:/wiiflash/saves";
pub const CONTROLS_FILE: &str = "sd:/wiiflash/controls.txt";
pub const AUDIO_FILE: &str = "sd:/wiiflash/audio.txt";
/// Mission 40: audio.txt, then audio.txt.txt (a new text file named "audio.txt" in Windows with extensions hidden).
pub const AUDIO_FILES: [&str; 2] = ["sd:/wiiflash/audio.txt", "sd:/wiiflash/audio.txt.txt"];
const COLS: usize = 74;
const MAX_ENTRIES: usize = 1000;

// ------------------------------------------------------------------ console output
struct StackLine {
    buf: [u8; 240],
    len: usize,
}
impl core::fmt::Write for StackLine {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &b in s.as_bytes() {
            if self.len < self.buf.len() - 2 {
                self.buf[self.len] = if b == 0 { b'?' } else { b };
                self.len += 1;
            }
        }
        Ok(())
    }
}
/// One console line without heap allocation (safe in OOM/panic hooks).
fn emit(args: core::fmt::Arguments) {
    let mut l = StackLine { buf: [0; 240], len: 0 };
    let _ = l.write_fmt(args);
    l.buf[l.len] = b'\n';
    l.buf[l.len + 1] = 0;
    if CRASH_CAPTURE.load(Relaxed) {
        crash_capture(&l.buf[..l.len + 1]); // Mission 141 (I): the FATAL screen's text, no allocation
    }
    unsafe { wiiflash_host_puts(l.buf.as_ptr() as *const c_char) };
}
macro_rules! say { ($($t:tt)*) => { emit(format_args!($($t)*)) } }

// ------------------------------------------------- Mission 141 (I): crash report text
static CRASH_CAPTURE: AtomicBool = AtomicBool::new(false);
static IN_OOM: AtomicBool = AtomicBool::new(false);
struct CrashBuf(core::cell::UnsafeCell<[u8; 8192]>);
// SAFETY: written only by the thread in the OOM hook (IN_OOM admits one), read after it stops writing.
unsafe impl Sync for CrashBuf {}
static CRASH_BUF: CrashBuf = CrashBuf(core::cell::UnsafeCell::new([0; 8192]));
static CRASH_LEN: AtomicUsize = AtomicUsize::new(0);
fn crash_capture(b: &[u8]) {
    if b.first() == Some(&0x1b) {
        return; // console control (clear screen)
    }
    let at = CRASH_LEN.load(Relaxed);
    let n = b.len().min(8192 - at);
    // SAFETY: see CrashBuf
    unsafe { (&mut *CRASH_BUF.0.get())[at..at + n].copy_from_slice(&b[..n]) };
    CRASH_LEN.store(at + n, Relaxed);
}
/// Mission 141 (I): the captured FATAL text to SD:/wiiflash/diagnostics/ (see m141::diag), when it is safe enough.
fn m141_crash_save(largest: u32) {
    CRASH_CAPTURE.store(false, Relaxed);
    use crate::m141::diag;
    if !diag::CRASH_ON.load(Relaxed) {
        return;
    }
    // Mission 144 (K): the boot-time crash reserve goes back to the heap first (physical beta 1.43 JFC: no report could
    // be saved after the heap ran out); then 48 KiB (writer stack, file structures) is enough
    let largest = if crate::m144k::reserve_release() { unsafe { wiiflash_host_largest_block() }.max(largest) } else { largest };
    // Mission 156 (L): the writer's stack is the reserve's other half; only without it the heap must have room for one
    let stack = crate::m144k::crash_stack();
    if stack.is_null() && largest < 48 << 10 {
        diag::STATS[3].fetch_add(1, Relaxed);
        say!(" crash report not saved (only {} KiB obtainable)", largest / 1024);
        return;
    }
    // Mission 156 (L): the writer allocates nothing itself (static path, static text, plain open/write/close: libfat's own
    // small file structure is all), tries twice, and leaves its step and error code behind. The physical 1.55.2 crash
    // (Run 3, 16 KiB obtainable) only said "card busy or not writable", although a diagnostics write takes 50 ms there.
    // The device's own lock decides who may use the card; a writer that waits for it is left alone after the bounded wait.
    static PATH: CrashPath = CrashPath(core::cell::UnsafeCell::new([0; 64]));
    let path: &'static [u8] = {
        // SAFETY: one thread in the OOM hook (IN_OOM); the writer only reads it, after this
        let p = unsafe { &mut *PATH.0.get() };
        let mut l = StackLine { buf: [0; 240], len: 0 };
        let _ = write!(l, "{}/crash-{:016x}.txt", diag::DIR, unsafe { wiiflash_m105_timebase() });
        let n = l.len.min(63);
        p[..n].copy_from_slice(&l.buf[..n]);
        p[n] = 0;
        // SAFETY: as above
        unsafe { &(&*PATH.0.get())[..n + 1] }
    };
    CRASH_STEP.store(0, Relaxed);
    // A short-lived writer (never joined: the process ends at this screen; libogc has no detach). Bounded wait.
    let work = || {
        // SAFETY: written before the thread exists (PATH above), only read here
        let path: &'static [u8] = unsafe { &*PATH.0.get() };
        CRASH_WRITER.store(unsafe { wiiflash_m156_thread() }, Relaxed);
        for round in 0..2 {
            // SAFETY: static, NUL-terminated path; static text of known length; the C side only stores the step
            let r = unsafe { wiiflash_m156_crash_write(path.as_ptr() as *const c_char, CRASH_BUF.0.get() as *const u8, CRASH_LEN.load(Relaxed) as u32, &CRASH_STEP) };
            if r == 0 {
                CRASH_STEP.store(100, Relaxed);
                return;
            }
            CRASH_ERR.store(r, Relaxed);
            if round == 0 {
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        }
        CRASH_STEP.fetch_add(200, Relaxed);
    };
    extern "C" fn on_reserve(work: *mut core::ffi::c_void) -> *mut core::ffi::c_void {
        // SAFETY: `work` is the `fn()` passed to wiiflash_m156_start below
        let f: fn() = unsafe { core::mem::transmute(work) };
        f();
        core::ptr::null_mut()
    }
    let started = if stack.is_null() {
        let t = std::thread::Builder::new().name("m141-crash".into()).stack_size(32 << 10).spawn(work);
        let ok = t.is_ok();
        std::mem::forget(t);
        ok
    } else {
        let f: fn() = work;
        // SAFETY: a 32-byte aligned block of STACK_BYTES that nothing else uses and nobody frees; `f` captures nothing
        unsafe { wiiflash_m156_start(on_reserve, f as *mut core::ffi::c_void, stack as *mut core::ffi::c_void, crate::m144k::STACK_BYTES as u32) == 0 }
    };
    // up to 3 s, and up to 8 s while the writer is getting further
    let (mut seen, mut quiet, mut total) = (0, 0, 0);
    while started && total < 160 && quiet < 60 {
        let s = CRASH_STEP.load(Relaxed);
        if s >= 100 {
            break;
        }
        (seen, quiet) = if s != seen { (s, 0) } else { (seen, quiet + 1) };
        total += 1;
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let step = CRASH_STEP.load(Relaxed);
    let ok = step == 100;
    diag::STATS[if ok { 2 } else { 3 }].fetch_add(1, Relaxed);
    if ok {
        say!(" crash report saved: {}", core::str::from_utf8(&path[3..path.len() - 1]).unwrap_or("diagnostics"));
    } else if !started {
        say!(" crash report not saved (its writer could not start; {} KiB obtainable)", unsafe { wiiflash_host_largest_block() } / 1024);
    } else {
        let what = ["the writer did not run", "waiting for the card: opening the file", "waiting for the card: writing", "waiting for the card: closing"][(step % 100).min(3) as usize];
        let refused = CRASH_REFUSED.load(Relaxed);
        if refused != 0 {
            say!(" crash report not saved ({} B refused in its writer, step {})", refused, step % 100);
        } else if step >= 200 {
            say!(" crash report not saved (card error {} at step {})", CRASH_ERR.load(Relaxed), step % 100);
        } else {
            say!(" crash report not saved ({what})");
        }
    }
}
struct CrashPath(core::cell::UnsafeCell<[u8; 64]>);
// SAFETY: written by the one thread in the OOM hook before the writer thread exists, then only read
unsafe impl Sync for CrashPath {}
/// Mission 156 (L): step of the crash report writer (1 open, 2 write, 3 close, 100 done, 200 + step = failed twice), its
/// last error code, its thread, and the size of a request refused inside it.
static CRASH_STEP: AtomicU32 = AtomicU32::new(0);
static CRASH_ERR: AtomicU32 = AtomicU32::new(0);
static CRASH_WRITER: AtomicU32 = AtomicU32::new(0);
static CRASH_REFUSED: AtomicU32 = AtomicU32::new(0);
unsafe extern "C" {
    fn wiiflash_m156_thread() -> u32;
    fn wiiflash_m156_start(entry: extern "C" fn(*mut core::ffi::c_void) -> *mut core::ffi::c_void, arg: *mut core::ffi::c_void, stack: *mut core::ffi::c_void, bytes: u32) -> i32;
    fn wiiflash_m156_crash_write(path: *const c_char, text: *const u8, len: u32, step: &AtomicU32) -> u32;
    fn wiiflash_m156_park() -> !;
}

/// Mission 144 (K): one checkpoint (src/m144k.rs). Critical part without allocation; the summary lines only with memory.
fn m144k_write(state: &str, game: &str, game_loop: u32, rec: Option<&recorder::Recorder>, texts: &[String]) {
    let largest = unsafe { wiiflash_host_largest_block() };
    let m = mem();
    let ph = HB_PHASE.load(Relaxed) as usize;
    crate::m144k::write(state, game, largest, &mut |w| {
        let _ = write!(w, "phase {} | play loops {} (process loops {}) | memory: malloc heap {} KiB, in use {} KiB, free {} KiB, largest obtainable {} KiB, MEM1 left {} KiB, MEM2 left {} KiB | Rust {} KiB (peak {}) | GX buffers {} KiB",
            PHASES.get(ph).copied().unwrap_or("?"), game_loop, HB_LOOPS.load(Relaxed), m[0] / 1024, m[1] / 1024, m[2] / 1024, largest / 1024,
            m[3] / 1024, m[4] / 1024, kib(heap_current()), kib(heap_peak()), kib(wiiflash_gx::device_bytes_live()));
        let f = &crate::m45::FAIL;
        let _ = write!(w, "\nallocation failures {} (last: {} B, reason {}, at play loop {}) | full-resolution tiles: textures {} KiB, codes {} KiB | small-object pool: live pages {}, live blocks {}",
            crate::m45::FAILS.load(Relaxed), f[0].load(Relaxed), crate::m45::REASONS.get(f[3].load(Relaxed)).copied().unwrap_or("?"), f[5].load(Relaxed),
            wiiflash_gx::backend::M140_TILE_LIVE.load(Relaxed) >> 10, wiiflash_gx::m142tile::COLD_LIVE.load(Relaxed) >> 10,
            crate::m124pool::C[crate::m124pool::c::LIVE_PAGES].load(Relaxed), crate::m124pool::C[crate::m124pool::c::LIVE_BLOCKS].load(Relaxed));
        if let Some(r) = rec {
            let _ = w.write_str("\n");
            r.m144_partial(w);
        }
    }, &mut |w| {
        let _ = writeln!(w, "start-up steps: {}", crate::m1161::rcrumbs_text());
        if let Some(l) = crate::m124::session_lines().last() {
            let _ = writeln!(w, "memory points: {l}");
        }
        for (k, l) in [("M139", crate::m139::line()), ("M140", crate::m140::line()), ("M141", crate::m141::line()), ("M142", crate::m142::line()),
                       ("M143", crate::m143::line()), ("M144", crate::m144::line()), ("M144 switches", crate::m144::switches_line()), ("M145 diagnostics", crate::m145d::line()), ("M145", crate::m145::line()), ("M146", crate::m146::line()), ("M147", crate::m147::line()), ("M148", crate::m148::line()), ("M149", crate::m149::line()), ("M150", crate::m150::line()), ("M151", crate::m151::line()), ("M152", crate::m152::line()), ("M153", crate::m153::line()), ("M154", crate::m154::line()), ("M155", crate::m155::line())] {
            let _ = writeln!(w, "{k}: {l}");
        }
        let _ = writeln!(w, "Developer settings: {}", crate::devcfg::all_lines().join(" | "));
        for t in texts {
            let _ = writeln!(w, "{t}");
        }
    });
}

// ------------------------------------------------- Mission #11 freeze watchdog
/// Play-loop heartbeat: incremented once per loop iteration.
static HB_LOOPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Play-loop phase (see PHASES); 0 = not in the play loop (watchdog disarmed).
static HB_PHASE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static HB_FRAME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const PHASES: [&str; 8] = ["idle", "input", "Ruffle tick/run_frame", "render (prepare+submit+present)",
    "diagnostics page", "pause menu", "unload", "loop end"];
fn phase(p: u32) {
    HB_PHASE.store(p, Relaxed);
    if p == 5 { crate::m152t::NOT_PLAY.store(true, Relaxed); } // Mission 152 (D1): menu/report time is not loading
}

// ------------------------------------------- Mission 45: crash-time memory record
/// malloc's state measured by the allocator the moment an allocation failed (before the OOM hook prints anything):
/// heap, in use, free in pieces, MEM1 left, MEM2 left, largest block (bytes), and the failure count it belongs to.
static FAIL_MEM: [AtomicU32; 7] = [const { AtomicU32::new(0) }; 7];
use crate::heapwalk::WfWalk;
/// Mission 46: the newlib heap walk (crate::heapwalk) under newlib's own malloc lock, for Rust and for host.c (game
/// list, failure screen, startup self-check). No heap use: reads chunk headers only. `probe` may be null.
#[unsafe(no_mangle)]
pub extern "C" fn wiiflash_heap_walk(out: *mut WfWalk, probe: *mut u8) {
    let mut b = [0u32; 4];
    unsafe { wiiflash_malloc_lock() };
    unsafe { wiiflash_heap_bounds(b.as_mut_ptr()) };
    let bounds = crate::heapwalk::Bounds {
        top: b[0] as usize,
        sbrk_base: if b[1] == u32::MAX { usize::MAX } else { b[1] as usize },
        second: b[0] >= 0x9000_0000,
        end1: b[2] as usize,
        start2: b[3] as usize,
    };
    // SAFETY: the bounds describe newlib's live heap (all readable RAM) and the lock keeps it still while walking.
    let w = unsafe { crate::heapwalk::walk(&bounds, probe as usize) };
    unsafe { wiiflash_malloc_unlock() };
    unsafe { out.write(w) };
}
/// Written once, by the failing thread inside the allocator (fail_probe), then only read by the OOM hook.
struct FailWalk(std::cell::UnsafeCell<WfWalk>);
// SAFETY: written only in fail_probe before the OOM screen reads it; a second concurrent failure could interleave,
// which only mixes diagnostic numbers.
unsafe impl Sync for FailWalk {}
static FAIL_WALK: FailWalk = FailWalk(std::cell::UnsafeCell::new(WfWalk::ZERO));
/// Rust live bytes by class at the moment of failure (KiB), to compare with the walk.
static FAIL_CLS: [AtomicU32; 24] = [const { AtomicU32::new(0) }; 24];

/// Called by the allocator right after a failure. C calls only (mallinfo and the heap walk): no Rust heap.
/// Mission 46: the largest block now comes from the walk (no malloc/free trials, so measuring changes nothing).
fn fail_probe() {
    // Mission 47 first: the callers of the failing allocation (frames above m45::failed and the allocator).
    let mut ra = [0u32; 24];
    unsafe { wiiflash_backtrace(ra.as_mut_ptr(), 24) };
    for (f, v) in FAIL_RA.iter().zip(ra) {
        f.store(v, Relaxed);
    }
    let mut m = [0u32; 5];
    unsafe { wiiflash_host_mem(m.as_mut_ptr()) };
    for (f, c) in FAIL_CLS.iter().zip(crate::m45::CLS_B.iter()) {
        f.store((c.load(Relaxed) / 1024) as u32, Relaxed);
    }
    // Mission 94: the whole-heap walk and the largest-block search are only needed for the out-of-memory screen. Most
    // refusals are fallible requests the game survives (try_reserve: filter and cache memory, the M92/M94 overflow
    // retries); M93 walked the whole heap for every one of them. Now oom_hook does the walk, on the failing thread
    // right after the refusal (nothing is allocated in between, so it sees the same heap). m94-off.txt = M93.
    let largest = if M94_LAZY_WALK.load(Relaxed) {
        0
    } else {
        fail_walk();
        unsafe { wiiflash_host_largest_block() }
    };
    for (f, v) in FAIL_MEM.iter().zip([m[0], m[1], m[2], m[3], m[4], largest, crate::m45::FAILS.load(Relaxed) as u32]) {
        f.store(v, Relaxed);
    }
}

/// Mission 94: probe mode (true = walk the heap only for the out-of-memory screen; false = M93, at every refusal).
/// Mission 95: false = sd:/wiiflash/m95-off.txt (every M95 change off).
pub static M95_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 97: false = sd:/wiiflash/m97-off.txt (every M97 change off).
pub static M97_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 96: false = sd:/wiiflash/m96-off.txt (every M96 change off).
pub static M96_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 98 master switch (sd:/wiiflash/m98-off.txt).
pub static M98_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 99 master switch (sd:/wiiflash/m99-off.txt), read at startup with the other switches.
pub static M99_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 99: player stack 1 MiB + native stack guard (false = m99-stack-off.txt: 4 MiB, no guard).
pub static M99_STACK_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub const M99_STACK: usize = 1 << 20;
pub const M99_STACK_RESERVE: usize = 192 << 10;
static M94_LAZY_WALK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 94: the heap walk of the failing allocation (the old block of a failed realloc is marked).
fn fail_walk() {
    let old_ptr = if crate::m45::FAIL[2].load(Relaxed) == 3 { crate::m45::FAIL_OLD[1].load(Relaxed) } else { 0 };
    wiiflash_heap_walk(FAIL_WALK.0.get(), old_ptr as *mut u8);
}
fn thread_self() -> usize {
    unsafe { wiiflash_host_thread() as usize }
}
fn thread_name(id: usize) -> &'static str {
    let t = &crate::m45::THREADS;
    if id == 0 { "?" } else if id == t[0].load(Relaxed) { "ruffle" } else if id == t[1].load(Relaxed) { "audio" } else { "other" }
}
/// Memory history (Mission 46): every play loop for the first 60 loops of a game, then every 30th (about 1-2 s), plus
/// load milestones; the last MEMHIST_N kept. Each sample: what (0 = play loop, else MILESTONES index), game loop,
/// root frame, Rust heap, malloc heap, malloc in use, malloc free, MEM1 left, MEM2 left (KiB). Fixed size, no heap.
const MEMHIST_N: usize = 16;
const MILESTONES: [&str; 4] = ["loop", "before load", "SWF loaded", "player built"];
static MEMHIST: [[AtomicU32; 9]; MEMHIST_N] = [const { [const { AtomicU32::new(0) }; 9] }; MEMHIST_N];
static MEMHIST_SEQ: AtomicU32 = AtomicU32::new(0);
fn memhist_sample(what: u32, game_loop: u32) {
    let m = mem();
    let seq = MEMHIST_SEQ.fetch_add(1, Relaxed) + 1;
    let row = &MEMHIST[seq as usize % MEMHIST_N];
    let v = [what, game_loop, HB_FRAME.load(Relaxed), (heap_current() / 1024) as u32, m[0] / 1024, m[1] / 1024, m[2] / 1024,
             m[3] / 1024, m[4] / 1024];
    for (f, x) in row.iter().zip(v) {
        f.store(x, Relaxed);
    }
}
/// Mission 62: memory timeline. About every 10 s of play one heap-walk sample (the walk reads chunk headers under
/// newlib's lock, a few ms on the Wii); the last MEMTL_N kept in fixed statics (no heap). Generic: no game or Replay
/// detection, the rows show how memory develops over the last ~8 minutes. Columns: seconds since the game started,
/// game loop, root frame, Rust live, heap span (MEM1+MEM2 regions), in use, free, free pieces, largest free, top,
/// M57 region span and live (KiB), allocation failures so far.
const MEMTL_N: usize = 48;
const MEMTL_W: usize = 13;
static MEMTL: [[AtomicU32; MEMTL_W]; MEMTL_N] = [const { [const { AtomicU32::new(0) }; MEMTL_W] }; MEMTL_N];
static MEMTL_SEQ: AtomicU32 = AtomicU32::new(0);
fn memtl_sample(secs: u32, game_loop: u32) {
    let mut w = WfWalk::ZERO;
    wiiflash_heap_walk(&mut w, std::ptr::null_mut());
    let g = crate::dmaregion::stats();
    let seq = MEMTL_SEQ.fetch_add(1, Relaxed) + 1;
    let row = &MEMTL[seq as usize % MEMTL_N];
    let v = [secs, game_loop, HB_FRAME.load(Relaxed), (heap_current() / 1024) as u32, (w.r1 + w.r2) / 1024, w.used / 1024,
             w.free_b / 1024, w.free_n, w.big_free / 1024, w.top / 1024, (g[0] / 1024) as u32, (g[1] / 1024) as u32,
             crate::m45::FAILS.load(Relaxed) as u32];
    for (f, x) in row.iter().zip(v) {
        f.store(x, Relaxed);
    }
}
/// Mission 62: the timeline as text, oldest first (allocates; normal context only).
pub fn memtl_text() -> String {
    let last = MEMTL_SEQ.load(Relaxed);
    let mut s = format!("  Memory timeline (M62, about every 10 s of play, oldest first; KiB): {} samples
", last);
    s += "    t_s   loop  frame |  Rust | span    use   free pieces largest  top | region span  live | fails
";
    for q in last.saturating_sub(MEMTL_N as u32 - 1)..=last {
        if q == 0 {
            continue;
        }
        let r: [u32; MEMTL_W] = std::array::from_fn(|i| MEMTL[q as usize % MEMTL_N][i].load(Relaxed));
        s += &format!("  {:>5} {:>6} {:>6} | {:>5} | {:>5} {:>6} {:>6} {:>6} {:>7} {:>4} | {:>11} {:>5} | {:>5}
",
                      r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7], r[8], r[9], r[10], r[11], r[12]);
    }
    s
}
/// Mission 46: one-paragraph heap walk report (performance recorder and diagnostics). Allocates (normal context only).
pub fn heap_walk_text() -> String {
    let mut w = WfWalk::ZERO;
    wiiflash_heap_walk(&mut w, std::ptr::null_mut());
    let rust: [usize; 24] = std::array::from_fn(|c| crate::m45::CLS_B[c].load(Relaxed));
    let mut s = format!("  Heap walk (M46):     {}, {} region(s) {}+{} KiB | in use {} KiB in {} blocks | free {} KiB in {} + top {} KiB | biggest free {} KiB | MEM1 handed to malloc at boot {} KiB\n",
        w.status(), w.regions, w.r1 / 1024, w.r2 / 1024, w.used / 1024, w.used_n, w.free_b / 1024, w.free_n, w.top / 1024,
        w.big_free / 1024, unsafe { wiiflash_host_mem1_claimed() } / 1024);
    s += &format!("  Free chunks by size (M56, top excluded), count/KiB: <256 B {}/{} | <4 KiB {}/{} | <64 KiB {}/{} | <1 MiB {}/{} | >=1 MiB {}/{}\n",
        w.free_hn[0], w.free_hb[0] / 1024, w.free_hn[1], w.free_hb[1] / 1024, w.free_hn[2], w.free_hb[2] / 1024, w.free_hn[3],
        w.free_hb[3] / 1024, w.free_hn[4], w.free_hb[4] / 1024);
    s += "  In use by size class (malloc chunks KiB / blocks | Rust live KiB / blocks):\n";
    for c in 0..24 {
        if w.cls_n[c] != 0 || rust[c] != 0 {
            s += &format!("    < {:>9} B: {:>6} / {:>6} | {:>6} / {:>6}\n", 1u64 << c, w.cls_b[c] / 1024, w.cls_n[c], rust[c] / 1024,
                          crate::m45::CLS_N[c].load(Relaxed));
        }
    }
    s += &format!("  Largest in-use blocks KiB: {:?}\n", w.largest.map(|x| x / 1024));
    s += &format!("  Largest live Rust blocks (M147, owner when made): {}\n", crate::m45::live_line());
    s
}

/// Diagnostic only: never resets, recovers or touches the player. Reports when
/// the play loop makes no progress for 6 s (normal loops take < 0.2 s), then
/// refreshes every 2 s; if the loop resumes it says so. If this screen never
/// appears during a freeze, the whole system (interrupts/GPU/IOS) is stalled.
fn start_watchdog() {
    let _ = std::thread::Builder::new().name("watchdog".into()).stack_size(64 << 10).spawn(|| {
        unsafe { wiiflash_host_watchdog_prio() };
        let (mut last_loops, mut stalled_s, mut reported) = (HB_LOOPS.load(Relaxed), 0u32, false);
        // Mission 115 (O3.a): work seen while the loop is stalled (newlib allocation count, Rust heap), lock-free reads
        let work = || { let mut t = [0u32; 4]; unsafe { wiiflash_host_mem_tracked(t.as_mut_ptr()) }; (t[3], heap_current()) };
        let (mut last_work, mut idle) = (work(), 0u32);
        // Mission 121 (B1): the HOME escape while a stall screen is shown (100 ms samples; src/m121.rs)
        let mut esc = crate::m121::Escape::Off;
        loop {
            for _ in 0..5 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                crate::m152t::sample(); // Mission 152 (D1)
                if crate::m121::ESCAPING.load(Relaxed) {
                    // the player thread is leaving: no more console output from here (it shuts everything down)
                    crate::m121::WD_PARKED.store(true, Relaxed);
                    loop {
                        std::thread::sleep(std::time::Duration::from_millis(1000));
                    }
                }
                if reported && esc != crate::m121::Escape::Off {
                    esc = crate::m121::escape_step(esc, crate::m121::buttons_held(), &mut ruffle_core::wiiflash_m121::request);
                }
            }
            let loops = HB_LOOPS.load(Relaxed);
            let ph = HB_PHASE.load(Relaxed);
            let w = work();
            if w != last_work { idle = 0; last_work = w; } else { idle += 1; }
            if loops != last_loops || ph == 0 || ph == 5 {
                if reported && loops != last_loops {
                    say!("[watchdog] play loop resumed after {} s (loop {})", stalled_s / 2, loops);
                    // Mission 115: give the screen back to the game (the play loop hides the console)
                    if crate::m115::WATCH.load(Relaxed) && crate::m115::WD_SHOWN.load(Relaxed) { crate::m115::WD_HIDE.store(true, Relaxed); }
                }
                last_loops = loops;
                stalled_s = 0;
                reported = false;
                esc = crate::m121::Escape::Off;
                continue;
            }
            stalled_s += 1; // half-seconds
            let step = crate::m115::watch_step(crate::m115::WATCH.load(Relaxed), stalled_s, idle);
            if step == crate::m115::Watch::Quiet {
                continue;
            }
            if !reported {
                esc = crate::m121::escape_start(); // Mission 121 (B1)
                unsafe { wgx_show_console(1) };
                crate::m115::WD_SHOWN.store(true, Relaxed);
                if step == crate::m115::Watch::Loading { crate::m115::WD_NOTICES.fetch_add(1, Relaxed); } else { WD_REPORTS.fetch_add(1, Relaxed); }
            }
            reported = true;
            if step == crate::m115::Watch::Loading {
                let cat = ruffle_core::wiiflash_profile::CURRENT.load(Relaxed) as usize;
                let cat = ruffle_core::wiiflash_profile::NAMES.get(cat).copied().unwrap_or("none");
                say!("[2J[1;1H");
                say!("");
                say!("  SWFii: STILL LOADING - the game is working ({} s).", stalled_s / 2);
                say!("");
                say!("  This game does a lot of work before its next picture.");
                say!("  Please wait: it continues by itself. Nothing is frozen.");
                say!("");
                if let Some(h) = crate::m121::hint(esc) {
                    say!("{h}"); // Mission 121 (B1)
                    say!("");
                }
                say!("  (loop {} frame {} | {} | {} | work {} | Rust heap {} KiB of {} KiB)", loops, HB_FRAME.load(Relaxed),
                    PHASES.get(ph as usize).copied().unwrap_or("?"), cat, w.0, kib(heap_current()), kib(heap_limit()));
                continue;
            }
            {
                let cat = ruffle_core::wiiflash_profile::CURRENT.load(Relaxed) as usize;
                let cat = ruffle_core::wiiflash_profile::NAMES.get(cat).copied().unwrap_or("none");
                let gx = ["idle/presented", "draw submit", "begin frame", "GX_DrawDone #1 (GPU)", "GX_CopyDisp", "GX_DrawDone #2 (GPU)", "VSync wait"];
                let st = unsafe { wgx_debug_stage() } as usize;
                say!("\x1b[2J\x1b[1;1H");
                say!("[watchdog] NO PROGRESS for {} s - loop {} frame {}", stalled_s / 2, loops, HB_FRAME.load(Relaxed));
                if let Some(h) = crate::m121::hint(esc) {
                    say!("{h}"); // Mission 121 (B1)
                }
                say!("[watchdog] loop phase: {}", PHASES.get(ph as usize).copied().unwrap_or("?"));
                say!("[watchdog] Ruffle profiler category: {}", cat);
                say!("[watchdog] GX step: {} | GX frames presented {}", gx.get(st).copied().unwrap_or("?"), unsafe { wgx_debug_frames() });
                // Lock-free reads only (no mallinfo/allocation: the stalled thread may hold the malloc lock).
                say!("[watchdog] Rust heap {} KiB peak {} KiB limit {} KiB", kib(heap_current()), kib(heap_peak()), kib(heap_limit()));
                let mut d=[0u32;98];
                unsafe { wgx_debug_snapshot(d.as_mut_ptr()) };
                say!("GX frame {} draws {} verts {} maxbatch {} bad {}",d[0],d[1],d[2],d[3],d[11]);
                say!("op {} completed draw {} maxidx {} state {:x}",d[4],d[5],d[12],d[14]);
                say!("completion requested {} issued {} returned {}",d[6],d[7],d[8]);
                say!("finish IRQ before {} now {} token want {:04x} GPU {:04x}",d[9],d[25],d[10],d[24]);
                say!("CP status {:04x} control {:04x} FIFO bytes {}",d[16],d[17],d[20]);
                say!("FIFO physical read {:08x} write {:08x}",d[18],d[19]);
                say!("PI cause {:08x} mask {:08x} PE control {:04x}",d[21],d[22],d[23]);
                say!("Last four draws: seq op vtx idx texture dimensions state batches");
                for back in (0..4u32).rev() {
                    if d[1]<=back {continue;}
                    let i=26+(((d[1]-1-back)%8)*8) as usize;
                    say!("{} {} {} {} {:08x} {:08x} {:08x} {}",d[i],d[i+1],d[i+2],d[i+3],d[i+4],d[i+5],d[i+6],d[i+7]);
                }
                say!("FIFO cursor words {:08x} {:08x} {:08x} {:08x}",d[90],d[91],d[92],d[93]);
                say!("                  {:08x} {:08x} {:08x} {:08x}",d[94],d[95],d[96],d[97]);
                say!("Diagnostic only. Photograph once; power off if still frozen.");
            }
        }
    });
}


fn puts(s: &str) {
    let mut v: Vec<u8> = s.bytes().map(|b| if b == 0 { b'?' } else { b }).collect();
    v.push(0);
    unsafe { wiiflash_host_puts(v.as_ptr() as *const c_char) };
}

/// ASCII-only, printable, truncated: safe and readable on the console font.
fn clean(s: &str, max: usize) -> String {
    let mut o: String = s.chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect();
    if o.len() > max {
        o.truncate(max.saturating_sub(1));
        o.push('~');
    }
    o
}

/// Clear the console and draw a page (lines wrapped to the console width).
fn page(lines: &[String]) {
    let mut out = String::from("\x1b[2J\x1b[1;1H");
    let mut n = 0;
    for l in lines {
        let l = clean(l, 400);
        let mut rest = l.as_str();
        loop {
            let cut = rest.len().min(COLS);
            let _ = writeln!(out, " {}", &rest[..cut]);
            n += 1;
            rest = &rest[cut..];
            if rest.is_empty() || n >= 27 {
                break;
            }
        }
        if n >= 27 {
            break;
        }
    }
    puts(&out);
}

fn mem() -> [u32; 5] {
    let mut m = [0u32; 5];
    unsafe { wiiflash_host_mem(m.as_mut_ptr()) };
    m
}
/// Mission 31: "malloc heap" is the memory malloc really holds (M30's "malloc arena" was newlib's figure, which
/// counts the ~230 MiB address gap between MEM1 and MEM2). "free" is all free pieces together; "largest block"
/// is the biggest single allocation possible now, which is what a game load needs.
fn mem_line_with(largest: Option<u32>) -> String {
    let m = mem();
    format!(
        "Heap: Rust {} KiB (peak {}, budget {}), GX bufs {} KiB | malloc heap {} KiB, free {} KiB{} | MEM1 left {} KiB, MEM2 left {} KiB",
        kib(heap_current()), kib(heap_peak()), kib(heap_limit()), kib(wiiflash_gx::device_bytes_live()),
        m[0] / 1024, m[2] / 1024, largest.map(|b| format!(", largest block {} KiB", b / 1024)).unwrap_or_default(),
        m[3] / 1024, m[4] / 1024
    )
}
/// In-game pages (rebuilt every frame): no trial allocations.
fn mem_line() -> String {
    mem_line_with(None)
}
/// Game list, load and failure screens: also measures the largest block (about 12 malloc/free pairs).
fn mem_line_probe() -> String {
    mem_line_with(Some(unsafe { wiiflash_host_largest_block() }))
}

fn input() -> (u32, u32, Option<(f64, f64)>) {
    let (mut d, mut h, mut ir) = (0u32, 0u32, [0f32; 3]);
    unsafe { wiiflash_host_input(&mut d, &mut h, ir.as_mut_ptr()) };
    (d, h, (ir[2] != 0.0).then_some((ir[0] as f64, ir[1] as f64)))
}

include!("controls_menu.rs");

// ------------------------------------------------------------------ games list
struct Game {
    path: PathBuf,
    root: &'static str,
    name: String,
    size: u64,
    /// Mission 117 (M5): a game folder with swfii.txt (path = its main SWF, name = "<folder>/<main>")
    folder: Option<crate::gamefolder::FolderGame>,
    /// list order: the lower-case file name; a folder sorts as if it were "<title>.swf"
    sort: String,
}

/// Mission 118: the list entry of a folder game (swfii.txt, one .swf, or several .swf files).
fn folder_entry(fg: crate::gamefolder::FolderGame, tag: &'static str, fname: &str) -> Game {
    let (path, size) = if fg.main.is_empty() {
        // start file not chosen yet: the folder; size = all top-level .swf files
        let size = fg.choices.iter().map(|c| std::fs::metadata(fg.dir.join(c)).map_or(0, |m| m.len())).sum();
        (fg.dir.clone(), size)
    } else {
        let main = fg.main_path();
        let size = std::fs::metadata(&main).map_or(0, |m| m.len());
        (main, size)
    };
    let sort = format!("{}.swf", fg.label().to_ascii_lowercase());
    Game { path, root: tag, name: format!("{fname}/{}", fg.main), size, sort, folder: Some(fg) }
}

fn scan() -> (Vec<Game>, Vec<String>) {
    let mut games = Vec::new();
    let mut notes = Vec::new();
    crate::m118::load_picks(); // Mission 118: remembered start files of game folders with several .swf files
    let t0 = std::time::Instant::now();
    let mut folders = [0u32; 4]; // Mission 118 log: game folders, several-.swf folders, categories, not listed
    for (tag, dir) in GAME_ROOTS {
        match std::fs::read_dir(dir) {
            Ok(rd) => {
                let before = games.len();
                for e in rd.flatten() {
                    if games.len() >= MAX_ENTRIES {
                        notes.push(format!("{tag}: more than {MAX_ENTRIES} files, list truncated"));
                        break;
                    }
                    let path = e.path();
                    let fname = e.file_name().to_string_lossy().into_owned();
                    // Mission 118 (F1-F5): automatic game folders, category folders and wrapper folders; swfii.txt wins.
                    if !fname.starts_with('.') && crate::m118::auto_folders() && e.file_type().is_ok_and(|t| t.is_dir()) {
                        let (c, cnotes) = crate::gamefolder::classify(&path, crate::m117::swfii_txt(), true, &|d| crate::m118::pick_for(d));
                        for n in cnotes {
                            notes.push(format!("{tag}: folder {fname}: {n}"));
                        }
                        match c {
                            crate::gamefolder::Classified::Game(fg) => {
                                for n in &fg.notes {
                                    notes.push(format!("{tag}: {fname}/swfii.txt: {n}"));
                                }
                                folders[0] += 1;
                                if fg.kind == crate::gamefolder::Kind::Multi {
                                    folders[1] += 1;
                                    notes.push(format!("{tag}: folder {fname}: {} .swf files, start file {}", fg.choices.len(),
                                        if fg.main.is_empty() { "chosen at the first start".to_string() } else { format!("{} (remembered or detected)", fg.main) }));
                                } else if fg.dir != fg.top {
                                    notes.push(format!("{tag}: folder {fname}: looked through to {}", fg.dir.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())));
                                }
                                games.push(folder_entry(fg, tag, &fname));
                            }
                            crate::gamefolder::Classified::Category(list) => {
                                folders[2] += 1;
                                notes.push(format!("{tag}: folder {fname}: category, {} games", list.len()));
                                for f in list {
                                    if games.len() >= MAX_ENTRIES {
                                        break;
                                    }
                                    let file = f.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                                    let size = std::fs::metadata(&f).map_or(0, |m| m.len());
                                    let sort = file.to_ascii_lowercase();
                                    games.push(Game { path: f, root: tag, name: format!("{fname}/{file}"), size, folder: None, sort });
                                }
                            }
                            crate::gamefolder::Classified::Skip(why) => {
                                folders[3] += 1;
                                if let Some(why) = why {
                                    notes.push(format!("{tag}: folder {fname} is not listed: {why}"));
                                }
                            }
                        }
                        continue;
                    }
                    // Mission 117 (M5): a folder with a valid swfii.txt is one game (its other SWFs stay hidden).
                    if !fname.starts_with('.') && crate::m117::swfii_txt() && e.file_type().is_ok_and(|t| t.is_dir()) {
                        match crate::gamefolder::read(&path) {
                            Some(Ok(fg)) => {
                                let main = fg.main_path();
                                let size = std::fs::metadata(&main).map_or(0, |m| m.len());
                                for n in &fg.notes {
                                    notes.push(format!("{tag}: {fname}/swfii.txt: {n}"));
                                }
                                let sort = format!("{}.swf", fg.label().to_ascii_lowercase());
                                games.push(Game { path: main, root: tag, name: format!("{fname}/{}", fg.main), size, sort, folder: Some(fg) });
                            }
                            Some(Err(why)) => notes.push(format!("{tag}: folder {fname} is not listed: {why}")),
                            None => {}
                        }
                        continue;
                    }
                    // Skip hidden files and macOS "._" resource forks; only regular files.
                    if fname.starts_with('.') || !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("swf")) {
                        continue;
                    }
                    let Ok(md) = e.metadata() else { continue };
                    if !md.is_file() {
                        continue;
                    }
                    let sort = fname.to_ascii_lowercase();
                    games.push(Game { path, root: tag, name: fname, size: md.len(), folder: None, sort });
                }
                notes.push(format!("{tag}: {} SWF file(s) in {dir}", games.len() - before));
            }
            Err(e) if tag == "SD" => notes.push(format!("SD: cannot open {dir} ({e})")),
            Err(_) => {}
        }
    }
    games.sort_by(|a, b| (&a.sort, a.root).cmp(&(&b.sort, b.root)));
    if crate::m118::auto_folders() {
        notes.push(format!("Mission 118 scan: {} games, {} game folders ({} with several .swf), {} category folders, {} folders not listed, {} ms",
            games.len(), folders[0], folders[1], folders[2], folders[3], t0.elapsed().as_millis()));
    }
    crate::m117::folder_notes(&notes);
    (games, notes)
}

/// Mission 118: "Which file starts the game?" for a game folder with several .swf files. Remembers the choice and
/// returns the game with that start file; None = backed out (B / HOME).
fn choose_start_file(g: &Game) -> Option<Game> {
    let fg = g.folder.as_ref()?;
    crate::m1162::reveal(); // a text screen
    menu_release_gate();
    input();
    let current = (!fg.main.is_empty()).then_some(fg.main.as_str());
    let mut p = menu::StartPicker::new(fg.choices.clone(), current);
    let title = clean(fg.label(), COLS - 4);
    let mut dirty = true;
    loop {
        if dirty {
            draw_lines(&p.lines(&title));
            dirty = false;
        }
        unsafe { wiiflash_host_vsync(); wiiflash_host_keyboard_flush(); }
        let (d, h, _) = input();
        match p.handle(d, h) {
            menu::StartPick::None => {}
            menu::StartPick::Redraw => dirty = true,
            menu::StartPick::Cancel => return None,
            menu::StartPick::Confirm(main) => {
                match crate::m118::remember_pick(&fg.top, &main) {
                    Ok(()) => say!("[M118] {}: start file {main} remembered", fg.folder),
                    Err(e) => say!("[M118] {}: start file {main} not remembered ({e})", fg.folder),
                }
                let fg2 = fg.with_main(&main);
                return Some(folder_entry(fg2, g.root, &fg.folder));
            }
        }
    }
}

enum Choice {
    /// Game index; true = show the controller list even if a saved profile exists.
    Play(usize, bool),
    Exit,
    /// Mission 77: switch between the GX game browser and the classic console list.
    Switch,
}

fn selector(games: &mut Vec<Game>, notes: &mut Vec<String>, sel: &mut usize, message: &mut Option<String>) -> Choice {
    stage(2);
    crate::m1162::reveal(); // Mission 116.2: the classic list is a text screen (no GX frame ends a silent restart)
    const ROWS: usize = 15;
    let mut dirty = true;
    let mut repeat = 0u32;
    loop {
        m144_late_settle_tick(); // Mission 144 (A5)
        if *sel >= games.len().max(1) {
            *sel = games.len().saturating_sub(1);
        }
        if dirty {
            dirty = false;
            let mut l = vec![
                env!("SWFII_TITLE").to_string(), // Mission 116.1 (H9): VERSION.toml
                "Games folder: sd:/wiiflash/games/  (also usb:/wiiflash/games/)".to_string(),
                String::new(),
            ];
            if games.is_empty() {
                l.push("No .swf files found.".into());
                l.push("Copy SWF games to SD:/wiiflash/games/ and press 2 to rescan.".into());
                l.extend(notes.iter().cloned());
            } else {
                let top = sel.saturating_sub(ROWS / 2).min(games.len().saturating_sub(ROWS));
                for i in top..(top + ROWS).min(games.len()) {
                    let g = &games[i];
                    l.push(format!(
                        "{} {:<3} {:<54} {:>6} KiB",
                        if i == *sel { ">" } else { " " },
                        g.root,
                        clean(&g.name, 54),
                        g.size.div_ceil(1024)
                    ));
                }
                for _ in (top + ROWS).min(games.len()) - top..ROWS {
                    l.push(String::new());
                }
                l.push(format!("{} of {} games", *sel + 1, games.len()));
            }
            l.push(String::new());
            if let Some(m) = message.as_ref() {
                l.push(m.clone());
            } else {
                l.push(String::new());
            }
            l.push(mem_line_probe());
            l.push(audio_note());
            l.push("A or + (GameCube: Start): Choose controller, then play".into());
            l.push("UP/DOWN: Select    LEFT/RIGHT: Page    2: Rescan    1: Game browser    HOME: Exit".into());
            // Mission #11: redraw the console page while a copy is displayed (no white flash).
            unsafe { wgx_console_redraw_begin() };
            page(&l);
            unsafe { wgx_console_redraw_end() };
        }
        unsafe { wiiflash_host_vsync() };
        let (down, held, _) = input();
        unsafe {wiiflash_host_keyboard_flush()};
        if down & bit::HOME != 0 {
            return Choice::Exit;
        }
        if down & bit::ONE != 0 {
            CLASSIC_LIST.store(false, Relaxed); // Mission 77: back to the game browser
            return Choice::Switch;
        }
        if down & (bit::A | bit::PLUS) != 0 && !games.is_empty() {
            return Choice::Play(*sel, down & bit::PLUS != 0);
        }
        if down & bit::TWO != 0 {
            stage(1);
            (*games, *notes) = scan();
            *message = Some(format!("Rescanned: {} game(s)", games.len()));
            stage(2);
            dirty = true;
            continue;
        }
        // Auto-repeat after 18 frames, then every 4 frames.
        let nav = bit::UP | bit::DOWN | bit::LEFT | bit::RIGHT;
        let step = if down & nav != 0 {
            repeat = 0;
            held & nav
        } else if held & nav != 0 {
            repeat += 1;
            if repeat > 18 && repeat % 4 == 0 { held & nav } else { 0 }
        } else {
            repeat = 0;
            0
        };
        if step != 0 && !games.is_empty() {
            let n = games.len();
            let old = *sel;
            if step & bit::UP != 0 {
                *sel = (*sel + n - 1) % n;
            } else if step & bit::DOWN != 0 {
                *sel = (*sel + 1) % n;
            } else if step & bit::LEFT != 0 {
                *sel = sel.saturating_sub(ROWS);
            } else if step & bit::RIGHT != 0 {
                *sel = (*sel + ROWS).min(n - 1);
            }
            dirty |= old != *sel;
        }
    }
}

// ------------------------------------------------------------------ Mission 77 game browser
/// Layout files beside boot.dol (the user copies only SD:/apps/<app>/). Mission 79: optional; the same layouts are
/// built into boot.dol. The artwork comes from the themes/ folder (THEME_DIRS).
/// Mission 111: from the app folder (crate::appdir), no longer a hard-coded folder name.
fn browser_dirs() -> Vec<String> { crate::appdir::sub_dirs("browser") }
/// Same folder as the controller profiles (sd:/wiiflash/config/controls/).
const BROWSER_PREFS: &str = "sd:/wiiflash/config/browser.txt";
/// Artwork larger than this is not read.
const BROWSER_PNG_MAX: u64 = 4 << 20;
static CLASSIC_LIST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Mission 79: the controller entry chosen last (Choice::layout, 0 = none yet this session); highlighted first next time.
static LAST_CHOICE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Mission 80: Restart Game: the game (sha256) and the controls in effect when it was closed (also unsaved changes),
/// used again by the restarted game without the controller list or the configure question.
pub(crate) static RESTART_PROFILE: std::sync::Mutex<Option<(String, gamepad::Profile)>> = std::sync::Mutex::new(None);

/// Mission 79: theme images (swfii_game_browser_<4x3|16x9>_BASE_<NAME>.png) beside boot.dol. The first folder that
/// holds at least one theme file is used (SD first, then USB).
/// Mission 111: from the app folder (crate::appdir).
fn theme_dirs() -> Vec<String> { crate::appdir::sub_dirs("themes") }
/// Files in a themes folder looked at (names only; nothing is opened while listing).
const THEME_LIST_MAX: usize = 400;

/// Mission 78/79: the layout of ONE design (4:3 or 16:9): the app folder's Coordinate Editor export, or the identical
/// copy built into boot.dol when that file is missing, invalid or for the other canvas. Never fails for a good build.
fn browser_layout(aspect: crate::browser::Aspect) -> Result<(crate::browser::Layout, String), String> {
    let (cw, ch) = aspect.canvas();
    let mut errs = Vec::new();
    for dir in browser_dirs() {
        let path = format!("{dir}/{}", aspect.layout_file());
        let from_file = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))
            .and_then(|b| crate::browser::parse_layout(&String::from_utf8_lossy(&b)))
            .and_then(|l| if (l.cw, l.ch) == (cw as f32, ch as f32) { Ok(l) } else { Err(format!("canvas {} x {} is not the {} design", l.cw, l.ch, aspect.name())) });
        match from_file {
            Ok(l) => return Ok((l, path)),
            Err(e) => errs.push(e),
        }
    }
    let l = crate::browser::parse_layout(aspect.embedded_layout()).map_err(|e| format!("built-in layout: {e}"))?;
    Ok((l, format!("built-in layout ({})", errs.join("; "))))
}

/// Mission 79: list the themes folder (names only). Returns the themes and the folder they are in.
fn theme_scan() -> (Vec<crate::browser::Theme>, String) {
    let dirs = theme_dirs();
    for dir in &dirs {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        let names = rd.flatten().take(THEME_LIST_MAX).map(|e| e.file_name().to_string_lossy().into_owned());
        let themes = crate::browser::discover_themes(names);
        if !themes.is_empty() {
            return (themes, dir.clone());
        }
    }
    (Vec::new(), dirs.into_iter().next().unwrap_or_default())
}

/// Mission 79: the chosen theme's image for this design, as one GX texture. Any problem (no image for this design,
/// too large, not a PNG of exactly the canvas size, decode failure, no memory) is an Err: the caller shows black.
fn theme_texture(dir: &str, t: &crate::browser::Theme, aspect: crate::browser::Aspect) -> Result<wiiflash_gx::texels::TexImage, String> {
    let Some(file) = t.file(aspect) else {
        return Err(format!("theme {} has no {} image ({})", t.name(), aspect.name(), crate::browser::theme_file_name(&t.key, aspect)));
    };
    let path = format!("{dir}/{file}");
    match std::fs::metadata(&path) {
        Ok(m) if m.len() > BROWSER_PNG_MAX => return Err(format!("{file} is larger than 4 MiB")),
        Ok(_) => {}
        Err(e) => return Err(format!("{file}: {e}")),
    }
    let png = std::fs::read(&path).map_err(|e| format!("{file}: {e}"))?;
    let (cw, ch) = aspect.canvas();
    // The PNG bytes are freed when this returns; only the texture is kept.
    crate::browser::background_texture(&png, cw, ch).map_err(|e| format!("{file}: {e}"))
}

/// Mission 155.1 (C1): the saved theme, its list and its picture. A step that fails for a reason that can pass (the card
/// did not answer, a damaged read, no room yet) is tried `tries` times, with the freed heap trimmed in between; a
/// theme that really is not there (or has no picture for this design) is not. The owner's choice is never replaced by
/// another theme. Every failure goes to the session log with the memory at that moment.
struct ThemeLoad {
    themes: Vec<crate::browser::Theme>,
    dir: String,
    index: usize,
    tex: Option<wiiflash_gx::texels::TexImage>,
    /// what the status line says (None = shown as chosen)
    note: Option<String>,
    /// worth another try later
    again: bool,
    /// the saved choice (kept when settings are written while its picture is missing)
    wanted: Option<String>,
}
fn theme_load(aspect: crate::browser::Aspect, tries: u32) -> ThemeLoad {
    let mut out = ThemeLoad { themes: Vec::new(), dir: String::new(), index: 0, tex: None, note: None, again: false, wanted: None };
    for k in 0..tries.max(1) {
        if k > 0 {
            crate::m98::trim(2);
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        let pref = crate::browser::load_theme_pref_checked(Path::new(BROWSER_PREFS)).and_then(|p| {
            if crate::m1551::theme_test_fail() { Err("test: refused read".to_string()) } else { Ok(p) }
        });
        (out.themes, out.dir) = theme_scan();
        out.tex = None;
        let why = match pref {
            Err(e) => { out.index = out.themes.len(); out.again = true; Some(format!("Theme settings not readable ({e})")) }
            Ok(p) => {
                let (i, note) = crate::browser::initial_theme(&out.themes, p.as_deref());
                out.index = i;
                out.wanted = p.or_else(|| out.themes.get(i).map(|t| t.key.clone()));
                match out.themes.get(i) {
                    Some(t) => match theme_texture(&out.dir, t, aspect) {
                        Ok(tex) => { out.tex = Some(tex); None }
                        Err(e) => { out.again = t.file(aspect).is_some(); Some(format!("Theme {}: {e}", t.name())) }
                    },
                    None if out.themes.is_empty() => { out.again = true; Some(format!("No themes found in {}", out.dir)) }
                    None => { out.again = note.is_some(); note } // "None (black)" chosen: no note
                }
            }
        };
        match why {
            None => {
                if out.tex.is_some() { crate::appdir::ui_note(true); }
                if k > 0 || crate::m1551::theme_failed() {
                    crate::m1551::theme_event(&format!("shown (try {})", k + 1));
                }
                out.note = None;
                out.again = false;
                return out;
            }
            Some(w) => {
                crate::appdir::ui_note(false);
                say!("[M79] {w}; plain black background");
                crate::m1551::theme_event(&format!("NOT shown (try {}): {w} | largest obtainable {} KiB | {}", k + 1, unsafe { wiiflash_host_largest_block() } / 1024,
                    if out.again { "tried again" } else { "final" }));
                out.note = Some(format!("{w}. Plain black background."));
                if !out.again { return out; }
            }
        }
    }
    out
}

/// Preview images: <games folder>/<game name>.png|.jpg|.jpeg|.gif, or the same name in <games folder>/previews/.
/// The folders are listed once per scan (no SD access while moving through the list).
fn preview_index(games: &[Game]) -> std::collections::HashSet<String> {
    let mut set = std::collections::HashSet::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for g in games {
        // Mission 117: a folder game also looks in its folder and in the games folder (preview_candidates)
        let cands: Vec<PathBuf> = match &g.folder {
            Some(f) => crate::gamefolder::preview_candidates(f).into_iter().map(|(d, _)| d).collect(),
            None => g.path.parent().map(|d| vec![d.to_path_buf(), d.join("previews")]).unwrap_or_default(),
        };
        for d in cands {
            if !dirs.iter().any(|x| *x == d) {
                dirs.push(d);
            }
        }
    }
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten().take(4000) {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            if [".png", ".jpg", ".jpeg", ".gif"].iter().any(|x| n.ends_with(x)) && !n.starts_with('.') {
                set.insert(d.join(&n).to_string_lossy().to_ascii_lowercase());
            }
        }
    }
    set
}
fn load_preview(g: &Game, index: &std::collections::HashSet<String>, max_w: u32, max_h: u32) -> Option<(Vec<u8>, u32, u32)> {
    let cands: Vec<(PathBuf, String)> = match &g.folder {
        Some(f) => crate::gamefolder::preview_candidates(f),
        None => {
            let dir = g.path.parent()?;
            let stem = g.path.file_stem()?.to_string_lossy().into_owned();
            vec![(dir.to_path_buf(), stem.clone()), (dir.join("previews"), stem)]
        }
    };
    for (sub, stem) in cands {
        for ext in ["png", "jpg", "jpeg", "gif"] {
            let p = sub.join(format!("{stem}.{ext}"));
            if !index.contains(&p.to_string_lossy().to_ascii_lowercase()) {
                continue;
            }
            // The index is lower case; FAT lookups ignore case, so the lower-case path opens the real file.
            let p = PathBuf::from(p.to_string_lossy().to_ascii_lowercase());
            match std::fs::metadata(&p) {
                Ok(m) if m.len() <= crate::browser::PREVIEW_MAX_FILE => {}
                _ => { say!("[M77] preview {} skipped (missing or over 2 MiB)", p.display()); continue; }
            }
            let Ok(bytes) = std::fs::read(&p) else { continue };
            match crate::browser::prepare_preview(&bytes, max_w, max_h) {
                Ok(x) => return Some(x),
                Err(e) => say!("[M77] preview {}: {e}", p.display()),
            }
        }
    }
    None
}
fn browser_entries(games: &[Game], layout: &crate::browser::Layout) -> Vec<crate::browser::Entry> {
    games.iter().map(|g| crate::browser::Entry::new(crate::browser::display_name(g.folder.as_ref().map_or(&g.name, |f| f.label()), g.root),
        format!("{} KiB - {}{}", g.size.div_ceil(1024), if g.root == "SD" { "SD card" } else { "USB" }, if g.folder.is_some() { " (game folder)" } else { "" }), layout)).collect()
}

/// The GX game browser. None = cannot run (assets missing or no memory): the caller shows the classic list.
/// Mission 88: create sd:/wiiflash/music when missing (failure is harmless: music is optional), read the MP3 list and the
/// music settings (browser.txt; defaults On / 50 %).
fn music_startup() {
    if let Err(e) = std::fs::create_dir_all(crate::music::MUSIC_DIR) {
        say!("[M88 music] could not create {}: {e} (music is optional; SWFii continues)", crate::music::MUSIC_DIR);
    }
    crate::music::set_prefs(crate::browser::load_music_prefs(Path::new(BROWSER_PREFS)));
    crate::music::set_shuffle(crate::browser::load_music_shuffle(Path::new(BROWSER_PREFS)));
    // Mission 119 (C2): browser.txt media_cache_mib (missing: 512)
    if let Some(n) = std::fs::read(BROWSER_PREFS).ok().and_then(|b| crate::spill::parse_limit(&String::from_utf8_lossy(&b))) {
        crate::spill::LIMIT_MIB.store(n, Relaxed);
    }
    music_rescan();
    say!("[M88 music] {}", crate::music::status_line());
}
/// Mission 89: values that differ on every start (and every Rescan) for the shuffle seed: the Wii timebase (startup
/// takes a different number of ticks each time) and the real-time clock.
fn music_entropy() {
    let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    crate::music::add_entropy(&[unsafe { wiiflash_host_ticks() }, clock]);
}
/// Mission 88: (re)read the music folder; returns the number of MP3 files found.
fn music_rescan() -> usize {
    match crate::music::scan(Path::new(crate::music::MUSIC_DIR)) {
        Ok(pl) => {
            let n = pl.tracks.len();
            say!("[M88 music] {n} MP3 file(s) in {} ({} other entries ignored{})", crate::music::MUSIC_DIR, pl.ignored, if pl.truncated { "; list truncated" } else { "" });
            music_entropy();
            crate::music::install(pl.tracks);
            say!("[M89 music] shuffle {}, first track {:?}", if crate::music::shuffle() { "on" } else { "off" }, crate::music::now_playing().map(|i| i + 1));
            n
        }
        Err(e) => {
            say!("[M88 music] {} not readable: {e}; no menu music", crate::music::MUSIC_DIR);
            crate::music::install(Vec::new());
            0
        }
    }
}

/// Mission 155.1 (H1): the diagnostic bundle (src/bundle.rs), only when chosen in a menu.
fn export_bundle(from: &str) -> String {
    let r = crate::bundle::write_in("sd:", &|w| {
        writeln!(w, "Written by: {} (build #{}) from the {from}", crate::recorder::BUILD_ID, crate::recorder::BUILD_STAMP)?;
        writeln!(w, "Restarts in this chain: {} | largest obtainable block now: {} KiB (fresh {} KiB) | Rust heap {} KiB", crate::m116::COUNT.load(Relaxed),
            unsafe { wiiflash_host_largest_block() } / 1024, crate::m141::ret::FRESH_KIB.load(Relaxed), kib(heap_current()))?;
        writeln!(w, "Return policy: {}", crate::m141::ret::line())?;
        writeln!(w, "Mission 155.1: {}", crate::m1551::line())?;
        writeln!(w, "Previous restart: {}", crate::m142::PREVIOUS_RESTART.lock().map(|p| if p.is_empty() { "completed, or none made".to_string() } else { p.clone() }).unwrap_or_default())?;
        writeln!(w, "Developer settings: {}", crate::devcfg::all_lines().join(" | "))
    });
    let s = match r {
        Ok(d) => d.text(),
        Err(e) => format!("Diagnostic bundle NOT saved: {e}"),
    };
    say!("[M155.1] {s}");
    s
}

fn gx_browser(games: &mut Vec<Game>, notes: &mut Vec<String>, sel: &mut usize, message: &mut Option<String>) -> Option<Choice> {
    use crate::browser::{Action, Aspect, Browser, Input, Renderer};
    stage(2);
    let _m1161 = crate::m1161::enter_browser(); // Mission 116.1: the watchdog's "game list running" flag
    let Some(mut dev) = (unsafe { OgcDevice::attach() }) else { return None };
    // Mission 78: the design follows the logical screen, which wiiflash_player_run set from the Wii's own aspect
    // setting (CONF_GetAspectRatio: 854 logical pixels on 16:9, 640 on 4:3); PAL/NTSC and 480i/480p only change the
    // height and refresh, never this choice.
    let (lw, lh) = dev.dims();
    let aspect = Aspect::for_screen(lw, lh);
    // Mission 79: the layout of the screen's own design is always available (app file or the built-in copy), so the
    // browser no longer depends on any image file. 4:3 and 16:9 are never drawn into each other.
    let (layout, layout_from) = match browser_layout(aspect) {
        Ok(x) => x,
        Err(e) => {
            say!("[M79] game browser layout: {e}");
            *message = Some(format!("Game browser not available ({e}). Classic list shown; 1: try again"));
            return None;
        }
    };
    dev.set_display_frame(None);
    // The artwork is drawn in the normal 24-bit framebuffer: hardware AA (16-bit samples) is switched off here. The game
    // renderer applies the user's AA setting again before its first frame (GxRenderBackend::submit_frame), as before.
    dev.set_hardware_aa(false);
    let (cw, ch) = aspect.canvas();
    let color = crate::browser::load_prefs(Path::new(BROWSER_PREFS));
    // Mission 79: themes are listed by name only; just the chosen theme's image for THIS design is decoded.
    // Mission 155.1 (C1): with bounded further tries (here, then at the frames of THEME_AGAIN while the list runs)
    let ThemeLoad { mut themes, dir: mut theme_dir, index: theme_i, tex: bg, note: theme_note, again: mut theme_again, wanted: mut theme_wanted } = theme_load(aspect, 3);
    const THEME_AGAIN: [u32; 4] = [30, 150, 600, 1800];
    let mut theme_frames = 0u32;
    fn theme_key_of(themes: &[crate::browser::Theme], b: &Browser, wanted: Option<&str>) -> String {
        match themes.get(b.theme) {
            Some(t) => t.key.clone(),
            None => wanted.unwrap_or(crate::browser::THEME_NONE).to_string(),
        }
    }
    macro_rules! theme_key { ($b:expr) => { theme_key_of(&themes, $b, if theme_again { theme_wanted.as_deref() } else { None }) }; }
    let inner = layout.preview_inner();
    let mut entries = browser_entries(games, &layout);
    let mut index = preview_index(games);
    let mut r = Renderer::with_canvas(&mut dev, (cw, ch), bg);
    let mut b = Browser::new(layout, games.len(), *sel, color);
    b.set_themes(themes.iter().map(|t| t.label(aspect)).collect(), theme_i);
    b.music = crate::music::prefs();
    b.set_music_tracks(crate::music::track_names()); // Mission 89: also music_tracks
    b.set_music_status(crate::music::now_playing(), crate::music::paused(), crate::music::shuffle());
    say!("[M79] game browser: {} design ({cw} x {ch}) on logical {lw} x {lh} (Wii aspect setting {}), layout {layout_from}, {} games, color {}, theme {} ({} found in {theme_dir}), background {}, view {:?}, textures {} KiB",
         aspect.name(), if OgcDevice::widescreen() { "16:9" } else { "4:3" }, games.len(), color.key(), theme_key!(&b), themes.len(),
         if r.has_background() { "theme image" } else { "plain black" }, r.view(), r.bytes() / 1024);
    for w in &b.layout.warnings { say!("[M78] layout warning: {w}"); }
    let said = match (message.take(), theme_note) {
        (Some(m), Some(t)) => Some(format!("{t} | {m}")), // Mission 155.1 (C1): a missing theme was hidden behind "Closed ..."
        (m, t) => m.or(t),
    };
    if let Some(m) = said {
        say!("[M77] {m}");
        b.message = Some(m);
    }
    let mut shown = false;
    let mut preview_for: Option<usize> = None;
    let mut rest = 0u32;
    let mut last_sel = usize::MAX;
    let mut msg_frames = 0u32;
    let choice = loop {
        m144_late_settle_tick(); // Mission 144 (A5)
        if theme_again {
            theme_frames += 1;
            if THEME_AGAIN.contains(&theme_frames) {
                let t = theme_load(aspect, 1);
                if !t.again {
                    // shown now, or known to be really missing
                    (themes, theme_dir, theme_again, theme_wanted) = (t.themes, t.dir, false, t.wanted);
                    b.set_themes(themes.iter().map(|x| x.label(aspect)).collect(), t.index);
                    r.set_background(&mut dev, t.tex);
                    b.message = Some(t.note.unwrap_or_else(|| "Theme shown again".to_string()));
                    msg_frames = 0;
                    b.mark_dirty();
                } else if theme_frames >= THEME_AGAIN[THEME_AGAIN.len() - 1] {
                    crate::m1551::theme_event("given up until the list is opened again; the saved choice is kept");
                }
            }
        }
        let (down, held, ir) = input();
        crate::m1161::mark(5); // Mission 116.1: first input poll (first time only)
        unsafe { wiiflash_host_keyboard_flush() };
        let pointer = ir.map(|(x, y)| r.view().to_design(x as f32, y as f32));
        let act = b.update(&Input { down, held, pointer });
        *sel = b.list.sel;
        match act {
            Action::Exit => break Choice::Exit,
            Action::Launch(i, c) => {
                *sel = i;
                break Choice::Play(i, c);
            }
            Action::Classic => {
                CLASSIC_LIST.store(true, Relaxed);
                *message = Some("Classic list (1: back to the game browser)".into());
                break Choice::Switch;
            }
            Action::Rescan => {
                stage(1);
                (*games, *notes) = scan();
                entries = browser_entries(games, &b.layout);
                index = preview_index(games);
                stage(2);
                b.set_count(games.len());
                // Mission 88: the music folder is read again too (new MP3 files; broken ones get another chance).
                music_rescan();
                b.set_music_tracks(crate::music::track_names()); // Mission 89: the track list follows the folder
                b.message = Some(format!("Rescanned: {} game(s), {} MP3 file(s)", games.len(), b.music_tracks));
                msg_frames = 0;
                preview_for = None;
                last_sel = usize::MAX;
            }
            Action::ThemeChanged(i) => {
                // Free the old image first, so two theme textures never coexist; then decode only this design's image.
                r.drop_background();
                theme_again = false; // the owner's new choice
                let (tex, what) = match themes.get(i) {
                    Some(t) => match theme_texture(&theme_dir, t, aspect) {
                        Ok(tex) => { crate::appdir::ui_note(true); (Some(tex), t.name()) }
                        Err(e) => {
                            crate::appdir::ui_note(false);
                            say!("[M79] theme {}: {e}", t.key);
                            (None, format!("{} - {e}; plain black background", t.name()))
                        }
                    },
                    None => (None, crate::browser::THEME_BLACK_LABEL.to_string()),
                };
                r.set_background(&mut dev, tex);
                let key = theme_key!(&b);
                b.message = Some(match crate::browser::save_prefs(Path::new(BROWSER_PREFS), b.color, Some(&key), Some(b.music)) {
                    Ok(()) => format!("Theme: {what} (saved)"),
                    Err(e) => format!("Theme: {what} (could not save: {e})"),
                });
                say!("[M79] theme changed to {key}; background {}; textures {} KiB", if r.has_background() { "theme image" } else { "plain black" }, r.bytes() / 1024);
                msg_frames = 0;
                b.mark_dirty();
            }
            Action::ColorChanged(c) => {
                let key = theme_key!(&b);
                b.message = Some(match crate::browser::save_prefs(Path::new(BROWSER_PREFS), c, Some(&key), Some(b.music)) {
                    Ok(()) => format!("Selection highlight color: {} (saved)", c.name()),
                    Err(e) => format!("Selection highlight color: {} (could not save: {e})", c.name()),
                });
                msg_frames = 0;
                b.mark_dirty();
            }
            Action::MusicChanged(m) => {
                // Mission 88: applied at once (volume from the next 10 ms of music; Off releases the decoder), then saved.
                crate::music::set_prefs(m);
                let key = theme_key!(&b);
                let what = if m.enabled { format!("Music: On, volume {}%", m.volume) } else { "Music: Off".to_string() };
                let extra = if m.enabled && b.music_tracks == 0 { " - no MP3 files in sd:/wiiflash/music" } else { "" };
                b.message = Some(match crate::browser::save_prefs(Path::new(BROWSER_PREFS), b.color, Some(&key), Some(m)) {
                    Ok(()) => format!("{what} (saved){extra}"),
                    Err(e) => format!("{what} (could not save: {e})"),
                });
                say!("[M88 music] settings: {}", crate::music::status_line());
                msg_frames = 0;
                b.mark_dirty();
            }
            Action::DevOpen => {
                // Mission 141 (H): Developer Settings from src/devcfg.rs (current values, legacy files in force)
                let s = crate::devcfg::settings();
                let legacy = crate::devcfg::legacy_set();
                let rows = crate::devcfg::DEFS.iter().enumerate().map(|(i, d)| crate::browser::DevRow {
                    label: d.label.into(),
                    group: crate::devcfg::GROUPS[d.group].into(),
                    help: d.help.into(),
                    applies: d.applies.text().into(),
                    choices: d.choices.iter().map(|c| c.label.to_string()).collect(),
                    cur: s.values[i],
                    default: d.default,
                    note: crate::devcfg::overridden_by(&s, &legacy, i).map(|f| format!("legacy file {f} is in force")).unwrap_or_default(),
                }).collect();
                b.dev = Some(crate::browser::DevPanel::new(rows, legacy.into_iter().collect()));
                b.mark_dirty();
            }
            Action::DevSave => {
                if let Some(d) = b.dev.as_mut() {
                    let old = crate::devcfg::settings();
                    let mut s = old.clone();
                    for (i, r) in d.rows.iter().enumerate() {
                        s.values[i] = r.cur;
                    }
                    let later = crate::devcfg::DEFS.iter().enumerate()
                        .any(|(i, def)| def.applies == crate::devcfg::Applies::Restart && s.values[i] != old.values[i]);
                    b.message = Some(match crate::devcfg::save_in("sd:/wiiflash", &s) {
                        Ok(()) => {
                            d.changed = false;
                            m141_reapply();
                            say!("[M141] developer settings saved: {}", crate::devcfg::report_lines().join(" | "));
                            format!("Developer Settings saved{}", if later { " - some changes apply after restarting SWFii" } else { "" })
                        }
                        Err(e) => format!("Developer Settings NOT saved: {e}"),
                    });
                    msg_frames = 0;
                    b.mark_dirty();
                }
            }
            Action::DevBundle => {
                b.message = Some(export_bundle("game list"));
                msg_frames = 0;
                b.mark_dirty();
            }
            Action::Music(cmd) => {
                // Mission 89: Music Player. Play, Previous, Next and a chosen track switch Music On when it was Off (saved).
                use crate::browser::MusicCmd;
                let key = theme_key!(&b);
                let wants_sound = matches!(cmd, MusicCmd::Pause(false) | MusicCmd::Previous | MusicCmd::Next | MusicCmd::Select(_));
                let mut saved = Ok(());
                if wants_sound && !b.music.enabled && b.music_tracks > 0 {
                    b.music.enabled = true;
                    crate::music::set_prefs(b.music);
                    saved = crate::browser::save_prefs(Path::new(BROWSER_PREFS), b.color, Some(&key), Some(b.music));
                }
                let name = |i: Option<usize>| i.and_then(|i| b.music_names.get(i).cloned()).unwrap_or_default();
                let what = match cmd {
                    MusicCmd::Shuffle(on) => {
                        crate::music::set_shuffle(on);
                        saved = crate::browser::save_prefs_with(Path::new(BROWSER_PREFS), b.color, Some(&key), Some(b.music), Some(on));
                        format!("Shuffle: {}", if on { "On" } else { "Off" })
                    }
                    MusicCmd::Pause(on) => {
                        crate::music::set_paused(on);
                        if on { "Music paused".to_string() } else { format!("Playing: {}", name(crate::music::now_playing())) }
                    }
                    MusicCmd::Previous => format!("Playing: {}", name(crate::music::previous())),
                    MusicCmd::Next => format!("Playing: {}", name(crate::music::next())),
                    MusicCmd::Select(i) => {
                        if crate::music::select(i) { format!("Playing: {}", name(Some(i))) } else { "That track is no longer available (press 2 to Rescan)".to_string() }
                    }
                };
                b.message = Some(match saved {
                    Ok(()) if matches!(cmd, MusicCmd::Shuffle(_)) => format!("{what} (saved)"),
                    Ok(()) => what,
                    Err(e) => format!("{what} (could not save: {e})"),
                });
                say!("[M89 music] {cmd:?}: {}", crate::music::status_line());
                msg_frames = 0;
                b.mark_dirty();
            }
            Action::None => {}
        }
        // Mission 89: what the music does now (shown on the Music Player page; redrawn only when it changes).
        b.set_music_status(crate::music::now_playing(), crate::music::paused(), crate::music::shuffle());
        // Mission 88: decoder events (track started, file skipped) to the log, not every frame.
        for l in crate::music::take_log() {
            say!("[M88 music] {l}");
        }
        // A message goes back to the help line after about 10 seconds.
        if b.message.is_some() {
            msg_frames += 1;
            if msg_frames > 600 {
                b.message = None;
                b.mark_dirty();
            }
        } else {
            msg_frames = 0;
        }
        // Preview: loaded once the selection has rested for 10 frames (scrolling stays smooth).
        let want = (!games.is_empty()).then_some(b.list.sel);
        if b.list.sel != last_sel {
            last_sel = b.list.sel;
            rest = 0;
        } else {
            rest = rest.saturating_add(1);
        }
        if want != preview_for && (rest >= 10 || want.is_none()) {
            preview_for = want;
            let img = want.and_then(|i| load_preview(&games[i], &index, inner.w as u32, inner.h as u32));
            r.set_preview(&mut dev, img.as_ref().map(|(v, w, h)| (&v[..], *w, *h)));
            b.mark_dirty();
        }
        if b.take_dirty() || !shown {
            r.draw(&mut dev, &b, &entries);
            if !shown {
                dev.show_console(false);
                shown = true;
            }
        }
        unsafe { wiiflash_host_vsync() };
        // Mission 116.1: progress for the watchdog; start-up breadcrumbs after a restart (logged once each)
        crate::m1161::LOOPS.fetch_add(1, Relaxed);
        crate::m1161::rmark(7); // Mission 144 (B2)
        crate::m1161::follow_step(&mut |l| say!("{l}"));
        crate::m1161::reap();
    };
    // GX has finished (end_frame waits for the GPU): free every browser texture before a game loads.
    say!("[M77] game browser closed after {} drawn frames", r.frames_drawn);
    drop(r);
    dev.show_console(true);
    Some(choice)
}

// ------------------------------------------------------------------ play
enum Outcome {
    /// Mission 118: "Change start file" in the controller list (game folders with several .swf files)
    ChangeStart,
    Selector(String),
    /// Mission 59: the game was closed through the normal unload path; load the same game again.
    Restart(String),
    LoadFailed(crate::load_error::LoadFailure),
    Exit,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Hidden,
    Diag,
    DiagInput,
    DiagMemory,
    Performance,
    AvmGc,
    Devices,
    Controller,
    Gpu,
}
const LIVE_PAGES: [Page; 8] = [Page::Diag, Page::DiagInput, Page::DiagMemory, Page::Performance, Page::AvmGc, Page::Devices, Page::Controller, Page::Gpu];

struct Timing {
    loops: u32,
    tick_us: u128,
    tick_worst: u128,
    present_us: u128,
    present_worst: u128,
    loads_us: u128,
    input_us: u128,
    gpu_us: u128,
    vsync_us: u128,
    frame_us: u128,
    frame_worst: u128,
    since: std::time::Instant,
}
impl Timing {
    fn new() -> Self {
        Self { input_us: 0, gpu_us: 0, vsync_us: 0, frame_us: 0, frame_worst: 0, loops: 0, tick_us: 0, tick_worst: 0, present_us: 0, present_worst: 0, loads_us: 0, since: std::time::Instant::now() }
    }
}

/// Text of one diagnostics page. `secs` is the length of the timing window: while
/// playing it is still growing, while paused it is the length before the pause.
fn diag_lines(g: &Game, info: &MovieInfo, p: &mut Player, c: &gamepad::Profile, t: &Timing, page_kind: Page, ctl_notes: &[String], secs: f64) -> Vec<String> {
    let secs = secs.max(0.001);
    let n = t.loops.max(1) as u128;
    let mut l = vec![
        format!("File: {}:{} ({} KiB)", g.root, g.name, g.size.div_ceil(1024)),
        format!("USB keyboard init {}; connected {}",KEYBOARD_STATUS.load(Relaxed),unsafe {wiiflash_host_keyboard_connected()}!=0),
        format!(
            "SWF v{}  {}  stage {}x{}  {} fps  frame {}/{}  compression {}",
            info.version,
            if info.as3 { "AVM2 (ActionScript 3)" } else { "AVM1 (ActionScript 1/2)" },
            info.width,
            info.height,
            info.fps,
            p.current_frame().map(|f| f.to_string()).unwrap_or("-".into()),
            info.frames,
            info.compression
        ),
        format!(
            "Loop {:.1}/s | Ruffle tick avg {} us worst {} | render+present avg {} us worst {} (incl. vsync) | loads {} us",
            t.loops as f64 / secs,
            t.tick_us / n,
            t.tick_worst,
            t.present_us / n,
            t.present_worst,
            t.loads_us / n
        ),
        mem_line(),
    ];
    if page_kind == Page::Controller {
        l.clear();
        l.push(format!("Selected: {} | connected {}",gamepad::DEVICES[c.device as usize],controller_snapshot(c.device).connected));
        let devices=present();
        l.push(format!("Detected: Remote {} Nunchuk {} Classic {} GameCube {:?} USB keyboard {}",devices.remote,devices.nunchuk,devices.classic,devices.gamecube,devices.usb_keyboard));
        l.push(format!("Preset: {}",gamepad::PRESETS[c.preset as usize]));
        l.push(format!("Sticks: left {} | right {}",gamepad::MODES[c.sticks[0] as usize],gamepad::MODES[c.sticks[1] as usize]));
        l.push(format!("Dead zone {}%; mouse speed {} pixels/s",c.deadzone,c.speed));
        for (name,b) in gamepad::BUTTONS.iter().zip(c.map.iter()) {
            if *b!=gamepad::Binding::default() {l.push(format!("{} = {}",name,b.label()));}
        }
        for note in ctl_notes {l.push(note.clone());}
        return l;
    }
    if page_kind == Page::Gpu {
        l.clear();
        let mut d=[0u32;98];
        unsafe { wgx_debug_snapshot(d.as_mut_ptr()) };
        l.push(format!("Present GPU/copy {} | VSync {} us/loop",t.gpu_us/n,t.vsync_us/n));
        l.push(format!("GX frame {} draws {} verts {} maxbatch {} rejected {}",d[0],d[1],d[2],d[3],d[11]));
        l.push(format!("Completion requested {} issued {} returned {}",d[6],d[7],d[8]));
        l.push(format!("Finish IRQ before {} now {} token want {:04x} GPU {:04x}",d[9],d[25],d[10],d[24]));
        l.push(format!("CP status {:04x} control {:04x} FIFO bytes {}",d[16],d[17],d[20]));
        l.push(format!("Watchdog no-progress reports this session: {}",WD_REPORTS.load(Relaxed)));
        if let Some(b) = backend::<OgcDevice>(p) {l.extend(b.stats.report_lines());}
        return l;
    }
    if page_kind == Page::Devices {
        l.clear();
        l.push(format!("File {}:{}",g.root,clean(&g.name,52)));
        l.push(format!("USB keyboard init {}; connected {}",KEYBOARD_STATUS.load(Relaxed),unsafe {wiiflash_host_keyboard_connected()}!=0));
        l.push(format!("USB: US boot layout; auto native keyboard {}",if AUTO_OSK.load(Relaxed) {"ON"}else{"OFF"}));
        l.push("Click an editable field: native keyboard opens without USB".into());
        l.push("Manual: pause menu, Controller Settings. Native keys apply immediately.".into());
        l.push("Done/Cancel closes; existing edits are not undone.".into());
        if audio_on() {l.extend(audio::report_lines(audio::DECODERS));}
        else {l.push(audio_note());}
        l.push("Sound counts: registered, starts, start failures, stops,".into());
        l.push("stop-all, transforms, all-zero transforms, stream starts".into());
        l.push("Counters are requests, not proof of audible output.".into());
        return l;
    }
    if page_kind == Page::Performance {
        use ruffle_core::wiiflash_profile as cpu;
        l.clear();
        l.push(format!("File {}:{}", g.root, clean(&g.name, 52)));
        l.push(format!("Loop {:.1}/s; SWF {:.1} fps; frame us avg {} max {}", t.loops as f64 / secs, info.fps, t.frame_us/n, t.frame_worst));
        l.push(format!("Input {} | tick {} | render {} | loaders {} us/loop", t.input_us/n, t.tick_us/n, t.present_us/n, t.loads_us/n));
        l.push(format!("Present GPU/copy {} | VSync {} us/loop (inside render)", t.gpu_us/n, t.vsync_us/n));
        l.push(format!("Detailed CPU profiling {}; exclusive us/loop / worst call", if !cfg!(feature="cpu-profile") { "NOT COMPILED" } else if CPU_ON.load(Relaxed) { "ON" } else { "OFF" }));
        let d=cpu::snapshot(false);
        for (i,b) in d.buckets.iter().enumerate() {
            if b.calls == 0 || [cpu::TIMERS,cpu::PRELOAD,cpu::SHAPE,cpu::TESS,cpu::INPUT,cpu::LOADS].contains(&i) { continue; }
            l.push(format!("{:<24} {:>7} / {:>7}", cpu::NAMES[i], b.ns as u128/1000/n, b.worst_ns/1000));
        }
        if CPU_ON.load(Relaxed) {
            l.push(format!("Flash advances {:.1}/s (loop rate differs)",d.frames as f64/secs));

        }
        if d.overflow>0 {l.push(format!("Depth overflow {}: excess stays with parent",d.overflow));}
        l.push(format!("Rust heap {} KiB; peak {}; budget {}", kib(heap_current()), kib(heap_peak()), kib(heap_limit())));
        l.push(format!("Audio underruns {} ({} frames)", audio::RING.underrun_events.load(Relaxed), audio::RING.underrun_frames.load(Relaxed)));
        return l;
    }
    if page_kind == Page::AvmGc {
        use ruffle_core::wiiflash_profile as cpu;
        let d=cpu::snapshot(false);
        l.clear();
        l.push(format!("File {}:{}",g.root,clean(&g.name,52)));
        l.push(format!("Detailed CPU profiling {}; exclusive us/loop / worst call",if CPU_ON.load(Relaxed) {"ON"} else {"OFF"}));
        l.push(format!("Loop {:.1}/s; requested {:.1}; Flash advances {:.1}/s",t.loops as f64/secs,info.fps,d.frames as f64/secs));
        for i in [cpu::AVM1,cpu::NATIVE,cpu::CALL_SETUP,cpu::RESOLVE,cpu::BUTTON,cpu::HOVER,cpu::GC,cpu::ACTIONS] {
            let b=&d.buckets[i];
            l.push(format!("{:<24} {:>7} / {:>7}",cpu::NAMES[i],b.ns as u128/1000/n,b.worst_ns/1000));
        }
        l.push(format!("Update GC/loop: alloc {} payload {} KiB freed {}",d.gc_counts[0] as u128/n,d.gc_counts[1] as u128/n/1024,d.gc_counts[6] as u128/n));
        l.push(format!("GC marked/traced/roots {:?} (window)",[d.gc_counts[2],d.gc_counts[3],d.gc_counts[7]]));
        l.push(format!("GC entry sleep/mark/marked/sweep {:?}",d.gc_phases));
        l.push(format!("Function setup alloc/payload KiB per loop {}/{} (subset)",d.setup_gc[0] as u128/n,d.setup_gc[1] as u128/n/1024));
        l.push(format!("Button/name probes per loop {}/{}",d.button_checks as u128/n,d.handler_names as u128/n));
        l.push(format!("Clip refs/path segments per loop {:?}",d.movie_paths.map(|v|v as u128/n)));
        l.push(format!("String literal/path/int/float {:?} (window)",d.string_sources));
        l.push("GC payload excludes headers/backing buffers; phases are entry counts".into());
        l.push(format!("Rust heap {} KiB; peak {}; budget {}",kib(heap_current()),kib(heap_peak()),kib(heap_limit())));
        return l;
    }
    if page_kind == Page::DiagMemory {
        let m = mem();
        l.push(String::new());
        l.push("MEMORY (explicit counters; no per-allocation tracking on the Wii)".into());
        let cache = backend::<OgcDevice>(p).map(|b| b.cache_bytes());
        l.extend(memory_report_lines(p, info, cache));
        let frag = if m[0] > 0 { m[2] as u64 * 100 / m[0] as u64 } else { 0 };
        l.push(format!(
            "malloc heap {} KiB: in use {} KiB, free inside heap {} KiB ({}%, in pieces; largest block shown on the game list)",
            m[0] / 1024, m[1] / 1024, m[2] / 1024, frag
        ));
        l.push(format!("MEM1 never-claimed {} KiB | MEM2 never-claimed {} KiB", m[3] / 1024, m[4] / 1024));
        if let Some(b) = backend::<OgcDevice>(p) {
            l.extend(b.stats.report_lines());
        }
        if audio_on() {
            l.extend(audio::report_lines(audio::DECODERS));
        }
        return l;
    }
    if let Some(s) = (p.storage() as &dyn Any).downcast_ref::<storage::SdStorage>() {
        l.push(format!(
            "Saves ({SAVES_DIR}): {} written, {} failed{}",
            s.writes_ok,
            s.writes_failed,
            s.last_error.as_ref().map(|e| format!(" - {e}")).unwrap_or_default()
        ));
    }
    if let Some(b) = backend::<OgcDevice>(p) {
        l.extend(b.stats.report_lines());
    }
    if audio_on() {
        l.extend(audio::report_lines(audio::DECODERS));
    } else {
        l.push(format!("Audio: off ({})", audio_note()));
    }
    l.push(format!("Controller: {} | connected {} | preset {}", gamepad::DEVICES[c.device as usize],controller_snapshot(c.device).connected,gamepad::PRESETS[c.preset as usize]));
    l.push(format!("A={} B={}",c.map[0].label(),c.map[1].label()));
    for n in ctl_notes {
        l.push(format!("  {n}"));
    }
    diag::with(|d| {
        l.push(format!("ActionScript errors: {} | Ruffle warnings: {} | trace lines: {}", d.error.total, d.warn.total, d.trace.total));
        if d.net.total > 0 {
            l.push(format!("Resource loads/links: {} (last: {})", d.net.total, d.net.lines.back().map(|s| s.as_str()).unwrap_or("")));
        }
        let (errs, warns, traces) = if page_kind == Page::Diag { (3, 3, 4) } else { (1, 1, 1) };
        for e in d.error.lines.iter().rev().take(errs).rev() {
            l.push(format!("  ERR  {e}"));
        }
        for w in d.warn.lines.iter().rev().take(warns).rev() {
            l.push(format!("  warn {w}"));
        }
        for tr in d.trace.lines.iter().rev().take(traces).rev() {
            l.push(format!("  >    {tr}"));
        }
        if page_kind == Page::DiagInput {
            l.push("Input log (pointer enter/leave and button transitions):".into());
            for i in d.input.lines.iter() {
                l.push(format!("  {i}"));
            }
        }
    });
    l
}

/// A diagnostics page shown while the game keeps running.
fn diag_page(g: &Game, info: &MovieInfo, p: &mut Player, c: &gamepad::Profile, t: &Timing, page_kind: Page, ctl_notes: &[String]) {
    let name=LIVE_PAGES.iter().position(|x|*x==page_kind).map_or("",|i|menu::DIAG_PAGES[i]);
    let mut lines=vec![format!("Live: {name} | 1+2+Down+B: hide | HOME: menu")];
    lines.extend(diag_lines(g,info,p,c,t,page_kind,ctl_notes,t.since.elapsed().as_secs_f64()));
    page(&lines);
}

/// What the pause menu needs from the running game.
struct WiiHost<'a> {
    g:&'a Game, info:&'a MovieInfo, p:&'a mut Player, timing:&'a Timing, ctl_notes:&'a [String],
    profile:gamepad::Profile, controls_base:&'a str, defaults:gamepad::Profile, secs:f64,
}
impl MenuHost for WiiHost<'_> {
    fn present(&self)->Present {present()}
    fn audio_on(&self)->bool {audio_on()}
    fn muted(&self)->bool {audio::RING.flags()&audio::FLAG_MUTE!=0}
    fn toggle_mute(&mut self) {let on=!self.muted();audio::RING.set_flag(audio::FLAG_MUTE,on);}
    fn right_first(&self)->bool {audio::RING.flags()&audio::FLAG_RIGHT_FIRST!=0}
    fn toggle_stereo(&mut self) {let on=!self.right_first();audio::RING.set_flag(audio::FLAG_RIGHT_FIRST,on);}
    fn text_smoothing(&self)->bool {wiiflash_gx::backend::GLYPH_AA.load(Relaxed)!=0}
    fn toggle_text_smoothing(&mut self) {
        let g=&wiiflash_gx::backend::GLYPH_AA;
        g.store(if g.load(Relaxed)!=0 {0} else {wiiflash_gx::backend::GLYPH_AA_ALPHA},Relaxed);
    }
    fn edge_smoothing(&self)->bool {wiiflash_gx::backend::EDGE_AA.load(Relaxed)!=0}
    fn toggle_edge_smoothing(&mut self) {
        let g=&wiiflash_gx::backend::EDGE_AA;
        g.store(if g.load(Relaxed)!=0 {0} else {wiiflash_gx::backend::EDGE_AA_ALPHA},Relaxed);
    }
    fn adaptive_resolution(&self)->Option<bool> {OgcDevice::widescreen().then(||wiiflash_gx::backend::ADAPTIVE.load(Relaxed))}
    fn toggle_adaptive_resolution(&mut self) {let a=&wiiflash_gx::backend::ADAPTIVE;a.store(!a.load(Relaxed),Relaxed);}
    fn hardware_aa(&self)->Option<bool> {OgcDevice::hardware_aa_supported().then(||wiiflash_gx::backend::HARDWARE_AA.load(Relaxed))}
    fn toggle_hardware_aa(&mut self) {
        if !OgcDevice::hardware_aa_supported() {return;}
        let a=&wiiflash_gx::backend::HARDWARE_AA;a.store(!a.load(Relaxed),Relaxed);
        // Mission 30: one preset whenever AA is switched on; Mission 41: the startup default (Sharper), was Balanced.
        if a.load(Relaxed) {wiiflash_gx::backend::AA_PRESET.store(wiiflash_gx::backend::STARTUP_AA_PRESET,Relaxed);}
    }
    fn aa_preset(&self)->Option<&'static str> {
        use wiiflash_gx::backend::{AA_PRESET,AA_PRESETS,HARDWARE_AA};
        (OgcDevice::hardware_aa_supported()&&HARDWARE_AA.load(Relaxed)).then(||AA_PRESETS[AA_PRESET.load(Relaxed) as usize].0)
    }
    fn step_aa_preset(&mut self,step:i32) {
        use wiiflash_gx::backend::{AA_PRESET,AA_PRESETS};
        let (n,now)=(AA_PRESETS.len() as i32,AA_PRESET.load(Relaxed) as i32);
        AA_PRESET.store((now+step).rem_euclid(n) as u8,Relaxed);
    }
    fn auto_keyboard(&self)->bool {AUTO_OSK.load(Relaxed)}
    fn toggle_auto_keyboard(&mut self) {AUTO_OSK.store(!AUTO_OSK.load(Relaxed),Relaxed);}
    fn cpu_compiled(&self)->bool {cfg!(feature="cpu-profile")}
    fn cpu_on(&self)->bool {CPU_ON.load(Relaxed)}
    fn toggle_cpu(&mut self) {
        let on=cfg!(feature="cpu-profile")&&!CPU_ON.load(Relaxed);CPU_ON.store(on,Relaxed);
        ruffle_core::wiiflash_profile::enable(on);
    }
    fn diag_lines(&mut self,page:usize)->Vec<String> {
        let kind=LIVE_PAGES[page.min(LIVE_PAGES.len()-1)];
        let lines=diag_lines(self.g,self.info,self.p,&self.profile,self.timing,kind,self.ctl_notes,self.secs);
        lines.iter().flat_map(|l|wrap_text(&clean(l,400),COLS-3)).collect()
    }
    /// Mission 79: saved for this game AND its controller entry (Controller Settings > Save for this game).
    fn save_profile(&mut self,p:&gamepad::Profile)->Result<(),String> {
        self.profile=p.clone();
        let path=controller_profile_path(self.controls_base,menu::choice_of(p,&present()));
        gamepad::save_profile(&path,p).map_err(|e|e.to_string())
    }
    fn default_profile(&self,_device:u8)->gamepad::Profile {self.defaults.clone()}
    /// Mission 89: Player 2 (files beside Player 1's: <game>.<controller>.p2.txt and <game>.player2.txt).
    fn present2(&self)->crate::player2::Present2 {present2()}
    fn load_player2_profile(&self,choice:menu::Choice)->Option<gamepad::Profile> {gamepad::load_profile(&crate::player2::profile_path(self.controls_base,choice))}
    fn last_player2(&self)->Option<crate::player2::Pick> {crate::player2::load_state(self.controls_base)}
    fn save_player2(&mut self,q:&crate::player2::Player2)->Result<(),String> {
        gamepad::save_profile(&crate::player2::profile_path(self.controls_base,q.pick.choice),&q.profile).map_err(|e|e.to_string())?;
        crate::player2::save_state(self.controls_base,q.pick).map_err(|e|e.to_string())
    }
    fn player2_changed(&mut self,q:Option<&crate::player2::Player2>) {
        say!("[M89] Player 2: {}",q.map_or("removed".to_string(),|q|q.pick.label()));
    }
    fn mapping_screen_p2(&mut self,choice:menu::Choice,current:&gamepad::Profile,defaults:&gamepad::Profile)->Result<Option<gamepad::Profile>,String> {
        let title=clean(&self.g.name,60);
        let b=backend::<OgcDevice>(&mut *self.p).ok_or_else(||"no graphics device".to_string())?;
        run_player2_mapping_screen(b.device_mut(),choice,&title,current,defaults)
    }
    /// Mission 80: the horizontal Wii Remote mapping screen, drawn with the paused game's GX device. Its Save returns the
    /// mappings; the menu writes them (Save for This Game) and applies them to the running game.
    fn mapping_screen(&mut self,choice:menu::Choice,current:&gamepad::Profile,defaults:&gamepad::Profile)->Result<Option<gamepad::Profile>,String> {
        let title=clean(&self.g.name,60);
        let b=backend::<OgcDevice>(&mut *self.p).ok_or_else(||"no graphics device".to_string())?;
        run_any_mapping_screen(b.device_mut(),choice,&title,current,defaults,|_|Ok(()))
    }
    /// Mission 34: sequential SD read speed. Reads up to 16 MiB of the largest .swf in this game's folder (often the
    /// game itself) in 64 KiB pieces into one reused buffer. Read-only; runs only when chosen; the game stays paused.
    fn export_bundle(&mut self)->String {export_bundle(&format!("paused game {}",self.g.name))}
    fn sd_read_test(&mut self)->String {
        let dir=self.g.path.parent().map(|d|d.to_path_buf()).unwrap_or_default();
        let mut best:Option<(u64,PathBuf)>=None;
        if let Ok(rd)=std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p=e.path();
                if !p.extension().is_some_and(|x|x.eq_ignore_ascii_case("swf")) {continue;}
                if let Ok(m)=e.metadata() {if best.as_ref().is_none_or(|b|m.len()>b.0) {best=Some((m.len(),p));}}
            }
        }
        let Some((size,path))=best else {return "SD read test: no .swf file found in the game folder".into()};
        let name=path.file_name().map(|n|n.to_string_lossy().to_string()).unwrap_or_default();
        let t0=std::time::Instant::now();
        let r=match crate::sd_read_speed(&path,16<<20,||t0.elapsed().as_secs_f64()) {
            Ok((n,s)) if n>0 && s>0.0 => format!("SD read: {:.1} MiB of {} in {:.2} s = {:.2} MiB/s (64 KiB pieces){}",
                n as f64/1048576.0,clean(&name,40),s,n as f64/1048576.0/s,if size<(10<<20) {"; file under 10 MiB, less reliable"} else {""}),
            Ok((n,_))=>format!("SD read test: read {n} bytes, too fast to time"),
            Err(e)=>format!("SD read test failed: {e}"),
        };
        say!("[M34] {r}");
        r
    }
}

// ------------------------------------------------------------------ recorder
/// Reports go to the root of the SD card, never to USB or the app folder.
const REPORT_DIR:&str="sd:/";
struct SdReports;
impl recorder::ReportStore for SdReports {
    fn highest_export(&self)->Result<u32,String> {recorder::scan_highest(Path::new(REPORT_DIR))}
    fn write_new(&self,name:&str,data:&[u8])->Result<(),recorder::WriteError> {
        let mut path=format!("{REPORT_DIR}{name}").into_bytes();path.push(0);
        let code=unsafe {wiiflash_host_write_new_file(path.as_ptr() as *const c_char,data.as_ptr(),data.len() as u32)};
        Err(recorder::WriteError::Failed(match code {
            0=>return Ok(()),
            17=>return Err(recorder::WriteError::Exists),
            28=>"SD card is full".into(),
            30|13=>"SD card is write-protected".into(),
            2|19=>"SD card not available".into(),
            n=>format!("SD write error {n}"),
        }))
    }
}

fn wii_probe(p:&mut recorder::Probe) {
    p.mem=Some(mem());
    let mut d=[0u32;98];
    unsafe {wgx_debug_snapshot(d.as_mut_ptr())};
    p.gx_rejected=Some(d[11]);
    let mut k=[0u32;6];
    unsafe {wgx_reject_kinds(k.as_mut_ptr())};
    p.gx_reject_kinds=Some(k);
    p.watchdog_reports=Some(WD_REPORTS.load(Relaxed));
    p.heap_walk=Some(heap_walk_text() + &trace_text() + &memtl_text()); // Mission 46 (+ M47 thread/sbrk trace, M62 timeline)
}

// ------------------------------------------------------------------ Mission 28: diagnostic bridge
unsafe extern "C" {
    fn wgx_capture_info(out:*mut u32,vfilter:*mut u8,pattern:*mut u8);
    fn wgx_aa_preset()->i32;
    fn wgx_capture_frame(dst:*mut u8,capacity:u32)->u32;
    fn wiiflash_net_start();
    fn wiiflash_net_status()->i32;
    fn wiiflash_net_set_active(on:i32);
    fn wiiflash_net_cancelled()->i32;
    fn wiiflash_host_ticks()->u64;
    fn wiiflash_net_connect(ip:u32,port:u32,timeout_ms:u32)->i32;
    fn wiiflash_net_send(fd:i32,data:*const u8,len:u32,timeout_ms:u32)->i32;
    fn wiiflash_net_recv(fd:i32,data:*mut u8,len:u32,timeout_ms:u32)->i32;
    fn wiiflash_net_close(fd:i32);
}
/// One bounded worker at a time. The player thread reads these words and never waits on them.
static BRIDGE_BUSY:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
static BRIDGE_STATE:std::sync::atomic::AtomicU32=std::sync::atomic::AtomicU32::new(bridge::ST_IDLE);
/// The worker writes this before it stores a failed state; the player reads it after seeing that state.
pub(crate) static BRIDGE_REASON:std::sync::Mutex<String>=std::sync::Mutex::new(String::new());
const NET_START_LIMIT_MS:u64=30_000;
const CONNECT_LIMIT_MS:u32=8_000;

struct WiiSocket(i32);
impl bridge::Transport for WiiSocket {
    fn send_all(&mut self,data:&[u8],timeout_ms:u32)->Result<(),String> {
        match unsafe {wiiflash_net_send(self.0,data.as_ptr(),data.len() as u32,timeout_ms)} {0=>Ok(()),e=>Err(format!("send error {e}"))}
    }
    fn recv_exact(&mut self,out:&mut [u8],timeout_ms:u32)->Result<(),String> {
        match unsafe {wiiflash_net_recv(self.0,out.as_mut_ptr(),out.len() as u32,timeout_ms)} {0=>Ok(()),e=>Err(format!("receive error {e}"))}
    }
}
impl Drop for WiiSocket {fn drop(&mut self) {unsafe {wiiflash_net_close(self.0)}}}

/// Mission 31: the bridge worker's JoinHandle. On the Wii, libogc's __syscall_thread_create mallocs the thread's
/// stack and control block as one block (stack size + 1256 bytes) and only __syscall_thread_join frees it.
/// pthread_detach returns ENOSYS (88) because __syscall_thread_detach is not implemented, and Rust's JoinHandle
/// drop ignores that. So each detached worker left 66,792 bytes of C heap allocated for the rest of the session,
/// at whatever address it was given mid-game, and the Rust heap counter cannot see it.
pub(crate) static BRIDGE_THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// Joins a finished bridge worker, which frees its stack. Never waits for a transfer still in progress: that one
/// is joined at the next call (the next capture or the next game unload).
fn reap_bridge_thread() {
    if BRIDGE_BUSY.load(Relaxed) {
        return;
    }
    let h = BRIDGE_THREAD.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(h) = h {
        let _ = h.join(); // the worker cleared BRIDGE_BUSY as its last step, so this returns at once
    }
}

/// Worker thread: one network start, one connection, one session, then it ends and frees the session.
fn bridge_transfer(session:bridge::Session,host:[u8;4],port:u16,sd_saved:bool) {
    use bridge::*;
    let clock=std::time::Instant::now();
    let result=(||->Result<Delivered,String> {
        BRIDGE_STATE.store(ST_NETWORK,Relaxed);
        unsafe {wiiflash_net_start()};
        loop {
            let r=unsafe {wiiflash_net_status()};
            if r==0 {break;}
            if r<0 {return Err(format!("network start error {r}"));}
            if unsafe {wiiflash_net_cancelled()}!=0 {return Err("cancelled".into());}
            if clock.elapsed().as_millis() as u64>NET_START_LIMIT_MS {return Err("network start timed out".into());}
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        BRIDGE_STATE.store(ST_CONNECTING,Relaxed);
        let fd=unsafe {wiiflash_net_connect(u32::from_be_bytes(host),port as u32,CONNECT_LIMIT_MS)};
        if fd<0 {return Err(format!("connect error {fd}"));}
        let mut socket=WiiSocket(fd);
        BRIDGE_STATE.store(ST_TRANSFERRING,Relaxed);
        let start=std::time::Instant::now();
        send_session(&session,&mut socket,&mut ||start.elapsed().as_millis() as u64,&mut |_,_|{
            std::thread::yield_now();
            (unsafe {wiiflash_net_cancelled()})==0
        })
    })();
    say!("[bridge] session {}: {:?}",session.id_str(),result);
    drop(session);
    if let (Err(e),Ok(mut r))=(&result,BRIDGE_REASON.lock()) {*r=e.clone();}
    BRIDGE_STATE.store(if result.is_ok() {ST_COMPLETE} else if sd_saved {ST_FAILED} else {ST_FAILED_NO_SD},Relaxed);
    unsafe {wiiflash_net_set_active(0)};
    BRIDGE_BUSY.store(false,Relaxed);
}

fn read_bridge_config()->bridge::Config {
    let text=bridge::CONFIG_PATHS.iter().find_map(|p|std::fs::read(p).ok());
    bridge::parse_config(text.as_deref())
}

/// Mission 67R: the reason shown when the bridge is off (re-reads the small config file; after a capture only).
fn bridge_off_note()->&'static str {
    let text=bridge::CONFIG_PATHS.iter().find_map(|p|std::fs::read(p).ok());
    let note=bridge::off_reason(text.as_deref());
    say!("[bridge] {note} (SD:/wiiflash/diagnostics/bridge.ini; standard report only, no session folder, no transfer)");
    note
}

fn graphics_info()->bridge::GraphicsInfo {
    let (mut o,mut f,mut p)=([0u32;12],[0u8;7],[0u8;24]);
    unsafe {wgx_capture_info(o.as_mut_ptr(),f.as_mut_ptr(),p.as_mut_ptr())};
    bridge::GraphicsInfo {tv_mode:o[0],widescreen:o[1]!=0,efb:(o[2],o[3]),xfb_lines:o[4],stride_pixels:o[5],vi:(o[6],o[7],o[8]),aa_on:o[9]!=0,aa_supported:o[10]!=0,
        adaptive_on:wiiflash_gx::backend::ADAPTIVE.load(Relaxed),frames_presented:o[11],vfilter:f,
        // What the copy unit was given for this frame, not the menu's next choice. Empty with AA off.
        aa_preset:if o[9]!=0 {wiiflash_gx::backend::AA_PRESETS.get(unsafe {wgx_aa_preset()} as usize).map_or("unknown",|p|p.0)} else {""},sample_pattern:std::array::from_fn(|i|[p[i*2],p[i*2+1]])}
}

/// Straight after render(), on the player thread: the frame is complete and nothing is writing it. Bounded buffer, freed with the session.
fn capture_frame(g:&bridge::GraphicsInfo,missing:&mut Vec<String>)->Option<(Vec<u8>,bridge::FrameInfo)> {
    let stride=g.stride_pixels as usize*2;
    let body=stride*g.xfb_lines as usize;
    if body==0 || body>bridge::MAX_FRAME_BYTES {missing.push(format!("framebuffer: unexpected size {body}"));return None;}
    let mut out:Vec<u8>=Vec::new();
    if out.try_reserve_exact(bridge::FB_HEADER_BYTES+body).is_err() {missing.push("framebuffer: not enough memory for the copy".into());return None;}
    out.extend_from_slice(&bridge::frame_header(g.stride_pixels,g.xfb_lines,stride as u32));
    out.resize(bridge::FB_HEADER_BYTES+body,0);
    let start=std::time::Instant::now();
    let n=unsafe {wgx_capture_frame(out.as_mut_ptr().add(bridge::FB_HEADER_BYTES),body as u32)} as usize;
    if n!=body {missing.push("framebuffer: the GX layer refused the copy".into());return None;}
    let info=bridge::FrameInfo {width:g.stride_pixels,height:g.xfb_lines,copy_ms:start.elapsed().as_millis() as u32};
    Some((out,info))
}

/// Writes a session under SD:/wiiflash/diagnostics. New folder, new files only. A failed write is reported, and the session can still be sent.
fn save_session_to_sd(s:&bridge::Session)->Result<String,String> {
    let root=Path::new(bridge::SESSION_ROOT);
    std::fs::create_dir_all(root).map_err(|e|format!("cannot create the diagnostics folder: {e}"))?;
    let names:Vec<String>=std::fs::read_dir(root).map_err(|e|e.to_string())?.flatten().map(|e|e.file_name().to_string_lossy().into_owned()).collect();
    let number=bridge::next_session_number(names.iter().map(|n|n.as_str()));
    let folder=format!("session_{number:04}");
    let dir=root.join(&folder);
    std::fs::create_dir(&dir).map_err(|e|format!("cannot create {folder}: {e}"))?;
    for (id,data) in &s.files {
        let name=bridge::FILE_NAMES.iter().find(|f|f.0==*id).map(|f|f.1).unwrap_or("unknown");
        let mut path=format!("{}/{folder}/{name}",bridge::SESSION_ROOT).into_bytes();path.push(0);
        let code=unsafe {wiiflash_host_write_new_file(path.as_ptr() as *const c_char,data.as_ptr(),data.len() as u32)};
        if code!=0 {return Err(format!("SD write error {code} on {name}"));}
    }
    Ok(folder)
}

/// Builds, saves and, if the bridge is on, hands off a session. Runs at a frame boundary on the player thread; gameplay waits for the SD write only.
/// Returns the text for the status line.
fn finish_session(kind:&str,game:&str,config:&bridge::Config,rec:Option<&recorder::Recorder>,clean_frame:bool)->String {
    use bridge::*;
    phase(5);
    let g=graphics_info();
    let mut missing:Vec<String>=Vec::new();
    if let Config::Invalid(e)=config {missing.push(format!("bridge.ini: {e}"));}
    let frame=if clean_frame {capture_frame(&g,&mut missing)} else {missing.push("framebuffer: not collected, no clean presented frame was available".into());None};
    // The timebase runs at 60.75 MHz from boot: monotonic, and different for each session.
    let ticks=unsafe {wiiflash_host_ticks()};
    let id=session_id(ticks^((SESSION_COUNT.fetch_add(1,Relaxed) as u64)<<40));
    let id_text=String::from_utf8_lossy(&id).into_owned();
    let mut order=vec![FILE_MANIFEST,FILE_GRAPHICS];
    let (mut csv,mut audio,mut report,mut summary)=(None,None,None,None);
    if let Some(r)=rec {
        match r.session_csv() {Ok(c)=>{csv=Some(c);order.push(FILE_PERFORMANCE)},Err(e)=>missing.push(format!("performance.csv: {e}"))}
        audio=Some(r.session_audio_json().into_bytes());order.push(FILE_AUDIO);
        report=Some(r.report_bytes().to_vec());order.push(FILE_REPORT);
        summary=Some(r.session_summary_json());
    } else {
        missing.push("performance.csv, audio.json, report.txt: this session is a single frame, no recording".into());
    }
    if frame.is_some() {order.push(FILE_FRAMEBUFFER);}
    let meta=rec.map(|r|r.meta());
    let m=manifest(&ManifestInput {build:recorder::BUILD_ID,session_id:&id_text,kind,game,stage:meta.map(|x|x.stage),swf_version:meta.map(|x|x.swf_version),as3:meta.map(|x|x.as3),fps:meta.map(|x|x.fps),
        duration_us:rec.map(|r|r.duration_us()),capture_clock_us:ticks*4/243,summary_json:summary.as_deref(),missing:&missing,files:&order},&g);
    let mut files:Vec<(u16,Vec<u8>)>=vec![(FILE_MANIFEST,m.into_bytes()),(FILE_GRAPHICS,g.to_json(frame.as_ref().map(|f|&f.1)).into_bytes())];
    if let Some(c)=csv {files.push((FILE_PERFORMANCE,c));}
    if let Some(a)=audio {files.push((FILE_AUDIO,a));}
    if let Some(t)=report {files.push((FILE_REPORT,t));}
    if let Some((f,_))=frame {files.push((FILE_FRAMEBUFFER,f));}
    let session=Session {id,build:recorder::BUILD_ID.to_string(),files};
    let saved=save_session_to_sd(&session);
    let sd_note=match &saved {Ok(n)=>format!("Saved {n}"),Err(e)=>format!("Not saved: {e}")};
    say!("[bridge] {kind} session {id_text}: {sd_note}");
    let text=match config {
        Config::Disabled=>format!("{sd_note}. {}",bridge_off_note()),
        Config::Invalid(e)=>format!("{sd_note}. {e}"),
        Config::Enabled {host,port}=>{
            if BRIDGE_BUSY.swap(true,Relaxed) {
                format!("{sd_note}. Not sent: busy")
            } else {
                let (host,port,sd_saved)=(*host,*port,saved.is_ok());
                // Mission 31: BRIDGE_BUSY was false, so any previous worker has finished: join it (frees its stack).
                if let Some(h)=BRIDGE_THREAD.lock().unwrap_or_else(|e|e.into_inner()).take() {let _=h.join();}
                unsafe {wiiflash_net_set_active(1)};
                BRIDGE_STATE.store(ST_NETWORK,Relaxed);
                // The session moves into the worker, which frees it. A spawn failure drops it here; the SD copy remains.
                match std::thread::Builder::new().name("bridge".into()).stack_size(64<<10).spawn(move||bridge_transfer(session,host,port,sd_saved)) {
                    Ok(h)=>{*BRIDGE_THREAD.lock().unwrap_or_else(|e|e.into_inner())=Some(h);format!("{sd_note}. Sending")},
                    Err(_)=>{
                        unsafe {wiiflash_net_set_active(0)};
                        BRIDGE_STATE.store(if sd_saved {ST_FAILED} else {ST_FAILED_NO_SD},Relaxed);BRIDGE_BUSY.store(false,Relaxed);
                        format!("{sd_note}. Not sent")
                    }
                }
            }
        }
    };
    phase(1);
    text
}
static SESSION_COUNT:std::sync::atomic::AtomicU32=std::sync::atomic::AtomicU32::new(0);

const REC_RED:[u8;4]=[255,70,70,255];
/// Mission 72: Measure Gameplay label colour.
const MEASURE_GREEN:[u8;4]=[90,230,120,255];
const REC_GREEN:[u8;4]=[110,255,110,255];
/// Fixed strings: the countdown must not allocate while a capture runs.
const REC_LABELS:[&str;11]=["REC 0s","REC 1s","REC 2s","REC 3s","REC 4s","REC 5s","REC 6s","REC 7s","REC 8s","REC 9s","REC 10s"];

/// Mission 113: the replay line of every export ("REPLAY: <file>, update N of M ..." or why there is none).
const M113_BLUE:[u8;4]=[90,170,255,255];
fn m113_replay_line(r:&Option<crate::m113replay::Replay>,err:&Option<String>)->String {
    match (r,err) {
        (Some(r),_)=>r.export_line(),
        (None,Some(e))=>format!("not started: {e}"),
        (None,None)=>"off (no SD:/wiiflash/m113-replay.txt at game start)".to_string(),
    }
}

fn overlay(p:&mut Player,text:&str,color:[u8;4]) {
    if let Some(b)=backend::<OgcDevice>(p) {if text.is_empty() {b.overlay.clear();} else {b.overlay.set(text,color);}}
}

/// Stops a capture that has not finished. Restores the profiler state from before it.
fn cancel_recording(rec:&mut Option<recorder::Recorder>)->bool {
    let active=rec.take().is_some();
    // Mission 104: a cancelled capture also stops the sampler (harmless when it is not running; its buffer is never freed)
    let _=crate::wprof::stop();
    if active {ruffle_core::wiiflash_profile::enable(CPU_ON.load(Relaxed));}
    active
}

/// Mission 104: saves the sampling profile of a capture beside its saved report (once; never per frame). Returns a note
/// for the status line ("" when the profiler was off).
fn save_profile(r:&recorder::Recorder,result:&Result<String,String>,st:Option<crate::wprof::Stats>)->String {
    let (Ok(name),Some(st))=(result,st) else {return String::new()};
    let pname=crate::wprof::profile_name(name);
    if st.stride>2 {
        // Mission 123: stack samples: a small text header + the sampler's own buffer as raw words (no large String)
        let bname=crate::wprof::profile_bin_name(name);
        let words=crate::wprof::samples(&st);
        let bytes=unsafe {std::slice::from_raw_parts(words.as_ptr() as *const u8,words.len()*4)};
        let head=crate::wprof::export_header_bin(recorder::BUILD_ID,&r.meta().swf_file,&st,&bname);
        let note=match recorder::ReportStore::write_new(&SdReports,&bname,bytes)
            .and_then(|_|recorder::ReportStore::write_new(&SdReports,&pname,head.as_bytes())) {
            Ok(())=>format!(" Profile: {pname} + {bname} ({} samples).",st.stored),
            Err(e)=>format!(" Profile not saved: {e:?}."),
        };
        say!("[profiler]{note}");
        return note;
    }
    let text=crate::wprof::export_text(recorder::BUILD_ID,&r.meta().swf_file,&st,crate::wprof::samples(&st));
    let note=match recorder::ReportStore::write_new(&SdReports,&pname,text.as_bytes()) {
        Ok(())=>format!(" Profile: {pname} ({} samples).",st.stored),
        Err(e)=>format!(" Profile not saved: {e:?}."),
    };
    say!("[profiler]{note}");
    note
}

/// Format and write the report: after the capture, on the player thread. Gameplay is
/// held for this short time only, and the watchdog is told this is not a stall.
fn save_recording(r:&mut recorder::Recorder)->Result<String,String> {
    phase(5);
    let result=recorder::save_report(&SdReports,r.format_report());
    say!("[recorder] format {} ms: {:?}",r.format_ms(),result);
    phase(1);
    result
}

/// Drain a bounded number of libogc events; dispatch only on the owning thread.
fn poll_keyboard(p:&mut Player,k:&mut keyboard::Keyboard) {
    for _ in 0..64 {
        let mut e=[0u32;4];
        if unsafe {wiiflash_host_keyboard_event(e.as_mut_ptr())}==0 {break;}
        k.event(e[0],e[1] as u8,e[2] as u16,e[3] as u16,std::time::Instant::now(),|e|{p.handle_event(e);});
    }
    k.tick(std::time::Instant::now(),|e|{p.handle_event(e);});
}

fn poll_keyboard_mux(p:&mut Player,k:&mut keyboard::Keyboard,m:&mut gamepad::EventMux) {
    k.external_mods=m.modifiers_except(1);
    for _ in 0..64 {let mut e=[0u32;4];if unsafe{wiiflash_host_keyboard_event(e.as_mut_ptr())}==0{break;}
        k.event(e[0],e[1]as u8,e[2]as u16,e[3]as u16,std::time::Instant::now(),|e|m.event(1,e,|e|{p.handle_event(e);}));
    }
    k.tick(std::time::Instant::now(),|e|m.event(1,e,|e|{p.handle_event(e);}));
}

fn native_keyboard(p:&mut Player,usb:&mut keyboard::Keyboard) {
    menu_release_gate();
    usb.release_all(|e|{p.handle_event(e);});
    unsafe {wiiflash_host_keyboard_flush()};
    let mut keys=osk::Osk::default();let mut dirty=true;
    loop {
        if dirty {
            let mut lines=vec!["SWFii keyboard | A: key | B/HOME: close".into(),
                "D-pad or pointer selects; Shift toggles letters and symbols".into(),
                "Keys apply immediately; Done/Cancel close without undo".into(),String::new()];
            for (r,row) in osk::ROWS.iter().enumerate() {
                let mut text=String::new();
                for (c,&code) in row.iter().enumerate() {
                    let label=keys.label(code);let selected=keys.marked(r,c);
                    let cell=format!("{}{:<6}",if selected {">"}else{" "},label);
                    let _=write!(text,"{:<7}",cell);
                }
                lines.push(text);lines.push(String::new());
            }
            unsafe {wgx_console_redraw_begin()};page(&lines);unsafe {wgx_console_redraw_end()};dirty=false;
        }
        unsafe {wiiflash_host_vsync()};let (down,_,ir)=input();
        poll_keyboard(p,usb);
        // IR is expressed in the Ruffle logical viewport, which can be wide.
        // Mission 111: shared pointer/D-pad rules (osk::Osk::step): no stale key highlight, A types only a live target.
        let width=if OgcDevice::widescreen(){854.0}else{640.0};
        let (typed,changed)=keys.step(down,ir.map(|(x,y)|(x*640.0/width,y)));
        dirty|=changed;
        if down & (bit::B|bit::HOME)!=0 {break;}
        if let Some(code)=typed {
            match code {
                osk::SHIFT=>{keys.shift=!keys.shift;dirty=true;},osk::DONE|osk::CANCEL=>break,
                code=>keyboard::tap(code,keys.shift,|e|{p.handle_event(e);}),
            }
        }
    }
    usb.release_all(|e|{p.handle_event(e);});unsafe {wiiflash_host_keyboard_flush()};
}

fn menu_release_gate() {
    loop {let(_,held,_)=input();unsafe{wiiflash_host_keyboard_flush();}if held==0 {break;}unsafe{wiiflash_host_vsync();}}
}


/// Mission 21: stays on screen until dismissed, so the message cannot be lost by the next action.
/// Mission 96: the heap layout behind a refused load (one heap walk, no allocation by the walk): top chunk and the
/// MEM2 room sbrk can still add (newlib cannot join the two for one request: it asks sbrk for the whole request),
/// the largest free chunk with the in-use block right above it (what keeps it from joining the free memory above),
/// the four largest free chunks, and the Rust heap now against the idle baseline at startup (blocks a game left).
fn m96_layout_line()->String {
    let mut w=crate::heapwalk::WfWalk::ZERO;
    wiiflash_heap_walk(&mut w,std::ptr::null_mut());
    let m=mem();
    if w.ok!=1 {return format!("M96 heap layout: walk {}",w.status());}
    format!("M96 heap layout: top {} KiB at {:08x} + MEM2 room {} KiB (not joinable for one request); largest free {} KiB at {:08x}, followed by an in-use {} B block; free pieces >= 1 MiB: {} ({} KiB), largest {}/{}/{}/{} KiB; Rust {} KiB (idle at startup {} KiB)",
        w.top/1024,w.top_at,m[4]/1024,w.big_free/1024,w.big_at,w.big_next,w.free_hn[4],w.free_hb[4]/1024,
        w.free4[0]/1024,w.free4[1]/1024,w.free4[2]/1024,w.free4[3]/1024,kib(heap_current()),kib(M96_IDLE_RUST.load(Relaxed)))
}
/// Mission 103: newlib free memory by fragment size (one heap walk, no allocation by the walk), for Measure Gameplay.
fn m103_frag_line()->String {
    let mut w=crate::heapwalk::WfWalk::ZERO;
    wiiflash_heap_walk(&mut w,std::ptr::null_mut());
    if w.ok!=1 {return format!("walk {}",w.status());}
    format!("{} KiB free in {} pieces (top {} KiB not counted): <256 B {}/{}K, <4K {}/{}K, <64K {}/{}K, <1M {}/{}K, 1M+ {}/{}K; largest {} KiB",
        w.free_b/1024,w.free_n,w.top/1024,w.free_hn[0],w.free_hb[0]/1024,w.free_hn[1],w.free_hb[1]/1024,w.free_hn[2],w.free_hb[2]/1024,
        w.free_hn[3],w.free_hb[3]/1024,w.free_hn[4],w.free_hb[4]/1024,w.big_free/1024)
}
/// Mission 96: Rust live bytes at the game list right after startup (warm-up included).
static M96_IDLE_RUST: AtomicUsize = AtomicUsize::new(0);

fn show_load_failure(f:&crate::load_error::LoadFailure)->String {
    let memory=if M96_ON.load(Relaxed) {format!("{} | {}",mem_line_probe(),m96_layout_line())} else {mem_line_probe()};
    let memory=if M98_ON.load(Relaxed) {format!("{memory} | {}",crate::m98::line())} else {memory}; // Mission 98
    m124_rec(crate::m124::pt::BEFORE_LOAD); // Mission 124 (C2): the memory the refused load saw (after its own frees)
    let report_m124=format!("M124 session: {}",crate::m124::session_summary(crate::m116::COUNT.load(Relaxed)));
    let report=f.report(recorder::BUILD_ID,&format!("{memory}
{report_m124}"));
    say!("[M21 load failure] {} | {} | {}",f.game,f.stage,f.detail);
    let mut note=String::new();
    let mut saved=false;
    let mut dirty=true;
    loop {
        if dirty {
            let mut l:Vec<String>=f.screen().iter().flat_map(|x|if x.is_empty() {vec![String::new()]} else {wrap_text(&clean(x,400),COLS-3)}).collect();
            l.extend(wrap_text(&clean(&memory,400),COLS-3));
            l.push(String::new());
            l.push(note.clone());
            l.push(if saved {"A or B: Back to game list".into()} else {"A or B: Back to game list    + (GameCube: Start): Save a report to the SD card".to_string()});
            unsafe {wgx_console_redraw_begin()};
            page(&l);
            unsafe {wgx_console_redraw_end()};
            dirty=false;
        }
        unsafe {wiiflash_host_vsync()};
        let (down,_,_)=input();
        unsafe {wiiflash_host_keyboard_flush()};
        if down&(bit::A|bit::B|bit::HOME)!=0 {return f.summary();}
        if down&bit::PLUS!=0 && !saved {
            match crate::load_error::save_report(&SdReports,&report) {
                Ok(name)=>{note=format!("Saved: {name}");saved=true;},
                Err(e)=>note=format!("Report not saved: {e}"),
            }
            dirty=true;
        }
    }
}

/// `from_list`: launched from the game list (Mission 79: the controller list is always shown). false = Restart Game:
/// the controller chosen for this run is used again without asking, if it is still connected.
/// Mission 116 (G5): a bridge transfer worker that has finished is joined now (its 64 KiB stack is freed). Until M115 a
/// finished worker was joined only when the next transfer started, so its stack stayed allocated (FATAL C: "threads 4,
/// last 64 KiB ... finish_session").
fn m116_join_finished_bridge() {
    if crate::m116::ON.load(Relaxed) && !BRIDGE_BUSY.load(Relaxed) {
        if let Some(h) = BRIDGE_THREAD.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = h.join();
        }
    }
}

static PLAY_UNLOADED: AtomicBool = AtomicBool::new(false);
/// One game. Mission 155.1 (B2): the pool's spare pages, the reserves and the trim come after `play_game` has returned: they ran
/// inside it, while its own strings (controls path, notes, message parts) still kept pages of the game's heap.
fn play(g: &Game, from_list: bool) -> Outcome {
    PLAY_UNLOADED.store(false, Relaxed);
    let mut out = play_game(g, from_list);
    if PLAY_UNLOADED.swap(false, Relaxed) {
        // Mission 155.1 (B2): what the game's time leaves for later moves into SWFii's own pages first
        if let Outcome::Restart(s) | Outcome::Selector(s) = &mut out { let c = s.clone(); *s = c; }
        crate::m1551::rehome(&RESTART_PROFILE);
        crate::m1551::rehome(&AUDIO_NOTE);
        crate::m1551::rehome_notes();
        let m137_swf = g.name.as_str();
        crate::m140::session_end_pool(); // Mission 140 (A): last pool step (no spare pages between games)
        m144k_write("ENDED", &g.name, 0, None, &[]); // Mission 144 (K): the session ended normally
        crate::dmaregion::m144_session_release(); // Mission 144 (A4): the session's emergency reserve/pieces back before the trim
        if crate::m124pool::SITES {
            // Mission 155.1 (B1), development builds: the owners of what outlived the game
            let t = crate::m124pool::sites::report();
            let _ = std::fs::write(format!("sd:/wiiflash/diagnostics/sites-{}.txt", crate::m124pool::GEN.load(Relaxed)), t);
        }
        m98_session_end(); // Mission 98: heap top back to MEM2, blocks still splitting free memory (src/m98.rs)
        crate::m137::exit::step(13, true, m137_swf);
    }
    out
}
fn play_game(g: &Game, from_list: bool) -> Outcome {
    crate::m137::GAMES.fetch_add(1, Relaxed); // Mission 137: game number in this process (diagnostic attribution)
    m116_join_finished_bridge();
    *crate::m121::CUR_GAME.lock().unwrap_or_else(|e| e.into_inner()) = Some(g.name.clone()); // Mission 121 (B1)
    crate::m121::diag_start(&g.name, heap_current() >> 10); // Mission 121 (I1, opt-in)
    crate::m122::diag_origin(); // Mission 122 (L1, opt-in)
    reset_heap_peak();
    stage(3);
    crate::m1161::rmark(9); // Mission 144 (B2)
    let label = format!("{}:{}", g.root, g.name);
    page(&[format!("Loading {label} ..."), mem_line_probe()]);
    memhist_sample(1, 0); // Mission 46: load milestones in the memory history
    let url = movie_url(&g.path.to_string_lossy());
    // Mission 117 (M3): a game folder's base_url is the URL the movie reports; the navigator keeps the local one.
    let m117_spoof = g.folder.as_ref().and_then(|f| f.spoof_url.clone()).filter(|_| crate::m117::swfii_txt());
    crate::m117::set_spoof(m117_spoof.clone());
    crate::m117::session_start(&g.name, m117_spoof.as_deref());
    if let Some(s) = &m117_spoof {
        say!("[M117] {} reports the URL {s}", g.name);
    }
    // Mission 96: re-read the mixer settings before the SWF body is allocated: the status lines it keeps for the
    // diagnostics page live until the next launch, and placed after the body they would sit above it.
    let m96_audio_early = crate::m96::SESSION.load(Relaxed);
    // Mission 98: give the heap top back to MEM2 before the pre-load check (also after a failed load), so the check
    // and the SWF body see top + room as one block. See src/m98.rs.
    crate::m98::trim(2);
    crate::m124::next_session();
    m124_rec(crate::m124::pt::BEFORE_LOAD); // Mission 124 (C2)
    if m96_audio_early {
        let lc = audio::load_config(&AUDIO_FILES);
        audio::apply_mixer(&lc.cfg);
        audio::set_config_status(&lc, "at game launch");
    }
    // Mission 34: the file is streamed from SD in 64 KiB pieces, decompressed and hashed in one pass; the whole
    // compressed file is never in memory (M32: std::fs::read of the whole file, then parse). The file-size limit is
    // now derived from the 48 MiB declared-size limit; the memory checks below protect memory.
    let loaded = crate::load_movie_file(&g.path, m117_spoof.clone().unwrap_or_else(|| url.clone()), |head, file_len| {
        say!("[M34 load] {} SWF v{}: file {} KiB, declares {} KiB; heap {} KiB", head.compression, head.version, kib(file_len), kib(head.declared), kib(heap_current()));
        stage(4);
        // Mission #7: refuse up front when the game cannot fit. Lower bound only: the uncompressed SWF (kept by
        // Ruffle) plus a minimum engine floor (Mission 2 measured 12.4 MiB peak on a real Wii for small SWFs).
        // Passing this check does not guarantee the game fits. Mission 34: the file no longer counts (streamed).
        let need = head.declared + MIN_ENGINE_BYTES;
        let room = heap_limit().saturating_sub(heap_current());
        if heap_limit() != 0 && need > room {
            return Err(("checking free memory", format!("not enough memory (needs at least {} KiB, {} KiB free)", kib(need), kib(room))));
        }
        // Mission 31: the uncompressed SWF must be one block, and Ruffle's allocation of it cannot fail gracefully.
        crate::check_parse_room_for(head.declared).map_err(|e| ("checking free memory", e))
    });
    let crate::StreamedMovie { mut movie, info, sha256: identity, temp_bytes } = match loaded {
        Ok(x) => x,
        Err((stage_name, e)) => return Outcome::LoadFailed(crate::load_error::LoadFailure::new(&label,stage_name,e)),
    };
    // Mission 118 (R4): large media payloads to SD:/wiiflash/cache (read again when used; src/spill.rs)
    crate::spill::set_game(&g.path.to_string_lossy()); // Mission 119 (C4): lru.txt names the game of each file
    if let Some(r) = crate::m118_media(&mut movie, &identity) {
        let m = format!("M118 media: {} KiB in {} entries {}; body {} -> {} KiB{}{}", r.moved_bytes / 1024, r.entries,
            if r.wrote_file { "written to the card" } else if r.reused_file { "already on the card" } else { "kept in memory" },
            r.body_before / 1024, r.body_after / 1024, if r.note.is_empty() { "" } else { "; " }, r.note);
        say!("[M118] {m}");
        crate::m117::load_log(&m);
    }
    crate::m98::IN_SESSION.store(true, Relaxed); // Mission 98: the SWF body is allocated (optional caller trace)
    crate::m124pool::GEN.fetch_add(1, Relaxed); crate::m140::session_start(); // Mission 140 (A): spare pool pages allowed again during play
    let game_blocks = crate::m124pool::GameBlocks::begin(); // Mission 155.1 (B2)
    m124_rec(crate::m124::pt::LOADED); // Mission 124 (C2)
    crate::m1161::rmark(10); // Mission 144 (B2)
    crate::m141::diag::session_line(&format!("loaded {} | {} | {} | {}", g.name, crate::m124::session_lines().last().cloned().unwrap_or_default(),
        crate::m141::ret::line(), crate::devcfg::report_lines().join(" | "))); // Mission 141 (I)
    say!("[M34 load] streamed: file {} KiB, SWF {} KiB, temporary copy {} KiB; heap {} KiB peak {} KiB", kib(info.file_bytes), kib(info.swf_bytes), kib(temp_bytes), kib(heap_current()), kib(heap_peak()));
    memhist_sample(2, 0);
    // Mission 79: the controller list is shown before every launch (saved profiles no longer skip it). Then the
    // saved mappings for this game AND the chosen controller are looked up; the pre-M79 per-game profile is used
    // (read only) when it was made for the same controller; otherwise the game's defaults for that controller.
    let controls_base=format!("sd:/wiiflash/config/controls/{identity}");
    let legacy=gamepad::load_profile(&PathBuf::from(format!("{controls_base}.txt")));
    let (controls, used, mut ctl_notes) = load_controls(Path::new(CONTROLS_FILE), &g.path);
    input();
    let keep_mappings=!used.is_empty();
    let default_profile=gamepad::Profile::from_legacy(&controls);
    // Mission 80: Restart Game reuses the controller and the controls in effect when the game was closed (also
    // unsaved ones), with no list and no question, while that controller is still connected.
    let mut resumed:Option<gamepad::Profile>=None;
    if !from_list {
        // Mission 155 (I1): after a memory restart the controls come from the one-time file; the controller gets up to 5 s
        // to connect again (then the list is shown as before)
        let file=crate::m155::resume_file(&identity);
        if RESTART_PROFILE.lock().is_ok_and(|r|r.is_none()) {
            if let Some(p)=gamepad::load_profile(&file) {
                let t=std::time::Instant::now();
                while !menu::choice_of(&p,&present()).connected(&present()) && t.elapsed().as_secs()<5 {
                    unsafe {wiiflash_host_vsync()};
                    input();
                }
                if let Ok(mut r)=RESTART_PROFILE.lock() {*r=Some((identity.clone(),p));}
            }
            for f in [file.clone(),file.with_extension("bak")] {let _=std::fs::remove_file(f);}
        }
        if let Ok(mut r)=RESTART_PROFILE.lock() {
            if let Some((id,p))=r.take() {
                if id==identity && menu::choice_of(&p,&present()).connected(&present()) {resumed=Some(p);}
            }
        }
    }
    let highlight=LAST_CHOICE.load(Relaxed);
    let current=(1..=6).contains(&highlight).then(||menu::CHOICES[highlight as usize-1])
        .or_else(||legacy.as_ref().map(|l|menu::choice_of(l,&present())));
    let again=(!from_list).then_some(current).flatten().filter(|c|(1..=6).contains(&highlight)&&c.connected(&present()));
    let (choice,now)=match (resumed.as_ref(),again) {
        (Some(p),_)=>(menu::choice_of(p,&present()),present()),
        (None,Some(c))=>(c,present()),
        (None,None)=>{
            // Mission 118: game folders with several .swf files get a "Change start file" row
            let extra=g.folder.as_ref().filter(|f|f.kind==crate::gamefolder::Kind::Multi).map(|f|format!("Change start file (now: {})",f.main));
            match run_picker(&clean(&g.name,COLS-4),current,extra) {
                PickOutcome::Chosen(x)=>x,
                PickOutcome::Cancel=>return Outcome::Selector("Launch cancelled".into()),
                PickOutcome::Extra=>return Outcome::ChangeStart,
            }
        },
    };
    LAST_CHOICE.store(choice.layout(),Relaxed);
    let choice_path=controller_profile_path(&controls_base,choice);
    let (mut profile,source_text)=match resumed {
        Some(p)=>(p,"the controls in effect before Restart Game"),
        None=>{
            // Mission 88: Wiimote (Vertical) also finds the profiles M79-M87 saved for Wiimote (Vertical) and Wiimote & Nunchuck
            // (read only, merged when both exist); its Save writes only the unified file.
            let loaded=menu::load_saved_profile(&controls_base,choice,|p|gamepad::load_profile(p));
            let saved_text=loaded.as_ref().map_or("saved for this game and controller",|(_,t)|*t);
            let saved=loaded.map(|(p,_)|p);
            let (mut p,source)=menu::resolve_launch_profile(choice,&now,saved,legacy,&default_profile,keep_mappings);
            let mut text=match source {
                menu::ProfileSource::Saved=>saved_text,
                menu::ProfileSource::Legacy=>"pre-M79 profile of this game (same controller), not saved again",
                menu::ProfileSource::Defaults=>"defaults for this controller (nothing saved)",
            };
            // Mission 80: no controls saved for this game and controller: ask before playing.
            if menu::needs_setup_prompt(source) {
                let game=clean(&g.name,COLS-4);
                loop {
                    match run_setup_prompt(&game,choice,source==menu::ProfileSource::Legacy) {
                        menu::SetupChoice::PlayDefaults=>break,
                        menu::SetupChoice::Configure=>{
                            if let Some(s)=configure_before_play(&game,choice,&p,&default_profile,&choice_path,keep_mappings) {
                                p=s;
                                text="configured and saved before playing";
                                break;
                            }
                        }
                        _=>return Outcome::Selector("Launch cancelled".into()),
                    }
                }
            }
            (p,text)
        }
    };
    say!("[M80] controller: {} ({}), mappings: {source_text}", choice.label(), choice_path.display());
    ctl_notes.insert(0, format!("M80 mappings: {source_text}"));
    say!("[M9 load] SWF parsed; heap {} KiB peak {} KiB", kib(heap_current()), kib(heap_peak()));
    stage(5);
    let Some(mut dev) = (unsafe { OgcDevice::attach() }) else {
        return Outcome::LoadFailed(crate::load_error::LoadFailure::new(&label,"starting graphics","GX device not initialised"));
    };
    dev.set_display_frame(None); // Mission 23: every game starts from the normal frame.

    ctl_notes.insert(0, format!("M15 controller: {} ({}); preset: {}",choice.label(),gamepad::DEVICES[profile.device as usize],gamepad::PRESETS[profile.preset as usize]));
    for u in used {
        ctl_notes.insert(0, format!("controls from {u}"));
    }
    diag::reset();
    let heap_before = heap_current();
    // Sandbox for loadMovie/Loader/URLLoader: the games folder this SWF came from.
    let sandbox = GAME_ROOTS.iter().find(|(t, _)| *t == g.root).map(|r| r.1).unwrap_or(GAME_ROOTS[0].1);
    // Mission 40: re-read the mixer settings at every game launch, so changing audio.txt needs no restart for them
    // (enabled/muted/channel order still apply at startup only). No game is playing here.
    if !m96_audio_early {
        let lc = audio::load_config(&AUDIO_FILES);
        audio::apply_mixer(&lc.cfg);
        audio::set_config_status(&lc, "at game launch");
    }
    // Mission 113 (O2): replay of an M105 recording (switch SD:/wiiflash/m113-replay.txt; read once, before the build).
    let mut m113_replay:Option<crate::m113replay::Replay>=None;
    let mut m113_replay_error:Option<String>=None;
    match crate::m113replay::load(&g.name) {
        Ok(Some(mut r))=>{say!("[M113] {} ({} Flash frames, {})",r.status(),r.frames_total,r.notes);r.begin();m113_replay=Some(r);}
        Ok(None)=>{},
        Err(e)=>{say!("[M113] replay not started: {e}");m113_replay_error=Some(e);}
    }
    // Mission 127 (B1): optional per-update timing log (+ whole-replay profile) of this replay (m127timing.rs).
    let mut m127_log:Option<crate::m127timing::Log>=None;
    // the counters and time at the previous row (forced GC and the memory step run after a row is taken: they go into
    // the next row's forced_gc_us and period_us)
    let mut m127_last:Option<([u32;crate::m124::NT],std::time::Instant)>=None;
    if let Some(r)=m113_replay.as_ref() {
        let (on,hz)=crate::m127timing::options(&std::fs::read_to_string(crate::m113replay::SWITCH).unwrap_or_default());
        if on {
            m127_log=crate::m127timing::Log::new(r.frames_total,hz);
            if let Some(l)=m127_log.as_mut() { l.window=crate::m127timing::window(&std::fs::read_to_string(crate::m113replay::SWITCH).unwrap_or_default()); }
            say!("[M127] replay timing log {} (profile {:?} Hz)",if m127_log.is_some() {"on"} else {"refused (no memory)"},hz);
        }
    }
    let m113_storage:Box<dyn ruffle_core::backend::storage::StorageBackend>=match m113_replay.as_ref() {
        Some(r)=>Box::new(r.storage()), // the recording's saves, in memory; nothing written to the SD card
        None=>Box::new(storage::SdStorage::new(SAVES_DIR)),
    };
    let mut built = build_player(dev, movie, m113_storage, None, audio_on(), &url,
                                 sandbox, PathBuf::from(sandbox));
    say!("[M9 load] player built; heap {} KiB peak {} KiB", kib(heap_current()), kib(heap_peak()));
    memhist_sample(3, 0);
    let (player, proxy) = (built.player.clone(), built.proxy.take());
    if let Some(px) = proxy {
        audio::start_session(px);
    }
    crate::m1161::rmark(11); // Mission 144 (B2)
    crate::m119::begin_session(); // Mission 119: streaming statistics from zero
    page(&[
        format!("Loading {label} ..."),
        format!(
            "SWF v{} {} - player built (+{} KiB). Starting... HOME or Start+Z opens the menu",
            info.version,
            if info.as3 { "AVM2" } else { "AVM1" },
            kib(heap_current().saturating_sub(heap_before))
        ),
        mem_line(),
    ]);

    let mut mapper=gamepad::Mapper::default();
    // Mission 80/134: Wii Remote 1 + 2 + D-pad Down + B toggles the live diagnostics (last page shown from the HOME menu).
    let mut diag_chord=gamepad::Chord::default();
    let mut diag_live=Page::Diag;
    input();
    mapper.quarantine(controller_snapshot(profile.device));
    let mut selected_connected=true;
    let mut mux=gamepad::EventMux::default(); let _ = gamepad::m106k::take(); // Mission 106: counters per game
    let input_clock=std::time::Instant::now();
    let mut usb_keyboard=keyboard::Keyboard::default();
    // Mission 89: optional Player 2 (added from the pause menu; every launch starts with Player 1 only).
    let mut player2:Option<crate::player2::Player2>=None;
    let mut p2in:Option<crate::player2::P2Input>=None;
    let mut p2_home=crate::player2::Edge::default();
    unsafe {wiiflash_host_set_menu_exclude(0)};
    // Mission 85: the USB Keyboard profile's per-key remapping (empty for every other controller: passthrough).
    usb_keyboard.set_map(&profile.usb_map);
    unsafe {wiiflash_host_keyboard_flush()};
    let mut input_state = InputState::default();
    let mut pg = Page::Hidden;
    let mut ignored_remote=0u32;
    let mut first = true;
    let mut frame_check=0u32;
    let mut last = std::time::Instant::now();
    let mut timing = Timing::new();
    // Mission 69: work of the previous loop (tick + render without the VSync wait), in microseconds.
    let mut m69_prev_work: u128 = 0;
    // Mission 76: deadline pacing (src/pacing.rs). The refresh period is measured from the retrace counter since this
    // game started (the configured video mode's period until 120 retraces were seen).
    let m76_vi_mode = { let mut vm=[0u32;8]; unsafe {wgx_video_mode(vm.as_mut_ptr())}; vm[0] };
    let m76_mode_us = crate::pacing::mode_refresh_us(m76_vi_mode >> 2);
    let (m76_r0, m76_t0) = { let mut c=0u32; unsafe {wgx_retrace_info(&mut c)}; (c, std::time::Instant::now()) };
    let mut m76_refresh = m76_mode_us;
    let mut m76_window = crate::pacing::WorkWindow::default();
    let mut m76_prev_async = false;
    let mut next_draw = std::time::Instant::now();
    ruffle_core::wiiflash_profile::enable(CPU_ON.load(Relaxed));
    // Mission 18: a capture belongs to this play() call, so it can never continue
    // into another game; every way out of the loop passes through the menu below.
    let mut rec:Option<recorder::Recorder>=None;
    // Mission 105: input recording of this game (switch SD:/wiiflash/m105-inputrec.txt; one bounded file, see
    // src/inputrec.rs). Started before the first update so the recording holds everything Flash saw.
    let mut m105_rec:Option<crate::inputrec::InputRec>=None;
    let mut m113_end_shown=false;
    if m113_replay.is_none() && std::fs::metadata(crate::inputrec::SWITCH).is_ok() {
        let (w,h)=(if OgcDevice::widescreen(){854}else{640},480);
        let utc=chrono::Utc::now().timestamp_micros();
        let header=format!("swf={} w={w} h={h} fps={} utc_us={utc} build={}",g.name.replace(' ',"%20"),player.lock().unwrap().frame_rate(),recorder::BUILD_TAG);
        match crate::inputrec::InputRec::start(crate::inputrec::LOG,&header) {
            Ok(r)=>{say!("[M105] input recording to {}",crate::inputrec::LOG);m105_rec=Some(r);}
            Err(e)=>say!("[M105] input recording not started: {e}"),
        }
    }
    // Mission 104: sampling profiler of the current capture (option file m104-profiler.txt): running, counters after it.
    let mut prof_running=false;
    let mut prof_stats:Option<crate::wprof::Stats>=None;
    // Mission 72: Measure Gameplay (fixed-size block allocated when chosen; sums only while running).
    let mut measure:Option<Box<crate::measure::Measure>>=None;
    // Mission 99: true while `measure` runs for a Record Performance capture (its sections go into that report).
    let mut measure_for_rec=false;
    // Mission 99: flight recorder (src/flight.rs): previous cumulative counters, for per-loop differences.
    let mut fl_prev=crate::flight::Prev {refusals:crate::m94::refusals(),rb_fails:wiiflash_gx::backend::m99g::snapshot()[wiiflash_gx::backend::m99g::FAILS],
        list_us:wiiflash_gx::m92_phase::US[wiiflash_gx::m92_phase::LIST].load(Relaxed)};
    let mut fl_frame=0u32;
    let mut fl_down=0u32;
    // Mission 94: memory pressure controller (src/m94.rs), one per game; reads free memory every CHECK_EVERY loops.
    let mut m94_pressure = crate::m94::Pressure::new();
    let mut m94_check = 0u32;
    let mut m107_mem = crate::m107::MemCheck::new(crate::m107::MEM.load(Relaxed)); // Mission 107: calm interval
    let mut rec_status:Option<String>=None;
    let mut rec_label=usize::MAX;
    let mut toast_until:Option<std::time::Instant>=None;
    let mut m110_shown=0u32; // Mission 110: overlap violations already shown (check mode)
    // Mission 28: read when a recording or capture is requested, so nothing touches the card or the network unless asked.
    let mut bridge_config=bridge::Config::Disabled;
    let mut frame_wanted=false;
    let (mut frame_base,mut frame_wait)=(0u32,0u32);
    let mut shown_bridge=BRIDGE_STATE.load(Relaxed);
    let mut game_loop = 0u32;
    let (memtl_start, mut memtl_next) = (std::time::Instant::now(), std::time::Instant::now());
    let mut m144k_next = std::time::Instant::now(); // Mission 144 (K): last checkpoint
    let mut m121_loop_t = std::time::Instant::now(); // Mission 121 (I1)
    let mut m152_ep = crate::m152t::Episodes::new(); // Mission 152 (D1)
    let outcome = loop {
        ruffle_core::wiiflash_m121::point(); // Mission 121 (B1): an escape requested during the last frame
        let loop_no = HB_LOOPS.fetch_add(1, Relaxed) + 1;
        crate::m1161::GAME_LOOPS.fetch_add(1, Relaxed); // Mission 144 (B4)
        if loop_no == 2 {
            crate::m1161::rmark(12);
        }
        if crate::m121::DIAG.load(Relaxed) {
            // Mission 121 (I1, opt-in): the first frame, and every loop slower than 2 s
            let dt = m121_loop_t.elapsed().as_millis() as u64;
            if game_loop == 1 || dt > 2000 {
                crate::m121::diag(|| format!("{} {} ms (loop {}, SWF frame {}, Rust heap {} KiB, peak {} KiB)",
                    if game_loop == 1 { "first frame done: loop took" } else { "slow loop:" }, dt, game_loop,
                    HB_FRAME.load(Relaxed), heap_current() >> 10, heap_peak() >> 10));
            }
        }
        m121_loop_t = std::time::Instant::now();
        if let Some(l) = m152_ep.tick() {
            crate::m141::diag::session_line(&l); // Mission 152 (D1): between two loops, only with automatic diagnostics on
            m152_ep.draws.iter().for_each(|d| crate::m141::diag::session_line(&format!("  slow {d}"))); // Mission 154 (A2)
        }
        // Mission 153 (F2), development builds only: a real refused allocation inside a loading phase (the report's rows)
        if crate::m1161::TEST_HOOK && game_loop == 120 && crate::devcfg::marker("m156-test-fatal-full.txt") {
            // Mission 156 (L, development builds only): the heap filled with small blocks until the game ends for real
            loop {
                std::mem::forget(std::hint::black_box(vec![0x5au8; 1000]));
            }
        }
        if crate::m1161::TEST_HOOK && game_loop == 120 && crate::devcfg::marker("m153-test-fatal-load.txt") {
            std::thread::sleep(std::time::Duration::from_millis(1500)); // this loop counts as a long one
            drop(std::hint::black_box(Vec::<u8>::with_capacity(90 << 20)));
        }
        crate::m119::tick(); // Mission 119: MP3 streaming notes into the load log
        // Mission 115 (O3.a): the watchdog showed its console during a long tick and the loop has resumed: hide it
        if crate::m115::WD_HIDE.load(Relaxed) {
            crate::m115::WD_HIDE.store(false, Relaxed);
            crate::m115::WD_SHOWN.store(false, Relaxed);
            unsafe { wgx_show_console(0) };
        }
        crate::m45::LOOP.store(loop_no as usize, Relaxed);
        game_loop += 1;
        let m95_ts = std::time::Instant::now();
        if game_loop <= 60 || game_loop % 30 == 0 {
            memhist_sample(0, game_loop); // Mission 46: every loop while the game starts, then about once per 1-2 s
        }
        // Mission 95: the timeline walk (tens of ms on a large heap) waits while Measure Gameplay is measuring.
        if memtl_next.elapsed().as_secs() >= 10 && !measure.as_ref().is_some_and(|m| m.is_measuring()) {
            // Mission 62: memory timeline sample (heap walk, a few ms) about every 10 s of play
            memtl_next = std::time::Instant::now();
            memtl_sample(memtl_start.elapsed().as_secs() as u32, game_loop);
        }
        // Mission 144 (K): crash-surviving checkpoint: one second into the game, then every 60 s (15 s while a
        // performance capture or a gameplay measurement runs)
        if crate::m144k::ON.load(Relaxed) {
            let capture = rec.as_ref().is_some_and(|r| r.is_running()) || measure.as_ref().is_some_and(|m| m.is_measuring());
            let every = if capture { crate::m144k::CAPTURE_EVERY_S } else { crate::m144k::EVERY_S };
            let loading = m152_ep.began() && m144k_next.elapsed().as_secs() >= 3; // Mission 152 (D2)
            if game_loop == 60 || loading || m144k_next.elapsed().as_secs() >= every {
                m144k_next = std::time::Instant::now();
                let texts = if crate::m1161::TEST_HOOK && crate::m144k::TEXTDUMP.load(Relaxed) {
                    // Mission 144 (I3, dev): the text census plus the renderer's counters (cache renders/fallbacks)
                    let mut pl = player.lock().unwrap();
                    let mut t = pl.wiiflash_m144_text_census();
                    let caches = pl.wiiflash_m144_text_caches();
                    if let Some(b) = backend::<OgcDevice>(&mut *pl) {
                        // I3: the live cache textures of the cached text fields (render count, last render); the texel
                        // art only for the first 4 variable-bound ones (the record holds 12 KiB)
                        let mut arts = 0;
                        for (label, h, dirty) in caches.iter().take(24) {
                            let Some(mut art) = b.m144_cache_art(h) else { continue };
                            t.push(format!("text cache {label} | dirty {dirty} | {}", art[0]));
                            if arts < 4 && !label.contains("var ''") {
                                arts += 1;
                                art.remove(0);
                                t.extend(art.into_iter().filter(|l| l.trim_matches(|c| c == '|' || c == ' ') != ""));
                            }
                        }
                        t.extend(b.stats.report_lines().into_iter().filter(|l| l.starts_with("M60 GX cache")));
                    }
                    t
                } else { Vec::new() };
                m144k_write(if capture { "CAPTURE" } else if loading { "LOADING" } else { "RUNNING" }, &g.name, game_loop, rec.as_ref(), &texts);
            }
        }
        let m95_sample_us = m95_ts.elapsed().as_micros() as u64;
        phase(1);
        if let Some(r)=rec.as_mut().filter(|r|r.is_armed()) {
            // Gameplay has resumed: the capture starts with this loop.
            use ruffle_core::wiiflash_profile as cpu;
            let mut p=player.lock().unwrap();
            cpu::enable(true);
            let fresh=cpu::snapshot(false);
            let mut start=recorder::probe::<OgcDevice>(&mut p);
            wii_probe(&mut start);
            drop(p);
            timing=Timing::new();
            rec_label=usize::MAX;
            r.start(std::time::Instant::now(),start,fresh);
            prof_stats=None;
            prof_running=crate::wprof::option_hz().map_or(false,crate::wprof::start);
            if prof_running {say!("[profiler] sampling on");}
        }
        // Mission 76 rule 2: the previous loop presented a Flash frame without waiting for the TV refresh, and the next
        // Flash frame is due within one refresh: sleep until it is due (instead of rendering an unchanged picture and
        // then waiting for a refresh). A real sleep, shorter than one refresh; other threads (audio) run meanwhile.
        // Up to 3 rounds, so a sleep that returns a little early does not leave the frame not yet due.
        let mut m76_sleep_us = 0u64;
        if m76_prev_async && !first {
            let due_ms = player.lock().unwrap().wiiflash_frame_due_ms();
            for _ in 0..crate::pacing::SLEEP_ROUNDS {
                let due_in_us = due_ms * 1000.0 - last.elapsed().as_secs_f64() * 1e6;
                let s = crate::pacing::pre_tick_sleep_us(true, due_in_us, m76_refresh);
                if s == 0 { break; }
                let t = std::time::Instant::now();
                std::thread::sleep(std::time::Duration::from_micros(s));
                m76_sleep_us += t.elapsed().as_micros() as u64;
            }
        }
        m76_prev_async = false;
        if let Some(m) = measure.as_mut() {
            // Mission 95: inside the previous loop's time (before this loop starts): samples and pacing sleep
            m.add_tail(crate::measure::seg::SAMPLES, m95_sample_us.min(u32::MAX as u64) as u32);
            m.add_tail(crate::measure::seg::SLEEP, m76_sleep_us.min(u32::MAX as u64) as u32);
        }
        let was_first = first;
        let frame_start = std::time::Instant::now();
        if let Some(m)=measure.as_mut() { m.loop_start(frame_start, ruffle_core::wiiflash_profile::m72_frames()); }
        let (mut down, held, ir) = input();
        ignored_remote &= held;
        down &= !ignored_remote;
        let connected=controller_snapshot(profile.device).connected;
        if selected_connected && !connected {down|=bit::HOME;}
        if !selected_connected && connected {mapper.quarantine(controller_snapshot(profile.device));}
        selected_connected=connected;
        // Mission 89: Player 2's own HOME / Start+Z opens the pause menu (one press, one menu).
        let p2_sys=player2.as_ref().is_some_and(|q|unsafe{wiiflash_host_system_buttons()}&crate::player2::menu_exclude_mask(q.pick.slot)!=0);
        if p2_home.update(p2_sys) {down|=bit::HOME;}
        let poll_us = frame_start.elapsed().as_micros();
        let m95_lock0 = std::time::Instant::now();
        let mut p = player.lock().unwrap();
        let m95_lock_us = m95_lock0.elapsed().as_micros() as u32;
        fl_down=down as u32; // Mission 99 flight recorder
        if measure_for_rec && measure.as_ref().is_some_and(|m|m.state()==crate::measure::State::Done) {
            // Mission 99: Record Performance's own Measure window: its sections + the flight ring go into that report.
            measure_for_rec=false;
            if let Some(s)=measure.take().and_then(|m|m.summary()) {
                let fps=p.frame_rate();
                let info=vec![format!("Switches:          {}",crate::measure::switch_line()),
                    format!("Memory (M98):      {}",crate::m98::line()),
                    format!("Heap free (M103):  {}",m103_frag_line()),
                    format!("Threads (M98):     {}",m98_stack_line()),
                    format!("Input rec (M105):  {}",m105_rec.as_ref().map_or_else(||"off (no SD:/wiiflash/m105-inputrec.txt at game start)".to_string(),|r|r.status())),
                    // Mission 114: the counter lines of Measure Gameplay (M105-M114) in the consolidated section too
                    format!("Big sheets (M105): {}",crate::measure::m105_bigsheet_line()),
                    format!("Strings (M106):    {}",crate::measure::m106_strings_line()),
                    format!("GC (M106):         {}",crate::measure::m106_gc_line()),
                    format!("M107:              {}",crate::measure::m107_line()),
                    format!("Tex builds (M107): {}",crate::measure::m107_rebuild_line()),
                    format!("M108:              {}",crate::measure::m108_line()),
                    format!("M109:              {}",crate::measure::m109_line()),
                    format!("M110:              {}",crate::measure::m110_line()),
                    format!("M111:              {}",crate::measure::m111_line()),
                    format!("M112:              {}",crate::measure::m112_line()),
                    format!("M113:              {}",crate::measure::m113_line(s.loops)),
                    format!("M114:              {}",crate::measure::m114_line(s.loops)),
                    format!("M119:              {}",crate::m119::stream_line()),
                    format!("M119:              {}",wiiflash_gx::texfmt::line()),
                    format!("M115:              {}",crate::m115::line()),
                    format!("M123:              {}",crate::m123::line()),
                    format!("M124:              {}",crate::m124::line()),
                    format!("M124 session:      {}",crate::m124::session_summary(crate::m116::COUNT.load(Relaxed))),
                    format!("M125:              {}",crate::m125::line()),
                    format!("M126:              {}",crate::m126::line()),
                    format!("M127:              {}",crate::m127::line()),
                    format!("M128:              {}",crate::m128::line()),
                    format!("M129:              {}",crate::m129::line()),
                    format!("M130:              {}",crate::m130::line()),
                    format!("M133:              {}",crate::m133::line()),
                    format!("M134:              {}",crate::m134::line()),
                    format!("M134 GPU events:   {}",crate::m134::events_lines()),
                    format!("M136:              {}",crate::m136::line()),
                    format!("M137:              {}",crate::m137::line()),
                    format!("M138:              {}",crate::m138::line()),
                    format!("M139:              {}",crate::m139::line()),
                    format!("M140:              {}",crate::m140::line()),
                    format!("M141:              {}",crate::m141::line()),
                    format!("M142:              {}",crate::m142::line()),
                    format!("M143:              {}",crate::m143::line()),
                    format!("M144:              {}",crate::m144::line()),
                    format!("M144 switches:     {}",crate::m144::switches_line()),
                    format!("M145 diagnostics:  {}",crate::m145d::line()),
                    format!("M145:              {}",crate::m145::line()),
                    format!("M146:              {}",crate::m146::line()),
                    format!("M147:              {}",crate::m147::line()),
                    format!("M148:              {}",crate::m148::line()),
                    format!("M149:              {}",crate::m149::line()),
                    format!("M150:              {}",crate::m150::line()),
                    format!("M151:              {}",crate::m151::line()),
                    format!("M152:              {}",crate::m152::line()),
                    format!("M153:              {}",crate::m153::line()),
                    format!("M154:              {}",crate::m154::line()),
                    format!("M155:              {}",crate::m155::line()),
                    format!("M155.1:            {}",crate::m1551::line()),
                    format!("Developer (M141):  {}",crate::devcfg::report_lines().join(" | ")),
                    format!("Developer (M144):  all settings: {}",crate::devcfg::all_lines().join(" | ")),
                    format!("M141 return:       {}",crate::m141::ret::line()),
                    format!("M141 census:       {}",crate::m141::census::line()),
                    format!("M141 diagnostics:  {}",crate::m141::diag::line()),
                    format!("M139 G3:           {}",crate::m139::progress::line()),
                    format!("Replay (M113):     {}",m113_replay_line(&m113_replay,&m113_replay_error))];
                let mut text=String::from("CONSOLIDATED SECTIONS (Mission 99: the Measure Gameplay report of the same 10 s, then the flight recorder)\n");
                text+=&crate::measure::report(&s,fps,&info,true);
                text.push('\n');
                text+=&crate::flight::report_section();
                if let Some(r)=rec.as_mut() {r.set_extra(text);}
            }
        }
        if measure.as_ref().is_some_and(|m|m.state()==crate::measure::State::Done) {
            if let Some(s)=measure.take().and_then(|m|m.summary()) {
                phase(5);
                let fps=p.frame_rate();
                let info=vec![format!("SWF file:          {}:{}",g.root,g.name),format!("Build:             {}{} #{} ({})",recorder::BUILD_ID,recorder::VARIANT,recorder::BUILD_STAMP,recorder::PROFILE),
                    format!("Switches:          {}",crate::measure::switch_line()),
                    format!("Display:           {}",crate::pacing::display_line(m76_vi_mode,m76_refresh,m76_mode_us)),
                    format!("Memory (M98):      {}",crate::m98::line()),
                    format!("Heap free (M103):  {}",m103_frag_line()),
                    format!("Threads (M98):     {}",m98_stack_line()),
                    format!("Input rec (M105):  {}",m105_rec.as_ref().map_or_else(||"off (no SD:/wiiflash/m105-inputrec.txt at game start)".to_string(),|r|r.status())),
                    format!("Big sheets (M105): {}",crate::measure::m105_bigsheet_line()),
                    format!("Input (M106):      {}",{use std::sync::atomic::Ordering::Relaxed;use crate::gamepad::m106k as k;
                        format!("key downs {} / ups {} delivered to Flash since game start; ups delivered later than the next update 0 (events are handed to the player before each update); presses released in the loop they began (no update saw them held) {}; keys held now {}; pressed again within 3 loops of their release (M150) {} (arrows {})",
                            k::DOWNS.load(Relaxed),k::UPS.load(Relaxed),k::SAME_LOOP_UPS.load(Relaxed),mux.m106_held(),k::M150_REPRESS.load(Relaxed),k::M150_REPRESS_ARROWS.load(Relaxed))}),
                    format!("Strings (M106):    {}",crate::measure::m106_strings_line()),
                    format!("GC (M106):         {}",crate::measure::m106_gc_line()),
                    format!("M107:              {}",crate::measure::m107_line()),
                    format!("Tex builds (M107): {}",crate::measure::m107_rebuild_line()),
                    format!("M108:              {}",crate::measure::m108_line()),
                    format!("M109:              {}",crate::measure::m109_line()),
                    format!("M110:              {}",crate::measure::m110_line()),
                    format!("M111:              {}",crate::measure::m111_line()),
                    format!("M112:              {}",crate::measure::m112_line()),
                    format!("M113:              {}",crate::measure::m113_line(s.loops)),
                    format!("M114:              {}",crate::measure::m114_line(s.loops)),
                    format!("M119:              {}",crate::m119::stream_line()),
                    format!("M119:              {}",wiiflash_gx::texfmt::line()),
                    format!("M115:              {}",crate::m115::line()),
                    format!("M123:              {}",crate::m123::line()),
                    format!("M124:              {}",crate::m124::line()),
                    format!("M124 session:      {}",crate::m124::session_summary(crate::m116::COUNT.load(Relaxed))),
                    format!("M125:              {}",crate::m125::line()),
                    format!("M126:              {}",crate::m126::line()),
                    format!("M127:              {}",crate::m127::line()),
                    format!("M128:              {}",crate::m128::line()),
                    format!("M129:              {}",crate::m129::line()),
                    format!("M130:              {}",crate::m130::line()),
                    format!("M133:              {}",crate::m133::line()),
                    format!("M134:              {}",crate::m134::line()),
                    format!("M134 GPU events:   {}",crate::m134::events_lines()),
                    format!("M136:              {}",crate::m136::line()),
                    format!("M137:              {}",crate::m137::line()),
                    format!("M138:              {}",crate::m138::line()),
                    format!("M139:              {}",crate::m139::line()),
                    format!("M140:              {}",crate::m140::line()),
                    format!("M141:              {}",crate::m141::line()),
                    format!("M142:              {}",crate::m142::line()),
                    format!("M143:              {}",crate::m143::line()),
                    format!("M144:              {}",crate::m144::line()),
                    format!("M144 switches:     {}",crate::m144::switches_line()),
                    format!("M145 diagnostics:  {}",crate::m145d::line()),
                    format!("M145:              {}",crate::m145::line()),
                    format!("M146:              {}",crate::m146::line()),
                    format!("M147:              {}",crate::m147::line()),
                    format!("M148:              {}",crate::m148::line()),
                    format!("M149:              {}",crate::m149::line()),
                    format!("M150:              {}",crate::m150::line()),
                    format!("M151:              {}",crate::m151::line()),
                    format!("M152:              {}",crate::m152::line()),
                    format!("M153:              {}",crate::m153::line()),
                    format!("M154:              {}",crate::m154::line()),
                    format!("M155:              {}",crate::m155::line()),
                    format!("M155.1:            {}",crate::m1551::line()),
                    format!("Developer (M141):  {}",crate::devcfg::report_lines().join(" | ")),
                    format!("Developer (M144):  all settings: {}",crate::devcfg::all_lines().join(" | ")),
                    format!("M141 return:       {}",crate::m141::ret::line()),
                    format!("M141 census:       {}",crate::m141::census::line()),
                    format!("M141 diagnostics:  {}",crate::m141::diag::line()),
                    format!("M139 G3:           {}",crate::m139::progress::line()),
                    format!("Replay (M113):     {}",m113_replay_line(&m113_replay,&m113_replay_error))];
                let text=crate::measure::report(&s,fps,&info,true);
                let saved=match recorder::save_report(&SdReports,text.as_bytes()) {Ok(name)=>format!("Saved: {name}"),Err(e)=>format!("Summary not saved: {e}")};
                say!("[measure] {} | {}",crate::measure::toast(&s,fps),saved);
                overlay(&mut p,&crate::measure::toast(&s,fps),MEASURE_GREEN);
                toast_until=Some(std::time::Instant::now()+std::time::Duration::from_secs(10));
                rec_status=Some(format!("{} ({saved})",crate::measure::toast(&s,fps)));
                phase(1);
            }
        }
        if down & bit::HOME != 0 {
            mapper.release(|e|mux.event(0,e,|e|{p.handle_event(e);}));
            usb_keyboard.release_all(|e|mux.event(1,e,|e|{p.handle_event(e);}));
            if let Some(i)=p2in.as_mut() {i.release(&mut mux,|e|{p.handle_event(e);});}
            unsafe {wiiflash_host_set_menu_exclude(0)}; // Mission 89: in the menu every controller navigates
            unsafe {wiiflash_host_keyboard_flush()};
            if let Some(b) = backend::<OgcDevice>(&mut p) {
                b.device_mut().show_console(true);
            }
            p.set_is_playing(false); // Ruffle pauses its audio backend: queue held, silence
            phase(5);
            // A finished capture waiting for its save is still saved; a running one is
            // cancelled: it must not include time spent in the menu.
            if let Some(r)=rec.as_mut().filter(|r|r.is_done()) {
                let result=save_recording(r);
                let prof_note=save_profile(r,&result,prof_stats.take());
                rec_status=Some(match result {Ok(name)=>format!("Saved: {name}.{prof_note}"),Err(e)=>format!("Report not saved: {e}")});
                if !matches!(bridge_config,bridge::Config::Disabled) {
                    rec_status=Some(finish_session("recording",&label,&bridge_config,Some(&*r),false));
                }
                rec=None;phase(5);
            } else if cancel_recording(&mut rec) {
                rec_status=Some("Recording cancelled. No report was saved.".into());
            }
            if measure.take().is_some() {
                rec_status=Some("Measurement cancelled. Nothing was saved.".into());
            }
            overlay(&mut p,"",REC_RED);toast_until=None;
            let window_secs=timing.since.elapsed().as_secs_f64();
            let warning=(!connected).then(||format!("Controller disconnected: {}",gamepad::DEVICES[profile.device as usize]));
            // Mission 89: Player 2's controller unplugged during play (Player 2 kept playing without it).
            let warning=warning.or_else(||player2.as_ref().filter(|q|!controller_snapshot(q.pick.slot).connected).map(|q|format!("Player 2 controller disconnected: {}",q.pick.label())));
            let mut flow=PauseFlow::new(&clean(&label,COLS-4),profile.clone(),keep_mappings,warning,rec_status.clone()).with_player2(player2.clone());
            let exit={
                let mut host=WiiHost{g,info:&info,p:&mut p,timing:&timing,ctl_notes:&ctl_notes,profile:profile.clone(),controls_base:&controls_base,defaults:default_profile.clone(),secs:window_secs};
                run_pause_flow(&mut flow,&mut host)
            };
            profile=flow.profile.clone();
            // Mission 89: Player 2 added, changed, or removed (its inputs were released when the menu opened).
            player2=flow.player2.clone();
            match (player2.as_ref(),p2in.as_mut()) {
                (Some(q),Some(i))=>i.reconfigure(q,controller_snapshot(q.pick.slot)),
                (Some(q),None)=>p2in=Some(crate::player2::P2Input::new(q,controller_snapshot(q.pick.slot))),
                (None,_)=>p2in=None,
            }
            unsafe {wiiflash_host_set_menu_exclude(player2.as_ref().map_or(0,|q|crate::player2::menu_exclude_mask(q.pick.slot)))};
            p2_home.update(player2.as_ref().is_some_and(|q|unsafe{wiiflash_host_system_buttons()}&crate::player2::menu_exclude_mask(q.pick.slot)!=0));
            usb_keyboard.set_map(&profile.usb_map);
            if let Some(n)=ctl_notes.iter_mut().find(|n|n.starts_with("M15 controller:")){*n=format!("M15 controller: {}; preset: {}",gamepad::DEVICES[profile.device as usize],gamepad::PRESETS[profile.preset as usize]);}
            unsafe {wiiflash_host_keyboard_flush()};
            phase(1);
            pg=Page::Hidden;
            match exit {
                MenuExit::Resume=>{},
                MenuExit::RestartGame=>{
                    if let Ok(mut r)=RESTART_PROFILE.lock() {*r=Some((identity.clone(),profile.clone()));}
                    break Outcome::Restart(format!("Restarted {label}"));
                },
                MenuExit::GameList=>break Outcome::Selector(format!("Closed {label}")),
                MenuExit::HomebrewChannel=>{crate::m122::diag_exit("pause menu"); break Outcome::Exit},
                MenuExit::Keyboard=>{native_keyboard(&mut p,&mut usb_keyboard);built.keyboard_focus.take_request();},
                MenuExit::LiveDiagnostics(i)=>{pg=LIVE_PAGES[i.min(LIVE_PAGES.len()-1)];diag_live=pg;},
                MenuExit::CaptureFrame=>{bridge_config=read_bridge_config();frame_wanted=true;frame_base=graphics_info().frames_presented;frame_wait=0;},
                MenuExit::Measure=>{
                    measure=Some(crate::measure::Measure::new());
                    measure_for_rec=false;
                    rec_status=None;
                    overlay(&mut p,"Measuring 10 s",MEASURE_GREEN);toast_until=None;
                },
                exit@(MenuExit::Record|MenuExit::RecordHotspots)=>{
                    bridge_config=read_bridge_config();
                    let mut meta=recorder::Meta::new(&format!("{}:{}",g.root,g.name),&info,"Wii build, GX renderer");
                    meta.has_present_times=true;
                    meta.audio_enabled=audio_on();
                    meta.audio_queue=audio_on();
                    meta.cpu_profile_was_on=CPU_ON.load(Relaxed);
                    meta.controller=format!("{}, preset {}",gamepad::DEVICES[profile.device as usize],gamepad::PRESETS[profile.preset as usize]);
                    let mut vm=[0u32;8];
                    unsafe {wgx_video_mode(vm.as_mut_ptr())};
                    let mut gf=[0u32;3];
                    unsafe {wgx_frame_info(gf.as_mut_ptr())};
                    meta.settings=format!("text smoothing {}, edge smoothing {}, hardware AA {}, adaptive resolution {} (game frame EFB {}, VI {} at {}), video mode {} (EFB {}x{}, XFB height {}, VI {}x{}, aa {}, field rendering {}), sound {}, viewport {}",
                        if wiiflash_gx::backend::GLYPH_AA.load(Relaxed)!=0 {"on"} else {"off"},
                        if wiiflash_gx::backend::EDGE_AA.load(Relaxed)!=0 {"on"} else {"off"},
                        if !OgcDevice::hardware_aa_supported() {"not available"} else if wiiflash_gx::backend::HARDWARE_AA.load(Relaxed) {"on"} else {"off"},
                        if wiiflash_gx::backend::ADAPTIVE.load(Relaxed) {"on"} else {"off"},gf[0],gf[1],gf[2],
                        vm[0],vm[1],vm[2],vm[3],vm[4],vm[5],vm[6],vm[7],
                        if !audio_on() {"off"} else if audio::RING.flags()&audio::FLAG_MUTE!=0 {"muted"} else {"on"},
                        if OgcDevice::widescreen() {"854x480 (16:9)"} else {"640x480"});
                    meta.settings+=&format!(", {}",m113_replay_line(&m113_replay,&m113_replay_error));
                    match recorder::Recorder::try_new(meta) {
                        // Setting the text now reserves the overlay's fixed vertex list,
                        // so no allocation happens once timing has started.
                        Ok(mut r)=>{
                            if exit==MenuExit::RecordHotspots {r.set_deep();}
                            rec=Some(r);rec_status=None;overlay(&mut p,REC_LABELS[10],REC_RED);
                            // Mission 99: one consolidated session: the Measure Gameplay window runs alongside.
                            measure=Some(crate::measure::Measure::new());
                            measure_for_rec=true;
                        },
                        Err(e)=>{
                            overlay(&mut p,"Cannot record: low memory",REC_RED);
                            toast_until=Some(std::time::Instant::now()+std::time::Duration::from_secs(6));
                            rec_status=Some(format!("Cannot record: {e}"));
                        }
                    }
                }
            }
            input_state.log=pg==Page::DiagInput;
            ignored_remote=input().1;
            mapper.quarantine(controller_snapshot(profile.device)); // UI activation/closing buttons require release before entering Flash.
            frame_check=0; // Mission 23: a changed setting applies with the next frame.
            p.set_is_playing(true);
            if let Some(b) = backend::<OgcDevice>(&mut p) {
                b.device_mut().show_console(pg != Page::Hidden);
            }
            last = std::time::Instant::now();
            next_draw = last; timing = Timing::new();
            let _ = ruffle_core::wiiflash_profile::snapshot(true);
            continue;
        }
        // Mission 80: diagnostics chord on the Wii Remote's raw buttons (independent of the game's mappings). Button 1 alone
        // no longer opens diagnostics: 1 and 2 are ordinary gameplay buttons. While recognised, the three buttons are
        // taken from Flash (keys they already sent are released) until they are let go.
        let remote_now=controller_snapshot(0);
        if diag_chord.update(remote_now.connected,remote_now.held) {
            if profile.device==0 {mapper.block(gamepad::DIAG_CHORD);}
            if let Some(i)=p2in.as_mut().filter(|i|i.slot==0) {i.mapper.block(gamepad::DIAG_CHORD);} // Mission 89
            if rec.is_none() {
                pg = if pg==Page::Hidden {diag_live} else {Page::Hidden};
                input_state.log = pg == Page::DiagInput;
                if let Some(b) = backend::<OgcDevice>(&mut p) {
                    b.device_mut().show_console(pg != Page::Hidden);
                }
                next_draw = std::time::Instant::now();
            }
        }
        if pg != Page::Hidden && std::time::Instant::now() >= next_draw {
            phase(4);
            diag_page(g, &info, &mut p, &profile, &timing, pg, &ctl_notes);
            next_draw = std::time::Instant::now() + std::time::Duration::from_secs(1);
        }
        let input_start = std::time::Instant::now();
        crate::m108::note_head(input_start.saturating_duration_since(m95_lock0).as_micros() as u32); // Mission 108 (O2f)
        let now = std::time::Instant::now();
        if let Some(r)=m105_rec.as_mut() {r.poll(now);}
        crate::gamepad::m106k::next_loop(); // Mission 106 (O4): input delivery counters
        // Mission 113: while a replay runs, Flash gets only the recorded input (HOME still opens the menu).
        let m113_live=m113_replay.as_ref().map_or(true,|r|r.finished);
        { let _s = ruffle_core::wiiflash_profile::scope(ruffle_core::wiiflash_profile::INPUT);
          mapper.virtual_pointer=controller_has_sticks(profile.device)&&profile.sticks.contains(&3);
          let pointer_enabled=ir.is_some()||mapper.virtual_pointer;
          let previous=input_state.pointer();
          if m113_live {p.set_mouse_in_stage(pointer_enabled);}
          if m113_live&&!pointer_enabled&&previous.is_some(){p.handle_event(PlayerEvent::MouseLeave);}
          let snapshot=controller_snapshot(profile.device);
          // Mission 117 (K2): USB keyboard profile -> Wii Remote 1's A / B are the mouse buttons (its pointer already
          // moves the Flash pointer; HOME still opens the menu; its other buttons do nothing).
          mapper.remote_mouse=profile.device==6&&crate::m117::kbd_pointer();
          if mapper.remote_mouse {mapper.set_remote(controller_snapshot(0).held);}
          let dims=(if OgcDevice::widescreen(){854.0}else{640.0},480.0);
          mapper.external_mods=mux.modifiers_except(0);
          mapper.update(&profile,snapshot,ir,(now-last).as_secs_f64(),input_clock.elapsed().as_secs_f64(),dims,|e|mux.event(0,e,|e|{
              if input_state.log && !matches!(&e,PlayerEvent::MouseMove{..}) {diag::with(|d|d.input.push(&format!("mapped: {e:?}")));}
              if m113_live {p.handle_event(e);}
          }));
          input_state.pointer=pointer_enabled.then_some(mapper.cursor);
          // Mission 89: Player 2 after Player 1 (its mouse buttons click at Player 1's pointer).
          if let Some(i)=p2in.as_mut() {
              let s2=controller_snapshot(i.slot);
              i.update(&mapper,s2,(now-last).as_secs_f64(),input_clock.elapsed().as_secs_f64(),dims,&mut mux,|e|{
                  if input_state.log {diag::with(|d|d.input.push(&format!("player 2: {e:?}")));}
                  if m113_live {p.handle_event(e);}
              });
          }
        }
        usb_keyboard.cursor=mapper.cursor;
        if m113_live {poll_keyboard_mux(&mut p,&mut usb_keyboard,&mut mux);} else {unsafe {wiiflash_host_keyboard_flush()};}
        let m95_events_us = input_start.elapsed().as_micros() as u32;
        let loop_input_us=poll_us + input_start.elapsed().as_micros();
        timing.input_us += loop_input_us;
        if built.keyboard_focus.take_request() && AUTO_OSK.load(Relaxed) && unsafe {wiiflash_host_keyboard_connected()}==0 {
            if measure.take().is_some() {
                rec_status=Some("Measurement cancelled: the keyboard opened.".into());
                overlay(&mut p,"Measurement cancelled",MEASURE_GREEN);
                toast_until=Some(std::time::Instant::now()+std::time::Duration::from_secs(4));
            }
            if cancel_recording(&mut rec) {
                rec_status=Some("Recording cancelled: the keyboard opened. No report was saved.".into());
                overlay(&mut p,"Recording cancelled",REC_RED);
                toast_until=Some(std::time::Instant::now()+std::time::Duration::from_secs(4));
            }
            mapper.release(|e|mux.event(0,e,|e|{p.handle_event(e);}));
            usb_keyboard.release_all(|e|mux.event(1,e,|e|{p.handle_event(e);}));
            if let Some(i)=p2in.as_mut() {i.release(&mut mux,|e|{p.handle_event(e);});}
            p.set_is_playing(false);phase(5);
            if let Some(b)=backend::<OgcDevice>(&mut p) {b.device_mut().show_console(true);}
            native_keyboard(&mut p,&mut usb_keyboard);built.keyboard_focus.take_request();
            ignored_remote=input().1;
            mapper.quarantine(controller_snapshot(profile.device));
            if let Some(i)=p2in.as_mut() {i.mapper.quarantine(controller_snapshot(i.slot));}
            p.set_is_playing(true);
            if let Some(b)=backend::<OgcDevice>(&mut p) {b.device_mut().show_console(pg!=Page::Hidden);}
            last=std::time::Instant::now();next_draw=last;phase(1);continue;
        }

        if let Some(b) = backend::<OgcDevice>(&mut p) {
            b.cursor = input_state.pointer().map(|(x, y)| (x as f32, y as f32));
        }
        if let Some(r)=rec.as_ref().filter(|r|r.is_running()) {
            let left=(r.seconds_left(now) as usize).clamp(1,10);
            if left!=rec_label {rec_label=left;overlay(&mut p,REC_LABELS[left],REC_RED);}
        } else if toast_until.is_some_and(|t|now>=t) && !measure.as_ref().is_some_and(|m|m.is_running()) {
            toast_until=None;overlay(&mut p,"",REC_RED);
        }
        let dt = (now - last).as_secs_f64() * 1000.0;
        last = now;
        let mut pmc0 = [0u32; 4]; unsafe { wiiflash_pmc_read(pmc0.as_mut_ptr()) };
        let m76_frames0 = ruffle_core::wiiflash_profile::m72_frames();
        // Mission 110: release the previous frame's handles now if the GPU has already finished it (never waits).
        if let Some(b)=backend::<OgcDevice>(&mut p) {b.m110_poll();}
        if wiiflash_gx::m110::checking() {
            let v=wiiflash_gx::m110::VIOLATIONS.load(Relaxed);
            if v!=m110_shown {
                m110_shown=v;
                overlay(&mut p,&format!("M110 CHECK: OVERLAP VIOLATIONS {v} - please report"),REC_RED);
                toast_until=Some(std::time::Instant::now()+std::time::Duration::from_secs(8));
            }
        }
        let t0 = std::time::Instant::now();
        crate::m108::note_tail(t0.saturating_duration_since(input_start).as_micros().saturating_sub(m95_events_us as u128) as u32); // Mission 108 (O2f)
        phase(2);
        if first { stage(6); say!("[M9 load] first update starting; heap {} KiB", kib(heap_current())); }
        // Mission 113: a replay runs the recorded update (events, dt, frame count, getTimer); live once it has ended.
        let m127_c0=match (m127_log.as_mut(),m113_replay.as_ref()) {
            (Some(l),Some(r)) if !r.finished=>{
                // Mission 129: with profile_window the profiler runs over that update range only
                let at=r.done as u64;
                let start_now=match l.window { None=>l.rows().is_empty(), Some((a,_))=>at>=a && l.window_stats.is_none() };
                if !l.profiling && start_now { if let Some(hz)=l.hz { l.profiling=crate::wprof::start(hz); } }
                if let Some((_,b))=l.window { if l.profiling && at>b {
                    let st=crate::wprof::stop();
                    l.window_stats=Some(st);
                    l.profiling=false;
                    // written now (a later failure, e.g. out of memory, would lose it at the replay end)
                    let pn="sd:/wiiflash/m129-window-profile.txt";
                    let res=std::fs::File::create(pn).and_then(|f|{
                        let mut pw=std::io::BufWriter::with_capacity(4096,f);
                        crate::wprof::write_text(&mut pw,recorder::BUILD_ID,&label,&st,crate::wprof::samples(&st)).and_then(|_|std::io::Write::flush(&mut pw))
                    });
                    say!("[M129] window profile {}: {:?}",pn,res.is_ok());
                } }
                Some(crate::m124::tick_counters())
            }
            _=>None,
        };
        let m113_replayed=match m113_replay.as_mut() {
            Some(r) if !r.finished=>{
                let ran=r.step(&mut p,&mut |p|run_frame(p),&mut |p,d|tick(p,d));
                if !ran {say!("[M113] {}",r.status());}
                ran
            }
            _=>false,
        };
        if m113_replayed {
        } else if first {
            if m105_rec.is_some() {crate::inputrec::InputRec::direct_frame();}
            run_frame(&mut p);
        } else {
            tick(&mut p, ruffle_core::FloatDuration::from_millis(dt.min(100.0)));
        }
        let tick = t0.elapsed().as_micros();
        crate::m130::after_update(&mut p); // Mission 130 (census builds only; no-op otherwise)
        let mut pmc1 = [0u32; 4]; unsafe { wiiflash_pmc_read(pmc1.as_mut_ptr()) };
        if first { say!("[M9 load] first update complete; heap {} KiB peak {} KiB", kib(heap_current()), kib(heap_peak())); }
        let t1 = std::time::Instant::now();
        let m94_pre_us = t0.saturating_duration_since(frame_start).as_micros() as u32;
        let m94_rp0 = (ruffle_core::shape_cache::M94_REPARSE_US.load(Relaxed), ruffle_core::shape_cache::M94_REPARSE_N.load(Relaxed));
        let m155_re0 = (ruffle_core::wiiflash_m155::RENDER_EVENT_US.get(), ruffle_core::wiiflash_m155::RENDER_EVENTS.get()); // Mission 155 (J1)
        phase(3);
        HB_FRAME.store(p.current_frame().unwrap_or(0) as u32, Relaxed);
        // Mission 23: a stage can change its scale mode at any time. About twice a second is enough.
        if frame_check==0 {crate::sync_adaptive::<OgcDevice>(&mut p);frame_check=30;}
        frame_check-=1;
        // Mission 69: a game that is behind its frame rate (previous loop slower than one SWF frame) gains nothing
        // from waiting for the next retrace after the flip; the next display copy waits for it instead (wiigx.c).
        // Mission 76 rule 1 (src/pacing.rs): in deadline mode a loop that ran a Flash frame presents it without
        // waiting for the refresh as well. With M76 off this is exactly the Mission 69 decision.
        let m76_ran_frame = ruffle_core::wiiflash_profile::m72_frames() != m76_frames0;
        let m76_deadline;
        {
            let interval_us = 1_000_000.0 / p.frame_rate().max(1.0);
            let mut rc = 0u32;
            let async_ok = unsafe { wgx_retrace_info(&mut rc) } != 0;
            m76_refresh = crate::pacing::refresh_us(m76_mode_us, rc.wrapping_sub(m76_r0), m76_t0.elapsed().as_secs_f64() * 1e6);
            m76_deadline = crate::pacing::deadline_mode(crate::pacing::m76_on(), async_ok, m76_window.max_us(), interval_us, m76_refresh);
            let on = crate::pacing::async_present(ruffle_core::wiiflash_profile::m69_present(), async_ok,
                m69_prev_work as f64, interval_us, m76_deadline, m76_ran_frame);
            m76_prev_async = on && m76_deadline && m76_ran_frame;
            unsafe { wgx_set_async_present(on as i32) };
        }
        render(&mut p); // waits for vsync unless M69 (game behind) or M76 (deadline mode) skips it
        phase(7);
        let present = t1.elapsed().as_micros();
        let mut pmc2 = [0u32; 4]; unsafe { wiiflash_pmc_read(pmc2.as_mut_ptr()) };
        let mut pt = [0u32;2]; unsafe { wgx_present_times(pt.as_mut_ptr()); }
        timing.gpu_us += pt[0] as u128; timing.vsync_us += pt[1] as u128;
        m69_prev_work = (tick + present).saturating_sub(pt[1] as u128);
        // Mission 127 (B1): one timing row per replayed update; written once when the replay has ended.
        if let (Some(c0),Some(l),true)=(m127_c0,m127_log.as_mut(),m113_replayed) {
            use crate::m124::t;
            let c1=crate::m124::tick_counters();
            let d=|i:usize|c1[i].wrapping_sub(c0[i]);
            let (cl,period)=match m127_last.as_ref() { Some((c,at))=>(*c,at.elapsed().as_micros() as u32), None=>(c0,frame_start.elapsed().as_micros() as u32) };
            l.push([m113_replay.as_ref().map_or(0,|r|r.done), tick as u32, present as u32, pt[1],
                pmc1[0].wrapping_sub(pmc0[0]), pmc1[1].wrapping_sub(pmc0[1]), pmc1[2].wrapping_sub(pmc0[2]),
                d(t::GC_US), d(t::S3D_CMD_US), c1[t::MS_FORCED_US].wrapping_sub(cl[t::MS_FORCED_US]).wrapping_add(c1[t::MS_SLICE_US].wrapping_sub(cl[t::MS_SLICE_US])), (heap_current()/1024) as u32,
                crate::m94::M116_GC_COUNT.load(Relaxed), d(t::GC_ALLOCS), frame_start.elapsed().as_micros() as u32, period]);
            m127_last=Some((c1,std::time::Instant::now()));
        }
        if m113_replay.as_ref().is_some_and(|r|r.finished) {
            if let Some(l)=m127_log.take() {
                phase(5);
                let st=if l.profiling {Some(crate::wprof::stop())} else {l.window_stats};
                let head=format!("SWFii M127 replay timing log
build {}
swf {}
replay {}
M126: {}
M127: {}
M128: {}
M129: {}
M130: {}
allocation refusals since start: {}
{}",
                    recorder::BUILD_ID,label,m113_replay_line(&m113_replay,&m113_replay_error),crate::m126::line(),crate::m127::line(),crate::m128::line(),crate::m129::line(),crate::m130::line(),
                    crate::m94::refusals(),crate::m124::line());
                let res=crate::m127timing::free_name("sd:/wiiflash/").ok_or_else(||"no free name".to_string()).and_then(|name|{
                    let f=std::fs::File::create(&name).map_err(|e|format!("{name}: {e}"))?;
                    let mut w=std::io::BufWriter::with_capacity(4096,f);
                    l.write_csv(&mut w,&head).and_then(|_|std::io::Write::flush(&mut w)).map_err(|e|format!("{name}: {e}"))?;
                    if let Some(st)=st {
                        let pn=name.replace(".csv","-profile.txt");
                        let pf=std::fs::File::create(&pn).map_err(|e|format!("{pn}: {e}"))?;
                        let mut pw=std::io::BufWriter::with_capacity(4096,pf);
                        crate::wprof::write_text(&mut pw,recorder::BUILD_ID,&label,&st,crate::wprof::samples(&st))
                            .and_then(|_|std::io::Write::flush(&mut pw)).map_err(|e|format!("{pn}: {e}"))?;
                    }
                    Ok(name)
                });
                say!("[M127] replay timing log: {:?} ({} rows)",res,l.rows().len());
            }
        }
        let mut rec_loop=recorder::LoopInput::default();
        for i in 0..4 { rec_loop.pmc_tick[i]=pmc1[i].wrapping_sub(pmc0[i]); rec_loop.pmc_loop[i]=pmc2[i].wrapping_sub(pmc0[i]); }
        if let Some(m)=measure.as_mut() { m.add_loop(tick as u32,present as u32,pt[1],rec_loop.pmc_tick,m76_sleep_us as u32,m76_prev_async); }
        if rec.as_ref().is_some_and(|r|r.is_running()) {
            if let Some(b)=backend::<OgcDevice>(&mut p) {rec_loop.draws=b.stats.draws_last_frame;rec_loop.tris=b.stats.tris_last_frame;}
            rec_loop.gc=p.wiiflash_gc_counters();
            rec_loop.live_gc=p.wiiflash_gc_count();
            rec_loop.tick_us=tick as u32;
            rec_loop.render_us=present as u32;
            rec_loop.input_us=loop_input_us as u32;
            rec_loop.poll_us=poll_us as u32;
            rec_loop.gpu_us=pt[0];
            rec_loop.vsync_us=pt[1];
        }
        if first {
            first = false;
            stage(7);
            m124_rec(crate::m124::pt::PLAYING); // Mission 124 (C2)
            if pg == Page::Hidden {
                if let Some(b) = backend::<OgcDevice>(&mut p) {
                    b.device_mut().show_console(false);
                }
            }
            timing = Timing::new();
            let _ = ruffle_core::wiiflash_profile::snapshot(true);
        } else {
            timing.loops += 1;
            timing.tick_us += tick;
            timing.tick_worst = timing.tick_worst.max(tick);
            timing.present_us += present;
            timing.present_worst = timing.present_worst.max(present);
        }
        // Mission 94: safe point for memory recovery: the frame is drawn, end_frame waited for the GPU and emptied the
        // GX keep lists, and no allocation is in progress (never from the allocator itself).
        // Mission 131 (R1): the emergency reserve is (re)taken here (src/dmaregion.rs).
        crate::dmaregion::m131_reserve_tick(heap_current() + crate::dmaregion::RESERVE_ROOM < crate::heap_limit());
        crate::dmaregion::m134_piece_tick(heap_current() + crate::dmaregion::RESERVE_ROOM < crate::heap_limit()); // Mission 134 (C1)
        crate::m134::log_new_events(&g.name, crate::m137::GAMES.load(Relaxed)); // Mission 134 (D2), attributed (M137)
        let m94_rp = (ruffle_core::shape_cache::M94_REPARSE_US.load(Relaxed).wrapping_sub(m94_rp0.0),
                      ruffle_core::shape_cache::M94_REPARSE_N.load(Relaxed).wrapping_sub(m94_rp0.1));
        let m155_re = (ruffle_core::wiiflash_m155::RENDER_EVENT_US.get().wrapping_sub(m155_re0.0), ruffle_core::wiiflash_m155::RENDER_EVENTS.get().wrapping_sub(m155_re0.1));
        let tm94 = std::time::Instant::now();
        {
            // Mission 107: the reading (mallinfo walks every free heap piece: 4-5 ms with ~21k pieces) every 8 loops
            // near pressure as before, every 32 loops while calm (src/m107.rs; m107-mem-off.txt = M106).
            let (heap_now, refusals_now) = (heap_current(), crate::m94::refusals());
            let avail = if m107_mem.due(heap_now, refusals_now) {
                let tr = std::time::Instant::now();
                m94_check = crate::m94::CHECK_EVERY;
                // Mission 108 (m108-mem-off.txt): the O(1) lower bound when it alone proves calm; mallinfo otherwise
                let mut a2 = [0u32; 1];
                unsafe { wiiflash_host_mem_fast(a2.as_mut_ptr()) };
                let region_free = crate::dmaregion::stats()[3] as usize;
                crate::m94::M116_ROOM.store((a2[0] as usize).saturating_add(region_free), Relaxed); // Mission 116 (G10)
                // Mission 115 (O2.b): the O(1) in-use count adds newlib's free to the lower bound (src/m115.rs)
                let mut tk = [0u32; 4];
                unsafe { wiiflash_host_mem_tracked(tk.as_mut_ptr()) };
                let (av, slow) = crate::m115::reading(crate::m108::MEM.load(Relaxed), crate::m94::budget_avail(), a2[0] as usize, region_free, crate::m115::tracked_free(tk), || {
                    let mut m = [0u32; 5];
                    unsafe { wiiflash_host_mem(m.as_mut_ptr()) };
                    m[2] as usize
                });
                crate::m108::note(slow, tr.elapsed().as_micros().min(u32::MAX as u128) as u32);
                m107_mem.read(av, heap_now, refusals_now, crate::m94::CHECK_EVERY);
                crate::m107::note_read_us(tr.elapsed().as_micros().min(u32::MAX as u128) as u32);
                Some(av)
            } else {
                None
            };
            m94_check = m94_check.saturating_sub(1);
            crate::m94::step::<OgcDevice>(&mut p, &mut m94_pressure, avail);
        }
        // Mission 147 (C2): room for a movie load refused its body block; a controlled load failure is shown
        crate::m147::load_room_step::<OgcDevice>(&mut p);
        if let Some(t) = ruffle_core::loader::wiiflash_m147_load::take_failure() {
            // the movie was told (onLoadError / IOErrorEvent); a game that ignores it would wait forever: say so
            say!("[load] {t}");
            overlay(&mut p, &format!("{t}. Press HOME to open the menu and return to the game list."), REC_RED);
            toast_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(30));
        }
        let m94_us = tm94.elapsed().as_micros() as u32;
        fl_frame=p.current_frame().unwrap_or(0) as u32;
        if let Some(m)=measure.as_mut() { m.note_root_frame(fl_frame); }
        crate::m139::progress::tick(fl_frame); // Mission 139 (G3)
        drop(p);
        // Ruffle's loader futures (loadMovie, Loader, URLLoader, ImportAssets...);
        // they lock the player themselves.
        let tl = std::time::Instant::now();
        { let _s=ruffle_core::wiiflash_profile::scope(ruffle_core::wiiflash_profile::LOADS); built.run_loads(); }
        let frame_us=frame_start.elapsed().as_micros();
        {
            // Mission 99: flight recorder row of this loop (plain stores into the static ring).
            let rf=crate::m94::refusals();
            let fails=wiiflash_gx::backend::m99g::snapshot()[wiiflash_gx::backend::m99g::FAILS];
            let list=wiiflash_gx::m92_phase::US[wiiflash_gx::m92_phase::LIST].load(Relaxed);
            let c=|v:u128|v.min(u32::MAX as u128) as u32;
            crate::flight::RING.push([loop_no,c(frame_us),c(tick),c(present),list.wrapping_sub(fl_prev.list_us),rf.wrapping_sub(fl_prev.refusals),
                fails.wrapping_sub(fl_prev.rb_fails),fl_frame,fl_down,(heap_current()/1024) as u32]);
            fl_prev=crate::flight::Prev {refusals:rf,rb_fails:fails,list_us:list};
        }
        if let Some(m)=measure.as_mut() {
            m.add_segments([m94_pre_us, tl.elapsed().as_micros() as u32, m94_us, m94_rp.0, m94_rp.1, poll_us as u32, m95_events_us, 0, 0, m95_lock_us, m155_re.0, m155_re.1]);
        }
        // Mission 113: replay mark on screen (every 30 updates while no recording/measurement/toast owns the overlay),
        // the automatic Measure Gameplay at measure_at, and a toast when the recording has ended.
        if let Some(r)=m113_replay.as_mut() {
            let busy=rec.is_some()||measure.is_some()||toast_until.is_some();
            if r.measure_at.is_some_and(|n|r.done>=n) && !r.finished && rec.is_none() && measure.is_none() {
                r.measure_at=None;
                measure=Some(crate::measure::Measure::new());
                measure_for_rec=false;
                rec_status=None;
                let mut p=player.lock().unwrap();
                overlay(&mut p,&format!("REPLAY - Measuring 10 s from update {}",r.done),MEASURE_GREEN);toast_until=None;
            } else if r.finished && !m113_end_shown {
                m113_end_shown=true;
                let mut p=player.lock().unwrap();
                overlay(&mut p,&format!("REPLAY ended after {} updates - live",r.done),M113_BLUE);
                if !busy {toast_until=Some(std::time::Instant::now()+std::time::Duration::from_secs(6));}
            } else if !r.finished && !busy && r.done%30==1 {
                let mut p=player.lock().unwrap();
                overlay(&mut p,&format!("REPLAY {} {}/{}",r.file,r.done,r.total),M113_BLUE);
            }
        }
        // Mission 76: busy time of a loop that ran a Flash frame (input + tick + render + loads, without refresh waits;
        // the rule-2 sleep happened before frame_start).
        if m76_ran_frame { m76_window.push(frame_us.saturating_sub(pt[1] as u128).min(u32::MAX as u128) as u32); }
        if !was_first {
            timing.frame_us += frame_us; timing.frame_worst=timing.frame_worst.max(frame_us);
            timing.loads_us += tl.elapsed().as_micros();
        }
        let mut recording_ended=false;
        if let Some(r)=rec.as_mut() {
            if r.is_running() {
                use ruffle_core::wiiflash_profile as cpu;
                rec_loop.loop_us=frame_us as u32;
                rec_loop.heap=heap_current();
                rec_loop.audio_fill=audio::RING.fill();
                let snapshot_start=std::time::Instant::now();
                let snapshot=cpu::snapshot(false);
                let snapshot_ns=snapshot_start.elapsed().as_nanos() as u64;
                let finished=r.record(std::time::Instant::now(),&rec_loop,&snapshot);
                r.add_sample_cost(snapshot_ns);
                if finished {
                    let mut p=player.lock().unwrap();
                    let mut end=recorder::probe::<OgcDevice>(&mut p);
                    wii_probe(&mut end);
                    r.set_end_state(end);
                    r.calibrate_scope_cost();
                    if prof_running {prof_stats=Some(crate::wprof::stop());prof_running=false;}
                    cpu::enable(CPU_ON.load(Relaxed));
                    if matches!(bridge_config,bridge::Config::Disabled) {overlay(&mut p,"Saving report...",REC_GREEN);} else {overlay(&mut p,"",REC_GREEN);}
                    recording_ended=true;
                }
            } else if r.is_done() {
                // One frame showing "Saving report..." has been presented.
                let result=save_recording(r);
                // Mission 104: the profile, once, after the report (never per frame).
                let prof_note=save_profile(r,&result,prof_stats.take());
                let session_text=(!matches!(bridge_config,bridge::Config::Disabled)).then(||finish_session("recording",&label,&bridge_config,Some(&*r),true));
                rec=None;
                let (text,color,secs)=match result {
                    // Mission 67R: with the bridge off, say so and why (standard report only, nothing is sent).
                    Ok(name)=>{let t=session_text.unwrap_or_else(||format!("Saved: {name}. {}",bridge_off_note()))+&prof_note;rec_status=Some(t.clone());(t,REC_GREEN,6)},
                    Err(e)=>{rec_status=Some(format!("Report not saved: {e}"));(format!("NOT SAVED: {e}"),REC_RED,8)},
                };
                let mut p=player.lock().unwrap();
                overlay(&mut p,&text,color);
                toast_until=Some(std::time::Instant::now()+std::time::Duration::from_secs(secs));
                // The write is not game time, and diagnostics windows restart after it.
                last=std::time::Instant::now();
                next_draw=last;
                timing=Timing::new();
            }
        }
        if recording_ended {timing=Timing::new();}
        // Mission 28: this loop's frame has just been presented. The first one after the menu has no menu or message in it.
        // The menu draws into the same buffers, so only a frame presented since it closed counts. Bounded: after 3 s the session says none was collected.
        let frame_ready=frame_wanted && !first && graphics_info().frames_presented!=frame_base;
        if frame_wanted && !first && !frame_ready {frame_wait+=1;}
        if frame_ready || (frame_wanted && frame_wait>=180) {
            frame_wanted=false;
            let text=finish_session("frame",&label,&bridge_config,None,frame_ready);
            let mut p=player.lock().unwrap();
            overlay(&mut p,&text,REC_GREEN);
            rec_status=Some(text);
            toast_until=Some(std::time::Instant::now()+std::time::Duration::from_secs(5));
            last=std::time::Instant::now();
            next_draw=last;
            timing=Timing::new();
        }
        // Reads one word per loop. Text changes only when a transfer moves, and never during a recording.
        let bridge_now=BRIDGE_STATE.load(Relaxed);
        if bridge_now!=shown_bridge && !rec.as_ref().is_some_and(|r|r.is_running()) {
            shown_bridge=bridge_now;
            let text=bridge::status_text(bridge_now);
            let reason=if bridge_now>=bridge::ST_FAILED {BRIDGE_REASON.lock().map(|r|r.clone()).unwrap_or_default()} else {String::new()};
            rec_status=Some(if reason.is_empty() {text.to_string()} else {format!("{text}. {reason}")});
            let mut p=player.lock().unwrap();
            if reason.is_empty() {overlay(&mut p,text,if bridge_now>=bridge::ST_FAILED {REC_RED} else {REC_GREEN});}
            else {overlay(&mut p,&format!("{}: {reason}",if bridge_now==bridge::ST_FAILED {"Failed, on SD"} else {"Failed, not on SD"}),REC_RED);}
            toast_until=Some(std::time::Instant::now()+std::time::Duration::from_secs(if bridge_now>=bridge::ST_COMPLETE {8} else {60}));
        }
        if timing.since.elapsed().as_secs() >= 5 {
            timing = Timing::new();
            let _ = ruffle_core::wiiflash_profile::snapshot(true);
            if let Some(r)=rec.as_mut().filter(|r|r.is_running()) {r.profile_window_reset(ruffle_core::wiiflash_profile::snapshot(false));}
        }
    };
    phase(0); // watchdog disarmed outside the play loop
    // Mission 137 (F): durable exit trail (src/m137.rs exit), one per game end
    let m137_swf = g.name.as_str();
    crate::m137::exit::step(1, false, m137_swf);
    crate::m137::exit::step(2, true, m137_swf);
    // Mission 116.2 (S2): back to the game list through a clean restart: the TV stays black from here (the unload's
    // log lines and the restart go to the console unseen) until the new process presents its first game-list frame.
    if matches!(outcome, Outcome::Selector(_)) && crate::m116::RELAUNCH_ON.load(Relaxed) {
        crate::m1162::hold();
    }

    // ---- unload
    game_blocks.end(); // Mission 155.1 (B2): what is written from here on outlives the game
    stage(8);
    m124_rec(crate::m124::pt::UNLOAD); // Mission 124 (C2)
    let mut save_note = String::new();
    {
        let mut p = player.lock().unwrap();
        mapper.release(|e|mux.event(0,e,|e|{p.handle_event(e);}));
        usb_keyboard.release_all(|e|mux.event(1,e,|e|{p.handle_event(e);}));
        if let Some(i)=p2in.as_mut() {i.release(&mut mux,|e|{p.handle_event(e);});}
        unsafe {wiiflash_host_set_menu_exclude(0)}; // Mission 89: Player 2 ends with the game
        crate::m137::exit::step(3, false, m137_swf);
        p.flush_shared_objects();
        crate::m137::exit::step(4, false, m137_swf);
        if let Some(s) = (p.storage() as &dyn Any).downcast_ref::<storage::SdStorage>() {
            if s.writes_ok + s.writes_failed > 0 {
                save_note = format!(" | saves: {} written, {} failed", s.writes_ok, s.writes_failed);
            }
            if let Some(e) = &s.last_error {
                save_note += &format!(" ({e})");
            }
        }
        if let Some(b) = backend::<OgcDevice>(&mut p) {
            b.device_mut().show_console(true);
        }
    }
    // Mission 110: no frame may be in flight while the player is destroyed (its GC arena, which owns library and
    // bitmap textures the last frame may read, is dropped before the renderer).
    crate::m137::exit::step(7, true, m137_swf);
    let m137_rec0 = crate::m1161::stats()[2];
    if let Ok(mut p) = player.lock() {
        if let Some(b) = backend::<OgcDevice>(&mut p) { b.m110_sync(); }
    }
    crate::m137::exit::step(8, false, m137_swf);
    if crate::m1161::stats()[2] != m137_rec0 { crate::m137::exit::step(9, false, m137_swf); }
    // Stop this game's sound before its player (and mixer) is destroyed.
    crate::m137::exit::step(5, false, m137_swf);
    audio::end_session();
    crate::m137::exit::step(6, false, m137_swf);
    crate::m137::exit::step(10, true, m137_swf);
    wiiflash_gx::m143tex::keyed_begin_end(); // Mission 146 (Q2): the game's bitmaps hand off no texture codes
    drop(player);
    drop(built);
    wiiflash_gx::m143tex::keyed_end_session(); // Mission 146 (Q2): no kept code outlives its game
    crate::m137::exit::step(11, false, m137_swf);
    ruffle_core::shape_cache::clear(); // parsed shapes of the unloaded game
    ruffle_core::wiiflash_m155::end_session(); // Mission 155.1 (B2): vertex upload list, spectrum transform
    ruffle_core::wiiflash_m128_jit::end_session(); // Mission 155 (E2): compiled loops of the unloaded game
    ruffle_render::commands::wiiflash_m138_release_commands(); // Mission 138: the kept frame command vector
    if crate::m124::on(crate::m124::SESSION) {
        // Mission 124 (C4): Stage3D report strings made during play (they split the freed MEM2 heap after Run 3)
        crate::m124::S3D_RELEASED.store(wiiflash_gx::s3d::end_session() as u32, Relaxed);
        crate::dmaregion::pool_release_spare(); // Mission 124 (D): kept empty pool pages back to newlib
    }
    m124_rec(crate::m124::pt::PLAYER_GONE); // Mission 124 (C2)
    crate::m137::exit::step(12, false, m137_swf);
    diag::release(); // Mission 31: this game's log lines would otherwise stay scattered through the freed heap
    reap_bridge_thread(); // Mission 31: frees a finished bridge worker's stack (libogc frees it only on join)
    crate::m96::session_end(); // Mission 96: per-session buffers kept by libraries (see src/m96.rs)
    crate::m119::end_session(); // Mission 119: streaming totals into the load log
    crate::spill::end_session(); // Mission 118 (R4): the game's media file is closed (the cache file stays)
    PLAY_UNLOADED.store(true, Relaxed); // Mission 155.1 (B2): the last memory steps are in `play`, after this function's own strings
    match outcome {
        Outcome::Selector(m) => Outcome::Selector(format!(
            "{m}. Rust heap after unload: {} KiB (before load {} KiB){save_note}",
            kib(heap_current()),
            kib(heap_before)
        )),
        Outcome::Restart(m) => Outcome::Restart(format!(
            "{m}. Rust heap after unload: {} KiB (before load {} KiB){save_note}",
            kib(heap_current()),
            kib(heap_before)
        )),
        o => o,
    }
}

/// Mission 98: after an unload. One heap walk (no allocation) after the trim records the in-use chunks that still
/// split free memory of >= 1 MiB.
fn m98_session_end() {
    crate::m98::IN_SESSION.store(false, Relaxed);
    crate::m98::SESSIONS.fetch_add(1, Relaxed);
    if !M98_ON.load(Relaxed) {
        return;
    }
    crate::m98::trim(1);
    m124_rec(crate::m124::pt::TRIMMED); // Mission 124 (C2)
    let mut w=crate::heapwalk::WfWalk::ZERO;
    wiiflash_heap_walk(&mut w,std::ptr::null_mut());
    if w.ok==1 {
        let pins:[(u32,u32);4]=std::array::from_fn(|i|(w.pins[i],w.pin_sz[i]));
        crate::m98::record_left(&pins[..(w.pin_n as usize).min(4)],w.pin_n);
        crate::m141::census::record(crate::dmaregion::m141_census(),&pins[..(w.pin_n as usize).min(4)]); // Mission 141 (A2)
        crate::m141::diag::session_line(&format!("unloaded | {} | {} | {}", crate::m124::session_lines().last().cloned().unwrap_or_default(),
            crate::m141::census::line(), crate::m98::line())); // Mission 141 (I)
    }
}

/// Mission 144 (A4): the settled session end. Dolphin w4 (FPA2 -> SM63): at m98_session_end two 16 KiB pool pages
/// (0x9121cdb8, 0x91346338) still held blocks that play() frees only when it returns (its own session-born locals and
/// what they own), so that trim gave back 13,116 KiB and the reading said 33,255 KiB obtainable (63 % of fresh); a heap
/// walk a few hundred frames later found the whole MEM2 span free (20,226 KiB top + 32,003 KiB arena room) but nobody
/// trimmed again, and newlib cannot serve one request from top + room (M52/M98). Here, after play() has returned and
/// every session object is gone: the empty spare pool pages back, a second trim, and a "settled" record (exports and
/// session line). The pre-launch trim (M141 A4) stays. Switch m144-settle-off.txt.
fn m144_settle() {
    if !crate::m144::SETTLE.load(Relaxed) {
        return;
    }
    crate::dmaregion::pool_release_spare();
    let r = crate::m98::trim(3);
    crate::m144::SETTLE_STATS[0].fetch_add(1, Relaxed);
    crate::m144::SETTLE_STATS[1].store(r / 1024, Relaxed);
    m124_rec(crate::m124::pt::SETTLED);
    let obtainable = (unsafe { wiiflash_host_largest_block() } / 1024) as u32;
    crate::m144::SETTLE_STATS[2].store(obtainable, Relaxed);
    let mut w = crate::heapwalk::WfWalk::ZERO;
    wiiflash_heap_walk(&mut w, std::ptr::null_mut());
    crate::m141::diag::session_line(&format!("settled | trim {} KiB back to MEM2 | largest obtainable {obtainable} KiB (fresh {} KiB) | split points {}",
        r / 1024, crate::m141::ret::FRESH_KIB.load(Relaxed), if w.ok == 1 { w.pin_n } else { u32::MAX }));
    // Mission 144 (A5): Dolphin w10 four sessions: after JFC a 16 KiB block (0x91715e38) was still live at this point and
    // was freed a little later by the game list (the walk 550 frames on found the whole MEM2 span free), but nothing
    // trimmed again: settled 29,355 KiB (55 %) although the pre-launch trim later found 52,999. When the walk still
    // reports split points, trim again on the game list after ~2 s and ~10 s (two heap walks; game list only).
    let fresh = crate::m141::ret::FRESH_KIB.load(Relaxed);
    let short = fresh > 0 && (obtainable as u64) * 100 < (fresh as u64) * 90;
    M144_LATE.store(if short || (w.ok == 1 && w.pin_n > 1) { 1 } else { 0 }, Relaxed);
    M144_LATE_FRAMES.store(0, Relaxed);
}

/// Mission 144 (A5): late settle state: 0 = none, 1 = waiting for the ~2 s reading, 2 = waiting for the ~10 s reading.
static M144_LATE: AtomicU32 = AtomicU32::new(0);
static M144_LATE_FRAMES: AtomicU32 = AtomicU32::new(0);

/// Mission 144 (A5): one game-list frame (both list kinds call it; no allocation besides the session line).
fn m144_late_settle_tick() {
    let st = M144_LATE.load(Relaxed);
    if st == 0 {
        return;
    }
    let f = M144_LATE_FRAMES.fetch_add(1, Relaxed) + 1;
    if f < if st == 1 { 120 } else { 600 } {
        return;
    }
    let r = crate::m98::trim(3);
    let obtainable = (unsafe { wiiflash_host_largest_block() } / 1024) as u32;
    let mut w = crate::heapwalk::WfWalk::ZERO;
    wiiflash_heap_walk(&mut w, std::ptr::null_mut());
    crate::m144::LATE_STATS[0].fetch_add(1, Relaxed);
    crate::m144::LATE_STATS[1].fetch_add((r / 1024) as u32, Relaxed);
    crate::m144::LATE_STATS[2].store(obtainable, Relaxed);
    m124_rec(crate::m124::pt::SETTLED_LATE); // Mission 155 (I1): the exports showed only the first, too early reading
    crate::m141::diag::session_line(&format!("settled late ({f} list frames) | trim {} KiB back to MEM2 | largest obtainable {obtainable} KiB (fresh {} KiB) | split points {}",
        r / 1024, crate::m141::ret::FRESH_KIB.load(Relaxed), if w.ok == 1 { w.pin_n } else { u32::MAX }));
    M144_LATE.store(if st == 1 { 2 } else { 0 }, Relaxed);
    M144_LATE_FRAMES.store(0, Relaxed);
}

/// Mission 124 (C2): records the memory at a session point (src/m124.rs `pt`). One heap walk (no allocation by the walk)
/// plus the M46 largest-block reading (a second walk): only at transitions, never per frame.
fn m124_rec(point: u8) {
    let mut w=crate::heapwalk::WfWalk::ZERO;
    wiiflash_heap_walk(&mut w,std::ptr::null_mut());
    let m=mem();
    let ok=w.ok==1;
    let obtainable=unsafe { wiiflash_host_largest_block() };
    crate::m124::push(crate::m124::Rec { point, restart: crate::m116::COUNT.load(Relaxed).min(65535) as u16, session: crate::m124::session(),
        heap: m[0]/1024, used: m[1]/1024, big_free: if ok {w.big_free/1024} else {0}, top: if ok {w.top/1024} else {0}, mem1: m[3]/1024,
        mem2: m[4]/1024, obtainable: obtainable/1024, rust: (heap_current()/1024) as u32, pins: if ok {w.pin_n} else {0} });
}

/// Minimum engine memory besides the SWF itself (see the pre-load check).
const MIN_ENGINE_BYTES: usize = 10 << 20;

// ------------------------------------------------------------------ entry
fn oom_hook(l: Layout) {
    if IN_OOM.swap(true, Relaxed) {
        // Mission 156 (L): another thread's (the report writer's) refusal must not take over the screen of the first one
        if unsafe { wiiflash_m156_thread() } == CRASH_WRITER.load(Relaxed) {
            CRASH_REFUSED.store(l.size() as u32, Relaxed);
            unsafe { wiiflash_m156_park() }
        }
        unsafe { wiiflash_host_fatal() } // Mission 141 (I): a refusal inside the hook (crash report) ends here
    }
    CRASH_CAPTURE.store(crate::m141::diag::CRASH_ON.load(Relaxed), Relaxed);
    // Mission 45: disarm the watchdog first. This thread now waits for HOME forever, and before M45 the watchdog
    // cleared this screen after 6 s and showed its own "NO PROGRESS" report in its place.
    let (ph, loops) = (HB_PHASE.load(Relaxed), HB_LOOPS.load(Relaxed));
    phase(0);
    use crate::m45;
    let f: [usize; 7] = std::array::from_fn(|i| m45::FAIL[i].load(Relaxed));
    let cat = |c: usize| ruffle_core::wiiflash_profile::NAMES.get(c).copied().unwrap_or("none");
    let fo: [usize; 3] = std::array::from_fn(|i| m45::FAIL_OLD[i].load(Relaxed));
    // About 27 console rows in total (the screen holds about 28): every line stays under 80 characters.
    say!("\x1b[2J\x1b[1;1H");
    if f[2] == 3 {
        say!("FATAL {}{} realloc {}->{} B align {}, thread {}, stage {}", crate::recorder::BUILD_TAG, crate::recorder::VARIANT, fo[0], l.size(), l.align(),
             thread_name(fo[2]), last_stage());
    } else {
        say!("FATAL {}{} {} of {} B align {}, thread {}, stage {}", crate::recorder::BUILD_TAG, crate::recorder::VARIANT, m45::KINDS.get(f[2]).copied().unwrap_or("?"),
             l.size(), l.align(), thread_name(fo[2]), last_stage());
    }
    say!(" refused by {}: Rust {} budget {} peak {} KiB", m45::REASONS.get(f[3]).copied().unwrap_or("?"),
         kib(f[4]), kib(heap_limit()), kib(heap_peak()));
    // Mission 94: the heap walk and the largest free block now (the failing thread came straight here from the refusal).
    if M94_LAZY_WALK.load(Relaxed) {
        fail_walk();
        FAIL_MEM[5].store(unsafe { wiiflash_host_largest_block() }, Relaxed);
    }
    // Measured by the allocator at the moment of failure (fail_probe), before this screen started.
    let fm: [u32; 7] = std::array::from_fn(|i| FAIL_MEM[i].load(Relaxed));
    // Mission 90: EXH = exhausted (less free memory than asked for), FULL = >= 97% in use, FRAG = fragmented.
    let verdict = crate::oom_verdict(l.size(), fm[0] as usize, fm[1] as usize, fm[2] as usize, fm[5] as usize, fm[3] as usize + fm[4] as usize);
    say!(" fail KiB {}: heap {} use {} free {} largest {} MEM1 {} MEM2 {}", verdict,
         fm[0] / 1024, fm[1] / 1024, fm[2] / 1024, fm[5] / 1024, fm[3] / 1024, fm[4] / 1024);
    // SAFETY: written by fail_probe on the failing thread before this hook runs; only read here.
    let w = unsafe { &*FAIL_WALK.0.get() };
    say!(" walk {}: {}+{} KiB, use {}/{}, free {}/{}, top {} big {}", w.status(), w.r1 / 1024, w.r2 / 1024,
         w.used / 1024, w.used_n, w.free_b / 1024, w.free_n, w.top / 1024, w.big_free / 1024);
    // Mission 56: free chunks by size, count/KiB (the walk's histogram).
    say!(" free n/K <256 {}/{} <4K {}/{} <64K {}/{} <1M {}/{} 1M+ {}/{}", w.free_hn[0], w.free_hb[0] / 1024, w.free_hn[1],
         w.free_hb[1] / 1024, w.free_hn[2], w.free_hb[2] / 1024, w.free_hn[3], w.free_hb[3] / 1024, w.free_hn[4], w.free_hb[4] / 1024);
    if f[2] == 3 {
        const NEXT: [&str; 4] = ["?", "top", "free", "in use"];
        say!(" old block: chunk {} B, next {} {} B, prev free {} B", w.p_size, NEXT[w.p_next as usize % 4], w.p_next_size,
             w.p_prev_free);
    }
    // Mission 90: boot = Rust heap when the player build began (SWF loaded) + what the build added (AVM2 globals etc.).
    // Mission 91: aL<n> = AVM2 built-ins lazy (n = loaded later, 0 = never), aE = loaded at startup (m91-off.txt).
    say!(" loop {} ph {} fr {} {} GXframe {} fails {} M1c {}K boot {}+{}K a{}{}", loops, ph, HB_FRAME.load(Relaxed),
         cat(f[6]), unsafe { wgx_debug_frames() }, m45::FAILS.load(Relaxed), unsafe { wiiflash_host_mem1_claimed() } / 1024,
         crate::BOOT_HEAP_AT_BUILD.load(Relaxed) / 1024, crate::BOOT_BUILD_BYTES.load(Relaxed) / 1024,
         if ruffle_core::wiiflash_profile::m91_lazy_avm2() { "L" } else { "E" },
         ruffle_core::wiiflash_profile::M91_LATE_LOADS.load(Relaxed));
    // Explicit counters only (atomics / thread-local cells): no allocation here.
    let d = wiiflash_gx::device_stats();
    let (sb, sn, ..) = ruffle_core::shape_cache::stats();
    {
        use ruffle_core::memtag::counters as c;
        say!(" GX tex {} KiB ({}), vbuf {} KiB, sounds {} KiB, shapes {} KiB ({})",
             kib(d[0]), d[2], kib(d[3]), kib(c::get(&c::SOUND_BYTES)), kib(sb), sn);
        // Mission 92 (one row): GX textures by kind, KiB/count: b bitmaps, c cacheAsBitmap/filter caches, g gradients,
        // o other; fs = glow/shadow filters left out because their memory was refused; ov = large blocks newlib refused
        // that the M57 region held (n/KiB, region refused too); ll = lossless decodes in one buffer / via M91 code.
        let t = wiiflash_gx::texture_categories();
        let o = crate::dmaregion::overflow_stats();
        use ruffle_render::utils::m92_lossless_stats as ls;
        say!(" tx b{}/{} c{}/{} g{}/{} o{}/{} fs{} ov{}/{}K/{} ll{}/{}",
             kib(t[0].0), t[0].1, kib(t[1].0), t[1].1, kib(t[2].0), t[2].1, kib(t[3].0), t[3].1,
             wiiflash_gx::filters::M92_FILTER_MEM_SKIPS.load(Relaxed), o.0, o.1 / 1024, o.3,
             ls::IN_PLACE.load(Relaxed), ls::FALLBACK.load(Relaxed));
        // Mission 94 (one row): sm = small overflow tier held n/KiB live (refused: no gap/table/last large gap/cap);
        // ev = textures evicted gradients/bitmaps, rb = rebuilt gradients/bitmaps (failed); pr = pressure hard/soft.
        let (smn, _, sml, _, smr) = crate::dmaregion::small_stats();
        let r = wiiflash_gx::backend::m94r::snapshot();
        use wiiflash_gx::backend::m94r as q;
        // Mission 96: t = of the small-tier blocks, those below 16 KiB (M96 tiny tier) / refused below its minimum.
        say!(" M94 sm{}/{}K t{}/{} r{}/{}/{}/{} ev{}/{} rb{}/{}({}) pr{}/{}",
             smn, sml / 1024, crate::dmaregion::tiny_stats().0, smr[0], smr[3], smr[4], smr[5], smr[2], r[q::EVICT_GRAD], r[q::EVICT_BMP], r[q::REBUILD_GRAD], r[q::REBUILD_BMP],
             r[q::REBUILD_FAIL], crate::m94::HARD.load(Relaxed), crate::m94::SOFT.load(Relaxed));
        // Mission 116 (G10): pressure GC cycles / KiB the heap shrank by.
        say!(" gc{}/{}K", crate::m94::M116_GC_COUNT.load(Relaxed), crate::m94::M116_GC_FREED_KIB.load(Relaxed));
        // Mission 116 (G10): slab tier: blocks served / slabs live now / peak / refusals.
        let sl = crate::dmaregion::slab_stats();
        say!(" sl{}/{}/{}/{}", sl.0, sl.4, sl.5, sl.3);
        // Mission 103 (one row): v = bitmap texture KiB the last frame drew; c = culled shapes n/KiB in it; a = rebuild
        // attempts/failed; g = rebuilds gated retry/obtainable; w = wide critical floor released n/KiB; cr = crop textures
        // built/KiB saved/big; s = crop scratch KiB now/max.
        let m = wiiflash_gx::backend::m103s::snapshot();
        use wiiflash_gx::backend::m103s as z;
        say!(" M103{} v{}K c{}/{}K a{}/{} g{}/{} w{}/{}K cr{}/{}K/{} s{}/{}K", if z::on() { "" } else { " OFF" },
             m[z::VIS_KIB], m[z::CULL_N], m[z::CULL_KIB], m[z::ATTEMPTS], m[z::ATTEMPT_FAILS], m[z::GATE_RETRY], m[z::GATE_AVAIL],
             m[z::WIDE_EVICT], m[z::WIDE_EVICT_KIB], m[z::CROP_BUILDS], m[z::CROP_SAVED_KIB], m[z::CROP_BIG], m[z::SCRATCH_KIB], m[z::SCRATCH_MAX_KIB]);
    }
    // Mission 46: where malloc's in-use memory exceeds Rust's live bytes, by size class (KiB malloc/Rust), the eight
    // classes with the largest excess. Chunk sizes include newlib's 4-8 byte header and rounding.
    let mut top6 = [(i64::MIN, 0usize); 6];
    for c in 0..24 {
        let ex = (w.cls_b[c] / 1024) as i64 - FAIL_CLS[c].load(Relaxed) as i64;
        if let Some(i) = top6.iter().position(|&(e, _)| ex > e) {
            top6.copy_within(i..5, i + 1);
            top6[i] = (ex, c);
        }
    }
    // Mission 100: one row (was three): the three largest excesses, <2^n B malloc/Rust KiB.
    {
        let a: [(usize, u32, u32); 3] = std::array::from_fn(|k| {
            let c = top6[k].1;
            (c, w.cls_b[c] / 1024, FAIL_CLS[c].load(Relaxed))
        });
        say!(" excess malloc/Rust K: <2^{} {}/{} | <2^{} {}/{} | <2^{} {}/{}", a[0].0, a[0].1, a[0].2, a[1].0, a[1].1,
             a[1].2, a[2].0, a[2].1, a[2].2);
    }
    say!(" largest in-use blocks KiB: {} {} {} {} {} {}", w.largest[0] / 1024, w.largest[1] / 1024, w.largest[2] / 1024,
         w.largest[3] / 1024, w.largest[4] / 1024, w.largest[5] / 1024);
    // Mission 47: the failing allocation's callers, threads created (libogc malloc'd stacks) and heap growth (sbrk).
    let ra: [u32; 24] = std::array::from_fn(|i| FAIL_RA[i].load(Relaxed));
    say!(" ra: {:08x} {:08x} {:08x} {:08x} {:08x} {:08x} {:08x} {:08x}", ra[0], ra[1], ra[2], ra[3], ra[4], ra[5],
         ra[6], ra[7]);
    if ra[8] != 0 {
        // Mission 150 (D1): the deeper callers (symbolize with the matching ELF)
        say!(" ra+: {:08x} {:08x} {:08x} {:08x} {:08x} {:08x} {:08x} {:08x}", ra[8], ra[9], ra[10], ra[11], ra[12], ra[13],
             ra[14], ra[15]);
        say!(" ra++: {:08x} {:08x} {:08x} {:08x} {:08x} {:08x} {:08x} {:08x}", ra[16], ra[17], ra[18], ra[19], ra[20],
             ra[21], ra[22], ra[23]);
    }
    let t = trace_totals();
    let mut te = [0u32; THR_W];
    let tn = unsafe { wiiflash_trace_threads(te.as_mut_ptr(), 1) };
    say!(" threads {} ({} KiB stacks), last {} KiB loop {} by {:08x} {:08x}", t[2], t[3] / 1024,
         if tn == 1 { te[1] / 1024 } else { 0 }, te[4], te[6], te[7]);
    // Mission 99: the last loops from the flight recorder (fixed buffer, no allocation).
    say!("{}", crate::flight::fatal_row().as_str());
    let stk = m98_stack_line(); // Mission 98 (empty when off)
    if !stk.is_empty() {
        say!(" {}", stk);
    }
    let mut se = [0u32; SBRK_W * 2];
    let sn = unsafe { wiiflash_trace_sbrk(se.as_mut_ptr(), 2) } as usize;
    let sb = |k: usize| -> (i32, u32, u32) { if k < sn { (se[k * SBRK_W + 1] as i32 / 1024, se[k * SBRK_W + 6], se[k * SBRK_W + 9]) } else { (0, 0, 0) } };
    let (a, b) = (sb(0), sb(1));
    say!(" sbrk {} fail {} | K/loop/by {} {} {:08x} | {} {} {:08x}", t[0], t[1], a.0, a.1, a.2, b.0, b.1, b.2);
    // Mission 100: 2 rows (was a header + 4): what loop frame | Rust | heap use free | MEM1 MEM2 | use-Rust (KiB)
    let last = MEMHIST_SEQ.load(Relaxed);
    for s in last.saturating_sub(1)..=last {
        if s == 0 {
            continue;
        }
        let r: [u32; 9] = std::array::from_fn(|i| MEMHIST[s as usize % MEMHIST_N][i].load(Relaxed));
        say!(" hist {} {} {} | {} | {} {} {} | {} {} | {}", MILESTONES.get(r[0] as usize).copied().unwrap_or("?"), r[1], r[2],
             r[3], r[4], r[5], r[6], r[7], r[8], r[5] as i64 - r[3] as i64);
    }
    // Mission 57: GX DMA region (not part of newlib's heap above; its span is taken from MEM2's headroom)
    let g = crate::dmaregion::stats();
    if crate::dmaregion::installed() {
        // Mission 58: one row (the M57 line wrapped onto a second row on the Wii screen); adopted moves added.
        say!(" rgn K sp/pk/live {}/{}/{} n{} fr {}/{}/{} dcl {}/{}/{}/{} {} ad{}", g[0] / 1024, g[6] / 1024,
             g[1] / 1024, g[2], g[3] / 1024, g[4], g[5] / 1024, g[9], g[10], g[11], g[12], g[15] / 1024, g[17]);
    } else {
        say!(" rgn off");
    }
    // Mission 58: shape-registration buffers (tessellator reuse)
    {
        use ruffle_render::tessellator::m58_stats as t;
        // Mission 100: one row (was two): tessellator reuse + M60 cache / M61 filters / M59 GC pacing (on = +)
        say!(" tess {} grew {} drop {} kept {}/{}K max {}K{} | M60{} M61{} M59{}", t::DRAWS.load(Relaxed),
             t::GREW.load(Relaxed), t::DROPPED.load(Relaxed), t::KEPT_BYTES.load(Relaxed) / 1024,
             t::KEPT_PEAK.load(Relaxed) / 1024, t::MAX_DRAW_BYTES.load(Relaxed) / 1024,
             if ruffle_render::tessellator::WIIFLASH_M58_REUSE.load(Relaxed) { "" } else { " M58off" },
             if wiiflash_gx::backend::M60_GX_CACHE.load(Relaxed) { "+" } else { "-" },
             if wiiflash_gx::filters::M61_FILTERS.load(Relaxed) { "+" } else { "-" },
             if ruffle_core::WIIFLASH_M59_GC_PACING.load(Relaxed) { "+" } else { "-" });
    }
    // Mission 153 (F1): what the region lends below 64 KiB (part of rgn live above, not to be added to it): lent/peak/limit,
    // slabs, pool pages, critical passes, refusals; "gap" = the largest free gap the refused request could not use.
    {
        use crate::dmaregion::{m153_live, m153n as n, M153_N};
        let l = m153_live();
        say!(" lent K {}/{}/{} slab {} page {} crit {} ref {} gap {}K | slots {} ref {}", l[0] / 1024, l[1] / 1024, crate::dmaregion::SHARE_MAX / 1024,
             l[4], l[2], M153_N[n::CRITICAL].load(Relaxed), M153_N[n::REFUSED].load(Relaxed), g[5] / 1024,
             ruffle_render::tessellator::wiiflash_m153_scratch::N[6].load(Relaxed), ruffle_render::tessellator::wiiflash_m153_scratch::N[5].load(Relaxed));
    }
    // Mission 153 (F2): the loading this error interrupts (its summary line can no longer be written)
    if let Some(t) = crate::m152t::interrupted() {
        say!(" LOADING INTERRUPTED after {}.{} s (running loop {}.{} s, {} long loops before it)", t[0] / 1000, t[0] % 1000 / 100, t[1] / 1000, t[1] % 1000 / 100, t[2]);
        let mut row: [(&str, u32); 4] = [("", 0); 4];
        let mut n = 0;
        for i in 0..=crate::m152t::WORK_ITEMS {
            match crate::m152t::interrupted_work(i) {
                Some(w) if w.1 != 0 => { row[n] = w; n += 1; }
                _ => {}
            }
            if n == 4 || (i == crate::m152t::WORK_ITEMS && n > 0) {
                say!("  {} {} | {} {} | {} {} | {} {}", row[0].0, row[0].1, row[1].0, row[1].1, row[2].0, row[2].1, row[3].0, row[3].1);
                row = [("", 0); 4];
                n = 0;
            }
        }
    }
    // Mission 100: the last allocation >= 256 KiB on one row (was a header + 2 rows)
    let big = m45::recent_big().collect::<arrayvec_free::Six>();
    if let Some(b) = big.rows().last() {
        say!(" last >=256K: {} B a{} {} | Rust after {} KiB | loop {} | {}", b[1], b[2],
             m45::KINDS.get(b[3]).copied().unwrap_or("?"), kib(b[4]), b[5], cat(b[6]));
    }
    // Mission 100: the refusal, classified, on the last rows (they cannot scroll off the top of the screen)
    m100_refusal_rows(&f, l.size(), fm[5] as usize);
    // Mission 56: the failed request again on the last line, which cannot scroll off the top of the screen.
    say!(" {} OOM {} B a{} {}, {} | largest {} KiB", crate::recorder::BUILD_TAG, l.size(), l.align(),
         if f[2] == 3 { "realloc" } else { m45::KINDS.get(f[2]).copied().unwrap_or("?") }, cat(f[6]), fm[5] / 1024);
    m141_crash_save(fm[5]); // Mission 141 (I)
    unsafe { wiiflash_host_fatal() }
}

/// Mission 100: two FATAL rows (no allocation): who refused (Rust budget / newlib malloc), the budget arithmetic, and
/// what was tried before the fatal (overflow tiers, sbrk). `f` = m45::FAIL, `largest` = largest free block now.
fn m100_refusal_rows(f: &[usize; 7], size: usize, largest: usize) {
    use crate::m45;
    let m: [usize; 3] = std::array::from_fn(|i| m45::FAIL_M100[i].load(Relaxed));
    let i: [usize; 4] = std::array::from_fn(|k| crate::m100::INFO[k].load(Relaxed));
    let (cur, lim) = (f[4], m[0]);
    let left = lim.saturating_sub(cur);
    if f[3] == 1 {
        say!(" M100 BUDGET refused: Rust {}K + {}K > budget {}K (left {}K)", kib(cur), size.div_ceil(1024), kib(lim), kib(left));
        say!("  malloc NOT tried (largest free {}K), overflow not tried, sbrk fails {}", kib(largest), m[2]);
    } else {
        say!(" M100 MALLOC refused (newlib NULL): Rust {}K of budget {}K (left {}K)", kib(cur), kib(lim), kib(left));
        say!("  overflow: {}, sbrk fails {}, largest free {}K", crate::m100::ovf_text(m[1]), m[2], kib(largest));
    }
    if i[1] != 0 {
        say!("  budget = host {}K + 4096K - stacks {}K - C {}K | refusals b{} m{}", kib(i[0]), kib(i[1]), kib(i[2]),
             m45::FAIL_BY[1].load(Relaxed), m45::FAIL_BY[2].load(Relaxed));
    } else {
        say!("  budget = host {}K (M99 rule, m100-budget-off) | refusals b{} m{}", kib(i[0]),
             m45::FAIL_BY[1].load(Relaxed), m45::FAIL_BY[2].load(Relaxed));
    }
}

/// Mission 45: keeps the last six large-allocation rows on the stack (no heap) for the OOM screen.
mod arrayvec_free {
    pub struct Six {
        rows: [[usize; 7]; 6],
        n: usize,
    }
    impl FromIterator<[usize; 7]> for Six {
        fn from_iter<I: IntoIterator<Item = [usize; 7]>>(it: I) -> Self {
            let mut s = Six { rows: [[0; 7]; 6], n: 0 };
            for r in it {
                if s.n == 6 {
                    s.rows.copy_within(1.., 0);
                    s.n = 5;
                }
                s.rows[s.n] = r;
                s.n += 1;
            }
            s
        }
    }
    impl Six {
        pub fn rows(&self) -> &[[usize; 7]] {
            &self.rows[..self.n]
        }
    }
}

unsafe extern "C" { fn wiiflash_m105_timebase() -> u64; }

/// Mission 116: builds the clean-restart plan (src/m116.rs) from this session's menu state and settings. The DOL is
/// argv[0] when it names a .dol, else the first app folder holding a boot.dol.
fn m116_prepare(games: &[Game], sel: usize, message: &Option<String>) -> Result<String, String> {
    m116_prepare_sel(games.get(sel).map(|g| g.name.clone()), message)
}

/// Mission 141 (A4): the return mode from Developer Settings / legacy files (start-up and after Developer Settings
/// are saved).
fn m141_return_mode() {
    let on = crate::m116::ON.load(Relaxed);
    let direct = crate::devcfg::marker("m116-relaunch-off.txt");
    let m141 = !crate::devcfg::marker("m141-off.txt");
    let restart = crate::devcfg::marker("m141-return-restart.txt") || !m141; // m141-off.txt = the M140 behaviour
    crate::m116::RELAUNCH_ON.store(on && restart && !direct, Relaxed);
    crate::m141::ret::AUTO.store(on && !restart && !direct, Relaxed);
}

/// Mission 141 (H): Developer Settings saved in the game list: what applies at once / at the next game is read again
/// (no game is running). Settings marked "after restarting SWFii" are only read at start-up.
fn m141_reapply() {
    m141_return_mode();
    crate::m138::read_switches(); // restart trace
    crate::m141::diag::read_switches(); // session log / crash reports
    crate::m140::read_switches(); // oversized bitmaps / tile size (next game)
    crate::m141::read_tiles_auto();
}

/// Mission 121 (B1): m116_prepare with the selected game given by name (the escape has no game list at hand).
fn m116_prepare_sel(sel: Option<String>, message: &Option<String>) -> Result<String, String> {
    use wiiflash_gx::backend as gb;
    let f = audio::RING.flags();
    let h = crate::m116::Handoff {
        n: crate::m116::COUNT.load(Relaxed) + 1,
        t0: unsafe { wiiflash_m105_timebase() },
        sel,
        classic: CLASSIC_LIST.load(Relaxed),
        glyph_aa: gb::GLYPH_AA.load(Relaxed) as u32,
        edge_aa: gb::EDGE_AA.load(Relaxed) as u32,
        adaptive: gb::ADAPTIVE.load(Relaxed),
        hw_aa: gb::HARDWARE_AA.load(Relaxed),
        aa_preset: gb::AA_PRESET.load(Relaxed),
        mute: f & audio::FLAG_MUTE != 0,
        right_first: f & audio::FLAG_RIGHT_FIRST != 0,
        auto_osk: AUTO_OSK.load(Relaxed),
        cpu: CPU_ON.load(Relaxed),
        msg: message.clone(),
        // Mission 116.1: a normal return to the game list starts a new recovery chain; the switches travel along
        rc: 0,
        gxr_off: !crate::m1161::GXRESET.load(Relaxed),
        gxw_off: !crate::m1161::GXWAIT.load(Relaxed),
        txt: crate::m1162::show_text(), // Mission 116.2 (S3)
        pm: crate::m124::on(crate::m124::SESSION).then(crate::m124::handoff_field), // Mission 124 (C2)
        go: crate::m141::ret::GO.swap(false, Relaxed), // Mission 141 (A4)
        ho: None, // Mission 152 (C2): host.c fills the reserved digits
        rg: crate::m155::RESUME.swap(false, Relaxed), // Mission 155 (I1)
    };
    m116_prepare_handoff(&h)
}

unsafe extern "C" {
    fn wiiflash_m121_escape_go() -> i32;
    fn wiiflash_m1161_home_pressed() -> i32;
    fn wiiflash_m1161_exit_hbc();
    fn wgx_m1161_force_console();
}

/// Mission 121 (B1): the HOME escape, on the PLAYER thread at a safe point (core wiiflash_m121.rs; never returns).
/// Order: the watchdog stops drawing; the TV goes black (silent restart); a line in SD:/wiiflash/restart-log.txt; the
/// game's audio session ends and the mixer thread stops (it reads the SD card: M119 streaming, media cache); then the
/// normal clean restart to the game list, with this game selected and a note. Saves on the card are not touched.
/// If no restart plan can be made, a text screen says so and HOME exits to the Homebrew Channel.
fn m121_escape() -> ! {
    use std::time::{Duration, Instant};
    crate::m121::diag(|| format!("HOME escape: leaving the game (loop {}, SWF frame {}, Rust heap {} KiB)", HB_LOOPS.load(Relaxed),
        HB_FRAME.load(Relaxed), heap_current() >> 10)); // Mission 121 (I1, opt-in)
    crate::m121::ESCAPING.store(true, Relaxed);
    let t = Instant::now();
    while !crate::m121::WD_PARKED.load(Relaxed) && t.elapsed() < Duration::from_millis(1000) {
        std::thread::sleep(Duration::from_millis(5));
    }
    // as the normal return (Mission 116 G5): a diagnostics transfer still running is finished first (the restart
    // shuts the network down)
    if let Some(h) = BRIDGE_THREAD.lock().unwrap_or_else(|e| e.into_inner()).take() {
        if BRIDGE_BUSY.load(Relaxed) {
            crate::m1162::reveal();
            page(&["Finishing the diagnostics transfer before returning to the game list ...".to_string()]);
        }
        let _ = h.join();
    }
    crate::m1162::hold();
    let cat = ruffle_core::wiiflash_profile::CURRENT.load(Relaxed) as usize;
    crate::m1161::log_line(&format!("[M121] HOME escape: loop {} frame {} ({}), Rust heap {} KiB, watchdog parked {}",
        HB_LOOPS.load(Relaxed), HB_FRAME.load(Relaxed), ruffle_core::wiiflash_profile::NAMES.get(cat).copied().unwrap_or("none"),
        kib(heap_current()), crate::m121::WD_PARKED.load(Relaxed)));
    audio::end_session();
    audio::stop_mixer_thread();
    let t = Instant::now();
    while audio::mixer_running() && t.elapsed() < Duration::from_millis(1000) {
        std::thread::sleep(Duration::from_millis(2));
    }
    let mixer_stopped = !audio::mixer_running();
    let music_closed = crate::music::leave_menu(Duration::from_millis(1500));
    let sel = crate::m121::CUR_GAME.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let msg = Some("Returned to the game list (HOME was held while the game was loading)".to_string());
    let why = if !mixer_stopped || !music_closed {
        format!("audio did not stop (mixer stopped {mixer_stopped}, music closed {music_closed})")
    } else {
        match m116_prepare_sel(sel, &msg) {
            Ok(note) => {
                crate::m1161::log_line(&format!("[M121] HOME escape: clean restart ({note})"));
                unsafe { wiiflash_m121_escape_go() };
                "no restart plan".to_string()
            }
            Err(e) => e,
        }
    };
    crate::m116::cancel();
    crate::m1161::log_line(&format!("[M121] HOME escape: restart not possible: {why}"));
    crate::m1162::reveal();
    unsafe { wgx_m1161_force_console() };
    print!("\x1b[2J\x1b[1;1H\n\n\n");
    println!("  SWFii could not return to the game list ({why}).");
    println!("  Press HOME to return to the Homebrew Channel.");
    loop {
        if unsafe { wiiflash_m1161_home_pressed() } != 0 {
            unsafe { wiiflash_m1161_exit_hbc() };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Mission 116 (shared by Mission 116.1's watchdog): the DOL is argv[0] when it names a .dol, else the first app folder
/// holding a boot.dol; builds the plan for hand-off `h`.
fn m116_prepare_handoff(h: &crate::m116::Handoff) -> Result<String, String> {
    let a0 = crate::appdir::argv0().filter(|a| a.to_ascii_lowercase().ends_with(".dol"));
    let dol = match a0 {
        Some(a) if std::fs::metadata(&a).is_ok() => a,
        _ => crate::appdir::app_dirs().into_iter().map(|d| format!("{d}/boot.dol")).find(|p| std::fs::metadata(p).is_ok())
            .ok_or_else(|| "boot.dol not found in the app folder".to_string())?,
    };
    let mem = |a: u32, n: usize| -> Vec<u8> { unsafe { std::slice::from_raw_parts(a as usize as *const u8, n) }.to_vec() };
    // Mission 124 (C5): the plan needs no large block (code left in place, data in 256 KiB pieces); m124-session-off.txt
    // = the Mission 116 plan (boot.dol read whole + a plan buffer of the same size: two 11 MiB blocks).
    if crate::m124::on(crate::m124::SESSION) {
        crate::m116::prepare_pieces(&dol, &dol, h, &mem)
    } else {
        crate::m116::prepare(&dol, &dol, h, &mem)
    }
}

/// Called by host.c after video/GX, WPAD and storage init.
#[unsafe(no_mangle)]
pub extern "C" fn wiiflash_player_run(heap_budget: u32) -> u32 {
    stage(0);
    // Mission 141 (H2): Developer Settings + the legacy marker files on the card (one directory listing), before any
    // switch is read: every marker check below goes through crate::devcfg.
    crate::devcfg::load_wii();
    crate::m1161::rmark(0); // Mission 144 (B2)
    crate::m145d::read_switches_in("sd:/wiiflash"); // Mission 145 (I): before every diagnostic writer's switches
    crate::m144k::read_switches_in("sd:/wiiflash"); // Mission 144 (K)
    crate::m144k::reserve_take(); // Mission 144 (K): crash-report reserve, taken while the heap is young
    for l in crate::devcfg::report_lines() {
        say!("[M141] {l}");
    }
    crate::m141::diag::read_switches(); // Mission 141 (I)
    crate::m142::rotate_crash_reports(); // Mission 142 (H): at most CRASH_KEEP crash reports on the card
    crate::m145d::enforce(); // Mission 145 (I): count limits + 1 MiB budget, recognised automatic files only
    // Mission 111: the app folder comes from the loader's argv[0] (crate::appdir).
    {
        unsafe extern "C" { fn wiiflash_host_argv0() -> *const core::ffi::c_char; }
        let p = unsafe { wiiflash_host_argv0() };
        if !p.is_null() {
            let a = unsafe { core::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned();
            if !a.is_empty() { crate::appdir::set_argv0(&a); }
        }
        say!("[M111] argv[0] {:?}; app folders tried: {:?}", crate::appdir::argv0(), crate::appdir::app_dirs());
    }
    // Mission 116: switches (m116-off.txt = every M116 change off; m116-relaunch-off.txt = the M115 in-process return
    // to the game list) and the hand-off of a clean restart (argv[1], src/m116.rs).
    {
        let on = !crate::devcfg::marker("m116-off.txt");
        crate::m116::ON.store(on, Relaxed);
        // Mission 141 (A4): Developer Settings "Return to game list": Auto (default: direct return, restart before a
        // launch only when memory is degraded), Direct (m116-relaunch-off.txt), Restart after every game
        // (m141-return-restart.txt = M116-M140).
        m141_return_mode();
        // R3: m116-lazy-off.txt = eager game ABC loading (M115)
        ruffle_core::WIIFLASH_M116_LAZY_ABC.store(on && !crate::devcfg::marker("m116-lazy-off.txt"), Relaxed);
        // G10: m116-slab-off.txt = requests below 256 B refused by newlib stay refused (M115)
        crate::dmaregion::set_slab(on && !crate::devcfg::marker("m116-slab-off.txt"));
        // G10: m116-gc-off.txt = no pressure GC (M115)
        crate::m94::M116_GC.store(on && !crate::devcfg::marker("m116-gc-off.txt"), Relaxed);
        // R15: m116-r15-off.txt = the M115 windowed-draw sync copy
        wiiflash_gx::backend::M116_R15.store(on && !crate::devcfg::marker("m116-r15-off.txt"), Relaxed);
        unsafe extern "C" { fn wiiflash_host_argv1() -> *const core::ffi::c_char; }
        let p = unsafe { wiiflash_host_argv1() };
        let a = if p.is_null() { String::new() } else { unsafe { core::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned() };
        // Mission 116.1: switches (src/m1161.rs) before the hand-off is used
        crate::m1161::read_switches();
        crate::m1162::read_switches(); // Mission 116.2: silent restart / scrollbar switches
        crate::m117::read_switches(); // Mission 117 switches
        crate::m133::read_switches(); // Mission 133 switches
        crate::m134::read_switches(); // Mission 134 switches
        crate::m136::read_switches(); // Mission 136 switches
        crate::m137::read_switches(); // Mission 137 switches
        crate::m138::read_switches(); // Mission 138 switches
        crate::m139::read_switches(); // Mission 139 switches
        crate::m140::read_switches(); // Mission 140 switches
        crate::m141::read_switches(); // Mission 141 switches
        crate::m142::read_switches(); // Mission 142 switches
        crate::m143::read_switches(); // Mission 143 switches
        crate::m145::read_switches_in("sd:/wiiflash"); // Mission 145 switches
        crate::m146::read_switches_in("sd:/wiiflash"); // Mission 146 switches
        crate::m147::read_switches_in("sd:/wiiflash"); // Mission 147 switches
        crate::m148::read_switches_in("sd:/wiiflash"); // Mission 148 switches
        crate::m149::read_switches_in("sd:/wiiflash"); // Mission 149 switches
        crate::m150::read_switches_in("sd:/wiiflash"); // Mission 150 switches
        crate::m151::read_switches_in("sd:/wiiflash"); // Mission 151 switches
        crate::m152::read_switches_in("sd:/wiiflash"); // Mission 152 switches
        crate::m153::read_switches_in("sd:/wiiflash"); // Mission 153 switches
        crate::m154::read_switches_in("sd:/wiiflash"); // Mission 154 switches
        crate::m155::read_switches_in("sd:/wiiflash"); // Mission 155 switches
        crate::m1551::read_switches_in("sd:/wiiflash");
        crate::m1552::read_switches_in("sd:/wiiflash");
        crate::m156::read_switches_in("sd:/wiiflash");
        crate::m144::read_switches(); // Mission 144 switches
        crate::m118::read_switches(); // Mission 118 switches
        crate::m119::read_switches(); // Mission 119 switches
        crate::m120::read_switches(); // Mission 120 switches
        crate::m121::read_switches(); // Mission 121 switches
        crate::m122::read_switches(); // Mission 122 switches
        crate::m123::read_switches(); // Mission 123 switches
        crate::m124::read_switches(); // Mission 124 switches
        crate::m125::read_switches(); // Mission 125 switches
        crate::m126::read_switches(); // Mission 126 switches
        crate::m127::read_switches(); // Mission 127 switches
        crate::m128::read_switches(); // Mission 128 switches
        crate::m129::read_switches(); // Mission 129 switches
        crate::m130::read_switches(); // Mission 130 switches
        crate::m130::read_plan("sd:/wiiflash/m130-census.txt", "sd:/wiiflash"); // Mission 130 (census builds)
        if crate::m121::ESCAPE_ON.load(Relaxed) {
            ruffle_core::wiiflash_m121::set_hook(m121_escape); // Mission 121 (B1): HOME escape from STILL LOADING
        }
        let restart = crate::m116::Handoff::decode(&a);
        crate::m1161::apply_test_stall(restart.is_some());
        if restart.is_none() {
            crate::m142::check_previous_restart(&mut |l| say!("{l}")); // Mission 142 (G)
        }
        if let Some(h) = restart {
            crate::m116::COUNT.store(h.n, Relaxed);
            say!("[M116] clean restart #{} (hand-off {} bytes)", h.n, a.len());
            // Mission 116.1 (H2): what the start-up found and did, on screen and in SD:/wiiflash/restart-log.txt
            let line = crate::m1161::startup_text(&h);
            say!("{line}");
            crate::m1161::log_line("");
            crate::m1161::log_line(&line);
            if let Some(ho) = &h.ho {
                // Mission 152 (C2): what the old process did after its last SD write (host.c, supervised hand-off)
                let (t, bad) = crate::m116::handoff_steps_text(ho);
                let l = format!("[M152 hand-off] {}{t}", if bad > 0 { "RECOVERED: " } else { "" });
                say!("{l}");
                crate::m1161::log_line(&l);
            }
            crate::m1161::log_line("[M116.1] breadcrumb 0 process start, 1 GX init done (times are since process start)");
            crate::m1161::FOLLOW_ON.store(true, Relaxed);
            crate::m1161::GO.store(h.go, Relaxed); // Mission 144 (B4): this restart launches a game at once
            *crate::m1161::STARTUP.lock().unwrap_or_else(|e| e.into_inner()) = Some(h.clone());
            if let Some(pm) = &h.pm { crate::m124::set_prev(pm); } // Mission 124 (C2)
            *crate::m116::STARTUP.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
            crate::m1161::start_watchdog(m116_prepare_handoff); // H5: armed after a clean restart only
        }
        say!("[M116] relaunch on game exit: {}", crate::m116::RELAUNCH_ON.load(Relaxed));
    }
    set_heap_limit(heap_budget as usize);
    m124_rec(crate::m124::pt::STARTUP); // Mission 124 (C2): this process before the game list
    // Mission 57: GX DMA region (src/dmaregion.rs), after libogc's init-time MEM2 users (Bluetooth, USB storage).
    // sd:/wiiflash/m57-region-off.txt switches it off (M56 behaviour) for A/B tests.
    // Mission 58: sd:/wiiflash/m58-off.txt switches off both M58 changes (shape-buffer reuse, region adopting the
    // bridge's network heap move) for A/B tests; the M57 region switch above stays separate.
    let m58_off = crate::devcfg::marker("m58-off.txt");
    // Mission 59: sd:/wiiflash/m59-off.txt = gc-arena's default GC pacing (as M58) for A/B tests.
    ruffle_core::WIIFLASH_M59_GC_PACING.store(!crate::devcfg::marker("m59-off.txt"), Relaxed);
    // Mission 60: sd:/wiiflash/m60-off.txt = caches drawn on the CPU only (M59 behaviour) for A/B tests.
    wiiflash_gx::backend::M60_GX_CACHE.store(!crate::devcfg::marker("m60-off.txt"), Relaxed);
    // Mission 61: sd:/wiiflash/m61-off.txt = the M60 filter code and texel conversions (M60 GX caches and M59 GC
    // pacing stay as their own switches say).
    let m61_on = !crate::devcfg::marker("m61-off.txt");
    wiiflash_gx::filters::M61_FILTERS.store(m61_on, Relaxed);
    wiiflash_gx::texels::M61_TILING.store(m61_on, Relaxed);
    // sd:/wiiflash/m61-fused-off.txt = M61 kernels, but blur caches untiled/filtered/re-tiled in three steps (A/B)
    wiiflash_gx::filters::M61_FUSED.store(!crate::devcfg::marker("m61-fused-off.txt"), Relaxed);
    ruffle_render::tessellator::WIIFLASH_M58_REUSE.store(!m58_off, Relaxed);
    // Mission 63: sd:/wiiflash/m63-off.txt = M62 AVM1 behaviour for the M63 changes (A/B tests).
    ruffle_core::wiiflash_profile::set_m63_fast(!crate::devcfg::marker("m63-off.txt"));
    // Mission 66: sd:/wiiflash/m66-off.txt = M65 AVM1 dispatch/Push code paths (A/B tests).
    ruffle_core::wiiflash_profile::set_m66_fast(!crate::devcfg::marker("m66-off.txt"));
    // Mission 67: sd:/wiiflash/m67-off.txt = M66 property lookups (A/B tests).
    ruffle_core::wiiflash_profile::set_m67_fast(!crate::devcfg::marker("m67-off.txt"));
    // Mission 68: sd:/wiiflash/m68-off.txt = M67 property-name hashing (A/B tests).
    ruffle_core::wiiflash_profile::set_m68_fast(!crate::devcfg::marker("m68-off.txt"));
    // Mission 69: sd:/wiiflash/m69-off.txt = M68 GetMember path; m69-present-off.txt = always wait for VSync (A/B tests).
    ruffle_core::wiiflash_profile::set_m69_fast(!crate::devcfg::marker("m69-off.txt"));
    ruffle_core::wiiflash_profile::set_m69_present(!crate::devcfg::marker("m69-present-off.txt"));
    // Mission 70: sd:/wiiflash/m70-off.txt = M69 handlers for the AVM1 number/boolean fast paths (A/B tests).
    ruffle_core::wiiflash_profile::set_m70_fast(!crate::devcfg::marker("m70-off.txt"));
    // Mission 71: sd:/wiiflash/m71-off.txt = M70 property lookups and dispatch (A/B tests).
    ruffle_core::wiiflash_profile::set_m71_fast(!crate::devcfg::marker("m71-off.txt"));
    // Mission 72: sd:/wiiflash/m72-off.txt = M71 number-key lookups (A/B tests).
    ruffle_core::wiiflash_profile::set_m72_fast(!crate::devcfg::marker("m72-off.txt"));
    // Mission 73: sd:/wiiflash/m73-off.txt = M72 interpreter paths (A/B tests).
    ruffle_core::wiiflash_profile::set_m73_fast(!crate::devcfg::marker("m73-off.txt"));
    // Mission 74: sd:/wiiflash/m74-off.txt = M73 interpreter step (A/B tests).
    ruffle_core::wiiflash_profile::set_m74_fast(!crate::devcfg::marker("m74-off.txt"));
    // Mission 75: sd:/wiiflash/m75-off.txt = M74 variable/property lookups (A/B tests).
    ruffle_core::wiiflash_profile::set_m75_fast(!crate::devcfg::marker("m75-off.txt"));
    // Mission 76: sd:/wiiflash/m76-off.txt = Mission 75 presentation (M69 rule only; A/B tests).
    crate::pacing::set_m76_on(!crate::devcfg::marker("m76-off.txt"));
    // Mission 90: sd:/wiiflash/m90-off.txt = M89 BitmapData.draw (whole bitmap converted and rasterised every draw; A/B).
    wiiflash_gx::backend::M90_WINDOW.store(!crate::devcfg::marker("m90-off.txt"), Relaxed);
    // Mission 91: sd:/wiiflash/m91-off.txt = M90 (AVM2 built-in classes loaded for every movie, also AVM1 ones).
    ruffle_core::wiiflash_profile::set_m91_lazy_avm2(!crate::devcfg::marker("m91-off.txt"));
    // Mission 92: sd:/wiiflash/m92-off.txt = M91 lossless bitmap decoding and M91 glow/shadow memory behaviour.
    if crate::devcfg::marker("m92-off.txt") {
        ruffle_render::utils::WIIFLASH_M92_LOSSLESS.store(false, Relaxed);
        wiiflash_gx::filters::M92_FILTER_MEM.store(false, Relaxed);
    }
    // Mission 93: sd:/wiiflash/m93-off.txt = M92 filter path (every filtered cache texture untiled, filtered, re-tiled).
    // (also the M93 early decode of overlapping repeats of a short sound: M40 recording only)
    let m93_on = !crate::devcfg::marker("m93-off.txt");
    wiiflash_gx::filters::M93_TILED.store(m93_on, Relaxed);
    ruffle_core::backend::audio::wiiflash_m93_audio::set(m93_on);
    // Mission 94: sd:/wiiflash/m94-off.txt = M93 memory behaviour (no small overflow tier, no texture residency, no
    // pressure controller); m94-overflow-off.txt / m94-residency-off.txt switch one part off.
    let m94_on = !crate::devcfg::marker("m94-off.txt");
    let m94_res = m94_on && !crate::devcfg::marker("m94-residency-off.txt");
    crate::dmaregion::set_small_overflow(m94_on && !crate::devcfg::marker("m94-overflow-off.txt"));
    wiiflash_gx::backend::m94r::ON.store(m94_res, Relaxed);
    ruffle_core::wiiflash_profile::M94_BITMAP_SOURCES.store(m94_res, Relaxed);
    crate::m94::ON.store(m94_res, Relaxed);
    M94_LAZY_WALK.store(m94_on, Relaxed);
    // Mission 95: sd:/wiiflash/m95-off.txt = every M95 change off (M94 behaviour); m95-render-off.txt = mask stencils
    // inside cached objects write alpha again (M60-M94 black areas).
    let m95_on = !crate::devcfg::marker("m95-off.txt");
    M95_ON.store(m95_on, Relaxed);
    let m95_render = m95_on && !crate::devcfg::marker("m95-render-off.txt");
    wiiflash_gx::backend::M95_MASK_ALPHA_FIX.store(m95_render, Relaxed);
    wiiflash_gx::backend::M95_CT_ALPHA0_FIX.store(m95_render, Relaxed);
    // m95-decode-off.txt = M94 bitmap decoding (whole RGBA image first; a refused reservation runs the M91 decoder).
    let m95_decode = m95_on && !crate::devcfg::marker("m95-decode-off.txt");
    ruffle_render::utils::WIIFLASH_M95_DIRECT.store(m95_decode, Relaxed);
    ruffle_render::utils::WIIFLASH_M95_NO_M91_ON_REFUSAL.store(m95_decode, Relaxed);
    // Mission 96: sd:/wiiflash/m96-off.txt = every M96 change off (M95 behaviour, M95 render fixes stay on);
    // m96-session-off.txt = no session-boundary rules (startup warm-up, unload release, audio.txt before the SWF).
    let m96_on = !crate::devcfg::marker("m96-off.txt");
    M96_ON.store(m96_on, Relaxed);
    crate::m96::set_session(m96_on && !crate::devcfg::marker("m96-session-off.txt"));
    // m96-small-off.txt = newlib refusals below 16 KiB are not held by the region (M94/M95 rule);
    // m96-submit-off.txt = the first anti-aliasing pass gets a deep copy of the frame's command list (M95).
    crate::dmaregion::set_tiny(m96_on && !crate::devcfg::marker("m96-small-off.txt"));
    wiiflash_gx::backend::M96_SUBMIT_REF.store(m96_on && !crate::devcfg::marker("m96-submit-off.txt"), Relaxed);
    // Mission 97: sd:/wiiflash/m97-off.txt = every M97 change off (M96 behaviour); m97-bitmap-off.txt = bitmaps larger
    // than 1024 are decoded whole and then downscaled (M96); m97-blur-on.txt = OPT-IN tile-order BlurFilter steps (off by
    // default: exact but no gain in the PC benchmark; for a Wii A/B). Read at startup (restart SWFii after changing them).
    let m97_on = !crate::devcfg::marker("m97-off.txt");
    M97_ON.store(m97_on, Relaxed);
    wiiflash_gx::backend::m97b::ON.store(m97_on && !crate::devcfg::marker("m97-bitmap-off.txt"), Relaxed);
    wiiflash_gx::filters::M97_TILED_BLUR.store(m97_on && crate::devcfg::marker("m97-blur-on.txt"), Relaxed);
    // m97-avm1-off.txt = clip-value pushes walk the parent chain every time (M96) instead of using the path epoch
    ruffle_core::wiiflash_m97_path::ON.store(m97_on && !crate::devcfg::marker("m97-avm1-off.txt"), Relaxed);
    // m97-shape-off.txt = gradient bakes rebuild the stop table for every texel (M96); same bytes, slower
    wiiflash_gx::texels::M97_GRAD_STOPS.store(m97_on && !crate::devcfg::marker("m97-shape-off.txt"), Relaxed);
    // Mission 98: m98-gradient-off.txt = every radial gradient texel evaluated (M97; same texels either way).
    wiiflash_gx::texels::M98_GRAD_SYMMETRY.store(!crate::devcfg::marker("m98-off.txt")
        && !crate::devcfg::marker("m98-gradient-off.txt"), Relaxed);
    // Mission 98: sd:/wiiflash/m98-off.txt = every M98 change off (M97 behaviour); m98-session-off.txt = no trim of
    // the heap top at unload / before a load (M97); m98-pin-trace.txt = OPT-IN caller trace of small blocks left after
    // an unload (96 KiB table; diagnostics only). Read at startup.
    let m98_on = !crate::devcfg::marker("m98-off.txt");
    M98_ON.store(m98_on, Relaxed);
    M99_ON.store(!crate::devcfg::marker("m99-off.txt"), Relaxed); // Mission 99 master switch
    // Mission 100 master switch and the budget switch (src/m100.rs)
    crate::m100::ON.store(!crate::devcfg::marker("m100-off.txt"), Relaxed);
    crate::m100::BUDGET_ON.store(!crate::devcfg::marker("m100-budget-off.txt"), Relaxed);
    // Mission 100: Push string-literal cache (m100-avm1-off.txt or m100-off.txt = every Push makes a new string, as M99)
    ruffle_core::WIIFLASH_M100_AVM1.store(crate::m100::ON.load(Relaxed)
        && !crate::devcfg::marker("m100-avm1-off.txt"), Relaxed);
    // Mission 102: m102-off.txt = every M102 change off (M100 residency: no deferred handles, M94 victim order and
    // protection, no age pass); m102-age-off.txt = no age-based eviction only.
    // Mission 103: m103-off.txt = every M103 change off (M102 behaviour); m103-cull-off.txt = invisible shapes drawn
    // (and their textures rebuilt) as M102; m103-scratch-off.txt = eviction passes allocate their lists each time.
    {
        use wiiflash_gx::backend::m103s;
        m103s::ON.store(!crate::devcfg::marker("m103-off.txt"), Relaxed);
        m103s::CULL_ON.store(!crate::devcfg::marker("m103-cull-off.txt"), Relaxed);
        m103s::SCRATCH_ON.store(!crate::devcfg::marker("m103-scratch-off.txt"), Relaxed);
        ruffle_core::wiiflash_profile::M103_LAZY_ON.store(m103s::cull_on(), Relaxed);
        // m103-crop-off.txt = whole-image textures only (crop textures off)
        m103s::CROP_ON.store(!crate::devcfg::marker("m103-crop-off.txt"), Relaxed);
        // m103-big-off.txt = bitmaps larger than 1024 texels keep the M97 whole-factor downscale (no full-resolution crops)
        m103s::BIG_ON.store(!crate::devcfg::marker("m103-big-off.txt"), Relaxed);
    }
    // Mission 104: m104-off.txt = every M104 change off (M103 behaviour); m104-tiles-off.txt = bitmaps larger than 1024
    // texels use the M103 crops (no full-resolution tiles).
    {
        use wiiflash_gx::backend::m104s;
        m104s::ON.store(!crate::devcfg::marker("m104-off.txt"), Relaxed);
        // big-sheet tiles: OFF by default (known defect: SSF Training HUD icons missing); opt-in m104-tiles-on.txt,
        // m104-tiles-off.txt wins
        m104s::TILES_ON.store(crate::devcfg::marker("m104-tiles-on.txt")
            && !crate::devcfg::marker("m104-tiles-off.txt"), Relaxed);
        m104s::BIGCACHE_ON.store(!crate::devcfg::marker("m104-bigcache-off.txt"), Relaxed);
        m104s::RETRY_ON.store(!crate::devcfg::marker("m104-retry-off.txt"), Relaxed);
        // m104-cache-off.txt = the M103 filter code (ColorMatrix fast path off)
        wiiflash_gx::filters::M104_CMATRIX_FAST.store(m104s::on() && !crate::devcfg::marker("m104-cache-off.txt"), Relaxed);
    }
    // Mission 105: m105-off.txt = every M105 change off (M104 behaviour); m105-avm1-off.txt = child-name scan without
    // the length check; m105-timer-off.txt = profile scopes timed with Instant (clock_gettime) as M104.
    {
        let m105_on = !crate::devcfg::marker("m105-off.txt");
        ruffle_core::wiiflash_profile::M105_AVM1.store(m105_on && !crate::devcfg::marker("m105-avm1-off.txt"), Relaxed);
        ruffle_core::wiiflash_profile::M105_TIMER.store(m105_on && !crate::devcfg::marker("m105-timer-off.txt"), Relaxed);
    }
    // Mission 106: m106-off.txt = every M106 change off (M105 behaviour); one switch per group (README, Mission 106).
    {
        let m106_on = !crate::devcfg::marker("m106-off.txt");
        let sw = |n: &str| m106_on && !crate::devcfg::marker(&format!("{n}"));
        crate::inputrec::M106_REC.store(sw("m106-rec-off.txt"), Relaxed);
        ruffle_core::string::WIIFLASH_M106_INTSTR.store(sw("m106-avm1-off.txt"), Relaxed);
        wiiflash_gx::filters::M106_FILL.store(sw("m106-glow-off.txt"), Relaxed);
        // big-sheet tiles ON by default, selective (only images the M103 crop cannot serve); m106-tiles-off.txt = M105
        // (tiles only with m104-tiles-on.txt); m104-tiles-on.txt = tiles for every big image (M105 opt-in); m104-tiles-off.txt
        // and m104-off.txt still turn tiles off.
        {
            use wiiflash_gx::backend::{m104s, m106t};
            let explicit = crate::devcfg::marker("m104-tiles-on.txt");
            let m106_tiles = sw("m106-tiles-off.txt");
            m104s::TILES_ON.store((explicit || m106_tiles) && m104s::on()
                && !crate::devcfg::marker("m104-tiles-off.txt"), Relaxed);
            m106t::SELECTIVE.store(!explicit, Relaxed);
        }
    }
    // Mission 107: m107-off.txt = every M107 change off (M106 behaviour); one switch per group (README, Mission 107).
    {
        let m107_on = !crate::devcfg::marker("m107-off.txt");
        let sw = |n: &str| m107_on && !crate::devcfg::marker(&format!("{n}"));
        crate::m107::MEM.store(sw("m107-mem-off.txt"), Relaxed);
        ruffle_core::wiiflash_profile::M107_CACHE.store(sw("m107-cache-off.txt"), Relaxed);
        wiiflash_gx::filters::M107_GLOW.store(sw("m107-glow-off.txt"), Relaxed);
        ruffle_core::font::WIIFLASH_M107_FONT.store(sw("m107-font-off.txt"), Relaxed);
        crate::inputrec::M107_REC.store(sw("m107-rec-off.txt"), Relaxed);
    }
    // Mission 108: m108-off.txt = every M108 change off (M107 behaviour); one switch per group (README, Mission 108).
    {
        let m108_on = !crate::devcfg::marker("m108-off.txt");
        let sw = |n: &str| m108_on && !crate::devcfg::marker(&format!("{n}"));
        crate::m108::MEM.store(sw("m108-mem-off.txt"), Relaxed);
        wiiflash_gx::backend::m108e::ON.store(sw("m108-evict-off.txt"), Relaxed);
    }
    // Mission 109: m109-off.txt = every M109 change off (M108 behaviour); one switch per change (README, Mission 109).
    {
        let m109_on = !crate::devcfg::marker("m109-off.txt");
        let sw = |n: &str| m109_on && !crate::devcfg::marker(&format!("{n}"));
        ruffle_core::wiiflash_m109::CALL.store(sw("m109-call-off.txt"), Relaxed);
        ruffle_core::wiiflash_m109::MEMBER.store(sw("m109-member-off.txt"), Relaxed);
        ruffle_core::wiiflash_m109::FUSE.store(sw("m109-fuse-off.txt"), Relaxed);
        ruffle_core::wiiflash_m109::TARGET.store(sw("m109-target-off.txt"), Relaxed);
        ruffle_core::wiiflash_m109::ALLOC.store(sw("m109-alloc-off.txt"), Relaxed);
        ruffle_core::wiiflash_m109::LOCALS.store(sw("m109-locals-off.txt"), Relaxed);
    }
    // Mission 110: m110-off.txt = every M110 change off (M109 behaviour); m110-overlap-off.txt = synchronous frame end
    // (M109); m110-overlap-check.txt = overlap check mode (read sets, violation counter, poisoning; costs CPU time);
    // one m110-<change>-off.txt per O2 change (README, Mission 110).
    {
        let m110_on = !crate::devcfg::marker("m110-off.txt");
        let sw = |n: &str| m110_on && !crate::devcfg::marker(&format!("m110-{}-off.txt", n.to_ascii_lowercase()));
        wiiflash_gx::m110::OVERLAP.store(sw("overlap"), Relaxed);
        wiiflash_gx::m110::CHECK.store(m110_on && crate::devcfg::marker("m110-overlap-check.txt"), Relaxed);
        crate::m110::set_switches(m110_on, &sw);
        crate::m110::apply_overlap();
    }
    // Mission 111: m111-off.txt = every M111 speed change off (M110 behaviour; the UI fixes are not switchable: they
    // change no game behaviour); one m111-<change>-off.txt per change (m111-hitinit-off.txt, m111-hitcache-off.txt, m111-hitscope-off.txt, m111-fifo32-off.txt).
    {
        let m111_on = !crate::devcfg::marker("m111-off.txt");
        let sw = |n: &str| m111_on && !crate::devcfg::marker(&format!("m111-{}-off.txt", n.to_ascii_lowercase()));
        crate::m111::set_switches(m111_on, &sw);
    }
    // Mission 112: m112-off.txt = every M112 change off (M111 behaviour); one m112-<change>-off.txt per change
    // (m112-ic-off.txt, m112-frame-off.txt); opt-in experiment m112-var-on.txt.
    {
        let m112_on = !crate::devcfg::marker("m112-off.txt");
        let sw = |n: &str| m112_on && !crate::devcfg::marker(&format!("m112-{}-off.txt", n.to_ascii_lowercase()));
        let opt = |n: &str| m112_on && crate::devcfg::marker(&format!("m112-{}-on.txt", n.to_ascii_lowercase()));
        crate::m112::set_switches(m112_on, &sw, &opt);
    }
    // Mission 113: m113-off.txt = every M113 change off; m113-cliff-off.txt = the Mission 112 glyph-coverage path.
    {
        let m113_on = !crate::devcfg::marker("m113-off.txt");
        let sw = |n: &str| m113_on && !crate::devcfg::marker(&format!("m113-{}-off.txt", n.to_ascii_lowercase()));
        crate::m113::set_switches(m113_on, &sw);
    }
    // Mission 114: m114-off.txt = every M114 change off; m114-text-off.txt = the Mission 113 glyph path (moving text
    // rebuilt exactly every frame); m114-mem-off.txt = BitmapData pixel buffers made in the constructor (Mission 113).
    // No tick switch: Mission 114 ships no script change.
    {
        let m114_on = !crate::devcfg::marker("m114-off.txt");
        let sw = |n: &str| m114_on && !crate::devcfg::marker(&format!("m114-{}-off.txt", n.to_ascii_lowercase()));
        crate::m114::set_switches(m114_on, &sw);
    }
    // Mission 115: m115-off.txt = every M115 change off; m115-mem-off.txt = the Mission 114 memory paths;
    // m115-tick-off.txt = the Mission 114 script/tick paths; m115-glyph-off.txt = glyph coverage from every triangle edge
    // (M114); m115-read-off.txt = the M108 memory reading (no O(1) newlib in-use count).
    {
        let m115_on = !crate::devcfg::marker("m115-off.txt");
        let sw = |n: &str| m115_on && !crate::devcfg::marker(&format!("m115-{}-off.txt", n.to_ascii_lowercase()));
        crate::m115::set_switches(m115_on, &sw);
    }
    let m102_on = !crate::devcfg::marker("m102-off.txt");
    wiiflash_gx::backend::m102s::ON.store(m102_on, Relaxed);
    ruffle_core::wiiflash_profile::M102_DEFERRED_ON.store(m102_on, Relaxed);
    wiiflash_gx::backend::m102s::AGE_ON.store(!crate::devcfg::marker("m102-age-off.txt"), Relaxed);
    // Mission 99: m99-gx-off.txt = M98 texture rebuilds (no probe before decoding, no retry backoff after a failure).
    wiiflash_gx::backend::m99g::ON.store(M99_ON.load(Relaxed) && !crate::devcfg::marker("m99-gx-off.txt"), Relaxed);
    crate::m98::TRIM.store(m98_on && !crate::devcfg::marker("m98-session-off.txt"), Relaxed);
    crate::m98::install(crate::m98::Hooks {
        trim: |pad| unsafe { wiiflash_m98_trim(pad) },
        enter: || unsafe { wiiflash_m57_irq_off() },
        exit: |l| unsafe { wiiflash_m57_irq_restore(l) },
        callers: |r| {
            let mut ra = [0u32; 8];
            unsafe { wiiflash_backtrace(ra.as_mut_ptr(), 8) };
            r.copy_from_slice(&ra[1..6]);
        },
    });
    // Mission 98: m98-stack-off.txt = no stack fill for new threads (no high-water marks in the reports).
    unsafe { wiiflash_m98_stack_paint((m98_on && !crate::devcfg::marker("m98-stack-off.txt")) as u32) };
    if crate::devcfg::marker("m98-pin-trace.txt") {
        crate::m98::enable_pin_trace();
    }
    unsafe { wiiflash_pmc_start() }; // Mission 70: performance-monitor counters for the recording report
    // Mission 67: sd:/wiiflash/m67-stage-off.txt = M66 stage layout for NO_SCALE movies (wide window).
    ruffle_core::wiiflash_profile::set_m67_stage(!crate::devcfg::marker("m67-stage-off.txt"));
    // Mission 62: sd:/wiiflash/m62-off.txt = M61 memory behaviour for the M62 changes (A/B tests).
    let m62_on = !crate::devcfg::marker("m62-off.txt");
    ruffle_render::shape_utils::WIIFLASH_M62_EXACT.store(m62_on, Relaxed);
    swf::read::WIIFLASH_M62_EXACT_RECORDS.store(m62_on, Relaxed);
    if !crate::devcfg::marker("m57-region-off.txt") {
        unsafe {
            crate::dmaregion::install(crate::dmaregion::Hooks {
                arena_lo: || unsafe { wiiflash_m57_a2lo() },
                arena_hi: || unsafe { wiiflash_m57_a2hi() },
                set_arena_hi: |v| unsafe { wiiflash_m57_set_a2hi(v) },
                enter: || unsafe { wiiflash_m57_irq_off() },
                exit: |l| unsafe { wiiflash_m57_irq_restore(l) },
            }, 0)
        };
        crate::dmaregion::set_adopt(!m58_off);
        // Mission 92: sd:/wiiflash/m92-overflow-off.txt = M91 (a large block newlib refuses is not retried in the region)
        crate::dmaregion::set_overflow(!crate::devcfg::marker("m92-overflow-off.txt"));
    }
    std::alloc::set_alloc_error_hook(oom_hook);
    crate::m142::read_switches(); // Mission 142: switches first (A2 prewarm off switch)
    crate::m142::prewarm(); // Mission 142 (A2): every lazily made lock made now, before any game
    crate::m45::set_probe(fail_probe); // Mission 45: measure malloc at the moment an allocation fails
    crate::m45::set_thread_fn(thread_self); // Mission 46: name the failing thread on the out-of-memory screen
    std::panic::set_hook(Box::new(|info| {
        phase(0); // Mission 45: the watchdog must not replace this screen
        say!("\x1b[2J\x1b[1;1H");
        say!("FATAL: Rust panic: {info}");
        say!("  last stage: {}", last_stage());
        say!("  (a malformed or unsupported SWF can trigger this; please report the file)");
        unsafe { wiiflash_host_fatal() }
    }));
    diag::install(None);
    // Audio: libogc AI DMA (host.c) fed from audio::RING by a mixer thread.
    // Mission 40: tolerant loader (BOM, UTF-16, CR line ends, audio.txt.txt) that records what it found.
    let lc = audio::load_config(&AUDIO_FILES);
    let cfg = lc.cfg;
    let mut note = String::from("Audio: 48 kHz stereo");
    if let Some(p) = &lc.path {
        note += &format!(", settings from {p}");
        if let Some(w) = lc.warnings.first() {
            note += &format!(" ({w})");
        }
    }
    audio::set_config_status(&lc, "at startup");
    audio::RING.set_flag(audio::FLAG_MUTE, cfg.muted);
    audio::RING.set_flag(audio::FLAG_RIGHT_FIRST, cfg.right_first);
    // Mission 40: mixer mode (cached default / fast / original); applied again at every game launch.
    audio::apply_mixer(&cfg);
    note += &format!(", mixer {}", cfg.mixer.key());
    let mut mixer = None;
    if !cfg.enabled {
        note = format!("Audio disabled by {AUDIO_FILE}");
    } else if unsafe { wiiflash_host_audio_start() } != 0 {
        note = "Audio: Wii audio interface could not be started".into();
    } else {
        match audio::spawn_mixer_thread(audio_prio) {
            Ok(h) => {
                mixer = Some(h);
                AUDIO_ON.store(true, Relaxed);
                if cfg.muted {
                    note += " (MUTED: see Display & Audio in the pause menu)";
                }
            }
            Err(e) => {
                unsafe { wiiflash_host_audio_stop() };
                note = format!("Audio: mixer thread failed: {e}");
            }
        }
    }
    if let Ok(mut n) = AUDIO_NOTE.lock() {
        *n = note;
    }
    KEYBOARD_STATUS.store(unsafe {wiiflash_host_keyboard_init()},Relaxed);
    // Widescreen: give Ruffle an 854x480 viewport, squeezed by GX into the EFB.
    if let Some(mut dev) = unsafe { OgcDevice::attach() } {
        dev.set_logical_width(if OgcDevice::widescreen() { 854 } else { 0 });
        // Mission #11: the 16:9 squeeze narrows vertical glyph strokes below one
        // EFB pixel (dropped by single-sample rasterisation): smooth text edges.
        wiiflash_gx::backend::GLYPH_AA.store(
            if OgcDevice::widescreen() { wiiflash_gx::backend::GLYPH_AA_ALPHA } else { 0 }, Relaxed);
        // Mission 41: user-requested startup default: hardware anti-aliasing on, AA image quality "Sharper", when the
        // video mode supports hardware AA (as the menu's own check). Only the initial values; the menu still changes
        // both, and nothing is saved, so no stored preference can be overridden. Applies to every game this session.
        wiiflash_gx::backend::apply_startup_graphics_defaults(OgcDevice::hardware_aa_supported());
        // Mission 43: compare the M42 and M43 twips rounding on this Wii's FPU (main thread, about 0.4 M values);
        // the result is printed in the Performance Recorder report.
        crate::twips_selftest::run();
        let (w, h) = dev.dims();
        unsafe { wiiflash_host_set_vres(w, h) };
    }
    // Mission 116: a clean restart keeps the session settings of the previous process (Display & Audio).
    if let Some(h) = crate::m116::STARTUP.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        use wiiflash_gx::backend as gb;
        gb::GLYPH_AA.store(h.glyph_aa as u8, Relaxed);
        gb::EDGE_AA.store(h.edge_aa as u8, Relaxed);
        gb::ADAPTIVE.store(h.adaptive, Relaxed);
        gb::HARDWARE_AA.store(h.hw_aa && OgcDevice::hardware_aa_supported(), Relaxed);
        gb::AA_PRESET.store(h.aa_preset.min(gb::AA_PRESETS.len() as u8 - 1), Relaxed);
        audio::RING.set_flag(audio::FLAG_MUTE, h.mute);
        audio::RING.set_flag(audio::FLAG_RIGHT_FIRST, h.right_first);
        AUTO_OSK.store(h.auto_osk, Relaxed);
        let cpu = h.cpu && cfg!(feature = "cpu-profile");
        CPU_ON.store(cpu, Relaxed);
        ruffle_core::wiiflash_profile::enable(cpu);
        CLASSIC_LIST.store(h.classic, Relaxed);
    }
    // Ruffle runs on its own thread (libogc's main stack is 128 KiB). Mission 99: 1 MiB (owner's M98 Wii high-water
    // marks 68-75 KiB) with the native stack guard (ruffle_core::wiiflash_profile::m99_stack_low: AVM1/AVM2 calls stop
    // as at Flash's recursion limits when less than M99_STACK_RESERVE is left). sd:/wiiflash/m99-stack-off.txt or
    // m99-off.txt = 4 MiB without the guard (M98). Read here, before the thread exists.
    let m99_stack = M99_ON.load(Relaxed) && !crate::devcfg::marker("m99-stack-off.txt");
    M99_STACK_ON.store(m99_stack, Relaxed);
    // Mission 100: the Rust budget charges the thread stacks really reserved (src/m100.rs), for either stack size.
    crate::m100::apply(heap_budget as usize, if m99_stack { M99_STACK } else { 4 << 20 });
    crate::m1161::rmark(1); // Mission 144 (B2)
    start_watchdog(); // Mission #11 freeze diagnostics (armed only inside the play loop)
    let h = std::thread::Builder::new().name("ruffle".into()).stack_size(if m99_stack { M99_STACK } else { 4 << 20 }).spawn(|| { crate::m142::prewarm_thread();
        crate::m137::gx_thread_here(); // Mission 137 (D1): this thread writes every GX command: it is the GX thread
        if M99_STACK_ON.load(Relaxed) {
            ruffle_core::wiiflash_profile::m99_stack_guard_install(M99_STACK, M99_STACK_RESERVE);
        }
        crate::m45::register_thread(0);
        stage(1);
        crate::m1161::rmark(2); // Mission 144 (B2)
        // Mission 96: one-time library allocations now (before any game), on the thread that runs the games.
        crate::m96::warm_up();
        crate::m1161::rmark(3);
        let (mut games, mut notes) = scan();
        crate::m1161::rmark(4);
        music_startup();
        crate::m1161::rmark(5);
        let mut sel = 0usize;
        let mut message = None;
        let mut m141_go: Option<usize> = None;
        let mut m155_resumed = false; // Mission 155 (I1)
        // Mission 116: after a clean restart, the game list shows the game that was selected, with the old message.
        if let Some(h) = crate::m116::STARTUP.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let same_folder = |g: &Game, n: &str| g.folder.is_some() && n.split_once('/').is_some_and(|(f, _)| g.name.split_once('/').is_some_and(|(gf, _)| gf == f));
            if let Some(i) = h.sel.as_ref().and_then(|n| games.iter().position(|g| &g.name == n).or_else(|| games.iter().position(|g| same_folder(g, n)))) {
                sel = i;
                if h.go {
                    m141_go = Some(i); // Mission 141 (A4): launched at once (automatic restart before this launch)
                    m155_resumed = h.rg;
                    crate::m1161::rmark(8); // Mission 144 (B2)
                }
            }
            let now = unsafe { wiiflash_m105_timebase() };
            let ms = now.wrapping_sub(h.t0) / 60_750;
            let took = if h.t0 != 0 && ms > 0 && ms < 120_000 { format!(" in {}.{} s", ms / 1000, ms % 1000 / 100) } else { String::new() };
            say!("[M116] clean restart #{} done{took}", h.n);
            message = Some(match h.msg {
                Some(m) => format!("{m} | clean restart{took}"),
                None => format!("Clean restart{took}"),
            });
        }
        // Mission 144 (K): a previous session that did not end normally (its last checkpoint is kept)
        if let Some(m) = crate::m144k::startup_check() {
            say!("[M144] {m}");
            message = Some(match message.take() { Some(x) => format!("{x} | {m}"), None => m });
        }
        let baseline = heap_current();
        M96_IDLE_RUST.store(baseline, Relaxed);
        m124_rec(crate::m124::pt::LIST); // Mission 124 (C2): this process's game list (after a restart: the fresh layout)
        crate::m141::ret::FRESH_KIB.store(unsafe { wiiflash_host_largest_block() } / 1024, Relaxed); // Mission 141 (A4)
        loop {
            let choice = if let Some(i) = m141_go.take() {
                Choice::Play(i, true) // Mission 141 (A4): the game the old process was launching
            } else {
            // Mission 88: SWFii's menu is on screen (no game): menu music may play.
            crate::m1161::rmark(6); // Mission 144 (B2)
            crate::music::enter_menu();
            if CLASSIC_LIST.load(Relaxed) {
                selector(&mut games, &mut notes, &mut sel, &mut message)
            } else {
                match gx_browser(&mut games, &mut notes, &mut sel, &mut message) {
                    Some(c) => c,
                    None => {
                        CLASSIC_LIST.store(true, Relaxed);
                        continue;
                    }
                }
            }
            };
            match choice {
                Choice::Switch => continue,
                Choice::Exit => {
                    crate::music::leave_menu(std::time::Duration::from_millis(300));
                    crate::m122::diag_exit("game list"); // Mission 122 (L1, opt-in)
                    return 0u32;
                }
                Choice::Play(i, _) => {
                    // Mission 88: menu music stops before the game loads (its file, decoder and buffers are released;
                    // queued music is dropped), so it can never reach the game, its memory or its CPU time.
                    let released = crate::music::leave_menu(std::time::Duration::from_millis(300));
                    say!("[M88 music] stopped for the game (decoder released: {released})");
                    // Mission 118: a game folder with several .swf files asks for its start file once (remembered).
                    let mut chosen: Option<Game> = None;
                    if games[i].folder.as_ref().is_some_and(|f| f.needs_pick()) {
                        match choose_start_file(&games[i]) {
                            Some(g2) => chosen = Some(g2),
                            None => {
                                message = Some("Launch cancelled".into());
                                continue;
                            }
                        }
                    }
                    // Mission 141 (A4): Auto return: a launch after a direct return checks the memory first; when it
                    // is degraded, SWFii restarts and the new process launches this game at once.
                    // Mission 155 (I1): also before Restart Game and a changed start file, which loaded again without any check.
                    macro_rules! memory_check {
                        () => {
                    if crate::m141::ret::AUTO.load(Relaxed) && crate::m141::ret::GAMES_HERE.load(Relaxed) > 0 {
                        let g0 = chosen.as_ref().unwrap_or(&games[i]);
                        crate::m98::trim(2);
                        let now = (unsafe { wiiflash_host_largest_block() } / 1024) as u64;
                        let need = crate::m141::ret::swf_declared(&g0.path).map(|d| (d + MIN_ENGINE_BYTES as u64) / 1024).unwrap_or(0);
                        let fresh = crate::m141::ret::FRESH_KIB.load(Relaxed) as u64;
                        crate::m141::ret::STATS[0].fetch_add(1, Relaxed);
                        let decided = crate::m141::ret::decide(fresh, now, need, crate::m141::ret::GAMES_HERE.load(Relaxed));
                        // Mission 144 (B, development builds only): force the automatic restart to test the direct-launch path
                        let decided = decided.or_else(|| (crate::m1161::TEST_HOOK && crate::devcfg::marker("m144-test-autorestart.txt"))
                            .then(|| "test: m144-test-autorestart.txt".to_string()));
                        // Mission 142 (G): no automatic restart in a session that started after a restart that froze
                        let decided = decided.filter(|why| !crate::m142::veto_restart(&g0.name, why, &mut |l| say!("{l}")));
                        match decided {
                            None => {
                                crate::m141::ret::STATS[1].fetch_add(1, Relaxed);
                                *crate::m141::ret::LAST.lock().unwrap_or_else(|e| e.into_inner()) =
                                    format!("direct: largest {now} KiB, fresh {fresh} KiB, need {need} KiB");
                            }
                            Some(why) => {
                                say!("[M141] restart before {}: {why}", g0.name);
                                *crate::m141::ret::LAST.lock().unwrap_or_else(|e| e.into_inner()) = format!("restart: {why}");
                                if let Some(h) = BRIDGE_THREAD.lock().unwrap_or_else(|e| e.into_inner()).take() {
                                    let _ = h.join(); // G5: a running diagnostics transfer is finished first
                                }
                                crate::m1162::hold();
                                m124_rec(crate::m124::pt::PLAN);
                                crate::m141::ret::GO.store(true, Relaxed);
                                let note = Some(format!("Memory restart before {}", g0.name));
                                if crate::m155::RESUME.load(Relaxed) {
                                    // Mission 155 (I1): Restart Game keeps the controls in effect across the restart
                                    let p = RESTART_PROFILE.lock().unwrap_or_else(|e| e.into_inner());
                                    let ok = p.as_ref().is_some_and(|(id, p)| gamepad::save_profile(&crate::m155::resume_file(id), p).is_ok());
                                    crate::m155::RESUME.store(ok, Relaxed);
                                }
                                match m116_prepare(&games, i, &note) {
                                    Ok(n) => {
                                        crate::m141::ret::STATS[2].fetch_add(1, Relaxed);
                                        crate::m1161::log_line(&format!("[M141] automatic restart before {}: {why} | plan {n} | {}", g0.name, crate::m141::census::line()));
                                        return 0u32;
                                    }
                                    Err(e) => {
                                        crate::m141::ret::GO.store(false, Relaxed);
                                        crate::m116::cancel();
                                        crate::m1162::reveal();
                                        crate::m141::ret::STATS[3].fetch_add(1, Relaxed);
                                        crate::m1161::log_line(&format!("[M141] automatic restart not possible ({e}); launching directly"));
                                        say!("[M141] restart not possible ({e}); launching directly");
                                    }
                                }
                            }
                        }
                    }
                        };
                    }
                    memory_check!();
                    // Mission 79: a launch from the game list always shows the controller list (A, + and Settings
                    // alike). Mission 59: Restart Game runs play() again for the same game after its full unload;
                    // it keeps the controller just chosen (play(g, false)).
                    // Mission 155 (I1): not asked again when this process was started by Restart Game's memory check
                    let mut outcome = play(chosen.as_ref().unwrap_or(&games[i]), !std::mem::take(&mut m155_resumed));
                    loop {
                        match outcome {
                            Outcome::Restart(m) => {
                                say!("[M59] {m}; loading it again");
                                if crate::m155::RESTART_CHECK.load(Relaxed) {
                                    crate::m141::ret::GAMES_HERE.fetch_add(1, Relaxed);
                                    m144_settle();
                                    crate::m155::RESUME.store(true, Relaxed);
                                    memory_check!();
                                    crate::m155::RESUME.store(false, Relaxed);
                                }
                                outcome = play(chosen.as_ref().unwrap_or(&games[i]), false);
                            }
                            Outcome::ChangeStart => match choose_start_file(chosen.as_ref().unwrap_or(&games[i])) {
                                Some(g2) => {
                                    chosen = Some(g2);
                                    if crate::m155::RESTART_CHECK.load(Relaxed) {
                                        crate::m141::ret::GAMES_HERE.fetch_add(1, Relaxed);
                                        m144_settle();
                                        memory_check!();
                                    }
                                    outcome = play(chosen.as_ref().unwrap_or(&games[i]), true);
                                }
                                None => outcome = Outcome::Selector("Launch cancelled".into()),
                            },
                            o => {
                                outcome = o;
                                break;
                            }
                        }
                    }
                    crate::m141::ret::GAMES_HERE.fetch_add(1, Relaxed); // Mission 141 (A4)
                    m144_settle(); // Mission 144 (A4): play()'s own session-born blocks are gone now: trim + settled reading
                    // the list shows the new start file (the hand-off keeps the selection after a clean restart)
                    if let Some(g2) = chosen.take() {
                        games[i] = g2;
                    }
                    match outcome {
                        Outcome::Restart(_) | Outcome::ChangeStart => unreachable!(),
                        Outcome::Exit => return 0,
                        Outcome::Selector(m) => {
                            message = Some(format!("{m} | idle baseline {} KiB", kib(baseline)));
                            stage(2);
                        }
                        Outcome::LoadFailed(f) => {
                            let m = show_load_failure(&f);
                            message = Some(format!("{m} | idle baseline {} KiB", kib(baseline)));
                            stage(2);
                        }
                    }
                    // Mission 116: the game is closed and unloaded (saves written): restart SWFii from its boot.dol so
                    // the menu and the next game start with the memory of a fresh boot (src/m116.rs, host.c).
                    if crate::m116::RELAUNCH_ON.load(Relaxed) {
                        // G5: a bridge transfer still running is finished first (its thread joined; the restart shuts
                        // the network down)
                        if let Some(h) = BRIDGE_THREAD.lock().unwrap_or_else(|e| e.into_inner()).take() {
                            if BRIDGE_BUSY.load(Relaxed) {
                                crate::m1162::reveal(); // Mission 116.2: this note must be seen
                                page(&["Finishing the diagnostics transfer before returning to the game list ...".to_string()]);
                            }
                            let _ = h.join();
                        }
                        crate::m1162::hold(); // Mission 116.2 (S2): black until the new process shows the game list
                        m124_rec(crate::m124::pt::PLAN); // Mission 124 (C2): just before the restart plan
                        match m116_prepare(&games, sel, &message) {
                            Ok(note) => {
                                say!("[M116] clean restart prepared: {note}");
                                crate::m137::exit::step(14, false, "-"); // Mission 137 (F)
                                crate::m137::exit::step(15, true, "-"); // the last durable line before the hand-off
                                // Mission 124 (C2): on the card before the restart (SD:/wiiflash/restart-log.txt, bounded)
                                crate::m1161::log_line(&format!("[M124] restart plan: {note} | {}", crate::m124::session_lines().join(" | ")));
                                *crate::m124::LAST_PLAN.lock().unwrap_or_else(|e| e.into_inner()) = note;
                                return 0u32;
                            }
                            Err(e) => {
                                crate::m116::cancel();
                                m124_rec(crate::m124::pt::PLAN_FAILED); // Mission 124 (C2)
                                crate::m124::PLAN_FAILS.fetch_add(1, Relaxed);
                                *crate::m124::LAST_PLAN.lock().unwrap_or_else(|e| e.into_inner()) = format!("not possible: {e}");
                                crate::m1161::log_line(&format!("[M124] restart plan not possible: {e} | {}", crate::m124::session_lines().join(" | ")));
                                say!("[M116] clean restart not possible: {e}");
                                message = Some(format!("{} | clean restart not possible: {e}", message.take().unwrap_or_default()));
                            }
                        }
                    }
                }
            }
        }
    });
    let r = match h.map(|h| h.join()) {
        Ok(Ok(r)) => r,
        _ => {
            say!("FAIL: Ruffle thread could not run");
            1
        }
    };
    crate::m137::gx_thread_here(); // Mission 137 (D1): main issues the GX of the end screen / restart hand-off again
    crate::m139::handoff_crumb(1); // Mission 139 (D4): durable, only with a restart plan
    if let Some(m) = mixer {
        audio::end_session();
        audio::stop_mixer_thread();
        let _ = m.join();
        crate::m139::handoff_crumb(2);
        unsafe { wiiflash_host_audio_stop() };
    }
    r
}
