//! PC verification of the interactive player: real Ruffle -> GX backend ->
//! SoftDevice, driven by SIMULATED Wii Remote state through the same
//! `InputState` translation the Wii uses.
//!
//! Usage: player-host-run <file.swf> <frames> <out_dir> <saves_dir> [script]
//! Script: ';'-separated `FRAME:CMD[:ARG]` with commands
//!   move:x,y      pointer at viewport x,y (persists)    leave       pointer off screen
//!   hold:BTN      press and keep a button (A,B,PLUS,MINUS,TWO,UP,DOWN,LEFT,RIGHT)
//!   release:BTN   release it                            press:BTN   hold 2 frames
//!   aim:RRGGBB    move the pointer to the centroid of pixels of exactly that colour
//!   snap          write <out_dir>/<stem>_fNNN.png
//!   tree          write <out_dir>/<stem>_tree_fNNN.txt (Mission 133: display-list dump)
//! Frames advance at the SWF frame rate in simulated time (double-click timing is
//! therefore deterministic).
//!
//! Audio (Mission #5): the player gets the real `WiiAudioBackend` (Ruffle's
//! AudioMixer at 48 kHz stereo). After every frame exactly 48000/fps frames are
//! pulled from the mixer proxy, i.e. what the Wii mixer thread would queue in
//! real time at the SWF's frame rate. WIIFLASH_AUDIO_WAV=<file.wav> writes the
//! captured PCM; a summary is always printed. WIIFLASH_NO_AUDIO=1 disables audio.
//!
//! Recorder (Mission 18), same `recorder` module as the Wii, real-time clock:
//!   WIIFLASH_RECORD=<start frame>:<report dir>   start a capture at that frame
//!   WIIFLASH_RECORD_PACE=1          hold each loop to the SWF frame time (as VSync does)
//!   WIIFLASH_RECORD_CANCEL=<frame>  cancel a running capture at that frame
//!   WIIFLASH_RECORD_LEN_MS=<ms>     other capture length (overhead tests only)
//!   WIIFLASH_RECORD_STOP=<frames>   end the run this many frames after the report
//!   WIIFLASH_RECORD_SNAP=1          write PNGs showing the countdown and confirmation
//!   WIIFLASH_RECORD_NO_OVERLAY=1    no countdown (measures the overlay's own cost)
//!   WIIFLASH_RECORD_DEEP=1          detailed AVM1 recording
//!   WIIFLASH_HOT=1                  detailed counters from the warmup frame, printed at the end
#![feature(alloc_error_hook)]
use std::time::{Duration, Instant};
use wiiflash_gx::soft::SoftDevice;
use wiiflash_memory_player as g;
use wiiflash_memory_player::controls::{BUTTONS, Controls};

fn snap(dev: &SoftDevice, path: &std::path::Path) {
    // Mission 102: harness-only buffers (outside a Wii-budget heap limit when WIIFLASH_M102_LIMIT_EXCL_HARNESS is set)
    g::m102_harness_alloc(|| {
        let w = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut enc = png::Encoder::new(w, dev.w, dev.h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&dev.rgb_bytes()).unwrap();
    });
    println!("snapshot {}", path.display());
}

/// Centroid of the first cluster (within 12 px of the first match, scanning
/// top-left to bottom-right) of pixels of exactly this colour.
fn find_colour(dev: &SoftDevice, rgb: [u8; 3]) -> Option<(f64, f64)> {
    let mut first: Option<(u32, u32)> = None;
    let (mut sx, mut sy, mut n) = (0u64, 0u64, 0u64);
    for y in 0..dev.h {
        for x in 0..dev.w {
            if dev.pixel(x, y) != rgb {
                continue;
            }
            let (fx, fy) = *first.get_or_insert((x, y));
            if x.abs_diff(fx) <= 12 && y.abs_diff(fy) <= 24 {
                sx += x as u64;
                sy += y as u64;
                n += 1;
            }
        }
    }
    (n > 0).then(|| (sx as f64 / n as f64 + 0.5, sy as f64 / n as f64 + 0.5))
}

/// The AA model's vertical filter. Default: what wgx_set_aa uses. "prog" and "int": what M25 and M26 used in those modes.
/// The probe has one centre sample per line, so a filter that blends lines is what it tests only when asked for.
fn set_model_filter(d: &mut SoftDevice, probe: bool) {
    match std::env::var("WIIFLASH_AA_VFILTER").as_deref() {
        Ok("int") => d.aa_vfilter = [8, 8, 10, 12, 10, 8, 8],
        Ok("prog") => d.aa_vfilter = [0, 0, 21, 22, 21, 0, 0],
        // Mission 30, PC model only: seven comma separated numbers, to compare candidates. The Wii build has no such input.
        Ok(list) => {
            let v: Vec<u8> = list.split(',').map(|n| n.trim().parse().expect("WIIFLASH_AA_VFILTER: a number")).collect();
            d.aa_vfilter = <[u8; 7]>::try_from(v).expect("WIIFLASH_AA_VFILTER: seven numbers");
        }
        Err(_) if probe => d.aa_vfilter = [0, 0, 21, 22, 21, 0, 0],
        Err(_) => {}
    }
}

/// Mission 132 (harness only): Wii Remote button 1 ("ONE"), not in the legacy controls table; gamepad index 14.
const M132_ONE_BIT: u32 = 1 << 31;

fn button_bit(name: &str) -> u32 {
    if name.eq_ignore_ascii_case("ONE") {
        return M132_ONE_BIT;
    }
    BUTTONS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).unwrap_or_else(|| panic!("unknown button {name}")).1
}

/// Same as the Wii (src/wii.rs): Ruffle runs on a thread with a 4 MiB stack.
/// WIIFLASH_STACK_MIB overrides it (for investigating deep recursion).
#[cfg(windows)]
mod crash {
    //! Prints a backtrace when the process hits an access violation (PC only).
    use std::ffi::c_void;
    #[repr(C)]
    struct ExceptionRecord {
        code: u32,
        flags: u32,
        next: *mut c_void,
        address: *mut c_void,
        nparams: u32,
        info: [usize; 15],
    }
    #[repr(C)]
    struct Pointers {
        record: *mut ExceptionRecord,
        context: *mut c_void,
    }
    unsafe extern "system" {
        fn AddVectoredExceptionHandler(first: u32, h: unsafe extern "system" fn(*mut Pointers) -> i32) -> *mut c_void;
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn GetCurrentProcess() -> *mut c_void;
        fn GetLastError() -> u32;
        fn GetCurrentThreadStackLimits(low: *mut u64, high: *mut u64);
        fn VirtualQuery(addr: *const c_void, info: *mut [u64; 6], len: usize) -> usize;
    }
    #[link(name = "dbghelp")]
    unsafe extern "system" {
        fn SymInitialize(p: *mut c_void, path: *const u8, invade: i32) -> i32;
        fn SymLoadModuleEx(p: *mut c_void, file: *mut c_void, image: *const u8, module: *const u8, base: u64, size: u32, data: *mut c_void, flags: u32) -> u64;
        fn SymSetOptions(o: u32) -> u32;
        fn SymFromAddr(p: *mut c_void, addr: u64, disp: *mut u64, sym: *mut SymbolInfo) -> i32;
    }
    #[repr(C)]
    struct SymbolInfo {
        size_of_struct: u32,
        type_index: u32,
        reserved: [u64; 2],
        index: u32,
        size: u32,
        mod_base: u64,
        flags: u32,
        value: u64,
        address: u64,
        register: u32,
        scope: u32,
        tag: u32,
        name_len: u32,
        max_name_len: u32,
        name: [u8; 512],
    }
    /// Scan the raw stack at the fault for return addresses inside this exe and
    /// name them (the unwinder cannot start from a non-code fault address).
    unsafe fn scan(ctx: *mut c_void) {
        unsafe {
            let rsp = *(ctx.cast::<u8>().add(0x98) as *const u64);
            let rip = *(ctx.cast::<u8>().add(0xF8) as *const u64);
            let base = GetModuleHandleW(std::ptr::null()) as u64;
            eprintln!("rip {rip:#x} rsp {rsp:#x} exe base {base:#x}");
            let proc_ = GetCurrentProcess();
            // std's backtrace initialises dbghelp (and loads this exe's PDB) on first use
            let _ = format!("{}", std::backtrace::Backtrace::force_capture());
            let ok = SymInitialize(proc_, std::ptr::null(), 1);
            eprintln!("SymInitialize {ok} err {}", GetLastError());
            SymSetOptions(0x2 | 0x4 | 0x10); // UNDNAME | DEFERRED_LOADS | LOAD_LINES
            let exe = std::env::current_exe().unwrap();
            let mut path = exe.to_string_lossy().into_owned().into_bytes();
            path.push(0);
            let lb = SymLoadModuleEx(proc_, std::ptr::null_mut(), path.as_ptr(), std::ptr::null(), base, 0, std::ptr::null_mut(), 0);
            eprintln!("SymLoadModuleEx {lb:#x} err {}", GetLastError());
            let mut shown = 0;
            let (mut lo, mut hi) = (0u64, 0u64);
            GetCurrentThreadStackLimits(&mut lo, &mut hi);
            if rsp < lo || rsp >= hi {
                // not the thread stack (e.g. a stacker segment): use the memory region
                let mut mbi = [0u64; 6];
                VirtualQuery(rsp as *const c_void, &mut mbi, 48);
                hi = mbi[1] + mbi[3]; // AllocationBase.. no: BaseAddress + RegionSize
                hi = mbi[0] + mbi[3];
                eprintln!("rsp outside thread stack {lo:#x}..; region ends {hi:#x}");
            }
            eprintln!("scan {} qwords (stack {lo:#x}..{hi:#x})", (hi.saturating_sub(rsp)) / 8);
            for i in 0..((hi.saturating_sub(rsp)) / 8).min(200_000) {
                let v = *((rsp + i * 8) as *const u64);
                if v < base || v > base + 0x4000_0000 {
                    continue;
                }
                let mut si: SymbolInfo = std::mem::zeroed();
                si.size_of_struct = 88;
                si.max_name_len = 500;
                let mut d = 0u64;
                if SymFromAddr(proc_, v, &mut d, &mut si) == 0 {
                    eprintln!("  [rsp+{:#x}] exe+{:#x} (no symbol, err {})", i * 8, v - base, GetLastError());
                    shown += 1;
                } else {
                    let n = String::from_utf8_lossy(&si.name[..si.name_len.min(500) as usize]).into_owned();
                    eprintln!("  [rsp+{:#x}] {v:#x} {n}+{d:#x}", i * 8);
                    shown += 1;
                    if shown > 60 {
                        break;
                    }
                }
            }
        }
    }
    unsafe extern "system" fn handler(p: *mut Pointers) -> i32 {
        let r = unsafe { &*(*p).record };
        if r.code == 0xC000_0005 {
            eprintln!("ACCESS VIOLATION at {:?} (access {} address {:#x})", r.address, r.info[0], r.info[1]);
            let ctx = unsafe { (*p).context.cast::<u8>() };
            let rip = unsafe { *(ctx.add(0xF8) as *const u64) };
            if r.info[0] == 8 && rip == r.address as u64 {
                // Bad call target (DEP): the return address is at [rsp]; redirect the
                // "call" to a function that unwinds from there with DWARF info.
                eprintln!("ACCESS VIOLATION: call to non-code address {rip:#x}; unwinding from the caller");
                unsafe { *(ctx.add(0xF8) as *mut u64) = bad_call_target as usize as u64 };
                return -1; // EXCEPTION_CONTINUE_EXECUTION
            }
            unsafe { scan((*p).context) };
            std::process::exit(139);
        }
        0 // EXCEPTION_CONTINUE_SEARCH
    }
    extern "C" fn bad_call_target() -> ! {
        eprintln!("{}", std::backtrace::Backtrace::force_capture());
        std::process::exit(139);
    }
    pub fn install() {
        unsafe { AddVectoredExceptionHandler(1, handler) };
    }
}

std::thread_local! { static M115_ARGS: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) }; }

fn main() {
    #[cfg(windows)]
    if std::env::var_os("WIIFLASH_CRASH_TRACE").is_some() {
        crash::install();
    }
    // Mission 58: WIIFLASH_M58_OFF=1 switches off the shape-buffer reuse and the region's adoption of arena moves
    let m58_off = std::env::var_os("WIIFLASH_M58_OFF").is_some();
    // Mission 60: WIIFLASH_M60_OFF=1 = caches drawn on the CPU only (M59)
    if std::env::var_os("WIIFLASH_M60_OFF").is_some() {
        wiiflash_gx::backend::M60_GX_CACHE.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M60 GX cache renders OFF");
    }
    // Mission 61: WIIFLASH_M61_OFF=1 = the M60 filter code and texel conversions
    if std::env::var_os("WIIFLASH_M61_OFF").is_some() {
        wiiflash_gx::filters::M61_FILTERS.store(false, std::sync::atomic::Ordering::Relaxed);
        wiiflash_gx::texels::M61_TILING.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M61 filters OFF");
    }
    // Mission 63: WIIFLASH_M63_OFF=1 = M62 AVM1 behaviour for the M63 changes
    // Mission 66: WIIFLASH_M66_OFF=1 = M65 AVM1 dispatch/Push code paths
    // Mission 67: WIIFLASH_M67_OFF=1 = M66 property lookups
    // Mission 67: WIIFLASH_M67_STAGE_OFF=1 = M66 stage layout for NO_SCALE movies
    if std::env::var_os("WIIFLASH_M67_STAGE_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m67_stage(false);
    }
    // Mission 75: WIIFLASH_M75_OFF=1 = M74 lookups; WIIFLASH_M75_MASK=<hex> selects parts
    if std::env::var_os("WIIFLASH_M75_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m75_fast(false);
    }
    if let Some(mask) = std::env::var("WIIFLASH_M75_MASK").ok().and_then(|m| u32::from_str_radix(&m, 16).ok()) {
        ruffle_core::wiiflash_profile::set_m75_mask(mask);
    }
    // Mission 74: WIIFLASH_M74_OFF=1 = M73 interpreter step
    if std::env::var_os("WIIFLASH_M74_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m74_fast(false);
    }
    // Mission 73: WIIFLASH_M73_OFF=1 = M72 Push
    if std::env::var_os("WIIFLASH_M73_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m73_fast(false);
    }
    if let Some(mask) = std::env::var("WIIFLASH_M73_MASK").ok().and_then(|m| u32::from_str_radix(&m, 16).ok()) {
        ruffle_core::wiiflash_profile::set_m73_mask(mask);
    }
    // Mission 72: WIIFLASH_M72_OFF=1 = M71 number-key lookups
    if std::env::var_os("WIIFLASH_M72_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m72_fast(false);
    }
    if let Some(mask) = std::env::var("WIIFLASH_M72_MASK").ok().and_then(|m| u32::from_str_radix(&m, 16).ok()) {
        ruffle_core::wiiflash_profile::set_m72_mask(mask);
    }
    // Mission 71: WIIFLASH_M71_OFF=1 = M70 property lookups and dispatch
    if std::env::var_os("WIIFLASH_M71_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m71_fast(false);
    }
    if let Some(mask) = std::env::var("WIIFLASH_M71_MASK").ok().and_then(|m| u32::from_str_radix(&m, 16).ok()) {
        ruffle_core::wiiflash_profile::set_m71_mask(mask);
    }
    // Mission 70: WIIFLASH_M70_OFF=1 = M69 handlers for the number/boolean fast paths
    if std::env::var_os("WIIFLASH_M70_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m70_fast(false);
    }
    // Mission 69: WIIFLASH_M69_OFF=1 = M68 GetMember path
    if std::env::var_os("WIIFLASH_M69_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m69_fast(false);
    }
    // Mission 68: WIIFLASH_M68_OFF=1 = M67 property-name hashing
    if std::env::var_os("WIIFLASH_M68_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m68_fast(false);
    }
    if std::env::var_os("WIIFLASH_M67_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m67_fast(false);
    }
    if std::env::var_os("WIIFLASH_M66_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m66_fast(false);
    }
    if std::env::var_os("WIIFLASH_M63_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m63_fast(false);
        println!("M63 OFF");
    }
    // Mission 62: WIIFLASH_M62_OFF=1 = M61 memory behaviour for the M62 changes
    if std::env::var_os("WIIFLASH_M62_OFF").is_some() {
        ruffle_render::shape_utils::WIIFLASH_M62_EXACT.store(false, std::sync::atomic::Ordering::Relaxed);
        swf::read::WIIFLASH_M62_EXACT_RECORDS.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M62 OFF");
    }
    // Mission 90: WIIFLASH_M90_OFF=1 = M89 BitmapData.draw (whole bitmap); WIIFLASH_M90_VERIFY=1 = render every windowed
    // draw both ways and compare (PC test; the M89 result is kept)
    // Mission 116 (R3): WIIFLASH_M116_LAZY_OFF=1 = eager game ABC loading (Ruffle / M115)
    if std::env::var_os("WIIFLASH_M116_LAZY_OFF").is_some() || std::env::var_os("WIIFLASH_M116_OFF").is_some() {
        ruffle_core::WIIFLASH_M116_LAZY_ABC.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M116 lazy ABC OFF");
    }
    // Mission 116 (G10): WIIFLASH_M116_SLAB_OFF=1 = no slab tier for refused requests below 256 B
    if std::env::var_os("WIIFLASH_M116_SLAB_OFF").is_some() || std::env::var_os("WIIFLASH_M116_OFF").is_some() {
        g::dmaregion::set_slab(false);
        println!("M116 slab tier OFF");
    }
    // Mission 116 (G10): WIIFLASH_M116_GC_OFF=1 = no pressure GC
    if std::env::var_os("WIIFLASH_M116_GC_OFF").is_some() || std::env::var_os("WIIFLASH_M116_OFF").is_some() {
        g::m94::M116_GC.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M116 pressure GC OFF");
    }
    // Mission 116 (R15): WIIFLASH_M116_R15_OFF=1 = M115 windowed draw sync (an exact-size copy of the render buffer).
    if std::env::var_os("WIIFLASH_M116_R15_OFF").is_some() || std::env::var_os("WIIFLASH_M116_OFF").is_some() {
        wiiflash_gx::backend::M116_R15.store(false, std::sync::atomic::Ordering::Relaxed);
    }
    if std::env::var_os("WIIFLASH_M90_OFF").is_some() {
        wiiflash_gx::backend::M90_WINDOW.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M90 offscreen window OFF");
    }
    // Mission 91: WIIFLASH_M91_OFF=1 = M90 (AVM2 built-in classes loaded for every movie)
    if std::env::var_os("WIIFLASH_M91_OFF").is_some() {
        ruffle_core::wiiflash_profile::set_m91_lazy_avm2(false);
        println!("M91 lazy AVM2 OFF");
    }
    // Mission 92: WIIFLASH_M92_OFF=1 = M91 (lossless bitmaps decoded with the M91 buffers; a refused glow/shadow
    // filter memory takes the M50 code)
    if std::env::var_os("WIIFLASH_M92_OFF").is_some() {
        ruffle_render::utils::WIIFLASH_M92_LOSSLESS.store(false, std::sync::atomic::Ordering::Relaxed);
        wiiflash_gx::filters::M92_FILTER_MEM.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M92 OFF");
    }
    // Mission 93: WIIFLASH_M93_OFF=1 = M92 (every filtered cache render untiled, filtered and re-tiled)
    if std::env::var_os("WIIFLASH_M93_OFF").is_some() {
        wiiflash_gx::filters::M93_TILED.store(false, std::sync::atomic::Ordering::Relaxed);
        ruffle_core::backend::audio::wiiflash_m93_audio::set(false);
        println!("M93 OFF");
    }
    // Mission 94: WIIFLASH_M94_OFF=1 = M93 memory behaviour; WIIFLASH_M94_OVERFLOW_OFF / WIIFLASH_M94_RESIDENCY_OFF one
    // part; WIIFLASH_M94_FORCE=<frames> evicts every reconstructible texture idle that long, every frame (exactness
    // test: each one is rebuilt at its next draw); WIIFLASH_M94_HEAP_LIMIT_KIB=<n> caps the Rust heap (constrained test).
    {
        use std::sync::atomic::Ordering::Relaxed;
        let on = std::env::var_os("WIIFLASH_M94_OFF").is_none();
        let res = on && std::env::var_os("WIIFLASH_M94_RESIDENCY_OFF").is_none();
        g::dmaregion::set_small_overflow(on && std::env::var_os("WIIFLASH_M94_OVERFLOW_OFF").is_none());
        wiiflash_gx::backend::m94r::ON.store(res, Relaxed);
        ruffle_core::wiiflash_profile::M94_BITMAP_SOURCES.store(res, Relaxed);
        g::m94::ON.store(res, Relaxed);
        if let Some(n) = std::env::var("WIIFLASH_M94_FORCE").ok().and_then(|v| v.parse::<u32>().ok()) {
            wiiflash_gx::backend::m94r::FORCE_IDLE.store(n, Relaxed);
            println!("M94 FORCE: evict every texture idle {n} frames, every frame");
        }
        if let Some(k) = std::env::var("WIIFLASH_M94_HEAP_LIMIT_KIB").ok().and_then(|v| v.parse::<usize>().ok()) {
            g::set_heap_limit(k << 10);
            if std::env::var_os("WIIFLASH_M102_LIMIT_EXCL_HARNESS").is_some() {
                g::M102_EXCL_HARNESS.store(true, Relaxed);
                println!("M102: the heap limit excludes PC-harness buffers");
            }
            if let Some(r) = std::env::var("WIIFLASH_M102_LARGE_RESERVE_KIB").ok().and_then(|v| v.parse::<usize>().ok()) {
                g::M102_LARGE_RESERVE.store(r << 10, Relaxed);
                println!("M102 model: allocations >= 64 KiB keep {r} KiB free under the limit (Wii fragmentation stand-in)");
            }
            if std::env::var_os("WIIFLASH_M95_LIMIT_TRACE").is_some() {
                g::M95_LIMIT_TRACE.store(true, Relaxed);
            }
            if let Some(x) = std::env::var("WIIFLASH_M102_TRACE_EXACT").ok().and_then(|v| v.parse::<usize>().ok()) {
                g::M102_TRACE_EXACT.store(x, Relaxed);
                g::M95_LIMIT_TRACE.store(true, Relaxed);
            }
            println!("M94 heap limit {k} KiB");
        }
        if !on { println!("M94 OFF"); } else if !res { println!("M94 residency OFF"); }
    }
    // Mission 138 (D): allocation fault injection on REAL engine allocations (lib.rs m138_fault). WIIFLASH_M138_MAXBLOCK=<bytes>
    // refuses every larger request (largest-free-block stand-in); WIIFLASH_M138_EXACT=<bytes>[:<times>] refuses that size
    // (default once); WIIFLASH_M138_EVERY=<k>:<min bytes> refuses every k-th request >= min; WIIFLASH_M138_AFTER=<frame>
    // (default 1) arms them from that harness frame. A refusal that ends the program prints "M138 FATAL" + call stack.
    {
        use std::sync::atomic::Ordering::Relaxed;
        use wiiflash_memory_player::m138_fault as f;
        let num = |k: &str| std::env::var(k).ok();
        let mut any = false;
        if let Some(v) = num("WIIFLASH_M138_MAXBLOCK").and_then(|v| v.parse::<usize>().ok()) { f::MAXBLOCK.store(v, Relaxed); any = true; }
        if let Some(v) = num("WIIFLASH_M138_EXACT") {
            let mut it = v.split(':');
            if let Some(n) = it.next().and_then(|s| s.parse::<usize>().ok()) {
                f::EXACT.store(n, Relaxed);
                f::EXACT_LEFT.store(it.next().and_then(|s| s.parse().ok()).unwrap_or(1), Relaxed);
                f::EXACT_ALIGN.store(it.next().and_then(|s| s.parse().ok()).unwrap_or(0), Relaxed); // M139: :align
                any = true;
            }
        }
        if let Some(v) = num("WIIFLASH_M138_EVERY") {
            let mut it = v.split(':');
            if let (Some(k), Some(m)) = (it.next().and_then(|s| s.parse::<u32>().ok()), it.next().and_then(|s| s.parse::<usize>().ok())) {
                f::EVERY.store(k.max(1), Relaxed);
                f::EVERY_MIN.store(m, Relaxed);
                any = true;
            }
        }
        // Mission 144 (J1): WIIFLASH_M144_SITE=<stack text>:<min bytes>[:<times, default 1>[:<skip hits, default 0>]]
        if let Some(v) = num("WIIFLASH_M144_SITE") {
            // the text may contain "::": up to three numeric fields are taken from the right
            let mut p: Vec<&str> = v.split(':').collect();
            let mut nums: Vec<usize> = Vec::new();
            while nums.len() < 3 && p.len() > 1 && let Some(n) = p.last().and_then(|x| x.parse::<usize>().ok()) {
                nums.insert(0, n);
                p.pop();
            }
            let text = p.join(":");
            if let (false, Some(&min)) = (text.is_empty(), nums.first()) {
                *f::SITE.lock().unwrap() = text.clone();
                f::SITE_MIN.store(min, Relaxed);
                f::SITE_LEFT.store(nums.get(1).copied().unwrap_or(1) as u32, Relaxed);
                f::SITE_SKIP.store(nums.get(2).copied().unwrap_or(0) as u32, Relaxed);
                f::SITE_ON.store(true, Relaxed);
                println!("M144 site injection: '{text}' requests >= {min} B, refuse {} after {} hits", f::SITE_LEFT.load(Relaxed), f::SITE_SKIP.load(Relaxed));
                any = true;
            }
        }
        f::AFTER.store(num("WIIFLASH_M138_AFTER").and_then(|v| v.parse().ok()).unwrap_or(1), Relaxed);
        // Mission 148 (E1): large-request census (never refuses)
        if let Some(v) = num("WIIFLASH_M148_BIGLOG").and_then(|v| v.parse::<usize>().ok()) {
            f::BIG_MIN.store(v, Relaxed);
            println!("M148 large-request census: requests >= {v} B");
        }
        if any {
            println!("M138 fault injection: maxblock {} exact {}x{} every {}:{} from frame {}", f::MAXBLOCK.load(Relaxed), f::EXACT.load(Relaxed),
                f::EXACT_LEFT.load(Relaxed), f::EVERY.load(Relaxed), f::EVERY_MIN.load(Relaxed), f::AFTER.load(Relaxed));
            f::install_fatal_hook();
        }
    }
    // Mission 144 (C): WIIFLASH_M144_AVAIL_KIB=<KiB> pins the obtainable-memory reading of the Automatic tile rule
    if let Some(v) = std::env::var("WIIFLASH_M144_AVAIL_KIB").ok().and_then(|v| v.parse::<u32>().ok()) {
        wiiflash_gx::backend::M144_PC_AVAIL_KIB.store(v, std::sync::atomic::Ordering::Relaxed);
        println!("M144 pinned obtainable reading {v} KiB");
    }
    // Mission 95: WIIFLASH_M95_OFF=1 = every M95 change off (M94 behaviour); WIIFLASH_M95_RENDER_OFF = the M60-M94
    // render-to-texture alpha writes of mask stencils (now modelled as the Wii hardware does them).
    {
        use std::sync::atomic::Ordering::Relaxed;
        let on = std::env::var_os("WIIFLASH_M95_OFF").is_none();
        let render = on && std::env::var_os("WIIFLASH_M95_RENDER_OFF").is_none();
        wiiflash_gx::backend::M95_MASK_ALPHA_FIX.store(render, Relaxed);
        wiiflash_gx::backend::M95_CT_ALPHA0_FIX.store(render, Relaxed);
        // WIIFLASH_M95_DECODE_OFF = M94 bitmap decoding (whole RGBA image first; refused reservation -> M91 decoder)
        let decode = on && std::env::var_os("WIIFLASH_M95_DECODE_OFF").is_none();
        if std::env::var_os("WIIFLASH_M95_PC_MODEL_M94").is_some() {
            wiiflash_gx::soft::M95_PC_MODEL_M94.store(true, Relaxed);
            println!("M95 PC model: M60-M94 render-to-texture model (mask stencils never write alpha)");
        }
        ruffle_render::utils::WIIFLASH_M95_DIRECT.store(decode, Relaxed);
        ruffle_render::utils::WIIFLASH_M95_NO_M91_ON_REFUSAL.store(decode, Relaxed);
        if !on { println!("M95 OFF"); } else {
            if !render { println!("M95 render fix OFF"); }
            if !decode { println!("M95 decode OFF"); }
        }
    }
    // Mission 96: WIIFLASH_M96_OFF=1 = every M96 change off (M95 behaviour); _SESSION_OFF (startup warm-up / unload
    // release), _SMALL_OFF (region holds no newlib refusal below 16 KiB), _SUBMIT_OFF (deep copy for the first AA pass).
    {
        use std::sync::atomic::Ordering::Relaxed;
        let on = std::env::var_os("WIIFLASH_M96_OFF").is_none();
        let session = on && std::env::var_os("WIIFLASH_M96_SESSION_OFF").is_none();
        let small = on && std::env::var_os("WIIFLASH_M96_SMALL_OFF").is_none();
        let submit = on && std::env::var_os("WIIFLASH_M96_SUBMIT_OFF").is_none();
        g::m96::set_session(session);
        g::dmaregion::set_tiny(small);
        wiiflash_gx::backend::M96_SUBMIT_REF.store(submit, Relaxed);
        g::m150::read_env(); // Mission 150 (E): before the start-up statics (WARM_NELLY)
        g::m96::warm_up();
        if !on { println!("M96 OFF"); } else {
            if !session { println!("M96 session rules OFF"); }
            if !small { println!("M96 tiny tier OFF"); }
            if !submit { println!("M96 submit by reference OFF"); }
        }
        // Mission 97: WIIFLASH_M97_OFF = every M97 change off (M96); _BITMAP_OFF (bitmaps > 1024 decoded whole, then
        // downscaled). WIIFLASH_M97_BLUR_ON = opt-in tile-order BlurFilter steps (off by default: no PC gain).
        let on97 = std::env::var_os("WIIFLASH_M97_OFF").is_none();
        let bmp = on97 && std::env::var_os("WIIFLASH_M97_BITMAP_OFF").is_none();
        let filt = on97 && std::env::var_os("WIIFLASH_M97_BLUR_ON").is_some();
        wiiflash_gx::backend::m97b::ON.store(bmp, Relaxed);
        wiiflash_gx::filters::M97_TILED_BLUR.store(filt, Relaxed);
        let avm = on97 && std::env::var_os("WIIFLASH_M97_AVM1_OFF").is_none();
        ruffle_core::wiiflash_m97_path::ON.store(avm, Relaxed);
        let grad = on97 && std::env::var_os("WIIFLASH_M97_SHAPE_OFF").is_none();
        wiiflash_gx::texels::M97_GRAD_STOPS.store(grad, Relaxed);
        if !on97 { println!("M97 OFF"); } else {
            if !bmp { println!("M97 streamed downscale OFF"); }
            if filt { println!("M97 tile-order blur ON (opt-in)"); }
            if !avm { println!("M97 path epoch OFF"); }
            if !grad { println!("M97 gradient stop table OFF"); }
        }
        // Mission 98: WIIFLASH_M98_OFF = every M98 change off (M97); _GRADIENT_OFF = every radial texel evaluated.
        // (The session trim and the stack fill are Wii-only: newlib heap / libogc threads.)
        let on98 = std::env::var_os("WIIFLASH_M98_OFF").is_none();
        let sym = on98 && std::env::var_os("WIIFLASH_M98_GRADIENT_OFF").is_none();
        wiiflash_gx::texels::M98_GRAD_SYMMETRY.store(sym, Relaxed);
        if !on98 { println!("M98 OFF"); } else if !sym { println!("M98 gradient octant bake OFF"); }
    }
    if std::env::var_os("WIIFLASH_M90_VERIFY").is_some() {
        wiiflash_gx::backend::M90_VERIFY.store(true, std::sync::atomic::Ordering::Relaxed);
        println!("M90 offscreen window VERIFY");
    }
    // Mission 61: WIIFLASH_M61_FUSED_OFF=1 = M61 kernels without the fused tiled blur (three whole-image steps)
    if std::env::var_os("WIIFLASH_M61_FUSED_OFF").is_some() {
        wiiflash_gx::filters::M61_FUSED.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M61 fused tiled blur OFF");
    }
    // Mission 59: WIIFLASH_M59_OFF=1 = gc-arena's default GC pacing (as M58)
    ruffle_core::WIIFLASH_M59_GC_PACING.store(std::env::var_os("WIIFLASH_M59_OFF").is_none(), std::sync::atomic::Ordering::Relaxed);
    // Mission 103: WIIFLASH_M103_OFF / _CULL_OFF / _SCRATCH_OFF (as m103-off.txt, m103-cull-off.txt, m103-scratch-off.txt).
    {
        use wiiflash_gx::backend::m103s;
        use std::sync::atomic::Ordering::Relaxed as R3;
        m103s::ON.store(std::env::var_os("WIIFLASH_M103_OFF").is_none(), R3);
        m103s::CULL_ON.store(std::env::var_os("WIIFLASH_M103_CULL_OFF").is_none(), R3);
        m103s::SCRATCH_ON.store(std::env::var_os("WIIFLASH_M103_SCRATCH_OFF").is_none(), R3);
        ruffle_core::wiiflash_profile::M103_LAZY_ON.store(m103s::cull_on(), R3);
        m103s::CROP_ON.store(std::env::var_os("WIIFLASH_M103_CROP_OFF").is_none(), R3);
        if !m103s::CROP_ON.load(R3) { println!("M103 crop OFF"); }
        m103s::BIG_ON.store(std::env::var_os("WIIFLASH_M103_BIG_OFF").is_none(), R3);
        if !m103s::BIG_ON.load(R3) { println!("M103 big crops OFF"); }
        // Mission 105: WIIFLASH_M105_OFF / _AVM1_OFF / _TIMER_OFF (as m105-off.txt, m105-avm1-off.txt, m105-timer-off.txt)
        let m105_on = std::env::var_os("WIIFLASH_M105_OFF").is_none();
        ruffle_core::wiiflash_profile::M105_AVM1.store(m105_on && std::env::var_os("WIIFLASH_M105_AVM1_OFF").is_none(), R3);
        ruffle_core::wiiflash_profile::M105_TIMER.store(m105_on && std::env::var_os("WIIFLASH_M105_TIMER_OFF").is_none(), R3);
        // Mission 106: WIIFLASH_M106_OFF = all M106 off (as m106-off.txt); one WIIFLASH_M106_<GROUP>_OFF per group.
        let m106_on = std::env::var_os("WIIFLASH_M106_OFF").is_none();
        if !m106_on { println!("M106 OFF"); }
        let m106 = |g: &str| m106_on && std::env::var_os(format!("WIIFLASH_M106_{g}_OFF")).is_none();
        g::inputrec::M106_REC.store(m106("REC"), R3);
        ruffle_core::string::WIIFLASH_M106_INTSTR.store(m106("AVM1"), R3);
        wiiflash_gx::filters::M106_FILL.store(m106("GLOW"), R3);
        // Mission 107: WIIFLASH_M107_OFF = all M107 off (as m107-off.txt); one WIIFLASH_M107_<GROUP>_OFF per group.
        let m107_on = std::env::var_os("WIIFLASH_M107_OFF").is_none();
        if !m107_on { println!("M107 OFF"); }
        let m107 = |g: &str| m107_on && std::env::var_os(format!("WIIFLASH_M107_{g}_OFF")).is_none();
        wiiflash_gx::filters::M107_GLOW.store(m107("GLOW"), R3);
        g::m107::MEM.store(m107("MEM"), R3);
        ruffle_core::wiiflash_profile::M107_CACHE.store(m107("CACHE"), R3);
        ruffle_core::font::WIIFLASH_M107_FONT.store(m107("FONT"), R3);
        g::inputrec::M107_REC.store(m107("REC"), R3);
        ruffle_core::font::WIIFLASH_M107_VERIFY.store(std::env::var_os("WIIFLASH_M107_VERIFY").is_some(), R3);
        // Mission 108: WIIFLASH_M108_OFF = all M108 off (as m108-off.txt); one WIIFLASH_M108_<GROUP>_OFF per group.
        let m108_on = std::env::var_os("WIIFLASH_M108_OFF").is_none();
        if !m108_on { println!("M108 OFF"); }
        let m108 = |g: &str| m108_on && std::env::var_os(format!("WIIFLASH_M108_{g}_OFF")).is_none();
        g::m108::MEM.store(m108("MEM"), R3);
        wiiflash_gx::backend::m108e::ON.store(m108("EVICT"), R3);
        // Mission 109: WIIFLASH_M109_OFF = all M109 off (as m109-off.txt); one WIIFLASH_M109_<GROUP>_OFF per change;
        // WIIFLASH_M109_VERIFY=1 runs the verify modes (PC only).
        let m109_on = std::env::var_os("WIIFLASH_M109_OFF").is_none();
        if !m109_on { println!("M109 OFF"); }
        let m109 = |g: &str| m109_on && std::env::var_os(format!("WIIFLASH_M109_{g}_OFF")).is_none();
        ruffle_core::wiiflash_m109::CALL.store(m109("CALL"), R3);
        ruffle_core::wiiflash_m109::MEMBER.store(m109("MEMBER"), R3);
        ruffle_core::wiiflash_m109::FUSE.store(m109("FUSE"), R3);
        ruffle_core::wiiflash_m109::TARGET.store(m109("TARGET"), R3);
        ruffle_core::wiiflash_m109::ALLOC.store(m109("ALLOC"), R3);
        ruffle_core::wiiflash_m109::LOCALS.store(m109("LOCALS"), R3);
        ruffle_core::wiiflash_m109::DECODE_PROBE.store(std::env::var_os("WIIFLASH_M109_DECODE_PROBE").is_some(), R3);
        ruffle_core::wiiflash_m109::VERIFY.store(std::env::var_os("WIIFLASH_M109_VERIFY").is_some(), R3);
        // Mission 110: WIIFLASH_M110_OFF = all M110 off (as m110-off.txt); WIIFLASH_M110_OVERLAP_OFF (m110-overlap-off.txt);
        // WIIFLASH_M110_SIM=1: the simulated GPU (frames rasterised at the next sync) + read-set checks + poisoning;
        // WIIFLASH_M110_CHECK=1: checks + poisoning only. The PC device is synchronous: without SIM nothing is in flight.
        let m110_on = std::env::var_os("WIIFLASH_M110_OFF").is_none();
        if !m110_on { println!("M110 OFF"); }
        let m110 = |g: &str| m110_on && std::env::var_os(format!("WIIFLASH_M110_{g}_OFF")).is_none();
        wiiflash_gx::m110::OVERLAP.store(m110("OVERLAP"), R3);
        wiiflash_gx::m110::CHECK.store(std::env::var_os("WIIFLASH_M110_SIM").is_some() || std::env::var_os("WIIFLASH_M110_CHECK").is_some(), R3);
        g::m110::set_switches(m110_on, &m110);
        ruffle_core::wiiflash_m110::GC_DIAG.store(std::env::var_os("WIIFLASH_M110_GC_DIAG").is_some(), R3);
        // Mission 111: WIIFLASH_M111_OFF = all M111 speed changes off (as m111-off.txt); WIIFLASH_M111_<NAME>_OFF per
        // change (HITINIT, HITCACHE, HITSCOPE); WIIFLASH_M111_VERIFY=1 recomputes every cached hitTest bound and counts differences.
        let m111_on = std::env::var_os("WIIFLASH_M111_OFF").is_none();
        if !m111_on { println!("M111 OFF"); }
        let m111 = |g: &str| m111_on && std::env::var_os(format!("WIIFLASH_M111_{g}_OFF")).is_none();
        g::m111::set_switches(m111_on, &m111);
        ruffle_core::wiiflash_m111::VERIFY.store(std::env::var_os("WIIFLASH_M111_VERIFY").is_some(), R3);
        ruffle_core::wiiflash_m111::CHILD_PROBE.store(std::env::var_os("WIIFLASH_M111_CHILD_PROBE").is_some(), R3);
        // Mission 112: WIIFLASH_M112_OFF = all M112 changes off (as m112-off.txt); WIIFLASH_M112_<NAME>_OFF per change
        // (IC, ...); WIIFLASH_M112_VERIFY=1 recomputes every cache hit with the uncached path and counts differences.
        let m112_on = std::env::var_os("WIIFLASH_M112_OFF").is_none();
        if !m112_on { println!("M112 OFF"); }
        let m112 = |g: &str| m112_on && std::env::var_os(format!("WIIFLASH_M112_{g}_OFF")).is_none();
        let m112_opt = |g: &str| m112_on && std::env::var_os(format!("WIIFLASH_M112_{g}_ON")).is_some();
        g::m112::set_switches(m112_on, &m112, &m112_opt);
        ruffle_core::wiiflash_m112::VERIFY.store(std::env::var_os("WIIFLASH_M112_VERIFY").is_some(), R3);
        ruffle_core::wiiflash_m112::STRESS.store(std::env::var_os("WIIFLASH_M112_STRESS").is_some(), R3);
        // Mission 113: WIIFLASH_M113_OFF / WIIFLASH_M113_CLIFF_OFF (as m113-off.txt / m113-cliff-off.txt);
        // WIIFLASH_M113_VERIFY=1 also builds every glyph coverage the Mission 112 way and compares the texels.
        let m113_on = std::env::var_os("WIIFLASH_M113_OFF").is_none();
        let m113 = |g: &str| m113_on && std::env::var_os(format!("WIIFLASH_M113_{g}_OFF")).is_none();
        g::m113::set_switches(m113_on, &m113);
        wiiflash_gx::m113::VERIFY.store(std::env::var_os("WIIFLASH_M113_VERIFY").is_some(), R3);
        println!("M113 cliff fix {}", if wiiflash_gx::m113::on() { "on" } else { "OFF" });
        // Mission 114: WIIFLASH_M114_OFF / _TEXT_OFF (as m114-off.txt / m114-text-off.txt)
        let m114_on = std::env::var_os("WIIFLASH_M114_OFF").is_none();
        let m114 = |g: &str| m114_on && std::env::var_os(format!("WIIFLASH_M114_{g}_OFF")).is_none();
        g::m114::set_switches(m114_on, &m114);
        // Mission 115: WIIFLASH_M115_OFF / _MEM_OFF / _TICK_OFF / _GLYPH_OFF / _READ_OFF (as m115-off.txt / m115-<name>-off.txt)
        let m115_on = std::env::var_os("WIIFLASH_M115_OFF").is_none();
        let m115 = |g: &str| m115_on && std::env::var_os(format!("WIIFLASH_M115_{g}_OFF")).is_none();
        g::m115::set_switches(m115_on, &m115);
        println!("M115 memory {}, tick {}", if g::m115::mem_on() { "on" } else { "OFF" }, if g::m115::TICK.load(R3) { "on" } else { "OFF" });
        // PC experiments only: WIIFLASH_M114_Q (phase quantisation, 0 = bilinear only), WIIFLASH_M114_CACHE_KIB / _ENTRIES
        if let Some(v)=std::env::var("WIIFLASH_M114_Q").ok().and_then(|v|v.parse().ok()) {wiiflash_gx::m114::Q.store(v, R3);}
        // O3 (PC): WIIFLASH_M114_AGAL_DIR = dump every AGAL program there; WIIFLASH_M114_S3D_CW=1 = clockwise front face
        if let Ok(d)=std::env::var("WIIFLASH_M114_AGAL_DIR") {*wiiflash_gx::s3d::AGAL_DIR.lock().unwrap()=Some(d);}
        if std::env::var_os("WIIFLASH_M114_S3D_CW").is_some() {wiiflash_gx::s3d::FRONT_CW.store(true, R3);}
        if let Some(v)=std::env::var("WIIFLASH_M114_CACHE_KIB").ok().and_then(|v|v.parse().ok()) {wiiflash_gx::m114::CACHE_KIB.store(v, R3);}
        if let Some(v)=std::env::var("WIIFLASH_M114_CACHE_ENTRIES").ok().and_then(|v|v.parse().ok()) {wiiflash_gx::m114::CACHE_ENTRIES.store(v, R3);}
        println!("M114 moving text {}, BitmapData buffers on first use {}", if wiiflash_gx::m114::text_on() { "on" } else { "OFF" },
                 if ruffle_core::bitmap::bitmap_data::WIIFLASH_M114_LAZY_FILL.load(R3) { "on" } else { "OFF" });
        // Mission 104: WIIFLASH_M104_OFF / _TILES_OFF (as m104-off.txt, m104-tiles-off.txt)
        wiiflash_gx::backend::m104s::ON.store(std::env::var_os("WIIFLASH_M104_OFF").is_none(), R3);
        // tiles OFF by default (opt-in WIIFLASH_M104_TILES_ON; _TILES_OFF wins)
        wiiflash_gx::backend::m104s::TILES_ON.store(std::env::var_os("WIIFLASH_M104_TILES_ON").is_some() && std::env::var_os("WIIFLASH_M104_TILES_OFF").is_none(), R3);
        if !wiiflash_gx::backend::m104s::ON.load(R3) { println!("M104 OFF"); }
        if wiiflash_gx::backend::m104s::TILES_ON.load(R3) { println!("M104 tiles ON (opt-in)"); }
        // Mission 106: selective tiles by default (WIIFLASH_M106_TILES_OFF = M105; WIIFLASH_M104_TILES_ON = every big image)
        {
            let explicit = std::env::var_os("WIIFLASH_M104_TILES_ON").is_some();
            wiiflash_gx::backend::m104s::TILES_ON.store((explicit || m106("TILES")) && std::env::var_os("WIIFLASH_M104_TILES_OFF").is_none()
                && wiiflash_gx::backend::m104s::ON.load(R3), R3);
            wiiflash_gx::backend::m106t::SELECTIVE.store(!explicit, R3);
            if wiiflash_gx::backend::m104s::TILES_ON.load(R3) { println!("M106 tiles ON ({})", if explicit { "every big image" } else { "selective" }); }
        }
        wiiflash_gx::filters::M104_CMATRIX_FAST.store(wiiflash_gx::backend::m104s::ON.load(R3) && std::env::var_os("WIIFLASH_M104_CACHE_OFF").is_none(), R3);
        if !wiiflash_gx::filters::M104_CMATRIX_FAST.load(R3) { println!("M104 filter fast path OFF"); }
        wiiflash_gx::backend::m104s::BIGCACHE_ON.store(std::env::var_os("WIIFLASH_M104_BIGCACHE_OFF").is_none(), R3);
        if !wiiflash_gx::backend::m104s::BIGCACHE_ON.load(R3) { println!("M104 big-cache fix OFF"); }
        wiiflash_gx::backend::m104s::RETRY_ON.store(std::env::var_os("WIIFLASH_M104_RETRY_OFF").is_none(), R3);
        if !wiiflash_gx::backend::m104s::RETRY_ON.load(R3) { println!("M104 cache retry OFF"); }
        if let Some(n) = std::env::var("WIIFLASH_M104_SIM_CACHE_FAIL").ok().and_then(|s| s.parse::<u32>().ok()) {
            wiiflash_gx::backend::m104s::SIM_FAIL_EVERY.store(n, R3);
            println!("M104 simulated cache-render failure every {n}");
        }
        if !m103s::on() { println!("M103 OFF"); }
        if !m103s::CULL_ON.load(R3) { println!("M103 cull OFF"); }
    }
    // Mission 102: WIIFLASH_M102_OFF=1 = every M102 change off (as m102-off.txt); WIIFLASH_M102_AGE_OFF=1 = no age
    // eviction (as m102-age-off.txt); WIIFLASH_M102_AGE_FRAMES=<n> = idle threshold of an age eviction (test only).
    {
        let on = std::env::var_os("WIIFLASH_M102_OFF").is_none();
        wiiflash_gx::backend::m102s::ON.store(on, std::sync::atomic::Ordering::Relaxed);
        ruffle_core::wiiflash_profile::M102_DEFERRED_ON.store(on, std::sync::atomic::Ordering::Relaxed);
        wiiflash_gx::backend::m102s::AGE_ON.store(std::env::var_os("WIIFLASH_M102_AGE_OFF").is_none(), std::sync::atomic::Ordering::Relaxed);
        // the PC model of the Wii's EFB (render-to-texture) is harness memory too
        let _ = wiiflash_gx::soft::PC_HARNESS.set(|f| g::m102_harness_alloc(|| f()));
        if let Some(n) = std::env::var("WIIFLASH_M102_HEADROOM_KIB").ok().and_then(|v| v.parse::<usize>().ok()) {
            wiiflash_gx::backend::m102s::HEADROOM.store(n << 10, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(n) = std::env::var("WIIFLASH_M102_AGE_FRAMES").ok().and_then(|v| v.parse::<u32>().ok()) {
            wiiflash_gx::backend::m102s::AGE_FRAMES.store(n, std::sync::atomic::Ordering::Relaxed);
        }
    }
    // Mission 100: WIIFLASH_M100_OFF=1 = every M100 change off (as m100-off.txt); WIIFLASH_M100_AVM1_OFF=1 = Push
    // string-literal cache off (as m100-avm1-off.txt). The M100 budget rule only exists on the Wii.
    let m100_off = std::env::var_os("WIIFLASH_M100_OFF").is_some();
    wiiflash_memory_player::m100::ON.store(!m100_off, std::sync::atomic::Ordering::Relaxed);
    ruffle_core::WIIFLASH_M100_AVM1.store(!m100_off && std::env::var_os("WIIFLASH_M100_AVM1_OFF").is_none(), std::sync::atomic::Ordering::Relaxed);
    ruffle_render::tessellator::WIIFLASH_M58_REUSE.store(!m58_off, std::sync::atomic::Ordering::Relaxed);
    // Mission 115: WIIFLASH_M115_MODEL=1 (or "mem1=..,mem2=..,pin1=..,stacks=.." KiB) = the Wii memory model
    // (src/wiimodel.rs): newlib-style malloc over MEM1 then MEM2, GX region at MEM2's top. Replaces M57_PCREGION.
    let m115_model = std::env::var("WIIFLASH_M115_MODEL").ok();
    if let Some(cfg) = &m115_model {
        if std::env::var_os("WIIFLASH_M151R_MODEL_HARNESS_IN").is_some() {
            g::M151R_MODEL_HARNESS_OUT.store(false, std::sync::atomic::Ordering::Relaxed);
            println!("M151R: harness buffers inside the model (pre-M151R behaviour)");
        }
        if let Some(k) = std::env::var("WIIFLASH_M151R_BT_KIB").ok().and_then(|v| v.parse::<usize>().ok()) {
            g::wiimodel::BT_MIN.store(k << 10, std::sync::atomic::Ordering::Relaxed);
        }
        // Mission 151R (PC diagnostic, harness binary only): an infallible allocation the model refused aborts the
        // process; print where it came from first (outside the model) instead of only "memory allocation failed".
        std::alloc::set_alloc_error_hook(|layout| {
            g::m151r_host_scope(|| {
                eprintln!("M151R alloc error: {} B (align {})\n{}", layout.size(), layout.align(), std::backtrace::Backtrace::force_capture());
            });
        });
        let c = g::wiimodel::Config::parse(cfg);
        if g::wiimodel::install(c) {
            g::wiimodel::install_region();
            g::dmaregion::set_adopt(!m58_off);
            println!("M115 model ON: {c:?}");
            println!("{}", g::wiimodel::line());
        } else {
            eprintln!("M115: could not reserve the model arenas");
        }
    }
    // Mission 57: WIIFLASH_M57_PCREGION=<MiB> runs the Wii's GX DMA region code against a simulated arena of that size
    if m115_model.is_some() {
    } else if let Some(m) = std::env::var("WIIFLASH_M57_PCREGION").ok().and_then(|v| v.parse::<usize>().ok()) {
        if !g::dmaregion::install_pc_simulation(m << 20) {
            eprintln!("M57: could not reserve the simulated region arena");
        }
        g::dmaregion::set_adopt(!m58_off);
    }
    // Mission 99: WIIFLASH_M99_OFF / WIIFLASH_M99_GX_OFF = M98 texture rebuilds (no probe, no backoff);
    // WIIFLASH_M99_REBUILD_FAIL_SIM = texture allocations >= 64 KiB inside rebuilds fail (diagnostic).
    wiiflash_gx::backend::m99g::ON.store(std::env::var_os("WIIFLASH_M99_OFF").is_none() && std::env::var_os("WIIFLASH_M99_GX_OFF").is_none(), std::sync::atomic::Ordering::Relaxed);
    wiiflash_gx::device::M99_SIM_FAIL.store(std::env::var_os("WIIFLASH_M99_REBUILD_FAIL_SIM").is_some(), std::sync::atomic::Ordering::Relaxed);
    let mib: usize = std::env::var("WIIFLASH_STACK_MIB").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
    let m99_guard = std::env::var_os("WIIFLASH_M99_OFF").is_none() && std::env::var_os("WIIFLASH_M99_STACK_OFF").is_none();
    let h = std::thread::Builder::new().name("ruffle".into()).stack_size(mib << 20).spawn(move || {
        if m99_guard {
            ruffle_core::wiiflash_profile::m99_stack_guard_install(mib << 20, 192 << 10);
        }
        // Mission 115: WIIFLASH_M115_SEQ=<file> plays several games in one process as the Wii does between menu visits:
        // one line per game "swf<TAB>frames<TAB>script" (script optional); the out/saves arguments are shared.
        // Between games: the Wii's unload steps (src/wii.rs finish_session) and the M98 trim.
        if let Some(v) = std::env::var("WIIFLASH_M140_BT").ok() {
            // Mission 140 (A1): <bytes> or <lo>-<hi>
            let (lo, hi) = v.split_once('-').unwrap_or((&v, &v));
            if let (Ok(lo), Ok(hi)) = (lo.parse::<usize>(), hi.parse::<usize>()) {
                g::m140::bt::SIZE_HI.store(hi, std::sync::atomic::Ordering::Relaxed);
                g::m140::bt::SIZE.store(lo, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if let Ok(seq) = std::env::var("WIIFLASH_M115_SEQ") {
            let a: Vec<String> = std::env::args().collect();
            let text = std::fs::read_to_string(&seq).expect("M115 sequence file");
            for (k, line) in text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).enumerate() {
                let f: Vec<&str> = line.split('\t').collect();
                // Mission 140 (A): the sequence driver's own strings are PC-harness memory (on the Wii the shell's are
                // different and few); in the model heap they pinned pool pages and the heap top across sessions
                let v = g::m102_harness_alloc(|| {
                    let mut v = vec![a[0].clone(), f[0].to_string(), f.get(1).unwrap_or(&"300").to_string(), format!("{}/g{}", a[3], k + 1), a[4].clone()];
                    if let Some(sc) = f.get(2) { v.push(sc.to_string()); }
                    v
                });
                println!("M115 SEQ game {} = {}", k + 1, line);
                M115_ARGS.with(|x| *x.borrow_mut() = Some(v));
                g::m124pool::GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed); // M140 (A1)
                g::m140::session_start();
                let blocks = g::m124pool::GameBlocks::begin(); // Mission 155.1 (B2)
                real_main();
                blocks.end();
                if std::env::var_os("WIIFLASH_M140_OLDSEQ").is_some() {
                    // the M115-M139 sequence driver (for comparisons with earlier model results)
                    g::audio::end_session();
                    g::diag::release();
                    g::m96::session_end();
                } else {
                    // Mission 140 (A): the portable steps of src/wii.rs finish_session after the player is dropped, in
                    // the same order (keep in sync): before M140 the model skipped the shape cache, the kept command
                    // vector, the Stage3D strings and the M124 spare pool pages, which pinned the model heap.
                    g::audio::end_session();
                    ruffle_core::wiiflash_m155::end_session(); // Mission 155.1 (B2)
                    ruffle_core::shape_cache::clear();
                    ruffle_render::commands::wiiflash_m138_release_commands();
                    if g::m124::on(g::m124::SESSION) {
                        wiiflash_gx::s3d::end_session();
                        g::dmaregion::pool_release_spare();
                    }
                    g::diag::release();
                    g::m96::session_end();
                    g::m119::end_session();
                    g::spill::end_session();
                    g::m140::session_end_pool();
                }
                g::wiimodel::trim(1);
                println!("M115 SEQ after unload of game {}: {}", k + 1, g::wiimodel::line());
                println!("{}", g::wiimodel::map_line());
                if std::env::var_os("WIIFLASH_M140_CENSUS").is_some() {
                    println!("{}", g::wiimodel::census_line());
                }
            }
            return;
        }
        real_main()
    }).unwrap();
    if h.join().is_err() {
        std::process::exit(101);
    }
}

fn real_main() {
    let fixed_timer=std::env::var_os("WIIFLASH_BENCH_CLOCK").is_some();
    // Mission 36: A/B switch for the scope-resolution fast path inside one binary (PC only).
    if std::env::var_os("WIIFLASH_M36_OFF").is_some() {ruffle_core::wiiflash_profile::set_m36_scope_fast(false); eprintln!("m36: scope fast path OFF");}
    // Mission 37: A/B switch for the hit-test child skip (PC only), and its verify mode (probe build only).
    // Mission 41: WIIFLASH_M41_NODIRECT=1 selects the M40 cached path (direct mixing off).
    ruffle_core::backend::audio::wiiflash_m41::set_direct(std::env::var_os("WIIFLASH_M41_NODIRECT").is_none());
    ruffle_core::backend::audio::wiiflash_m41::set_fpu(std::env::var_os("WIIFLASH_M41_FPU").is_some());
    if std::env::var_os("WIIFLASH_M40_NOCACHE").is_some() || std::env::var_os("WIIFLASH_M40_CACHE_KIB").is_some() {
        let kib: u32 = std::env::var("WIIFLASH_M40_CACHE_KIB").ok().and_then(|v| v.parse().ok()).unwrap_or(2048);
        ruffle_core::backend::audio::wiiflash_m40::set_cache(std::env::var_os("WIIFLASH_M40_NOCACHE").is_none(), kib * 1024);
        eprintln!("m40: PCM cache {} budget {kib} KiB", if ruffle_core::backend::audio::wiiflash_m40::cache_on() { "ON" } else { "OFF" });
    }
    if std::env::var_os("WIIFLASH_M39_OFF").is_some() {ruffle_core::backend::audio::wiiflash_set_m39_block_mix(false); eprintln!("m39: block mixer OFF (M37 per-frame mixer)");}
    if std::env::var_os("WIIFLASH_M37_OFF").is_some() {ruffle_core::wiiflash_profile::set_m37_hit_skip(false); eprintln!("m37: hit-test child skip OFF");}
    if std::env::var_os("WIIFLASH_M42_OFF").is_some() {ruffle_core::wiiflash_profile::set_m42_hit_bounds(false); eprintln!("m42: single child-bounds pass OFF");}
    if std::env::var_os("WIIFLASH_M44_OFF").is_some() {ruffle_core::wiiflash_profile::set_m44_clip_resolve(false); eprintln!("m44: child-clip scope shortcut OFF");}
    if std::env::var_os("WIIFLASH_M45_OFF").is_some() {wiiflash_gx::backend::M45_LOW_PEAK.store(false, std::sync::atomic::Ordering::Relaxed); eprintln!("m45: low-peak texture uploads OFF");}
    if std::env::var_os("WIIFLASH_M49_OFF").is_some() {wiiflash_gx::backend::M49_RGB_DIRECT.store(false, std::sync::atomic::Ordering::Relaxed); ruffle_render::utils::WIIFLASH_M49_JPEG_ALPHA_IN_PLACE.store(false, std::sync::atomic::Ordering::Relaxed); eprintln!("m49: RGB-direct bitmap registration and in-place JPEG3 alpha OFF");}
    // Mission 52: M52_BIG=1 prints every allocation and free of >= 256 KiB (frame, kind, size, align, Rust heap after,
    // profiler category); M52_BT=<size>[,<size>] adds a short call stack to allocations of exactly those sizes
    // (M52_BT=all: every one). Same allocator configuration as the Wii in the perf build.
    if std::env::var_os("M52_BIG").is_some() {
        fn hook(kind: usize, size: usize, align: usize, cur: usize, cat: usize) {
            std::thread_local! { static IN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
            if IN.with(|g| g.replace(true)) {
                return;
            }
            const K: [&str; 5] = ["?", "alloc", "zeroed", "realloc", "free"];
            let f = wiiflash_memory_player::m45::LOOP.load(std::sync::atomic::Ordering::Relaxed);
            let c = ruffle_core::wiiflash_profile::NAMES.get(cat).copied().unwrap_or("none");
            eprintln!("m52big: f{f} {} {size} a{align} heap {} KiB cat {c}", K[kind % 5], cur / 1024);
            if kind != 4 {
                let bt = std::env::var("M52_BT").unwrap_or_default();
                if bt == "all" || bt.split(',').any(|s| s.trim().parse() == Ok(size)) {
                    let s = std::backtrace::Backtrace::force_capture().to_string();
                    let keep: Vec<&str> = s.lines().filter(|l| !l.contains("at /rustc") && !l.trim_start().starts_with("at ") &&
                        (l.contains("ruffle") || l.contains("wiiflash") || l.contains("gx") || l.contains("swf") || l.contains("jpeg") || l.contains("lyon") || l.contains("png") || l.contains("flate")))
                        .take(24).collect();
                    eprintln!("{}", keep.join("\n"));
                }
            }
            IN.with(|g| g.set(false));
        }
        wiiflash_memory_player::m45::M52_HOOK.store(hook as fn(usize, usize, usize, usize, usize) as usize, std::sync::atomic::Ordering::Relaxed);
        eprintln!("m52: large-allocation log ON");
    }
    // Mission 46 (memory-profiler build): WIIFLASH_TRACE_SIZE=a[,b] prints the call stack of reallocs to those sizes
    // (WIIFLASH_TRACE_MAX of them, default 12).
    #[cfg(feature = "memprof")]
    if let Ok(v) = std::env::var("WIIFLASH_TRACE_SIZE") {
        for (slot, s) in wiiflash_memory_player::memprof::TRACE_SIZE.iter().zip(v.split(',')) {
            slot.store(s.trim().parse().unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
        }
        let max: usize = std::env::var("WIIFLASH_TRACE_MAX").ok().and_then(|v| v.parse().ok()).unwrap_or(12);
        wiiflash_memory_player::memprof::TRACE_LEFT.store(max, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(feature = "hit-probe")]
    if std::env::var_os("WIIFLASH_M37_VERIFY").is_some() {ruffle_core::wiiflash_profile::m37_verify::ON.store(true, std::sync::atomic::Ordering::Relaxed);}
    // Mission 37: hit-test probe (no effect unless built with the hit-probe feature).
    ruffle_core::wiiflash_profile::hit_probe::set(std::env::var("WIIFLASH_HIT_PROBE").ok().and_then(|v|v.parse().ok()).unwrap_or(0),std::env::var("WIIFLASH_HIT_DOUBLE").ok().and_then(|v|v.parse().ok()).unwrap_or(0));
    ruffle_core::wiiflash_profile::set_bench_time(fixed_timer.then_some(0));
    let a: Vec<String> = M115_ARGS.with(|x| x.borrow().clone()).unwrap_or_else(|| std::env::args().collect());
    if a.len() < 5 {
        eprintln!("usage: player-host-run <file.swf> <frames> <out_dir> <saves_dir> [script]");
        std::process::exit(2);
    }
    let path = std::path::Path::new(&a[1]);
    let frames: u32 = a[2].parse().unwrap();
    let out = std::path::Path::new(&a[3]);
    std::fs::create_dir_all(out).unwrap();
    let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
    let m115_every: u32 = std::env::var("WIIFLASH_M115_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut script: Vec<(u32, String, String)> = a
        .get(5)
        .map(|s| {
            s.split(';')
                .filter(|x| !x.trim().is_empty())
                .map(|c| {
                    let mut it = c.trim().splitn(3, ':');
                    let f = it.next().unwrap().parse().expect("frame");
                    (f, it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    script.sort_by_key(|s| s.0);

    g::diag::install(Some(|s| println!("{s}")));
    // Same URL scheme as on the Wii, as if the file were in sd:/wiiflash/games/.
    // Mission 117: WIIFLASH_GAMES_ROOT=<folder> = that folder is SD:/wiiflash/games (the SWF keeps its sub-folder path,
    // so multi-file games and "../" loads behave as on the Wii); default: the SWF's own folder.
    let games_root = std::env::var_os("WIIFLASH_GAMES_ROOT").and_then(|r| std::fs::canonicalize(r).ok());
    let rel = games_root.as_ref().and_then(|r| std::fs::canonicalize(path).ok()?.strip_prefix(r).ok().map(|x| x.to_string_lossy().replace('\\', "/")));
    let url = g::movie_url(&format!("sd:/wiiflash/games/{}", rel.unwrap_or_else(|| path.file_name().unwrap().to_string_lossy().into_owned())));
    // Mission 117: switches from WIIFLASH_M117_* variables; the main SWF of a swfii.txt folder reports its base_url.
    g::m117::read_env();
    g::m133::read_env();
    g::m134::read_env();
    g::m136::read_env();
    g::m137::read_env();
    g::m138::read_env(); // Mission 138 switches
    g::m139::read_env(); // Mission 139 switches
    g::m140::read_env(); // Mission 140 switches
    g::m141::read_env(); // Mission 141 switches
    g::m142::read_env(); // Mission 142 switches
    g::m143::read_env(); // Mission 143 switches
    g::m145::read_env(); // Mission 145 switches
    g::m146::read_env(); // Mission 146 switches
    g::m147::read_env(); // Mission 147 switches
    g::m148::read_env(); // Mission 148 switches
    g::m149::read_env(); // Mission 149 switches
    g::m150::read_env(); // Mission 150 switches
    g::m151::read_env(); // Mission 151 switches
    g::m152::read_env(); // Mission 152 switches
    g::m153::read_env(); // Mission 153 switches
    g::m154::read_env(); // Mission 154 switches
    g::m155::read_env(); // Mission 155 switches
    g::m1551::read_env(); // Mission 155.1 switches
    g::m1552::read_env(); // Mission 155.2 switch
    g::m156::read_env(); // Mission 156 switch
    g::m144::read_env(); // Mission 144 switches
    g::m142::prewarm(); // Mission 142 (A2): lazily made locks made before the game (as on the Wii)
    g::m118::read_env(); // Mission 118 switches (WIIFLASH_M118_*)
    g::m119::read_env(); // Mission 119 switches (WIIFLASH_M119_*)
    g::m120::read_env(); // Mission 120 switches (WIIFLASH_M120_*)
    g::m121::read_env(); // Mission 121 switches (WIIFLASH_M121_*)
    g::m122::read_env(); // Mission 122 switches (WIIFLASH_M122_*)
    g::m123::read_env(); // Mission 123 switches (WIIFLASH_M123_*)
    g::m124::read_env(); // Mission 124 switches (WIIFLASH_M124_*)
    g::m125::read_env(); // Mission 125 switches (WIIFLASH_M125_*)
    g::m126::read_env(); // Mission 126 switches (WIIFLASH_M126_*)
    g::m127::read_env(); // Mission 127 switches (WIIFLASH_M127_*)
    g::m128::read_env(); // Mission 128 switches (WIIFLASH_M128_*)
    g::m129::read_env(); // Mission 129 switches (WIIFLASH_M129_*)
    g::m130::read_env(); // Mission 130 switches (WIIFLASH_M130_*)
    if let Some(f)=std::env::var_os("WIIFLASH_M130_CENSUS") { let f=f.to_string_lossy().to_string(); let d=std::path::Path::new(&f).parent().map(|d|d.to_string_lossy().to_string()).unwrap_or(".".into()); g::m130::read_plan(&f,&d); } // Mission 130
    if std::env::var_os("WIIFLASH_M128_JIT_STATS").is_some() {
        ruffle_core::wiiflash_m128_jit::pcstats::ON.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if std::env::var_os("WIIFLASH_M127_VPROF").is_some() { *wiiflash_gx::s3d::M127_VPROF.lock().unwrap() = Some(Default::default()); }
    #[cfg(feature = "memprof")]
    g::memprof::m120_trace_init();
    println!("{}", g::m120::line());
    println!("{}", g::m121::line());
    println!("{}", g::m122::line());
    println!("{}", g::m123::line());
    let spoof = if g::m117::swfii_txt() {
        let canon = std::fs::canonicalize(path).ok();
        path.parent().and_then(g::gamefolder::read).and_then(|r| r.map_err(|e| println!("M117 swfii.txt ignored: {e}")).ok())
            .filter(|f| std::fs::canonicalize(f.main_path()).ok() == canon).and_then(|f| f.spoof_url)
    } else {
        None
    };
    if let Some(s) = &spoof {
        println!("M117 spoofed movie URL {s}");
    }
    g::m117::set_spoof(spoof.clone());
    let parse_url = spoof.unwrap_or_else(|| url.clone());
    let tp = Instant::now();
    // Mission 34: the Wii's streamed loader (file read in 64 KiB pieces, hashed on the way). M34_SLICE_LOAD=1 uses
    // M32's whole-file read + parse_movie instead, to compare the two loaders alone.
    let (movie, info) = if std::env::var_os("M34_SLICE_LOAD").is_some() {
        let data = {
            let _t = ruffle_core::memtag::scope(ruffle_core::memtag::SWF_LOAD);
            std::fs::read(path).expect("read swf")
        };
        let r = g::parse_movie(&data, parse_url.clone());
        if let Ok(_) = &r { println!("loader: slice (M32), sha256 {}", g::profile_id::sha256(&data)); }
        drop(data); // as on the Wii: only Ruffle's (decompressed) copy stays alive
        match r {
            Ok(x) => x,
            Err(e) => {
                println!("LOAD FAILED: {e}");
                std::process::exit(1);
            }
        }
    } else {
        match g::load_movie_file(path, parse_url.clone(), |_, _| Ok(())) {
            Ok(mut s) => {
                println!("loader: streamed (M34), sha256 {}, file {} B, temporary copy {} B, load heap peak {} KiB",
                         s.sha256, s.info.file_bytes, s.temp_bytes, g::heap_peak() / 1024);
                // Mission 118 (R4): media on demand (only with WIIFLASH_M118_CACHE_DIR; read_env above)
                g::m118::read_env();
                g::m119::read_env();
                if g::spill::ON.load(std::sync::atomic::Ordering::Relaxed) {
                    if let Some(r) = g::m118_media(&mut s.movie, &s.sha256) {
                        println!("M118 media: {} KiB in {} entries (wrote {} reused {}); body {} -> {} KiB {}", r.moved_bytes / 1024,
                                 r.entries, r.wrote_file, r.reused_file, r.body_before / 1024, r.body_after / 1024, r.note);
                    }
                }
                (s.movie, s.info)
            }
            Err((stage, e)) => {
                println!("LOAD FAILED: {stage}: {e}");
                std::process::exit(1);
            }
        }
    };
    let parse_ms = tp.elapsed().as_millis();
    println!(
        "{stem}: SWF v{} {} {}x{} frames={} fps={} compression={} url={url}",
        info.version, if info.as3 { "AVM2" } else { "AVM1" }, info.width, info.height, info.frames, info.fps, info.compression
    );
    // Mission 107: a replay first restores the saves the recording read (O lines) into this run's saves folder.
    if let Ok(f) = std::env::var("WIIFLASH_REPLAY") {
        if let Ok(sc) = g::inputrec::parse(&std::fs::read_to_string(&f).unwrap_or_default()) {
            use ruffle_core::backend::storage::StorageBackend;
            let mut st = g::storage::SdStorage::new(&a[4]);
            for (k, v) in &sc.saves {
                match v { Some(b) => { st.put(k, b); } None => st.remove_key(k) }
            }
            println!("replay: {} recorded save(s) restored", sc.saves.len());
        }
    }
    // Mission 144 (I3): WIIFLASH_M144_SEED_SAVES=<folder>: its *.sol files are copied into this run's (new) saves folder
    // before the game starts (an owner save, e.g. the SM63 castle file; the original is never written)
    if let Ok(d) = std::env::var("WIIFLASH_M144_SEED_SAVES") {
        let mut n = 0;
        for e in std::fs::read_dir(&d).expect("seed saves folder").flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "sol") {
                let _ = std::fs::create_dir_all(&a[4]);
                std::fs::copy(&p, std::path::Path::new(&a[4]).join(p.file_name().unwrap())).expect("seed save copy");
                n += 1;
            }
        }
        println!("M144 seed saves: {n} copied from {d}");
    }
    // Mission 113: WIIFLASH_M113_REPLAY=<file> = the Wii replay code path (src/m113replay.rs; saves in memory).
    let mut m113r=std::env::var("WIIFLASH_M113_REPLAY").ok().map(|f|{
        let r=g::m113replay::from_text(&f,&std::fs::read_to_string(&f).expect("m113 replay file"),&path.file_name().unwrap().to_string_lossy(),None).expect("m113 replay");
        println!("m113 replay: {} ({} Flash frames, {}, {} saves)",r.status(),r.frames_total,r.notes,r.saves.len());r});
    let storage:Box<dyn ruffle_core::backend::storage::StorageBackend>=match m113r.as_ref() {
        Some(r)=>Box::new(r.storage()),
        None=>Box::new(g::storage::SdStorage::new(&a[4])),
    };
    if let Some(r)=m113r.as_mut() {r.begin();}
    // WIIFLASH_STAGE_VIEWPORT=1: render at the SWF's stage size (for comparisons
    // against reference images); default is the Wii's 640x480.
    let custom_view = std::env::var("WIIFLASH_VIEWPORT").ok().and_then(|v| { let (w,h)=v.split_once('x')?; Some((w.parse::<u32>().ok()?.clamp(1,4096),h.parse::<u32>().ok()?.clamp(1,4096))) });
    let (vw, vh) = if let Some(dims)=custom_view { dims } else if std::env::var_os("WIIFLASH_STAGE_VIEWPORT").is_some() {
        (info.width.round().max(1.0) as u32, info.height.round().max(1.0) as u32)
    } else if std::env::var_os("WIIFLASH_WIDESCREEN").is_some() {
        (854,480)
    } else {
        (640, 480)
    };
    let with_audio = std::env::var_os("WIIFLASH_NO_AUDIO").is_none();
    let tb = Instant::now();
    let fs_root = games_root.clone().unwrap_or_else(|| std::fs::canonicalize(path).ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default());
    let dev = g::m102_harness_alloc(|| {
        let _t = ruffle_core::memtag::scope(ruffle_core::memtag::HARNESS);
        // Mission #11: WIIFLASH_WIDESCREEN emulates the Wii 16:9 path (Ruffle gets an
        // 854x480 viewport, GX squeezes it into the 640-wide EFB).
        let probe = std::env::var_os("M25_AA_PROBE").is_some();
        let null_raster = std::env::var_os("M25_NULL_RASTER").is_some();
        if std::env::var_os("WIIFLASH_WIDESCREEN").is_some() {
            let mut d = SoftDevice::new(vw * 640 / 854, vh);
            d.aa_probe = probe;
            d.aa_no_dither = std::env::var_os("M25_AA_NO_DITHER").is_some();
            d.null_raster = null_raster;
            d.x_scale = 640.0 / 854.0;
            d.true_masks = std::env::var_os("WIIFLASH_TRUE_MASKS").is_some();
            set_model_filter(&mut d, probe);
            d
        } else {
            let mut d = SoftDevice::new(vw, vh);
            d.aa_probe = probe;
            d.aa_no_dither = std::env::var_os("M25_AA_NO_DITHER").is_some();
            d.null_raster = null_raster;
            set_model_filter(&mut d, probe);
            d
        }
    });
    let mut dev = dev;
    // Mission 110: the simulated GPU, only with overlap on (m110-overlap-off = the synchronous M109 device).
    if std::env::var_os("WIIFLASH_M110_SIM").is_some() && wiiflash_gx::m110::OVERLAP.load(std::sync::atomic::Ordering::Relaxed) {
        dev.m110_sim = Some(Box::new((Vec::new(), false)));
        println!("M110 SIM: simulated GPU on");
    }
    // The M25_ names survive older test tools, which remove every WIIFLASH_ variable from the environment.
    let forced_aa = std::env::var_os("WIIFLASH_HARDWARE_AA").is_some() || std::env::var_os("M25_FORCE_AA").is_some();
    wiiflash_gx::backend::HARDWARE_AA.store(forced_aa, std::sync::atomic::Ordering::Relaxed);
    if let Some(p) = std::env::var("M30_AA_PRESET").ok().and_then(|v| v.parse::<u8>().ok()) {
        wiiflash_gx::backend::AA_PRESET.store(p, std::sync::atomic::Ordering::Relaxed);
    }
    let adaptive = std::env::var_os("WIIFLASH_ADAPTIVE").is_some();
    wiiflash_gx::backend::ADAPTIVE.store(adaptive, std::sync::atomic::Ordering::Relaxed);
    // Mission 105: per-draw log of big-sheet draw paths (O4)
    if let Some(n)=std::env::var("WIIFLASH_M105_MIN_CHILDREN").ok().and_then(|v|v.parse().ok()) {ruffle_core::wiiflash_profile::M105_MIN_CHILDREN.store(n,std::sync::atomic::Ordering::Relaxed);}
    if std::env::var_os("WIIFLASH_M105_VERIFY").is_some() {ruffle_core::wiiflash_profile::M105_VERIFY.store(true,std::sync::atomic::Ordering::Relaxed);}
    if std::env::var_os("WIIFLASH_M106_VERIFY").is_some() {ruffle_core::string::WIIFLASH_M106_VERIFY.store(true,std::sync::atomic::Ordering::Relaxed);}
    if std::env::var_os("WIIFLASH_M105_BIGLOG").is_some() {wiiflash_gx::backend::m105b::LOG.store(true,std::sync::atomic::Ordering::Relaxed);}
    // Mission 21 experiments.
    if let Some(a) = std::env::var("WIIFLASH_EDGE_AA").ok().and_then(|v| v.parse::<u8>().ok()) {
        wiiflash_gx::backend::EDGE_AA.store(a, std::sync::atomic::Ordering::Relaxed);
    }
    if let Some(s) = std::env::var("WIIFLASH_TESS_SCALE").ok().and_then(|v| v.parse::<f32>().ok()) {
        wiiflash_gx::backend::TESS_SCALE_BITS.store(s.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
    let mut built = g::build_player(
        dev, movie, storage, Some(|s| println!("{s}")), with_audio, &url, "sd:/wiiflash/games", fs_root,
    );
    let build_ms = tb.elapsed().as_millis();
    let (player, proxy) = (built.player.clone(), built.proxy.take());
    let mut pcm: Vec<i16> = Vec::new();
    let mut float_pcm: Vec<f32> = Vec::new();
    let mut mix_us = 0u128;
    let (mut frame_us, mut frame_worst) = (0u128, 0u128);
    let (mut avm_us, mut avm_worst) = (0u128, 0u128);
    let mut steady_avm_us=0u128;
    let mut m109_steady_cycles=0u64;
    let mut host_input_us=0u128;let mut host_input_worst=0u128;
    if std::env::var_os("WIIFLASH_NO_OFFSCREEN").is_some() {
        let mut p = player.lock().unwrap();
        if let Some(b) = g::backend::<SoftDevice>(&mut p) {
            b.offscreen_enabled = false;
        }
        println!("offscreen rendering disabled (WIIFLASH_NO_OFFSCREEN)");
    }
    // Mission #11 glyph edge AA: default as on the Wii (on only for the 16:9 path).
    {
        let a = std::env::var("WIIFLASH_GLYPH_AA_ALPHA").ok().and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(if std::env::var_os("WIIFLASH_WIDESCREEN").is_some() { wiiflash_gx::backend::GLYPH_AA_ALPHA } else { 0 });
        let a = if std::env::var_os("WIIFLASH_NO_GLYPH_AA").is_some() { 0 } else { a };
        wiiflash_gx::backend::GLYPH_AA.store(a, std::sync::atomic::Ordering::Relaxed);
        println!("glyph edge antialiasing alpha {a} (0 = off)");
    }
    wiiflash_gx::backend::GLYPH_EDGE_ONLY.store(std::env::var_os("WIIFLASH_GLYPH_EDGE_ONLY").is_some(),std::sync::atomic::Ordering::Relaxed);
    println!("keyboard-focus initial {}",built.keyboard_focus.focused.load(std::sync::atomic::Ordering::Relaxed));
    // Mission 114 (PC harness only): WIIFLASH_CONTROLS="TWO=S;B=X" overrides the button mapping (controls.txt syntax).
    let mut controls = Controls::default();
    if let Ok(v) = std::env::var("WIIFLASH_CONTROLS") {
        for w in controls.apply(&v.replace(';', "
"), "WIIFLASH_CONTROLS") { println!("controls: {w}"); }
        println!("controls: {}", controls.summary());
    }
    let mem_every: u32 = std::env::var("WIIFLASH_MEM_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut mapped=std::env::var_os("WIIFLASH_LEGACY_INPUT").is_none();
    let mut simulated_pad=false;
    let mut mapped_pointer_present=false;
    let mut profile=g::gamepad::Profile::default();
    let mut pad=g::gamepad::Snapshot{connected:true,..Default::default()};
    let mut mapper=g::gamepad::Mapper::default();
    let mut mux=g::gamepad::EventMux::default();
    let mut usb_keyboard=g::keyboard::Keyboard::default();
    let mut input = g::InputState::default();
    input.log = true;
    let (mut held, mut ptr): (u32, Option<(f64, f64)>) = (0, None);
    let mut releases: Vec<(u32, u32)> = Vec::new();
    let t0 = Instant::now();
    let step = Duration::from_secs_f64(1.0 / info.fps.max(1.0));
    let cpu_profile = std::env::var_os("WIIFLASH_PROFILE").is_some();
    let profile_warmup: u32 = std::env::var("WIIFLASH_PROFILE_WARMUP").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    // Mission 97 (PC profiling only): WIIFLASH_M97_RENDER_EVERY=<n> renders only every n-th frame (and frame 1), so a
    // sampling profiler sees the tick instead of the PC software rasterizer. Pictures and render counters then differ.
    let m97_render_every: u32 = std::env::var("WIIFLASH_M97_RENDER_EVERY").ok().and_then(|s| s.parse().ok()).unwrap_or(1).max(1);
    // Mission 151R (PC diagnostic): WIIFLASH_M151R_SNAP_EVERY=<n> also saves a picture every n-th frame (named like a snap)
    let m151r_snap_every: u32 = std::env::var("WIIFLASH_M151R_SNAP_EVERY").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    ruffle_core::wiiflash_profile::enable(cpu_profile);
    let mut gc_before=player.lock().unwrap().wiiflash_gc_counters();
    let series=std::env::var_os("WIIFLASH_SERIES").is_some();
    // Mission 19: per-frame update times for tail latency (PC benchmark only).
    let frame_times_on=std::env::var_os("WIIFLASH_FRAME_TIMES").is_some();
    let mut frame_times:Vec<u32>=Vec::new();
    let frame_log=std::env::var_os("WIIFLASH_FRAME_LOG").is_some();
    let m156_peak: Option<(u32, u32, usize)> = std::env::var("WIIFLASH_M156_PEAK").ok().and_then(|v| {
        let (r, k) = v.split_once(':').map_or((v.as_str(), 0), |(r, k)| (r, k.parse().unwrap_or(0)));
        let (a, b) = r.split_once('-')?;
        Some((a.parse().ok()?, b.parse().ok()?, k))
    });
    // Mission 90: WIIFLASH_M90_METHODS=<n> prints the n AVM2 methods with the most exclusive time (PC diagnostics).
    let m90_methods: usize = std::env::var("WIIFLASH_M90_METHODS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    ruffle_core::wiiflash_profile::m90_methods::ON.store(m90_methods > 0, std::sync::atomic::Ordering::Relaxed);
    ruffle_core::wiiflash_profile::m125_ops::ON.store(std::env::var_os("WIIFLASH_M125_OPS").is_some(), std::sync::atomic::Ordering::Relaxed); // Mission 125 (E1)
    // Mission 118: WIIFLASH_M118_CENSUS=1 prints the AVM2 objects created per class after each of the first frames.
    let m118_census = std::env::var_os("WIIFLASH_M118_CENSUS").is_some();
    ruffle_core::wiiflash_profile::M118_CENSUS.store(m118_census, std::sync::atomic::Ordering::Relaxed);
    // Mission 118: WIIFLASH_M118_DRAWLOG=<n> prints a memseries line every n AS3 BitmapData.draw calls (PC diagnostics).
    if let Some(n) = std::env::var("WIIFLASH_M118_DRAWLOG").ok().and_then(|v| v.parse::<u32>().ok()).filter(|&n| n > 0) {
        static EVERY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        EVERY.store(n, std::sync::atomic::Ordering::Relaxed);
        let _ = ruffle_core::wiiflash_profile::M118_DRAW_HOOK.set(|c| {
            if c % EVERY.load(std::sync::atomic::Ordering::Relaxed) == 0 {
                print!("draw {c} ");
                mem_series(0);
            }
        });
    }
    // Mission 90: WIIFLASH_TIME_SCALE=<n> makes getTimer run n times faster than real time (emulates an n times slower CPU).
    if let Some(n) = std::env::var("WIIFLASH_TIME_SCALE").ok().and_then(|v| v.parse::<u32>().ok()).filter(|&n| n > 1) {
        ruffle_core::wiiflash_profile::PC_TIME_SCALE.store(n, std::sync::atomic::Ordering::Relaxed);
        println!("m90: getTimer time scale x{n}");
    }
    let m50_frames=std::env::var_os("WIIFLASH_M50_FRAMES").is_some();
    // Mission 50 A/B: WIIFLASH_M50_OFF=1 selects the M49 code paths of every M50 change (same binary).
    if std::env::var_os("WIIFLASH_M50_OFF").is_some() {
        wiiflash_gx::filters::M50_FAST_BLUR.store(false, std::sync::atomic::Ordering::Relaxed);
        wiiflash_gx::soft::M50_SIGN_REJECT.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M50 changes OFF (M49 paths)");
    }
    // Mission 59 (PC research only): run the current GC cycle to completion at these frames and report what it freed.
    // Same collector and semantics as the normal incremental collect_debt; only the timing differs.
    let m59_gc_at: Vec<u32> = std::env::var("WIIFLASH_M59_GC_AT").map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_default();
    let m51_watch: Vec<String> = std::env::var("M51_WATCH").map(|s| s.split('|').map(|x| x.to_string()).collect()).unwrap_or_default();
    let mut m51_last: Vec<String> = Vec::new();
    if !m51_watch.is_empty() {
        println!("m51w paths: {}", m51_watch.join(" | "));
    }
    // Mission 51 A/B: WIIFLASH_M51_OFF=1 selects the M50 one-stage colour transform for premultiplied textures.
    if std::env::var_os("WIIFLASH_M51_OFF").is_some() {
        wiiflash_gx::backend::M51_PREMUL_CT.store(false, std::sync::atomic::Ordering::Relaxed);
        ruffle_core::wiiflash_m51::UNLOAD_KEEPS_LOAD_STATE.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M51 fixes OFF (M50 paths: colour transform, unloadMovie load state)");
    }
    // Separate A/B switches: only the colour-transform fix off, or only the unloadMovie fix off.
    if std::env::var_os("WIIFLASH_M51_CT_OFF").is_some() {
        wiiflash_gx::backend::M51_PREMUL_CT.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M51 colour-transform fix OFF");
    }
    if std::env::var_os("WIIFLASH_M51_UNLOAD_OFF").is_some() {
        ruffle_core::wiiflash_m51::UNLOAD_KEEPS_LOAD_STATE.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M51 unloadMovie fix OFF");
    }
    // Mission 52 A/B: WIIFLASH_M52_OFF=1 selects the M51 memory behaviour (both changes); or one of them alone.
    let m52_all = std::env::var_os("WIIFLASH_M52_OFF").is_some();
    if m52_all || std::env::var_os("WIIFLASH_M52_SCRATCH_OFF").is_some() {
        wiiflash_gx::backend::M52_SCRATCH.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M52 CPU-render buffer reuse OFF");
    }
    if m52_all || std::env::var_os("WIIFLASH_M52_CACHE_OFF").is_some() {
        ruffle_core::wiiflash_m52::CACHE_FREE_BEFORE_RESIZE.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M52 free-before-resize of cache textures OFF");
    }
    // Mission 53 A/B: WIIFLASH_M53_OFF=1 selects the M52 memory behaviour (both changes); or one of them alone.
    let m53_all = std::env::var_os("WIIFLASH_M53_OFF").is_some();
    if m53_all || std::env::var_os("WIIFLASH_M53_INPLACE_OFF").is_some() {
        wiiflash_gx::backend::M53_IN_PLACE.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M53 in-place cache renders OFF");
    }
    if m53_all || std::env::var_os("WIIFLASH_M53_POOL_OFF").is_some() {
        wiiflash_gx::backend::M53_POOL.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M53 cache-texture reuse OFF");
    }
    // Mission 54 A/B: WIIFLASH_M54_OFF=1 = M53 geometry behaviour (no scale sharing, no eviction); or one alone.
    // WIIFLASH_M54_BUDGET_KIB / _MIN_IDLE / _EVERY change the eviction policy (e.g. 0 / 1 / 1 = stress test).
    {
        use std::sync::atomic::Ordering::Relaxed;
        let m54_all = std::env::var_os("WIIFLASH_M54_OFF").is_some();
        if m54_all || std::env::var_os("WIIFLASH_M54_SHARE_OFF").is_some() {
            wiiflash_gx::backend::M54_SHARE.store(false, Relaxed);
            println!("M54 scale-copy sharing OFF");
        }
        if m54_all || std::env::var_os("WIIFLASH_M54_EVICT_OFF").is_some() {
            wiiflash_gx::backend::M54_EVICT.store(false, Relaxed);
            println!("M54 idle geometry eviction OFF");
        }
        let num = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok());
        if let Some(v) = num("WIIFLASH_M54_BUDGET_KIB") { wiiflash_gx::backend::M54_BUDGET.store((v as usize) << 10, Relaxed); }
        if let Some(v) = num("WIIFLASH_M54_MIN_IDLE") { wiiflash_gx::backend::M54_MIN_IDLE.store(v as u32, Relaxed); }
        if let Some(v) = num("WIIFLASH_M54_MORPH_BUDGET_KIB") { wiiflash_gx::backend::M54_MORPH_BUDGET.store((v as usize) << 10, Relaxed); }
        if let Some(v) = num("WIIFLASH_M54_MORPH_MIN_IDLE") { wiiflash_gx::backend::M54_MORPH_MIN_IDLE.store(v as u32, Relaxed); }
        if let Some(v) = num("WIIFLASH_M54_EVERY") { wiiflash_gx::backend::M54_EVERY.store(v.max(1) as u32, Relaxed); }
        println!("M54 policy: share {} evict {} budget {} KiB min idle {} every {}", wiiflash_gx::backend::M54_SHARE.load(Relaxed),
            wiiflash_gx::backend::M54_EVICT.load(Relaxed), wiiflash_gx::backend::M54_BUDGET.load(Relaxed) >> 10,
            wiiflash_gx::backend::M54_MIN_IDLE.load(Relaxed), wiiflash_gx::backend::M54_EVERY.load(Relaxed));
    }
    // Mission 56 A/B: WIIFLASH_M56_OFF=1 = M54 behaviour for the over-1024 zero cache texture.
    if std::env::var_os("WIIFLASH_M56_OFF").is_some() {
        wiiflash_gx::backend::M56_BIG_ZERO.store(false, std::sync::atomic::Ordering::Relaxed);
        wiiflash_gx::soft::M56_SPAN.store(false, std::sync::atomic::Ordering::Relaxed);
        wiiflash_gx::soft::M56_ROUND.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M56 big zero texture, row spans and colour rounding OFF");
    }
    if std::env::var_os("WIIFLASH_M56_SPAN_OFF").is_some() {
        wiiflash_gx::soft::M56_SPAN.store(false, std::sync::atomic::Ordering::Relaxed);
        println!("M56 row spans OFF");
    }
    let mut m50_prev=[0u64;10];
    let mut m54_allocs_prev = 0usize;
    // Mission 54 (PC only): M54_SERIES=1 prints the geometry census every census period:
    // "m54s <frame> vtx <KiB> tex <KiB> heap <KiB> | <M54 geometry stats lines>".
    let m54_series = std::env::var_os("M54_SERIES").is_some();
    let mut m54_last_census = 0u64;
    // Mission 54 (PC only): M54_EV=<min bytes> M54_EV_FILE=<path> writes every allocation / free / realloc of at least
    // that size: "<frame> <kind> <ptr> <size> <old ptr> <old size>" (kind 1 alloc 2 zeroed 3 realloc 4 free).
    if let (Some(min), Some(path)) = (std::env::var("M54_EV").ok().and_then(|v| v.parse::<usize>().ok()), std::env::var_os("M54_EV_FILE")) {
        use std::io::Write;
        static OUT: std::sync::Mutex<Option<std::io::BufWriter<std::fs::File>>> = std::sync::Mutex::new(None);
        *OUT.lock().unwrap() = Some(std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&path).expect("M54_EV_FILE")));
        fn hook(kind: usize, p: usize, size: usize, q: usize, old: usize) {
            std::thread_local! { static IN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
            if IN.with(|g| g.replace(true)) {
                return;
            }
            if let Ok(mut g) = OUT.try_lock() {
                if let Some(w) = g.as_mut() {
                    let f = wiiflash_memory_player::m45::LOOP.load(std::sync::atomic::Ordering::Relaxed);
                    // Mission 55: + gx memtag, core memtag, profiler scope, GX site (attribution)
                    let (gt, ct) = (wiiflash_gx::memtag::current(), ruffle_core::memtag::current());
                    let sc = ruffle_core::wiiflash_profile::CURRENT.load(std::sync::atomic::Ordering::Relaxed);
                    let st = 0u8; // Mission 57: renderer site tags only in the attribution build (research/attr-m57-sources)
                    let _ = writeln!(w, "{f} {} {p:x} {size} {q:x} {old} {gt} {ct} {sc} {st} {}", kind & 0xff, kind >> 8);
                }
            }
            // Mission 100 (PC only): M54_EV_BT=<size>[,<size>] M54_EV_BT_FROM=<frame> prints the call stack of the first
            // M54_EV_BT_N (default 3) allocations / reallocs to each listed size from that frame on (allocation-site search).
            if kind & 0xff != 4 {
                static BT: std::sync::OnceLock<(Vec<usize>, usize, usize)> = std::sync::OnceLock::new();
                static LEFT: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
                let (sizes, from, n) = BT.get_or_init(|| {
                    let v: Vec<usize> = std::env::var("M54_EV_BT").unwrap_or_default().split(',').filter_map(|s| s.trim().parse().ok()).collect();
                    let from = std::env::var("M54_EV_BT_FROM").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let n = std::env::var("M54_EV_BT_N").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
                    (v, from, n)
                });
                if let Some(i) = sizes.iter().position(|&s| s == size) {
                    let f = wiiflash_memory_player::m45::LOOP.load(std::sync::atomic::Ordering::Relaxed);
                    if f >= *from {
                        let mut left = LEFT.lock().unwrap();
                        if left.len() < sizes.len() { left.resize(sizes.len(), *n); }
                        if left[i] > 0 {
                            left[i] -= 1;
                            drop(left);
                            let s = std::backtrace::Backtrace::force_capture().to_string();
                            let keep: Vec<&str> = s.lines().filter(|l| !l.trim_start().starts_with("at ") && !l.contains("backtrace") && !l.contains("m54_ev") && !l.contains("main::hook"))
                                .take(18).collect();
                            eprintln!("m100bt: f{f} kind {} size {size} old {old}
{}", kind & 0xff, keep.join("
"));
                        }
                    }
                }
            }
            IN.with(|g| g.set(false));
        }
        wiiflash_memory_player::m45::M54_EV_HOOK.store(hook as fn(usize, usize, usize, usize, usize) as usize, std::sync::atomic::Ordering::Relaxed);
        wiiflash_memory_player::m45::M54_EV_MIN.store(min, std::sync::atomic::Ordering::Relaxed);
        println!("m54: allocation event log ON (>= {min} B)");
        fn flush() {
            if let Ok(mut g) = OUT.lock() {
                if let Some(w) = g.as_mut() {
                    let _ = w.flush();
                }
            }
        }
        M54_EV_FLUSH_FN.store(flush as fn() as usize, std::sync::atomic::Ordering::Relaxed);
    }
    // Mission 125 (F1, PC only): WIIFLASH_M125_BIG=<min bytes> keeps a table of every live block of at least that size
    // with the call stack that made it (captured unresolved, resolved only when printed) and prints it, largest first,
    // at every "snap" step and at the end ("m125big" lines). Not with M54_EV (one allocation hook).
    if std::env::var_os("M54_EV").is_none() {
        if let Some(min) = std::env::var("WIIFLASH_M125_BIG").ok().and_then(|v| v.parse::<usize>().ok()) {
            fn hook(kind: usize, p: usize, size: usize, q: usize, _old: usize) {
                if M125_BIG_IN.with(|g| g.replace(true)) {
                    return;
                }
                let min = wiiflash_memory_player::m45::M54_EV_MIN.load(std::sync::atomic::Ordering::Relaxed);
                let f = wiiflash_memory_player::m45::LOOP.load(std::sync::atomic::Ordering::Relaxed);
                if let Ok(mut g) = M125_BIG.lock() {
                    let t = g.get_or_insert_with(std::collections::HashMap::new);
                    let tags = (wiiflash_gx::memtag::current(), ruffle_core::memtag::current());
                    match kind & 0xff {
                        4 => {
                            t.remove(&q);
                        }
                        3 => {
                            // a realloc keeps the stack of the block's first allocation
                            let prev = t.remove(&q);
                            if size >= min {
                                let e = match prev {
                                    Some(mut e) => {
                                        e.0 = size;
                                        e
                                    }
                                    None => (size, f, tags, std::backtrace::Backtrace::force_capture()),
                                };
                                t.insert(p, e);
                            }
                        }
                        _ => {
                            t.insert(p, (size, f, tags, std::backtrace::Backtrace::force_capture()));
                        }
                    }
                }
                M125_BIG_IN.with(|g| g.set(false));
            }
            wiiflash_memory_player::m45::M54_EV_HOOK.store(hook as fn(usize, usize, usize, usize, usize) as usize, std::sync::atomic::Ordering::Relaxed);
            wiiflash_memory_player::m45::M54_EV_MIN.store(min, std::sync::atomic::Ordering::Relaxed);
            println!("m125big: live table of blocks >= {min} B ON");
        }
    }
    let (mut series_avm,mut series_render)=(0u128,0u128);
    let mut m93_prev: (u32, u32) = { let (pu, pn) = wiiflash_gx::m92_phase::snapshot(); (pu[wiiflash_gx::m92_phase::SUBMIT], pn[wiiflash_gx::m92_phase::CACHE]) };
    // Mission 144 (J): sized before the loop (harness-only data): injected refusals must reach engine allocations, not this
    // Mission 151R (H2): ...and outside the M115 model (200,001 x 12 B = 2.3 MiB of harness data sat inside the
    // modelled Wii heap in every control-mode session; the end report's clone of it aborted one FPAW2 replay)
    let mut m93_frames: Vec<(u32, u32, u32)> = g::m102_harness_alloc(|| Vec::with_capacity(frames as usize + 1));
    // Mission 94: the same pressure controller as the Wii loop (avail = heap budget minus use when a budget is set)
    let m102_census_at: Vec<u32> = std::env::var("WIIFLASH_M102_CENSUS_AT").ok()
        .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_default();
    let m102_census_age: u64 = std::env::var("WIIFLASH_M102_CENSUS_AGE").ok().and_then(|v| v.parse().ok()).unwrap_or(90);
    let m102_census_rows = std::env::var_os("WIIFLASH_M102_CENSUS_ROWS").is_some();
    let mut m94_pressure = g::m94::Pressure::new();
    let mut m94_check = 0u32;
    let (mut m94_us, mut m94_worst) = (0u128, 0u128);
    // Mission 94: render-call time (Ruffle walk + submit), whole run, and the shape re-parse counter before each render
    let mut m94_render_us = 0u128;
    let mut m94_rp_render = 0u32;
    let rec_cfg:Option<(u32,std::path::PathBuf)>=std::env::var("WIIFLASH_RECORD").ok().and_then(|v|{let (s,d)=v.split_once(':')?;Some((s.parse().ok()?,d.into()))});
    let rec_cancel:Option<u32>=std::env::var("WIIFLASH_RECORD_CANCEL").ok().and_then(|v|v.parse().ok());
    let rec_len:Option<u64>=std::env::var("WIIFLASH_RECORD_LEN_MS").ok().and_then(|v|v.parse().ok());
    let rec_stop:Option<u32>=std::env::var("WIIFLASH_RECORD_STOP").ok().and_then(|v|v.parse().ok());
    let rec_pace=std::env::var_os("WIIFLASH_RECORD_PACE").is_some();
    let rec_snap=std::env::var_os("WIIFLASH_RECORD_SNAP").is_some();
    let mut rec:Option<g::recorder::Recorder>=None;
    let mut rec_label=0u64;
    let mut rec_started_at=0u32;
    let mut rec_end_at:Option<u32>=None;
    let mut rec_snap_at:Option<u32>=None;
    // Mission 105: input record (WIIFLASH_INPUTREC=<file>) / replay (WIIFLASH_REPLAY=<file>) of the Wii's format
    // (src/inputrec.rs). A replay drives the player only from the file: one harness frame = one recorded tick.
    let mut m105_rec=std::env::var("WIIFLASH_INPUTREC").ok().map(|f|{
        let h=format!("swf={} w={vw} h={vh} fps={} utc_us={} build=PC",path.file_name().unwrap().to_string_lossy().replace(' ',"%20"),info.fps,
            std::env::var("WIIFLASH_FIXED_UTC_MICROS").unwrap_or_default());
        g::inputrec::InputRec::start(&f,&h).expect("input recording")});
    let mut m105_replay=std::env::var("WIIFLASH_REPLAY").ok().map(|f|{
        let sc=g::inputrec::parse(&std::fs::read_to_string(&f).expect("replay file")).expect("replay format");
        println!("replay: {} steps, seed {:?}, {} preload caps, {} bad lines, end {:?}; header {}",sc.steps.len(),sc.seed,sc.caps.len(),sc.bad_lines,sc.ended,sc.header);
        if !sc.header.contains(&format!(" w={vw} ")) {println!("replay: WARNING the recording's stage size differs: {}",sc.header);}
        ruffle_core::wiiflash_inputlog::set_replay(sc.seed,sc.caps.clone());
        (std::collections::VecDeque::from(sc.steps),g::inputrec::key_table(),0usize)
    });
    // Mission 150 (D, PC only): WIIFLASH_M150_PRELOAD_BPF=<bytes> = the Wii's slow streamed preload: each run_frame
    // preloads at most <bytes> more of the movie (the M105 preload caps, without a recording), so a game's own loading
    // screen runs for as many frames as on the Wii (beta 1.49 Raze 3: about half of its 22.8 MB after 2,400 play loops).
    if m105_replay.is_none() {
        if let Some(n) = std::env::var("WIIFLASH_M150_PRELOAD_BPF").ok().and_then(|v| v.parse::<u32>().ok()).filter(|n| *n > 0) {
            let caps: Vec<u32> = g::m102_harness_alloc(|| (1..=(256u32 << 20) / n).map(|k| k * n).collect());
            println!("M150 preload: {} bytes per frame ({} caps)", n, caps.len());
            ruffle_core::wiiflash_inputlog::set_replay(None, caps);
        }
    }
    // Mission 127: WIIFLASH_SEED=<n> fixes the Math.random seed (same code path as a replay's S line) so control-mode
    // runs of the gameplay framework repeat exactly. A recording made meanwhile stores the seed in its S line.
    if m105_replay.is_none() {
        if let Some(seed) = std::env::var("WIIFLASH_SEED").ok().and_then(|v| v.parse::<u32>().ok()) {
            ruffle_core::wiiflash_inputlog::set_replay(Some(seed), Vec::new());
            println!("seed fixed: {seed}");
        }
    }
    // Mission 127 (A2): WIIFLASH_CONTROL=1 = interactive control for the host gameplay framework
    // (the gameplay-tests framework, not part of this repository). Whenever the run budget is used up the harness prints "ctl ready <frame>" and reads
    // commands from stdin: "run N" (advance N frames), "hold K" / "release K" / "press K" / "move x,y" / "preset n" /
    // "snap" (queued for the next frame exactly as script steps), "quit" (end the run normally: saves stay on disk).
    // Development tool only (harness binary; the Wii build has no such code).
    let m127_ctl = std::env::var_os("WIIFLASH_CONTROL").is_some();
    let mut m127_budget: u32 = 0;
    // Mission 151R (D1, PC model fixture): WIIFLASH_M151R_FRAG=<frame>,<free KiB>,<largest KiB> fragments the model heap
    let m151r_frag: Option<(u32, usize, usize)> = std::env::var("WIIFLASH_M151R_FRAG").ok().and_then(|v| {
        let a: Vec<usize> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (a.len() == 3).then(|| (a[0] as u32, a[1], a[2]))
    });
    'frames: for f in 1..=frames {
        if let Some((at, fk, lk)) = m151r_frag && f as u64 == at as u64 {
            let r = g::wiimodel::m151r_fragment(fk, lk);
            println!("{r}");
        }
        if m127_ctl && m127_budget == 0 {
            use std::io::BufRead;
            println!("ctl ready {f}");
            let stdin = std::io::stdin();
            let mut line = String::new();
            loop {
                line.clear();
                if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
                    break 'frames;
                }
                let t = line.trim();
                let (cmd, arg) = t.split_once(' ').unwrap_or((t, ""));
                match cmd {
                    "run" => {
                        m127_budget = arg.trim().parse().unwrap_or(1).max(1);
                        break;
                    }
                    "quit" => break 'frames,
                    "census" => {
                        // Mission 144 (I3): the Wii checkpoint's text census (m144-textdump.txt), for PC/Wii comparison
                        let mut p = player.lock().unwrap();
                        for l in p.wiiflash_m144_text_census() {
                            println!("ctl text {l}");
                        }
                        let caches = p.wiiflash_m144_text_caches();
                        if let Some(b) = g::backend::<SoftDevice>(&mut p) {
                            for (label, h, dirty) in caches.iter().take(24) {
                                println!("ctl text text cache {label} | dirty {dirty}");
                                for l in b.m144_cache_art(h).unwrap_or_default() { println!("ctl text {l}"); }
                            }
                        }
                        println!("ctl texts end");
                    }
                    // Mission 156: read-only AVM2 object look (core wiiflash_m156_probe)
                    "o2find" | "o2obj" | "o2get" => {
                        let arg = arg.trim_end_matches(['\r', '\n']).to_string();
                        let v = g::m102_harness_alloc(|| player.lock().unwrap().mutate_with_update_context(|c| match cmd {
                            "o2find" => ruffle_core::wiiflash_m156_probe::find(c, &arg),
                            "o2obj" => ruffle_core::wiiflash_m156_probe::obj(c, &arg),
                            _ => ruffle_core::wiiflash_m156_probe::get(c, &arg),
                        }));
                        for l in v { println!("ctl text o2\t{l}"); }
                        println!("ctl texts end");
                    }
                    "texts" => {
                        // read-only: visible text fields (Player::wiiflash_visible_texts), one line each
                        for (n, t) in player.lock().unwrap().wiiflash_visible_texts() {
                            println!("ctl text {n}\t{}", t.replace('\r', "\\n").replace('\n', "\\n"));
                        }
                        println!("ctl texts end");
                    }
                    // Mission 133: also USB keyboard keys (usbdown/usbup HID[,mods]), a display-list dump (tree), the pause
                    // menu round trip (menu) and a saved-profile load (profile-load)
                    "hold" | "release" | "press" | "move" | "preset" | "choice" | "snap" | "leave" | "usbdown" | "usbup" | "tree" | "menu" | "debugmove" => {
                        g::m102_harness_alloc(|| script.push((f, cmd.to_string(), arg.trim().to_string()))); // M151R (H2): outside the model
                    }
                    "" => {}
                    other => println!("ctl error unknown command {other}"),
                }
            }
        }
        if m127_ctl {
            m127_budget -= 1;
        }
        #[cfg(windows)]
        g::m101_trace::frame(f); // Mission 101: SWF body page trace (only with WIIFLASH_M101_TRACE)
        #[cfg(feature = "child-probe")]
        ruffle_core::wiiflash_profile::child_probe::frame();
        let loop_start=Instant::now();
        if let Some((start,_))=&rec_cfg {
            if f==*start {
                let mut meta=g::recorder::Meta::new(&path.file_name().unwrap().to_string_lossy(),&info,"PC harness, software renderer (NOT Wii timing)");
                meta.audio_enabled=with_audio;
                meta.cpu_profile_was_on=cpu_profile;
                match g::recorder::Recorder::try_new(meta) {
                    Ok(mut r)=>{
                        if let Some(ms)=rec_len {r.set_length(Duration::from_millis(ms));}
                        if std::env::var_os("WIIFLASH_RECORD_DEEP").is_some() {r.set_deep();}
                        let mut p=player.lock().unwrap();
                        ruffle_core::wiiflash_profile::enable(true);
                        let fresh=ruffle_core::wiiflash_profile::snapshot(false);
                        let probe=g::recorder::probe::<SoftDevice>(&mut p);
                        println!("recorder: armed at frame {f}; heap {} KiB; {} KiB reserved",g::kib(g::heap_current()),r.reserved_bytes()/1024);
                        r.start(Instant::now(),probe,fresh);
                        rec=Some(r);rec_started_at=f;
                    }
                    Err(e)=>println!("recorder: cannot record: {e}"),
                }
            }
        }
        if rec_cancel==Some(f)&&rec.take().is_some() {
            ruffle_core::wiiflash_profile::enable(cpu_profile);
            let mut p=player.lock().unwrap();
            if let Some(b)=g::backend::<SoftDevice>(&mut p) {b.overlay.clear();}
            println!("recorder: cancelled at frame {f}; heap {} KiB",g::kib(g::heap_current()));
        }
        if fixed_timer {ruffle_core::wiiflash_profile::set_bench_time(Some((((f-1)as f64*1000.0/info.fps.max(1.0)).round())as u32));}
        #[cfg(feature="gc-types")]
        if f==profile_warmup+1{gc_arena::metrics::type_counts::reset();}
        #[cfg(feature="gc-origins")]
        if f==profile_warmup+1{gc_arena::metrics::origin_counts::reset();}
        if f == profile_warmup + 1 {
            let _ = ruffle_core::wiiflash_profile::m106_gc::take(); // Mission 106: GC per update from the warmup frame
            if std::env::var_os("WIIFLASH_HOT").is_some() {ruffle_core::wiiflash_profile::hot_enable(true);}
            #[cfg(feature = "child-probe")]
            if let Some(m) = std::env::var("WIIFLASH_CHILD_PROBE").ok().and_then(|v| v.parse().ok()) {ruffle_core::wiiflash_profile::child_probe::set_mode(m);}
            let _ = ruffle_core::wiiflash_profile::snapshot(true);
            gc_before=player.lock().unwrap().wiiflash_gc_counters();
            if let Some(r)=rec.as_mut() {r.profile_window_reset(ruffle_core::wiiflash_profile::snapshot(false));}
        }
        let mut p = player.lock().unwrap();
        let input_start=Instant::now();
        let input_scope=ruffle_core::wiiflash_profile::scope(ruffle_core::wiiflash_profile::INPUT);
        for (when, b) in releases.iter() {
            if *when == f {
                held &= !b;
            }
        }
        for (_, cmd, arg) in script.iter().filter(|s| s.0 == f) {
            match cmd.as_str() {
                "usbdown" | "usbup" => {
                    let args:Vec<u16>=arg.split(',').map(|s|s.parse().unwrap()).collect();
                    let kind=if cmd=="usbdown" {2}else{3};
                    usb_keyboard.external_mods=mux.modifiers_except(1);
                    usb_keyboard.event(kind,args[0] as u8,*args.get(1).unwrap_or(&0),*args.get(2).unwrap_or(&0),Instant::now(),|e|mux.event(1,e,|e|{p.handle_event(e);}));
                }
                "usb-disconnect"=>usb_keyboard.release_all(|e|mux.event(1,e,|e|{p.handle_event(e);})),
                "tap"=>{
                    let (code,shift)=arg.split_once(',').unwrap_or((arg,"0"));
                    g::keyboard::tap(code.parse().unwrap(),shift=="1",|e|mux.event(2,e,|e|{p.handle_event(e);}));
                }

                "preset"=>{mapper.release(|e|mux.event(0,e,|e|{p.handle_event(e);}));profile.set_preset(arg.parse().unwrap());mapped=true;},
                // Mission 132: a controller list entry's built-in defaults (menu::choice_defaults), as a game launched with
                // that entry and no saved profile gets them: vertical | horizontal | classic | gamecube | usb.
                "choice"=>{mapper.release(|e|mux.event(0,e,|e|{p.handle_event(e);}));let c=match arg.as_str() {"horizontal"=>g::menu::Choice::RemoteHorizontal,"classic"=>g::menu::Choice::ProController,"gamecube"=>g::menu::Choice::GameCube,"usb"=>g::menu::Choice::UsbKeyboard,_=>g::menu::Choice::RemoteVertical};g::menu::choice_defaults(&mut profile,c);profile.layout=c.layout();mapped=true;},
                "bind"=>{let n:Vec<u16>=arg.split(',').map(|s|s.parse().unwrap()).collect();mapper.release(|e|mux.event(0,e,|e|{p.handle_event(e);}));profile.map[n[0]as usize]=g::gamepad::Binding{keys:[n[1]as u8,n[2]as u8,n[3]as u8,n[4]as u8],mouse:n[5]as u8};},
                "pad"=>{simulated_pad=true;let n:Vec<f32>=arg.split(',').map(|s|s.parse().unwrap()).collect();pad=g::gamepad::Snapshot{connected:true,held:n[0]as u32,axes:[n[1],n[2],n[3],n[4]]};},
                "pad-disconnect"=>pad.connected=false,
                "menu"|"switch"=>{mapper.release(|e|mux.event(0,e,|e|{p.handle_event(e);}));usb_keyboard.release_all(|e|mux.event(1,e,|e|{p.handle_event(e);}));mapper.quarantine(pad);},
                "profile-save"=>{g::gamepad::save_profile(&std::path::PathBuf::from(arg),&profile).unwrap();},
                "profile-load"=>{mapper.release(|e|mux.event(0,e,|e|{p.handle_event(e);}));profile=g::gamepad::load_profile(&std::path::PathBuf::from(arg)).unwrap();mapper.quarantine(pad);},
                "move" => {
                    let (x, y) = arg.split_once(',').unwrap();
                    ptr = Some((x.parse().unwrap(), y.parse().unwrap()));
                }
                "leave" => ptr = None,
                "aa" => wiiflash_gx::backend::HARDWARE_AA.store(arg != "off", std::sync::atomic::Ordering::Relaxed),
                "hold" => held |= button_bit(arg),
                "release" => held &= !button_bit(arg),
                "press" => {
                    held |= button_bit(arg);
                    releases.push((f + 2, button_bit(arg)));
                }
                "aim" => {
                    let v = u32::from_str_radix(arg, 16).unwrap();
                    let rgb = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
                    let dev = g::backend::<SoftDevice>(&mut p).unwrap().device_synced();
                    match find_colour(dev, rgb) {
                        Some(xy) => {
                            println!("frame {f}: aim {arg} -> {:.0},{:.0}", xy.0, xy.1);
                            ptr = Some(xy);
                        }
                        None => println!("frame {f}: aim {arg} -> colour not on screen"),
                    }
                }
                // Generic button finder: sweep the pointer over a 24 px grid, note
                // where Ruffle shows the hand cursor (buttons / buttonMode clips),
                // and click the centre of the largest such region.
                "probeclick" => {
                    let t = t0 + step * f;
                    let mut hits: Vec<(i32, i32)> = Vec::new();
                    for gy in (0..20).map(|i| 12 + i * 24) {
                        for gx in (0..27).map(|i| 12 + i * 24) {
                            if gx >= 640 {
                                continue;
                            }
                            input.update(&mut p, &controls, held, Some((gx as f64, gy as f64)), t);
                            if p.mouse_cursor() == ruffle_core::backend::ui::MouseCursor::Hand {
                                hits.push((gx, gy));
                            }
                        }
                    }
                    // 4-neighbour regions on the grid
                    let mut region = vec![usize::MAX; hits.len()];
                    let mut sizes = Vec::new();
                    for i in 0..hits.len() {
                        if region[i] != usize::MAX {
                            continue;
                        }
                        let id = sizes.len();
                        let (mut stack, mut n) = (vec![i], 0usize);
                        region[i] = id;
                        while let Some(k) = stack.pop() {
                            n += 1;
                            for j in 0..hits.len() {
                                let (dx, dy) = ((hits[j].0 - hits[k].0).abs(), (hits[j].1 - hits[k].1).abs());
                                if region[j] == usize::MAX && dx + dy == 24 {
                                    region[j] = id;
                                    stack.push(j);
                                }
                            }
                        }
                        sizes.push(n);
                    }
                    match (0..sizes.len()).max_by_key(|&r| sizes[r]) {
                        Some(best) => {
                            let pts: Vec<_> = hits.iter().zip(&region).filter(|(_, r)| **r == best).map(|(h, _)| *h).collect();
                            let cx = pts.iter().map(|p| p.0 as f64).sum::<f64>() / pts.len() as f64;
                            let cy = pts.iter().map(|p| p.1 as f64).sum::<f64>() / pts.len() as f64;
                            // click a grid point of the region nearest its centre (regions may be concave)
                            let c = *pts.iter().min_by_key(|p| ((p.0 as f64 - cx).powi(2) + (p.1 as f64 - cy).powi(2)) as i64).unwrap();
                            println!(
                                "frame {f}: probeclick {} hand points in {} regions; clicking {},{} (region of {})",
                                hits.len(), sizes.len(), c.0, c.1, sizes[best]
                            );
                            ptr = Some((c.0 as f64, c.1 as f64));
                            held |= button_bit("A");
                            releases.push((f + 2, button_bit("A")));
                        }
                        None => {
                            println!("frame {f}: probeclick no hand cursor anywhere");
                        }
                    }
                    // back to the previous pointer position before this frame's normal update
                    input.update(&mut p, &controls, held & !button_bit("A"), ptr, t);
                }
                "snap" => {}
                // Mission 152: DEBUG CHECKPOINT, never gameplay evidence: debugmove NAME,DX,DY
                "debugmove" => {
                    let a: Vec<&str> = arg.split(',').collect();
                    let ok = ruffle_core::wiiflash_m133_tree::debug_move_by(&mut p, a[0], a[1].parse().unwrap(), a[2].parse().unwrap());
                    println!("DEBUG CHECKPOINT debugmove {arg} at f{f}: {}", if ok { "moved" } else { "object not found" });
                }
                // Mission 133: display-list text dump (diagnostics) -> <out_dir>/<stem>_tree_fNNN.txt
                "tree" => { g::m102_harness_alloc(|| { let t=ruffle_core::wiiflash_m133_tree::dump(&mut p); std::fs::write(out.join(format!("{stem}_tree_f{f:03}.txt")),t).unwrap(); }); } // M151R (H2): the dump text outside the model
                other => panic!("unknown script command {other}"),
            }
        }
        if m105_replay.is_some() || m113r.is_some() {
        } else if mapped {
            if !simulated_pad {
                let mut bits=0u32;
                for (old,new) in [0u32,1,4,5,15,10,11,12,13].into_iter().enumerate(){if held&BUTTONS[old].1!=0 {bits|=1<<new;}}
                if held&M132_ONE_BIT!=0 {bits|=1<<14;}
                pad.held=bits;
            }
            mapper.virtual_pointer=simulated_pad&&profile.sticks.contains(&3);
            let present=ptr.is_some()||mapper.virtual_pointer;
            p.set_mouse_in_stage(present);
            if !present&&mapped_pointer_present {p.handle_event(ruffle_core::PlayerEvent::MouseLeave);}
            mapped_pointer_present=present;
            mapper.external_mods=mux.modifiers_except(0);
            mapper.update(&profile,pad,ptr,step.as_secs_f64(),step.as_secs_f64()*f as f64,(vw as f64,vh as f64),|e|mux.event(0,e,|e|{p.handle_event(e);}));
        } else {input.update(&mut p, &controls, held, ptr, t0 + step * f);}
        if let Some(b) = g::backend::<SoftDevice>(&mut p) {
            b.cursor = ptr.map(|(x, y)| (x as f32, y as f32));
            if let Some(r)=rec.as_ref().filter(|r|r.is_running()) {
                let left=r.seconds_left(Instant::now()).max(1);
                if left!=rec_label&&std::env::var_os("WIIFLASH_RECORD_NO_OVERLAY").is_none() {rec_label=left;b.overlay.set(&format!("REC {left}s"),[255,70,70,255]);}
            }
        }
        drop(input_scope);
        let input_elapsed=input_start.elapsed().as_micros();host_input_us+=input_elapsed;host_input_worst=host_input_worst.max(input_elapsed);
        let tf = Instant::now();
        let m109_c0 = m109_cycles();
        let steps = std::env::var_os("WIIFLASH_STEPS").is_some();
        wiiflash_memory_player::m45::LOOP.store(f as usize, std::sync::atomic::Ordering::Relaxed);
        #[cfg(feature = "memprof")]
        wiiflash_memory_player::memprof::TRACE_FRAME.store(f as usize, std::sync::atomic::Ordering::Relaxed);
        if steps {
            eprintln!("step: frame {f} run_frame");
        }
        if m113r.as_ref().is_some_and(|r|r.status().contains("finished")) && std::env::var_os("WIIFLASH_M114_CONTINUE").is_some() {
            // Mission 114 (PC): continue live after the recording (scripted input from here on)
            println!("m114: replay finished, live from harness frame {f}");m113r=None;
        }
        if let Some(r)=m113r.as_mut() {
            if !r.step(&mut p,&mut |p|g::run_frame(p),&mut |p,d|g::tick(p,d)) {
                println!("m113 replay: end of recording at harness frame {f}: {}",r.export_line());
                if std::env::var_os("WIIFLASH_M114_CONTINUE").is_none() {drop(p);break;}
            }
        } else if let Some((steps,keys,bad))=m105_replay.as_mut() {
            // events up to and including the next tick / direct frame
            let mut ran=false;
            while let Some(st)=steps.pop_front() {
                match st {
                    g::inputrec::Step::Event(e)=>match ruffle_core::wiiflash_inputlog::decode_event(&e,&|k|keys.iter().find(|d|ruffle_core::wiiflash_inputlog::encode_key(d)==k).copied()) {
                        Some(ev)=>{p.handle_event(ev);}
                        None=>{*bad+=1;if *bad<=10 {println!("replay: cannot replay event {e}");}}
                    },
                    g::inputrec::Step::MouseInStage(b)=>p.set_mouse_in_stage(b),
                    g::inputrec::Step::Frame=>{g::inputrec::InputRec::direct_frame();g::run_frame(&mut p);ran=true;break;}
                    g::inputrec::Step::Tick{dt,timer,frames:n}=>{
                        ruffle_core::wiiflash_profile::set_bench_time(Some(timer));
                        ruffle_core::wiiflash_inputlog::set_forced_frames(Some(n));
                        g::tick(&mut p, ruffle_core::FloatDuration::from_millis(dt));
                        ruffle_core::wiiflash_inputlog::set_forced_frames(None);
                        ran=true;break;
                    }
                }
            }
            if !ran {println!("replay: end of recording at harness frame {f} ({} events not replayable)",bad);drop(p);break;}
        } else if std::env::var_os("WIIFLASH_TICK").is_some() && f > 1 {
            g::tick(&mut p, ruffle_core::FloatDuration::from_millis(1000.0 / info.fps));
        } else { if m105_rec.is_some() {g::inputrec::InputRec::direct_frame();} g::run_frame(&mut p); }
        if let Some((a, b, k)) = m156_peak {
            use std::sync::atomic::Ordering::Relaxed;
            if f >= a && f <= b { println!("peak update {f}: heap after {} KiB, highest inside {} KiB", g::kib(g::heap_current()), g::kib(g::heap_peak())); }
            if f + 1 == a && k > 0 { g::m140::peak::AT.store(k * 1024, Relaxed); g::m140::peak::ON.store(true, Relaxed); }
            if f + 1 >= a && f < b { g::reset_heap_peak(); }
            if f == b && k > 0 { g::m140::peak::finish(); }
        }
        g::m130::after_update(&mut p); // Mission 130 (census harness builds only)
        if let Some(r)=m105_rec.as_mut() {r.poll(Instant::now());}
        if m59_gc_at.contains(&f) {
            let (n0, h0) = (p.wiiflash_gc_count(), g::heap_current());
            p.wiiflash_finish_gc_cycle();
            let (n1, h1) = (p.wiiflash_gc_count(), g::heap_current());
            println!("m59gc f={f} gc_live_before={n0} gc_live_after={n1} heap_before_kib={} heap_after_kib={} freed_kib={}", g::kib(h0), g::kib(h1), g::kib(h0.saturating_sub(h1)));
        }
        let ua = tf.elapsed().as_micros();
        if frame_times_on && f > profile_warmup { wiiflash_memory_player::m102_harness_alloc(|| frame_times.push(ua as u32)); }
        // Mission 36: every frame's update time, for windowed medians and p95 (PC benchmark only).
        if frame_log { println!("ft {f} {ua}"); }
        avm_us += ua;
        if m118_census && f <= 4 { let v = ruffle_core::wiiflash_profile::m118_census_take(); let tot: u64 = v.iter().map(|e| e.1).sum(); println!("census frame {f}: {tot} objects, {} classes", v.len()); for (n, c, s) in v.iter().take(25) { println!("census   {c:9} objects {s:10} slots  {n}"); } }
        if f == profile_warmup && std::env::var_os("WIIFLASH_M109_ALLOC_TRACE").is_some() { wiiflash_memory_player::m109_atrace::ON.store(true, std::sync::atomic::Ordering::Relaxed); }
        if f > profile_warmup { steady_avm_us += ua; m109_steady_cycles += m109_cycles().wrapping_sub(m109_c0); }
        avm_worst = avm_worst.max(ua);
        if steps {
            eprintln!("step: frame {f} render");
        }
        // Mission 23: the model of the Wii's adaptive frame, checked every frame so a test sees changes at once.
        if adaptive {
            let before = g::backend::<SoftDevice>(&mut p).and_then(|b| b.device_mut().frame);
            g::sync_adaptive::<SoftDevice>(&mut p);
            let now = g::backend::<SoftDevice>(&mut p).and_then(|b| b.device_mut().frame);
            if before != now { println!("adaptive frame at {f}: {now:?}"); }
        }
        let m94_t_render = std::time::Instant::now();
        let m94_rp0 = ruffle_core::shape_cache::M94_REPARSE_US.load(std::sync::atomic::Ordering::Relaxed);
        if m97_render_every <= 1 || f == 1 || f % m97_render_every == 0 || (m127_ctl && script.iter().any(|s| s.0 == f && s.1 == "snap")) {
            g::render(&mut p);
        }
        m94_render_us += m94_t_render.elapsed().as_micros();
        m94_rp_render = m94_rp_render.wrapping_add(ruffle_core::shape_cache::M94_REPARSE_US.load(std::sync::atomic::Ordering::Relaxed).wrapping_sub(m94_rp0));
        {
            // Mission 94: safe point after the render (as on the Wii)
            let t = std::time::Instant::now();
            let avail = if m94_check == 0 { m94_check = g::m94::CHECK_EVERY; g::wiimodel::reading().or_else(g::m94::budget_avail) } else { None };
            // Mission 115: model line every WIIFLASH_M115_EVERY frames (largest free block by trial allocations)
            if g::wiimodel::ON.load(std::sync::atomic::Ordering::Relaxed) && m115_every != 0 && f % m115_every == 0 {
                println!("frame {f}: {}", g::wiimodel::line());
            }
            m94_check -= 1;
            let (n, b) = g::m94::step::<SoftDevice>(&mut p, &mut m94_pressure, avail);
            // Mission 147 (C2): room for a movie load refused its body block; a controlled load failure is printed
            if g::m147::load_room_step::<SoftDevice>(&mut p) {
                println!("frame {f}: M147 load room pass: {}", g::m147::line());
            }
            if let Some(t) = ruffle_core::loader::wiiflash_m147_load::take_failure() {
                println!("frame {f}: M147 LOAD FAILED (controlled): {t}");
            }
            // Mission 102 (PC): residency census at the listed frames (WIIFLASH_M102_CENSUS_AT=f1,f2,..; idle threshold
            // WIIFLASH_M102_CENSUS_AGE rendered frames, default 90; WIIFLASH_M102_CENSUS_ROWS=1 lists every texture).
            if m102_census_at.contains(&f) {
                m102_census_print(&mut p, f, m102_census_age, m102_census_rows);
            }
            let e = t.elapsed().as_micros();
            m94_us += e;
            m94_worst = m94_worst.max(e);
            if n > 0 && std::env::var_os("WIIFLASH_M94_LOG").is_some() {
                println!("m94 f={f} evicted {n} textures {} KiB heap {} KiB", b / 1024, g::kib(g::heap_current()));
            }
        }
        {
            // Mission 93: cache renders and submit time of this frame (for the burst histogram at the end)
            let (pu, pn) = wiiflash_gx::m92_phase::snapshot();
            let c = pn[wiiflash_gx::m92_phase::CACHE].wrapping_sub(m93_prev.1);
            let s = pu[wiiflash_gx::m92_phase::SUBMIT].wrapping_sub(m93_prev.0);
            m93_prev = (pu[wiiflash_gx::m92_phase::SUBMIT], pn[wiiflash_gx::m92_phase::CACHE]);
            // Mission 144 (J): harness-only bookkeeping, outside the fault injection (e4j/e4k FATAL here at frame 2049)
            wiiflash_memory_player::m102_harness_alloc(|| m93_frames.push((f as u32, c, s)));
            g::m113::note_loop(s); // Mission 113 (PC: whole GX submit time of the frame)
        }
        if steps {
            eprintln!("step: frame {f} done");
        }
        let us = tf.elapsed().as_micros();
        // Mission 51 (PC only, opt-in): M51_WATCH="path|path|..." prints the AVM1 values (GetVariable paths from
        // _root) after each frame whenever any of them changed: "m51w <frame> v1 | v2 | ...".
        if !m51_watch.is_empty() {
            let vals = p.mutate_with_update_context(|ctx| ruffle_core::wiiflash_m51_probe::watch(ctx, &m51_watch));
            if vals != m51_last {
                println!("m51w {f} {}", vals.join(" | "));
                m51_last = vals;
            }
        }
        // Mission 50 (PC only, opt-in): per-frame render breakdown. Profiler buckets are cumulative (needs
        // WIIFLASH_PROFILE=1 for tessellation / re-parse times); backend stats are cumulative counters.
        if m50_frames {
            let s = ruffle_core::wiiflash_profile::snapshot(false);
            let (tess, rep) = (s.buckets[ruffle_core::wiiflash_profile::TESS], s.buckets[ruffle_core::wiiflash_profile::SHAPE]);
            let st = g::backend::<SoftDevice>(&mut p).map(|b| [b.stats.shapes_registered, b.stats.cache_renders, b.stats.filters_applied,
                b.stats.filters_us, b.stats.cache_too_large, b.stats.offscreen_us, b.stats.draws_last_frame as u64, b.stats.tris_last_frame as u64]).unwrap_or_default();
            let now = [tess.ns / 1000, tess.calls, rep.ns / 1000, rep.calls, st[0], st[1], st[2], st[3], st[4], st[5]];
            let d: Vec<u64> = now.iter().zip(m50_prev.iter()).map(|(a, b)| a.saturating_sub(*b)).collect();
            m50_prev = now;
            let na = wiiflash_memory_player::m45::M54_ALLOCS.load(std::sync::atomic::Ordering::Relaxed);
            println!("m50f {f} upd {ua} render {} | tess {} us {} | reparse {} us {} | shapes+ {} | cache {} | filters {} {} us | toolarge {} | offscreen {} us | draws {} tris {} | heap {} | allocs {}",
                us - ua, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7], d[8], d[9], st[6], st[7], g::kib(g::heap_current()), na - m54_allocs_prev);
            m54_allocs_prev = na;
        }
        if f == 1 {
            println!("init: parse {parse_ms} ms, build player {build_ms} ms, first frame {} ms (PC)", us / 1000);
            mem_line("startup (after frame 1)");
        }
        frame_us += us;
        frame_worst = frame_worst.max(us);
        if mem_every > 0 && f % mem_every == 0 {
            g::m102_harness_alloc(|| mem_series(f)); // M151R: the print is harness data (outside the Wii model)
        }
        let mut rec_loop=g::recorder::LoopInput::default();
        if rec.is_some() {
            if let Some(b)=g::backend::<SoftDevice>(&mut p) {rec_loop.draws=b.stats.draws_last_frame;rec_loop.tris=b.stats.tris_last_frame;}
            rec_loop.gc=p.wiiflash_gc_counters();
            rec_loop.live_gc=p.wiiflash_gc_count();
            rec_loop.tick_us=ua as u32;
            rec_loop.render_us=(us-ua) as u32;
            rec_loop.input_us=input_elapsed as u32;
        }
        drop(p);
        built.run_loads(); // Ruffle loader futures (loadMovie, URLLoader, ...), player unlocked
        if let Some(px) = &proxy {
            let want = ((f as f64 * g::audio::SAMPLE_RATE as f64 / info.fps.max(1.0)).round() as usize) * 2;
            let start = pcm.len();
            g::m102_harness_alloc(|| {
                let _t = ruffle_core::memtag::scope(ruffle_core::memtag::HARNESS); // PC-only capture of the mixed audio
                pcm.resize(want.max(start), 0);
                float_pcm.resize(pcm.len() - start, 0.0);
            });
            let _t = ruffle_core::memtag::scope(ruffle_core::memtag::AUDIO_MIX);
            let ta = Instant::now();
            g::audio::mix_saturating(px, &mut float_pcm, &mut pcm[start..]);
            mix_us += ta.elapsed().as_micros();
        }
        let mut p = player.lock().unwrap();
        if let Some(r)=rec.as_mut() {
            if rec_pace {
                let idle=step.saturating_sub(loop_start.elapsed());
                rec_loop.idle_us=idle.as_micros() as u32;
                std::thread::sleep(idle);
            }
            rec_loop.loop_us=loop_start.elapsed().as_micros() as u32;
            rec_loop.heap=g::heap_current();
            let snapshot_start=Instant::now();
            let snapshot=ruffle_core::wiiflash_profile::snapshot(false);
            let snapshot_ns=snapshot_start.elapsed().as_nanos() as u64;
            let finished=r.record(Instant::now(),&rec_loop,&snapshot);
            r.add_sample_cost(snapshot_ns);
            if finished {
                let end=g::recorder::probe::<SoftDevice>(&mut p);
                r.set_end_state(end);
                r.calibrate_scope_cost();
                ruffle_core::wiiflash_profile::enable(cpu_profile);
                let dir=rec_cfg.as_ref().unwrap().1.clone();
                let t=Instant::now();
                let result=g::recorder::save_report(&g::recorder::DirStore(dir),r.format_report());
                println!("recorder: finished at frame {f} after {} frames; format {} ms; format+write {} ms; {result:?}",f-rec_started_at+1,r.format_ms(),t.elapsed().as_millis());
                rec=None;
                let (text,color)=match &result {
                    Ok(name)=>(format!("Saved: {name}"),[110,255,110,255]),
                    Err(e)=>(format!("NOT SAVED: {e}"),[255,70,70,255]),
                };
                if let Some(b)=g::backend::<SoftDevice>(&mut p) {b.overlay.set(&text,color);}
                rec_end_at=rec_stop.map(|n|f+n);
                rec_snap_at=Some(f+2);
            }
        }
        if rec_snap&&(rec_started_at>0&&f==rec_started_at+3||rec_snap_at==Some(f)) {
            let _t = ruffle_core::memtag::scope(ruffle_core::memtag::HARNESS);
            let dev = g::backend::<SoftDevice>(&mut p).unwrap().device_synced();
            snap(dev, &out.join(format!("{stem}_rec_f{f:05}.png")));
        }
        if rec_end_at==Some(f) {println!("recorder: gameplay continued to frame {f} after the report");break;}
        if m54_series {
            if let Some(b) = g::backend::<SoftDevice>(&mut p) {
                if b.stats.m53_census_frame != m54_last_census {
                    m54_last_census = b.stats.m53_census_frame;
                    let ds = wiiflash_gx::backend::device_stats();
                    let lines: Vec<String> = b.stats.report_lines().into_iter().filter(|l| l.starts_with("M54") || l.starts_with("M53 shapes")).collect();
                    println!("m54s {f} vtx {} tex {} heap {} | {}", ds[3] / 1024, ds[0] / 1024, g::kib(g::heap_current()), lines.join(" || "));
                }
            }
        }
        if series && f%60==0 {
            println!("series frame={} update_us={} render_us={} gc={:?} live={}",f,(avm_us-series_avm)/60,((frame_us-avm_us)-series_render)/60,p.wiiflash_gc_counters(),p.wiiflash_gc_count());
            series_avm=avm_us;series_render=frame_us-avm_us;
        }
        if std::env::var_os("M26_FRAME_HASH").is_some() {
            let dev = g::backend::<SoftDevice>(&mut p).unwrap().device_synced();
            let mut h = 0xcbf29ce484222325u64;
            for px in &dev.rgb { for c in px { h = (h ^ *c as u64).wrapping_mul(0x100000001b3); } }
            println!("framehash {f} {h:016x}");
        }
        if script.iter().any(|s| s.0 == f && s.1 == "snap") || (m151r_snap_every != 0 && f % m151r_snap_every == 0) {
            m125_big_print(f as u64);
            if ruffle_core::wiiflash_profile::m125_ops::on() { print!("m125ops at frame {f}\n{}", ruffle_core::wiiflash_profile::m125_ops::report(60)); } // Mission 125 (E1): since the last snap
            let _t = ruffle_core::memtag::scope(ruffle_core::memtag::HARNESS);
            let dev = g::backend::<SoftDevice>(&mut p).unwrap().device_synced();
            snap(dev, &out.join(format!("{stem}_f{f:03}.png")));
        }
    }
    // Mission 144 (J): the play loop is over: the report below is harness-only (e4m: FATAL 91,260 B in its sort)
    wiiflash_memory_player::m138_fault::stop();
    if rec.take().is_some() {
        println!("recorder: capture still running at unload; dropped, no report");
    }
    #[cfg(feature = "verify-hits")]
    {
        let v = ruffle_core::wiiflash_profile::hitverify::take();
        println!("hitverify: {} {} | {} {} | {} {}", ruffle_core::wiiflash_profile::hitverify::NAMES[0], v[0], ruffle_core::wiiflash_profile::hitverify::NAMES[1], v[1], ruffle_core::wiiflash_profile::hitverify::NAMES[2], v[2]);
    }
    ruffle_core::wiiflash_profile::hit_probe::print();
    #[cfg(feature = "hit-probe")]
    { let v = ruffle_core::wiiflash_profile::m37_verify::take(); println!("m37verify: skipped {} verified {} disagreements {} fast_clip_nodes {}", v[0], v[1], v[2], v[3]); }
    #[cfg(feature = "hit-probe")]
    { let v = ruffle_core::wiiflash_profile::m42_count::take(); println!("m42count: fast_clips {} over32_children {} checks {} mismatches {}", v[0], v[1], v[2], v[3]); }
    if let Some(mut r)=m105_rec.take() {r.finish();println!("{}",r.status());}
    {use std::sync::atomic::Ordering::Relaxed as R5;use ruffle_core::wiiflash_profile as wp;
     println!("m105: child-name memo hits {}; verify {} lookups, {} differences; {}",wp::M105_MEMO_HITS.load(R5),wp::M105_VERIFY_N.load(R5),wp::M105_VERIFY_BAD.load(R5),wiiflash_gx::backend::m105b::line());}
    println!("m106: strings {}",g::measure::m106_strings_line());
    println!("m106: gc {}",g::measure::m106_gc_line());
    {use std::sync::atomic::Ordering::Relaxed as R6;println!("m106: verify {} cache hits compared with the slow path, {} differences",ruffle_core::string::WIIFLASH_M106_VERIFY_N.load(R6),ruffle_core::string::WIIFLASH_M106_VERIFY_BAD.load(R6));}
    println!("m106: tiles {} | {}",wiiflash_gx::backend::m106t::line(),wiiflash_gx::backend::m105b::line());
    if let Some((st,_,bad))=m105_replay.as_ref() {println!("replay: {} steps left, {} events not replayable",st.len(),bad);}
    if let Some(r)=m113r.as_ref() {println!("m113 replay: {}",r.export_line());}
    println!("host input: avg {} us worst {} us; core+input avg {} us (excludes audio capture/loaders/snapshots)",host_input_us/frames.max(1)as u128,host_input_worst,(host_input_us+frame_us)/frames.max(1)as u128);
    if cpu_profile {
        let after=player.lock().unwrap().wiiflash_gc_counters();
        let counts:Vec<_>=after.iter().zip(gc_before).map(|(a,b)|a.saturating_sub(b)).collect();
        println!("gc-cumulative: allocated payload-bytes marked traced remembered dropped freed roots {:?}",counts);
        let d = ruffle_core::wiiflash_profile::snapshot(false);
        println!("avm1-counts: button-checks={} handler-names={}",d.button_checks,d.handler_names);
        println!("string-sources literal/path/int/float {:?}",d.string_sources);
        println!("movie-paths references/segments {:?}",d.movie_paths);
        println!("gc-update-phases: {:?}; function-setup allocations/payload {:?}",d.gc_phases,d.setup_gc);
        for (i, b) in d.buckets.iter().enumerate() {
            println!("cpu: {} ns={} calls={} worst_self_ns={}", ruffle_core::wiiflash_profile::NAMES[i], b.ns, b.calls, b.worst_ns);
        }
        println!("cpu-counts: frames={} clips={} hit_tests={} depth_overflow={}", d.frames, d.clips, d.hit_tests, d.overflow);
        #[cfg(feature = "child-probe")]
        ruffle_core::wiiflash_profile::child_probe::print();
        if ruffle_core::wiiflash_profile::hot_enabled() {
            let h=ruffle_core::wiiflash_profile::hot_snapshot();
            for (i,n) in h.opcodes.iter().enumerate() { if *n > 0 { println!("opcode: {i:02x} {n}"); } }
            for (op,n,own,helper) in ruffle_core::wiiflash_profile::op_times() { println!("optime: {op:02x} {n} {own} {helper}"); }
            for (i,n) in h.counters.iter().enumerate() { println!("hot: {} {n}",ruffle_core::wiiflash_profile::HOT_NAMES[i]); }
            ruffle_core::wiiflash_profile::hot_enable(false);
        }
    }
    #[cfg(feature="gc-origins")]
    {let s=gc_arena::metrics::origin_counts::snapshot();for e in s.entries.iter().filter(|e|e.count!=0){println!("gc-origin: {}|{}:{}|{}|{}",e.name,e.file,e.line,e.count,e.bytes);}println!("gc-origin-overflow: {} {}",s.overflow_count,s.overflow_bytes);}
    #[cfg(feature="gc-types")]
    {let s=gc_arena::metrics::type_counts::snapshot();for e in s.entries.iter().filter(|e|e.count!=0){println!("gc-type: {} count={} payload={}",e.name,e.count,e.bytes);}println!("gc-type-overflow: count={} payload={}",s.overflow_count,s.overflow_bytes);}
    #[cfg(windows)]
    g::m101_trace::finish(); // Mission 101: write the page trace (before the end-of-run reports read anything)
    ruffle_core::wiiflash_profile::enable(false);
    let mut p = player.lock().unwrap();
    p.flush_shared_objects();
    let b = g::backend::<SoftDevice>(&mut p).unwrap();
    println!("{}", b.test.report());
    for l in b.stats.report_lines() {
        println!("stats: {l}");
    }
    g::diag::with(|d| {
        println!("diag: trace {} warn {} error {}", d.trace.total, d.warn.total, d.error.total);
        {
            let sl = g::dmaregion::slab_stats();
            println!("M116 slab tier: {} blocks served, slabs taken {} returned {} live {} peak {}, refused {}", sl.0, sl.1, sl.2, sl.4, sl.5, sl.3);
            println!("M116 pressure GC: {} cycles, heap shrank {} KiB", g::m94::M116_GC_COUNT.load(std::sync::atomic::Ordering::Relaxed),
                     g::m94::M116_GC_FREED_KIB.load(std::sync::atomic::Ordering::Relaxed));
            let c = &ruffle_core::WIIFLASH_M116_LAZY_COUNTS;
            let l = |i: usize| c[i].load(std::sync::atomic::Ordering::Relaxed);
            println!("M116 lazy ABC {}: classes registered {} loaded by lookup {} | definitions registered {} scripts loaded by lookup {}",
                     if ruffle_core::WIIFLASH_M116_LAZY_ABC.load(std::sync::atomic::Ordering::Relaxed) { "on" } else { "off" }, l(0), l(1), l(2), l(3));
        }
        println!("{}", ruffle_core::wiiflash_m121::draw_census::line()); // Mission 121 (C1)
        println!("{}", g::m121::line()); // Mission 121: totals at the end
        println!("{}", g::m122::line()); // Mission 122
        println!("{}", g::m123::line()); // Mission 123
        println!("{}", g::m124::line()); // Mission 124
        println!("M125: {}", g::m125::line()); // Mission 125
        println!("M126: {}", g::m126::line()); // Mission 126
        println!("M127: {}", g::m127::line()); // Mission 127
        println!("M128: {}", g::m128::line()); // Mission 128
        println!("M129: {}", g::m129::line()); // Mission 129
        println!("M130: {}", g::m130::line()); // Mission 130
        println!("M133: {}", g::m133::line()); // Mission 133
        println!("M134: {}", g::m134::line()); // Mission 134
        println!("M136: {}", g::m136::line()); // Mission 136
        println!("M137: {}", g::m137::line()); // Mission 137
        println!("M138: {}", g::m138::line()); // Mission 138
        println!("M139: {}", g::m139::line()); // Mission 139
        println!("M140: {}", g::m140::line()); // Mission 140
        println!("M141: {}", g::m141::line()); // Mission 141
        println!("M142: {}", g::m142::line()); // Mission 142
        if wiiflash_gx::soft::m139_extent::on() { println!("{}", wiiflash_gx::soft::m139_extent::line()); } // M139 E
        if std::env::var_os("WIIFLASH_M128_JIT_STATS").is_some() {
            println!("{}", ruffle_core::wiiflash_m128_jit::pcstats::report());
        }
        print!("{}", wiiflash_gx::s3d::m127_vprof_report());
        for l in &d.input.lines {
            println!("input: {l}");
        }
    });
    {
        use std::sync::atomic::Ordering::Relaxed;
        use wiiflash_memory_player::m138_fault as f;
        if f::SITE_STATS[0].load(Relaxed) != 0 || f::SITE_ON.load(Relaxed) {
            println!("M144 site injection result: candidates checked {}, site hits {}, refused at the site {}, last hit {} B",
                f::SITE_STATS[0].load(Relaxed), f::SITE_STATS[1].load(Relaxed), f::SITE_STATS[2].load(Relaxed), f::SITE_LAST_HIT.load(Relaxed));
        }
        if f::REFUSED.load(Relaxed) != 0 {
            println!("M138 fault injection: {} requests refused ({} KiB, largest {} B), program survived", f::REFUSED.load(Relaxed),
                f::REFUSED_KIB.load(Relaxed), f::REFUSED_MAX.load(Relaxed));
        }
    }
    println!(
        "timing: {} frames, run_frame+render avg {} us, worst {} us (PC; not Wii timing)",
        frames,
        frame_us / frames.max(1) as u128,
        frame_worst
    );
    println!(
        "timing split: run_frame (AVM/timeline) avg {} us worst {} us; render (PC software GX) avg {} us",
        avm_us / frames.max(1) as u128,
        avm_worst,
        (frame_us - avm_us) / frames.max(1) as u128
    );
    if m50_frames {
        let n: Vec<u64> = wiiflash_gx::backend::M50_CPU_RENDER_NS.iter().map(|a| a.load(std::sync::atomic::Ordering::Relaxed) / 1_000_000).collect();
        println!("m50 cpu_render ms: clear {} | target setup {} | rasterise {} | read-back {} | filters+tile {}", n[0], n[1], n[2], n[3], n[4]);
        let px: Vec<u64> = wiiflash_gx::soft::M50_PIXELS.iter().map(|a| a.load(std::sync::atomic::Ordering::Relaxed)).collect();
        println!("m50 soft raster: bounding-box pixels {} | rejected by the sign test {} ({:.1}%)", px[0], px[1], px[1] as f64 * 100.0 / px[0].max(1) as f64);
    }
    if frame_times_on && !frame_times.is_empty() {
        frame_times.sort_unstable();
        let at=|q:f64|frame_times[((frame_times.len()-1) as f64*q).round() as usize];
        println!("update-percentiles: p50={} p95={} p99={} worst={}",at(0.5),at(0.95),at(0.99),at(1.0));
    }
    println!("keyboard-focus final {}",built.keyboard_focus.focused.load(std::sync::atomic::Ordering::Relaxed));
    println!("audio-events reg/start/fail/stop/all/transform/zero/stream {:?}",g::audio::sound_events());
    if proxy.is_some() {
        let n = pcm.len() / 2;
        let secs = n as f64 / g::audio::SAMPLE_RATE as f64;
        let (mut peak, mut sq, mut nonsilent) = ([0i32; 2], [0f64; 2], 0usize);
        let mut first = None;
        for (i, fr) in pcm.chunks_exact(2).enumerate() {
            for c in 0..2 {
                peak[c] = peak[c].max((fr[c] as i32).abs());
                sq[c] += (fr[c] as f64).powi(2);
            }
            if fr[0] != 0 || fr[1] != 0 {
                nonsilent += 1;
                first.get_or_insert(i);
            }
        }
        let rms = |c: usize| (sq[c] / n.max(1) as f64).sqrt();
        println!(
            "audio: {n} frames ({secs:.2} s) at 48000 Hz, non-silent {nonsilent} frames, first sound at {}, peak L/R {}/{}, RMS L/R {:.0}/{:.0}, mix {:.1}% of real time (PC)",
            first.map(|i| format!("{:.3} s", i as f64 / 48000.0)).unwrap_or("-".into()),
            peak[0],
            peak[1],
            rms(0),
            rms(1),
            if secs > 0.0 { mix_us as f64 / (secs * 1e6) * 100.0 } else { 0.0 }
        );
        {
            use std::sync::atomic::Ordering::Relaxed;
            let s = &g::audio::STATS;
            println!("audio-quality: clipped {} jumps {} peak {}", s.clipped_samples.load(Relaxed), s.jumps.load(Relaxed), s.peak.load(Relaxed));
            println!("audio-mixer (Mission 39):{}", g::audio::mixer_line());
            println!("audio-cache (Mission 40):{}", g::audio::cache_line());
            println!("audio-fill (Mission 40):{}", g::audio::fill_line());
            println!("audio-mix (Mission 41):{}", g::audio::mix_line());
            if std::env::var_os("WIIFLASH_M40_TABLE").is_some() {
                for l in ruffle_core::backend::audio::wiiflash_m40_last_table() {
                    println!("audio-cache-key: {l}");
                }
            }
        }
        // Mission 119: external MP3 streaming notes and totals
        for l in ruffle_core::backend::audio::wiiflash_m119::take_log() {
            println!("m119: {l}");
        }
        println!("m119: {}", g::m119::stream_line());
        println!("m119: {}", wiiflash_gx::texfmt::line());
        if let Some(wav) = std::env::var_os("WIIFLASH_AUDIO_WAV") {
            write_wav(std::path::Path::new(&wav), &pcm);
            println!("audio: wrote {}", std::path::Path::new(&wav).display());
        }
    } else {
        println!("audio: disabled");
    }
    if m90_methods > 0 {
        let rows = ruffle_core::wiiflash_profile::m90_methods::take();
        let total: u64 = rows.iter().map(|r| r.excl_ns).sum();
        println!("m90 AVM2 methods: {} seen, exclusive total {} ms", rows.len(), total / 1_000_000);
        for r in rows.iter().take(m90_methods) {
            println!("m90m excl {:>9.1} ms | incl {:>9.1} ms | calls {:>9} | worst {:>9.1} ms | {}", r.excl_ns as f64 / 1e6, r.incl_ns as f64 / 1e6, r.calls, r.worst_ns as f64 / 1e6, r.name);
        }
    }
    println!("M91 AVM2 built-ins: {} | loaded later {} time(s)",
             if ruffle_core::wiiflash_profile::m91_lazy_avm2() { "lazy" } else { "at startup (M90)" },
             ruffle_core::wiiflash_profile::M91_LATE_LOADS.load(std::sync::atomic::Ordering::Relaxed));
    {
        use std::sync::atomic::Ordering::Relaxed;
        use ruffle_render::utils::m92_lossless_stats as ls;
        let t = wiiflash_gx::texture_categories();
        println!("M92 lossless bitmaps: {} | one-buffer decodes {} ({} KiB, largest {} KiB) | via M91 code {} | glow/shadow filters left out (memory refused) {}",
                 if ruffle_render::utils::WIIFLASH_M92_LOSSLESS.load(Relaxed) { "one buffer" } else { "M91 buffers" },
                 ls::IN_PLACE.load(Relaxed), ls::KIB.load(Relaxed), ls::LARGEST.load(Relaxed) / 1024, ls::FALLBACK.load(Relaxed),
                 wiiflash_gx::filters::M92_FILTER_MEM_SKIPS.load(Relaxed));
        println!("M92 GX textures by kind at the end (KiB/count): bitmaps {}/{} | caches {}/{} | gradients {}/{} | other {}/{}",
                 t[0].0 / 1024, t[0].1, t[1].0 / 1024, t[1].1, t[2].0 / 1024, t[2].1, t[3].0 / 1024, t[3].1);
        let (us, n) = wiiflash_gx::m92_phase::snapshot();
        let names = ["submit", "cache renders", "CPU filters", "cache GPU wait+copy", "shape registration", "bitmap registration",
                     "display list", "GPU finish", "BitmapData.draw", "texel convert"];
        let parts: Vec<String> = names.iter().enumerate().map(|(i, nm)| format!("{nm} {} ms/{}", us[i] / 1000, n[i])).collect();
        println!("M92 render phases (whole run, PC software GX; not Wii timing): {}", parts.join(" | "));
        let g = wiiflash_gx::backend::m97g::snapshot();
        println!("M98 gradient bakes: {} ({} us, PC) | octant bakes {}", g[0], g[2],
                 wiiflash_gx::texels::M98_GRAD_SYM_BAKES.load(std::sync::atomic::Ordering::Relaxed));
        use wiiflash_gx::m92_phase as q;
        let walk = (m94_render_us as i64 - us[q::SUBMIT] as i64 - us[q::SHAPE] as i64 - us[q::OFFSCREEN] as i64).max(0);
        println!("M94 render walk (whole run, PC): render calls {} ms = submit {} ms + shape registration {} ms + BitmapData.draw {} ms + walk/other {} ms; of the walk: shape re-parses {} ms, M54 geometry rebuilds {} ms/{}, unattributed {} ms | texture rebuilds {} ms/{} (in submit) | residency passes {} ms/{}",
            m94_render_us / 1000, us[q::SUBMIT] / 1000, us[q::SHAPE] / 1000, us[q::OFFSCREEN] / 1000, walk / 1000, m94_rp_render / 1000,
            us[q::REGEN] / 1000, n[q::REGEN], (walk - m94_rp_render as i64 - us[q::REGEN] as i64).max(0) / 1000, us[q::REBUILD] / 1000,
            n[q::REBUILD], us[q::RECLAIM] / 1000, n[q::RECLAIM]);
    }
    {
        use wiiflash_gx::filters::{m93_get, m93c};
        println!("m107: glow blur passes skipped (both radii 0) {} of {} glows; text-field _x/_y writes without a position change that no longer invalidate caches {}",
                 m93_get(m93c::M107_NOBLUR), m93_get(m93c::GLOWS), ruffle_core::wiiflash_profile::M107_TEXTPOS_SKIPS.load(std::sync::atomic::Ordering::Relaxed));
        { use std::sync::atomic::Ordering::Relaxed; use ruffle_core::font as f;
          println!("m107: font glyph lookups without a font parse {}, with a parse {}; verify {} compared, {} differences",
                   f::WIIFLASH_M107_FONT_HITS.load(Relaxed), f::WIIFLASH_M107_FONT_PARSES.load(Relaxed), f::WIIFLASH_M107_VERIFY_N.load(Relaxed), f::WIIFLASH_M107_VERIFY_BAD.load(Relaxed));
    println!("m107: texture builds in submit: {}", wiiflash_gx::backend::m107rb::totals());
    { use ruffle_core::wiiflash_m109 as m9; let c = m9::peek(); for (n, v) in m9::NAMES.iter().zip(c.iter()) { if *v != 0 { println!("m109: {n} {v}"); } }
      let ops: Vec<String> = (0..256).filter_map(|i| { let v = m9::SCAN_OP[i].load(std::sync::atomic::Ordering::Relaxed); (v != 0).then(|| format!("{i:02x}:{v}")) }).collect();
      if !ops.is_empty() { println!("m109: calls refused by the body scan, by opcode {}", ops.join(" ")); } }
    println!("m109 line: {}",g::measure::m109_line());
    { let c = wiiflash_gx::m110::counters();
      println!("m110: frames in flight {} | syncs {} waited {} ({} us, max {} us) | pressure drains {} | held max {} handles, {} KiB retired | violations {} of {} checks | poisoned {} KiB | read-set overflow {}",
               c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[8], c[9], c[10], c[11]);
      println!("m110 line: {}", g::measure::m110_line());
      println!("m111 line: {}", g::measure::m111_line());
      println!("m112 line: {}", ruffle_core::wiiflash_m112::line());
      println!("m143 line: {}", g::m143::line());
      println!("m145 line: {}", g::m145::line());
      println!("m146 line: {}", g::m146::line());
      println!("m147 line: {}", g::m147::line());
      println!("m148 line: {}", g::m148::line());
      println!("m149 line: {}", g::m149::line());
      println!("m150 line: {}", g::m150::line());
      println!("m151 line: {}", g::m151::line()); println!("m152 line: {}", g::m152::line()); println!("m153 line: {}", g::m153::line()); println!("m154 line: {}", g::m154::line()); println!("m155 line: {}", g::m155::line());
      for l in wiiflash_memory_player::m138_fault::big_report() {
          println!("{l}");
      }
      if std::env::var_os("WIIFLASH_M146_SITES").is_some() { print!("{}", ruffle_core::wiiflash_m146::census::report()); }
      println!("m144 line: {}", g::m144::line());
      println!("m144 switches: {}", g::m144::switches_line());
      if std::env::var_os("WIIFLASH_M143_STATS").is_some() { println!("m143 stats: {}", ruffle_core::wiiflash_m143_pcode::stats_report()); }
      println!("m113 line: {}", g::m113::line_since_start(frames));
      println!("m114 line: {}", g::m114::line_since_start(frames));
      println!("m114 mem: {}", g::m114::mem_line());
      println!("m115 line: {}", g::m115::line());
      println!("m114 s3d: {}", wiiflash_gx::s3d::line());
      println!("{}", wiiflash_gx::s3dgx::line());
      print!("{}", wiiflash_gx::s3d::inventory());
      if wiiflash_gx::m113::VERIFY.load(std::sync::atomic::Ordering::Relaxed) {println!("{}", g::m114::verify_line());}
      { use std::sync::atomic::Ordering::Relaxed as R; let c = &wiiflash_gx::m113::VERIFY_N; let d = &wiiflash_gx::m113::VERIFY_DIFF;
        println!("m113 verify: {} compared, {} differences; area path: largest |m12 sum - accumulated area| {:.3e} (DELTA {:e}), texels recomputed exactly {}",
                 c.load(R), d.load(R), wiiflash_gx::m113::AREA_MAX_ERR_NANO.load(R) as f64 * 1e-9, wiiflash_gx::m113::DELTA, wiiflash_gx::m113::AREA_EXACT_TEXELS.load(R)); }
      { let c = ruffle_core::wiiflash_m112::peek(); println!("m112 not cacheable: deeper than {} levels {}, absent/getter/__resolve/none {}, other {}", ruffle_core::wiiflash_m112::LEVELS, c[ruffle_core::wiiflash_m112::NC_DEEP], c[ruffle_core::wiiflash_m112::NC_NONE], c[ruffle_core::wiiflash_m112::NC_OTHER]); }
      { let c = ruffle_core::wiiflash_m112::peek(); println!("m112 push records {}, refused inline {}", c[ruffle_core::wiiflash_m112::PUSH_SEEN], c[ruffle_core::wiiflash_m112::PUSH_INLINE_REFUSED]); }
      { let c = ruffle_core::wiiflash_m112::peek(); println!("m112 variables: own hits {}, misses {}, fills {}, verify differences {}", c[ruffle_core::wiiflash_m112::VAR_HIT], c[ruffle_core::wiiflash_m112::VAR_MISS], c[ruffle_core::wiiflash_m112::VAR_FILL], c[ruffle_core::wiiflash_m112::VAR_DIFF]); }
      { use ruffle_core::wiiflash_m111 as m; use std::sync::atomic::Ordering::Relaxed as R;
        println!("m111 shape registrations by origin (other, static, static variant, morph, drawing, glyph) {:?}", ruffle_render::backend::WIIFLASH_M111_ORIGINS.iter().map(|c| c.load(R)).collect::<Vec<_>>());
        if m::CHILD_PROBE.load(R) { println!("m111 child probe: lengths {:?} found {} pending {} case-insensitive {}", m::CHILD_LEN.iter().map(|c| c.load(R)).collect::<Vec<_>>(), m::CHILD_FOUND.load(R), m::CHILD_PENDING.load(R), m::CHILD_CASE_INSENSITIVE.load(R)); } }
      { use std::sync::atomic::Ordering::Relaxed as R9; use ruffle_core::wiiflash_m110 as c1;
        println!("m110 gc: fix {} | clip-reference cache hits checked {}, detached (off-stage) clips {}", c1::gc_fix(), c1::CACHE_HITS_CHECKED.load(R9), c1::DETACHED_HITS.load(R9));
        println!("m110 o2: switches {:?} | pending-removal walks {} skipped {} (ever marked {})", c1::NAMES.iter().zip(c1::SWITCHES.iter()).map(|(n, s)| format!("{n}={}", s.load(R9))).collect::<Vec<_>>(),
                 c1::PENDING_WALKS.load(R9), c1::PENDING_SKIPS.load(R9), c1::EVER_PENDING.load(R9));
        println!("m110 o3: cache textures released at removal {}", c1::CACHES_RELEASED.load(R9)); } }
    { use std::sync::atomic::Ordering::Relaxed as R8; let c: Vec<usize> = g::m45::CHURN.iter().map(|x| x.swap(0, R8)).collect(); println!("m108: allocations by size class (bit length of size; whole run) {:?}; live blocks {:?}", c, g::m45::CLS_N.iter().map(|x| x.load(R8)).collect::<Vec<_>>()); }
    { use std::sync::atomic::Ordering::Relaxed as R8; let e = &ruffle_core::wiiflash_m97_path::BY; println!("m108: path epoch walked {} skipped {}; changes by depth/name/parent/movie {}/{}/{}/{}", ruffle_core::wiiflash_m97_path::WALKED.load(R8), ruffle_core::wiiflash_m97_path::SKIPPED.load(R8), e[0].load(R8), e[1].load(R8), e[2].load(R8), e[3].load(R8)); }
    println!("m108: age eviction kept small rebuilt textures {}", wiiflash_gx::backend::m108e::KEPT.load(std::sync::atomic::Ordering::Relaxed));
    if let Some(w) = wiiflash_gx::backend::m107rb::take() { println!("m107: {w}"); } }
        println!("M93 tile-order filters: {} | lists {} (glow lists {}, unsupported-only {}) | glows {} ({} kpx) | fill {} ms blur {} ms composite {} ms | handed to M92 path {}",
                 if wiiflash_gx::filters::M93_TILED.load(std::sync::atomic::Ordering::Relaxed) { "on" } else { "OFF" },
                 m93_get(m93c::LISTS), m93_get(m93c::LISTS) - m93_get(m93c::NOOP_LISTS), m93_get(m93c::NOOP_LISTS), m93_get(m93c::GLOWS),
                 m93_get(m93c::KPX), m93_get(m93c::FILL_US) / 1000, m93_get(m93c::BLUR_US) / 1000, m93_get(m93c::COMP_US) / 1000,
                 m93_get(m93c::DECLINED));
        let s = ruffle_core::backend::audio::wiiflash_m93_sound::snapshot();
        println!("M93 sound starts: requests {} | refused at the 32-sound limit {} | refused by the decoder {} | most sounds at once {} | streams refused at the limit {}",
                 s[0], s[1], s[2], s[3], s[4]);
        println!("M95 voices (AudioManager lifecycle):");
        for l in g::measure::m95_voice_lines(&ruffle_core::backend::audio::wiiflash_m95_voice::snapshot()) {
            println!("{l}");
        }
        let a = ruffle_core::backend::audio::wiiflash_m93_audio::snapshot();
        println!("M93 early decode of overlapping repeats: {} | decodes {} ({} ms, worst {} us) | without a cache entry (M40 voice) {}",
                 if ruffle_core::backend::audio::wiiflash_m93_audio::on() { "on" } else { "OFF" }, a[0], a[1] / 1000, a[3], a[2]);
        // frames by cache renders (PC frames; each frame here is one Flash update and one render)
        let edges = [0u32, 1, 2, 4, 8, 16, 32];
        let mut hist = [(0u32, 0u64, 0u64); 7];
        for &(_, c, us) in &m93_frames {
            let k = edges.iter().rposition(|&e| c >= e).unwrap_or(0);
            hist[k].0 += 1;
            hist[k].1 += c as u64;
            hist[k].2 += us as u64;
        }
        let parts: Vec<String> = hist.iter().enumerate().map(|(k, h)| {
            let lab = if k + 1 < edges.len() { format!("{}-{}", edges[k], edges[k + 1] - 1) } else { format!("{}+", edges[k]) };
            format!("{lab}: {} frames, {} caches, submit {} ms", h.0, h.1, h.2 / 1000)
        }).collect();
        println!("M93 frames by cache renders: {}", parts.join(" | "));
        let tops: Vec<String> = g::m102_harness_alloc(|| {
            let mut top = m93_frames.clone();
            top.sort_by_key(|t| std::cmp::Reverse((t.1, t.2)));
            top.iter().take(10).map(|t| format!("f{} {} caches {} ms", t.0, t.1, t.2 / 1000)).collect()
        });
        println!("M93 frames with most cache renders: {}", tops.join(" | "));
    }
    println!("steady update: {} us (after {} warmup frames)", steady_avm_us / frames.saturating_sub(profile_warmup).max(1) as u128, profile_warmup);
    if let Some(path) = std::env::var_os("WIIFLASH_M109_ALLOC_TRACE") {
        use std::sync::atomic::Ordering::Relaxed;
        use wiiflash_memory_player::m109_atrace as t;
        t::ON.store(false, Relaxed);
        unsafe extern "system" { fn GetModuleHandleW(n: *const u16) -> usize; }
        let mut text = format!("allocs {} base {:x}
", t::ALLOCS.load(Relaxed), unsafe { GetModuleHandleW(core::ptr::null()) });
        for e in t::TAB.iter() { let a = e[0].load(Relaxed); if a != 0 { text += &format!("{:x} {}
", a, e[1].load(Relaxed)); } }
        for e in t::EDGE.iter() { let a = e[0].load(Relaxed); if a != 0 { text += &format!("e {:x} {:x} {}
", a, e[1].load(Relaxed), e[2].load(Relaxed)); } }
        let _ = std::fs::write(path, text);
    }
    println!("m109: steady update thread cycles {} k per update (QueryThreadCycleTime; PC only)", m109_steady_cycles / 1000 / frames.saturating_sub(profile_warmup).max(1) as u64);
    m54_ev_flush();
    println!("allocs: {} allocations in the run (PC count, all sizes)", wiiflash_memory_player::m45::M54_ALLOCS.load(std::sync::atomic::Ordering::Relaxed));
    if g::spill::ON.load(std::sync::atomic::Ordering::Relaxed) { println!("{}", g::spill::stats()); }
    println!("{}", g::m118::bitmapdata_line());
    println!("heap now {} KiB peak {} KiB", g::kib(g::heap_current()), g::kib(g::heap_peak()));
    println!("{}", g::dmaregion::report_line());
    {
        use wiiflash_gx::backend::m94r as q;
        let r = q::snapshot();
        let c = &m94_pressure.counters;
        println!("M94 residency: passes {} ({} us) | evicted gradients {} ({} KiB), SWF bitmaps {} ({} KiB) | rebuilt gradients {}, bitmaps {} ({} KiB, {} us; again {}, failed {}) | sources {} | unsafe skips {}",
            r[q::PASSES], r[q::PASS_US], r[q::EVICT_GRAD], r[q::EVICT_GRAD_KIB], r[q::EVICT_BMP], r[q::EVICT_BMP_KIB], r[q::REBUILD_GRAD],
            r[q::REBUILD_BMP], r[q::REBUILD_KIB], r[q::REBUILD_US], r[q::REBUILD_AGAIN], r[q::REBUILD_FAIL], r[q::SOURCES], r[q::UNSAFE_SKIP]);
        {
            use wiiflash_gx::backend::m102s as z;
            let t = z::snapshot();
            println!("M102 residency {} (age {}, {} frames): deferred handles {} (built later {}) | age passes {} ({} us) evicted {} ({} KiB), rebuilt after age {} ({} us) | pressure evicted {} ({} KiB) | draws refused for headroom {}, demand passes {} ({} KiB) | registration failures kept as deferred (core) {} | failed rebuilds by step: rows {}, whole-image decode {}, texture {} | critical floor {} KiB: passes {} released {} ({} KiB), rebuilds held by the margin {}",
                if z::on() { "on" } else { "OFF" }, if z::age_on() { "on" } else { "off" }, z::AGE_FRAMES.load(std::sync::atomic::Ordering::Relaxed),
                t[z::DEFERRED], t[z::DEFERRED_BUILT], t[z::AGE_PASSES], t[z::AGE_US], t[z::AGE_EVICT], t[z::AGE_EVICT_KIB],
                t[z::REBUILD_AFTER_AGE], t[z::REBUILD_AFTER_AGE_US], t[z::PRESS_EVICT], t[z::PRESS_EVICT_KIB], t[z::HEADROOM_REFUSED], t[z::DEMAND_PASSES], t[z::DEMAND_EVICT_KIB],
                ruffle_core::wiiflash_profile::M102_DEFERRED.load(std::sync::atomic::Ordering::Relaxed),
                t[z::FAIL_ROWS], t[z::FAIL_DECODE], t[z::FAIL_REGISTER],
                z::FLOOR_KIB.load(std::sync::atomic::Ordering::Relaxed), t[z::CRIT_PASSES], t[z::CRIT_EVICT], t[z::CRIT_EVICT_KIB], t[z::CRIT_GATE]);
        }
        {
            use wiiflash_gx::backend::m103s as z;
            let t = z::snapshot();
            println!("M103 {} (cull {}, scratch {}): culled shapes alpha0 {} outside {} (evicted textures not rebuilt {}) | visible texture KiB last frame {} ({} tex), max {} | culled texture KiB last frame {} ({} tex), max {} | rebuild attempts {} failed {} | gated: retry {} obtainable {} | wide critical released {} ({} KiB) | lazy registrations {} | crop textures {} (saved {} KiB), grown {}, draws skipped {} | full-resolution crops of >1024 images {}, slid {}, capped {}",
                if z::on() { "on" } else { "OFF" }, if z::cull_on() { "on" } else { "off" }, if z::scratch_on() { "on" } else { "off" },
                t[z::CULL_ALPHA], t[z::CULL_OFF], t[z::CULL_EVICTED], t[z::VIS_KIB], t[z::VIS_N], t[z::VIS_MAX_KIB], t[z::CULL_KIB], t[z::CULL_N],
                t[z::CULL_MAX_KIB], t[z::ATTEMPTS], t[z::ATTEMPT_FAILS], t[z::GATE_RETRY], t[z::GATE_AVAIL], t[z::WIDE_EVICT], t[z::WIDE_EVICT_KIB],
                ruffle_core::wiiflash_profile::M103_LAZY.load(std::sync::atomic::Ordering::Relaxed),
                t[z::CROP_BUILDS], t[z::CROP_SAVED_KIB], t[z::CROP_GROW], t[z::CROP_SKIP], t[z::CROP_BIG], t[z::CROP_SLIDE], t[z::CROP_CAPPED]);
        }
        {
            use wiiflash_gx::backend::m104s as z;
            let t = z::snapshot();
            println!("M104 {} (tiles {}): big-bitmap tiles built {} ({} us, worst {} us), failed {} | tile draws {} | dropped (bound) {} | released by residency {} ({} KiB) | live {} KiB | draws back on the M103 path {}",
                if z::on() { "on" } else { "OFF" }, if z::tiles_on() { "on" } else { "off" }, t[z::BUILDS], t[z::BUILD_US], t[z::BUILD_WORST_US],
                t[z::BUILD_FAILED], t[z::DRAWS], t[z::DROPPED], t[z::RELEASED], t[z::RELEASED_KIB], t[z::LIVE_KIB], t[z::FALLBACK]);
            let c = ruffle_core::wiiflash_profile::m104_cache::snapshot();
            println!("M104 bitmap caches: re-rendered new {} invalidated {} matrix {} size {} | reused {} | entries not drawn {} (over the GX limit {}) | over 1024 drawn without the cache {} | failed renders marked {} rendered again {} | ColorMatrix {} ({} us)",
                c[0], c[1], c[2], c[3], c[4], t[z::CACHE_SKIPPED], t[z::CACHE_TOO_LARGE], t[z::CACHE_UNCACHED], t[z::CACHE_RETRY_MARKED], c[5], t[z::CMATRIX], t[z::CMATRIX_US]);
        }
        // Mission 99: failed rebuilds (time) and the rebuild gate; stack guard stops.
        use wiiflash_gx::backend::m99g as y;
        let m = y::snapshot();
        println!("M99 rebuild gate {}: failed rebuilds {} ({} us) | refused before decoding {} | skipped while backing off {} | retried early (memory freed) {} | rebuilt after failing {} | stack guard stops {}",
            if y::ON.load(std::sync::atomic::Ordering::Relaxed) { "on" } else { "OFF" }, m[y::FAILS], m[y::FAIL_US], m[y::PROBE_REFUSED], m[y::SKIPPED],
            m[y::RETRY_FREED], m[y::RECOVERED], ruffle_core::wiiflash_profile::M99_STACK_TRIPS.load(std::sync::atomic::Ordering::Relaxed));
        println!("M99 stack: deepest AVM1/AVM2 call at {} KiB of the player stack (PC x86-64 frames)", ruffle_core::wiiflash_profile::m99_stack_deepest() / 1024);
        println!("M94 pressure: checks {} hard {} soft {} passes {} shape trims {} restores {} | lowest obtainable {} KiB | step total {} us worst {} us | shapes released {} KiB",
            c[g::m94::C_CHECKS], c[g::m94::C_HARD], c[g::m94::C_SOFT], c[g::m94::C_PASSES], c[g::m94::C_TRIMS], c[g::m94::C_RESTORES],
            m94_pressure.min_avail.map_or(-1, |v| (v / 1024) as i64), m94_us, m94_worst,
            g::m94::SHAPE_RELEASED.load(std::sync::atomic::Ordering::Relaxed));
        if let Some(b) = g::backend::<SoftDevice>(&mut p) {
            let k = b.m94_census();
            println!("M94 census now: gradients resident {} ({} KiB), evicted {} | SWF bitmaps with a source resident {} ({} KiB), evicted {}",
                k[0], k[1], k[2], k[3], k[4], k[5]);
            let (sizes, dups, dup_kib) = b.m94_gradient_census();
            let parts: Vec<String> = sizes.iter().map(|(w, h, n, k)| format!("{w}x{h} {n} ({k} KiB)")).collect();
            println!("M94 gradient textures resident by size: {} | identical texels under another key: {} ({} KiB)", parts.join(", "), dups, dup_kib);
        }
        println!("M94 shape re-parses during the run: {} ({} us)", ruffle_core::shape_cache::M94_REPARSE_N.load(std::sync::atomic::Ordering::Relaxed),
            ruffle_core::shape_cache::M94_REPARSE_US.load(std::sync::atomic::Ordering::Relaxed));
    }
    {
        use ruffle_render::tessellator::m58_stats as t;
        use std::sync::atomic::Ordering::Relaxed;
        println!("M58 shape buffers: draws {} grew {} dropped {} | kept {} KiB (peak {}) | largest draw {} KiB | reuse {}",
                 t::DRAWS.load(Relaxed), t::GREW.load(Relaxed), t::DROPPED.load(Relaxed), t::KEPT_BYTES.load(Relaxed) / 1024,
                 t::KEPT_PEAK.load(Relaxed) / 1024, t::MAX_DRAW_BYTES.load(Relaxed) / 1024,
                 if ruffle_render::tessellator::WIIFLASH_M58_REUSE.load(Relaxed) { "on" } else { "off" });
        println!("M59 GC pacing: {}", if ruffle_core::WIIFLASH_M59_GC_PACING.load(Relaxed) { "on" } else { "off" });
        println!("M100: Push string cache {} reused, {} made ({})",
                 ruffle_core::WIIFLASH_M100_STR_COUNTS[0].load(Relaxed), ruffle_core::WIIFLASH_M100_STR_COUNTS[1].load(Relaxed),
                 if ruffle_core::WIIFLASH_M100_AVM1.load(Relaxed) { "on" } else { "off" });
    }
    mem_line("steady (end of run)");
    {
        let cache = g::backend::<SoftDevice>(&mut p).map(|b| b.cache_bytes());
        for l in g::memory_report_lines(&p, &info, cache) {
            println!("memcount: {l}");
        }
    }
    println!("gc: {} live Gc objects before full cycle", p.wiiflash_gc_count());
    mem_table();
    p.wiiflash_finish_gc_cycle();
    println!("gc: {} live Gc objects after full cycle", p.wiiflash_gc_count());
    mem_line("steady after full GC cycle");
    mem_series(frames);
    // Mission 110: no frame in flight while the player (GC arena first, renderer last) is destroyed.
    if let Some(b) = g::backend::<SoftDevice>(&mut p) { b.m110_sync(); }
    drop(p);
    drop(proxy);
    drop(built);
    drop(player);
    ruffle_core::wiiflash_m155::end_session(); // Mission 155.1 (B2)
    ruffle_core::shape_cache::clear(); // parsed shapes of the unloaded game
    ruffle_render::commands::wiiflash_m138_release_commands(); // Mission 138: the kept frame command vector
    mem_line("after unload (player, audio and loaders dropped)");
    if g::wiimodel::ON.load(std::sync::atomic::Ordering::Relaxed) { println!("after unload: {}", g::wiimodel::line()); }
    println!("{} [final]", g::m120::line());
    println!("m155 line: {}", g::m155::line()); println!("m156 line: {}", g::m156::line());
    println!("m110 final: violations {} (including teardown)", wiiflash_gx::m110::VIOLATIONS.load(std::sync::atomic::Ordering::Relaxed));
    mem_series(u32::MAX);
}

/// Live bytes excluding what only the PC harness allocates (framebuffer, PNG
/// snapshots, the whole-run audio capture).
fn game_bytes() -> usize {
    #[cfg(feature = "memprof")]
    {
        g::heap_current() - g::memprof::CUR[ruffle_core::memtag::HARNESS as usize].load(std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(not(feature = "memprof"))]
    {
        g::heap_current()
    }
}

fn mem_line(when: &str) {
    println!("mem: {when}: {} KiB (excl. PC-harness buffers), total {} KiB, peak {} KiB",
             g::kib(game_bytes()), g::kib(g::heap_current()), g::kib(g::heap_peak()));
}

/// One compact line: frame, game bytes, and every non-trivial category (KiB).
fn mem_series(f: u32) {
    #[allow(unused_mut)]
    let t3 = wiiflash_gx::backend::m103s::snapshot();
    let m99 = wiiflash_gx::backend::m99g::snapshot();
    use wiiflash_gx::backend::m103s as z3;
    // Mission 103: limit use (what the Wii budget counts), visible / culled texture KiB of the last frame, rebuild
    // attempts / failures, M99 skips (cumulative), GX texture KiB.
    let mut line = format!("memseries: f={f} game={} limit_use={} vis={} cull={} att={} fail={} skip={} tex={}", g::kib(game_bytes()),
        g::kib(g::heap_current_for_limit()), t3[z3::VIS_KIB], t3[z3::CULL_KIB], t3[z3::ATTEMPTS], t3[z3::ATTEMPT_FAILS],
        m99[wiiflash_gx::backend::m99g::SKIPPED], wiiflash_gx::device_stats()[0] >> 10);
    #[cfg(feature = "memprof")]
    for (i, (_, cur, ..)) in g::memprof::rows().into_iter().enumerate() {
        if cur >= 64 << 10 {
            line += &format!(" t{i}={}", cur >> 10);
        }
    }
    println!("{line}");
}

fn mem_table() {
    #[cfg(feature = "memprof")]
    {
        let h = ruffle_core::memtag::HARNESS as usize;
        let snap = g::memprof::SNAP_TOTAL.load(std::sync::atomic::Ordering::Relaxed);
        let harness_at_peak = g::memprof::AT_PEAK[h].load(std::sync::atomic::Ordering::Relaxed);
        println!("memtag: peak {} KiB of which PC-harness {} KiB -> game peak ~{} KiB; live blocks {}",
                 g::kib(snap), g::kib(harness_at_peak), g::kib(snap.saturating_sub(harness_at_peak)),
                 g::memprof::BLOCKS.load(std::sync::atomic::Ordering::Relaxed));
        println!("memtag: {:<44} {:>10} {:>10} {:>10} {:>9} {:>11} {:>11}", "category", "now KiB", "peak KiB", "@peak KiB", "allocs", "in KiB", "freed KiB");
        for (i, (n, cur, peak, at, allocs, bin, bout)) in g::memprof::rows().into_iter().enumerate() {
            if allocs == 0 && cur == 0 {
                continue;
            }
            println!("memtag: {:<44} {:>10} {:>10} {:>10} {:>9} {:>11} {:>11}  [{i}]", n, cur / 1024, peak / 1024, at / 1024, allocs, bin / 1024, bout / 1024);
            println!("memtagmax: [{i}] largest single allocation {} KiB", g::memprof::MAX_ONE[i].load(std::sync::atomic::Ordering::Relaxed) / 1024);
        }
        // Mission 120 (M1): live GC objects per Rust type (bytes = GC header + value; 64-bit PC sizes)
        for (n, c, b) in gc_arena::metrics::live_types::rows() {
            if c > 0 { println!("gc-live: {:>9} {:>11} {}", c, b, n); }
        }
    }
}

fn write_wav(path: &std::path::Path, pcm: &[i16]) {
    let data_len = (pcm.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&48000u32.to_le_bytes());
    v.extend_from_slice(&(48000u32 * 4).to_le_bytes());
    v.extend_from_slice(&4u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        v.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, v).unwrap();
}

/// Mission 125 (F1): the live large-block table (WIIFLASH_M125_BIG): ptr -> (size, frame made, (gx tag, core tag), stack).
type M125Big = std::collections::HashMap<usize, (usize, usize, (u8, u8), std::backtrace::Backtrace)>;
static M125_BIG: std::sync::Mutex<Option<M125Big>> = std::sync::Mutex::new(None);
/// Mission 125 (F1): prints the live large blocks, largest first, each with the frames of its stack that are ours.
std::thread_local! {
    /// Mission 125 (F1): this thread is inside the large-block hook or printing the table (allocations then are not
    /// recorded: resolving stacks allocates large blocks while the table is locked).
    static M125_BIG_IN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
fn m125_big_print(f: u64) {
    let _t = ruffle_core::memtag::scope(ruffle_core::memtag::HARNESS);
    if M125_BIG_IN.with(|g| g.replace(true)) {
        return;
    }
    struct Out;
    impl Drop for Out {
        fn drop(&mut self) {
            M125_BIG_IN.with(|g| g.set(false));
        }
    }
    let _out = Out;
    let Ok(g) = M125_BIG.lock() else { return };
    let Some(t) = g.as_ref() else { return };
    let mut v: Vec<_> = t.iter().collect();
    v.sort_by_key(|(_, e)| std::cmp::Reverse(e.0));
    let total: usize = v.iter().map(|(_, e)| e.0).sum();
    println!("m125big f{f}: {} live blocks, {} KiB", v.len(), total / 1024);
    for (p, (size, made, tags, bt)) in v.iter().take(80) {
        let s = bt.to_string();
        let keep: Vec<String> = s
            .lines()
            .filter(|l| !l.trim_start().starts_with("at ") && l.contains(": "))
            .map(|l| l.split(": ").nth(1).unwrap_or("").to_string())
            .filter(|l| !l.starts_with("std::") && !l.starts_with("core::") && !l.starts_with("alloc::") && !l.contains("backtrace") && !l.contains("m54_ev") && !l.contains("hook") && !l.contains("GlobalAlloc") && !l.contains("__rust") && !l.contains("dmaregion") && !l.contains("CountingAlloc"))
            .take(9)
            .collect();
        println!("m125big f{f}: {:>9} B at {:x} made f{made} tags gx {} core {} | {}", size, p, tags.0, ruffle_core::memtag::NAMES.get(tags.1 as usize).copied().unwrap_or("?"), keep.join(" < "));
    }
    // every live block grouped by its stack (our frames): bytes and count per owner, largest first
    let mut groups: std::collections::HashMap<String, (usize, usize)> = std::collections::HashMap::new();
    for (_, (size, _, tags, bt)) in v.iter() {
        let s = bt.to_string();
        let keep: Vec<String> = s
            .lines()
            .filter(|l| !l.trim_start().starts_with("at ") && l.contains(": "))
            .map(|l| l.split(": ").nth(1).unwrap_or("").to_string())
            .filter(|l| !l.starts_with("std::") && !l.starts_with("core::") && !l.starts_with("alloc::") && !l.starts_with("<alloc::") && !l.starts_with("<core::") && !l.starts_with("<std::") && !l.contains("hashbrown") && !l.contains("allocator_api2") && !l.contains("backtrace") && !l.contains("m54_ev") && !l.contains("hook") && !l.contains("GlobalAlloc") && !l.contains("__rust") && !l.contains("dmaregion") && !l.contains("CountingAlloc"))
            .take(7)
            .collect();
        let k = format!("core {} | {}", ruffle_core::memtag::NAMES.get(tags.1 as usize).copied().unwrap_or("?"), keep.join(" < "));
        let e = groups.entry(k).or_default();
        e.0 += *size;
        e.1 += 1;
    }
    let mut gv: Vec<_> = groups.into_iter().collect();
    gv.sort_by_key(|(_, e)| std::cmp::Reverse(e.0));
    for (k, (bytes, n)) in gv.iter().take(40) {
        println!("m125big group f{f}: {:>8} KiB {:>6} blocks | {}", bytes / 1024, n, k);
    }
}

/// Mission 54: flush function of the allocation event log (set when M54_EV is on).
static M54_EV_FLUSH_FN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn m54_ev_flush() {
    let f = M54_EV_FLUSH_FN.load(std::sync::atomic::Ordering::Relaxed);
    if f != 0 {
        // SAFETY: only ever set from a `fn()`.
        let f: fn() = unsafe { std::mem::transmute::<usize, fn()>(f) };
        f();
    }
}

/// Mission 102 (PC): one residency census line set (bytes by reason, idle bytes), plus the memory and M94/M99 counters.
fn m102_census_print(p: &mut ruffle_core::Player, f: u32, age: u64, rows: bool) {
    use wiiflash_gx::backend::m102c;
    let root = p.current_frame().unwrap_or(0);
    let Some(b) = g::backend::<SoftDevice>(p) else { return };
    let (c, list) = b.m102_census(age, rows);
    println!("M102 census f{f}: root timeline frame {root}");
    let r = wiiflash_gx::backend::m94r::snapshot();
    let y = wiiflash_gx::backend::m99g::snapshot();
    println!("M102 census f{f}: resident {} KiB in {} textures | idle >= {age} frames {} KiB | heap {} KiB (limit use {} KiB) | refusals {} | evicted bmp {} ({} KiB) grad {} ({} KiB) | rebuild fails {} skipped {}",
        c.resident() / 1024, c.count.iter().sum::<u32>(), c.idle_bytes / 1024, g::kib(g::heap_current()), g::kib(g::heap_current_for_limit()),
        g::m94::refusals(), r[wiiflash_gx::backend::m94r::EVICT_BMP], r[wiiflash_gx::backend::m94r::EVICT_BMP_KIB],
        r[wiiflash_gx::backend::m94r::EVICT_GRAD], r[wiiflash_gx::backend::m94r::EVICT_GRAD_KIB],
        y[wiiflash_gx::backend::m99g::FAILS], y[wiiflash_gx::backend::m99g::SKIPPED]);
    for i in 0..m102c::NR {
        if c.count[i] > 0 {
            println!("M102 census f{f}:   {:>9} KiB {:>5} x  {}", c.bytes[i] / 1024, c.count[i], m102c::REASON_NAMES[i]);
        }
    }
    let mut list = list;
    list.sort_by_key(|r| std::cmp::Reverse(r.bytes));
    for r in list.iter().filter(|r| r.bytes >= 64 << 10) {
        println!("M102 row f{f}: {:<13} {:>5}x{:<5} {:>8} KiB idle {:>6} rebuilds {:>3} strong {:>3}  {}",
            m102c::KIND_NAMES[r.kind as usize], r.w, r.h, r.bytes / 1024, r.idle, r.rebuilds, r.strong, m102c::REASON_NAMES[r.reason as usize]);
    }
}

/// Mission 109: CPU cycles charged to this thread so far (Windows QueryThreadCycleTime; preemption does not count).
fn m109_cycles() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut core::ffi::c_void;
        fn QueryThreadCycleTime(thread: *mut core::ffi::c_void, cycles: *mut u64) -> i32;
    }
    let mut c = 0u64;
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut c) };
    c
}
