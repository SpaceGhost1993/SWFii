//! Mission 96 copy of lifecycle-m49 with a survivor tracer (PC only): M96_SURV=1 lists every allocation made while
//! game 1 was loaded that is still live after its unload as (sequence number, size); M96_SURV_SEQ=n,n,... (second
//! run, same arguments) prints the call stack of exactly those allocations (the run is deterministic: pinned clock,
//! no audio, no threads; each stack is checked against the size seen in the first run).
//! Mission 48 (PC only, needs the memprof feature): repeated load -> play -> unload cycles in ONE process.
//! The sequence per game is lifecycle-m31's, which follows wii.rs play()'s memory steps with the Wii's streamed
//! loader (mode m34): load_movie_file with the Wii's checks, build player, audio session, frames, flush saves, end
//! session, drop player, clear shape cache, release diagnostics. Added in M48:
//!  - std threads started during each game (std spawn hook, inherited by every thread this one starts);
//!  - OS threads alive in the process after each unload (Toolhelp32 snapshot);
//!  - process working set / private bytes after each unload (Windows; process-level, NOT a leak measure);
//!  - pinned clock (bench time = frame * 33 ms) and FNV-1a hashes of the frame at the middle and at the end, so
//!    repeated loads of the same game can be compared for output consistency.
//! Rust-heap figures come from the memprof counting allocator: "born in this game and alive" lists exactly the blocks
//! allocated while that game was loaded that are still live after its unload (the live-object leak measure).
//! It cannot show libogc thread stacks, newlib fragmentation or addresses: the PC heap is not the Wii heap.
//! usage: lifecycle-m48 <saves_dir> <frames> <budget KiB, 0 = none> <swf>...
#![cfg_attr(feature = "memprof", feature(thread_spawn_hook))]
use wiiflash_gx::soft::SoftDevice;
use wiiflash_memory_player as g;
use wiiflash_memory_player::controls::{Controls, bit};

#[cfg(not(feature = "memprof"))]
fn main() {
    eprintln!("lifecycle-m48 needs the memprof feature");
    std::process::exit(2);
}

#[cfg(feature = "memprof")]
fn main() {
    let code = std::thread::Builder::new().stack_size(4 << 20).spawn(run).unwrap().join().unwrap();
    std::process::exit(code);
}

#[cfg(feature = "memprof")]
mod win {
    #[repr(C)]
    #[derive(Default)]
    struct Pmc {
        cb: u32,
        page_faults: u32,
        peak_ws: usize,
        ws: usize,
        a: usize,
        b: usize,
        c: usize,
        d: usize,
        pagefile: usize,
        peak_pagefile: usize,
        private: usize,
    }
    #[repr(C)]
    struct Te32 {
        size: u32,
        usage: u32,
        tid: u32,
        owner: u32,
        base_pri: i32,
        delta_pri: i32,
        flags: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetCurrentProcessId() -> u32;
        fn K32GetProcessMemoryInfo(h: isize, p: *mut Pmc, cb: u32) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Thread32First(h: isize, te: *mut Te32) -> i32;
        fn Thread32Next(h: isize, te: *mut Te32) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }
    /// (working set, private bytes) in KiB
    pub fn mem() -> (usize, usize) {
        let mut p = Pmc { cb: std::mem::size_of::<Pmc>() as u32, ..Default::default() };
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut p, p.cb) };
        (p.ws / 1024, p.private / 1024)
    }
    pub fn threads() -> usize {
        unsafe {
            let h = CreateToolhelp32Snapshot(4, 0);
            if h == -1 {
                return 0;
            }
            let me = GetCurrentProcessId();
            let mut te = Te32 { size: std::mem::size_of::<Te32>() as u32, usage: 0, tid: 0, owner: 0, base_pri: 0, delta_pri: 0, flags: 0 };
            let mut n = 0;
            let mut ok = Thread32First(h, &mut te);
            while ok != 0 {
                if te.owner == me {
                    n += 1;
                }
                te.size = std::mem::size_of::<Te32>() as u32;
                ok = Thread32Next(h, &mut te);
            }
            CloseHandle(h);
            n
        }
    }
}

#[cfg(feature = "memprof")]
static SPAWNED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(feature = "memprof")]
fn pins(e: usize) -> (usize, usize, String) {
    use g::memprof as m;
    use std::sync::atomic::Ordering::Relaxed;
    let mut tags: Vec<(usize, usize, &str)> = (0..m::N)
        .map(|t| (m::EP_TAG_B[e][t].load(Relaxed), m::EP_TAG_N[e][t].load(Relaxed), ruffle_core::memtag::NAMES[t]))
        .filter(|x| x.1 > 0)
        .collect();
    tags.sort_by(|a, b| b.1.cmp(&a.1));
    let s = tags.iter().take(6).map(|(b, n, name)| format!("{name} {n}/{b}B")).collect::<Vec<_>>().join(", ");
    (m::EP_N[e].load(Relaxed), m::EP_B[e].load(Relaxed), s)
}

#[cfg(feature = "memprof")]
fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3))
}

#[cfg(feature = "memprof")]
mod surv {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::sync::atomic::Ordering::Relaxed;
    thread_local! {
        static IN: Cell<bool> = const { Cell::new(false) };
        static SEQ: Cell<u64> = const { Cell::new(0) };
        static LIVE: RefCell<HashMap<usize, (u64, usize)>> = RefCell::new(HashMap::new());
        static WANT: RefCell<HashMap<u64, usize>> = RefCell::new(HashMap::new());
        static GOT: RefCell<Vec<(u64, usize, String)>> = const { RefCell::new(Vec::new()) };
        static BYTAG: RefCell<HashMap<usize, String>> = RefCell::new(HashMap::new());
        static TAGSZ: Cell<(usize, usize)> = const { Cell::new((usize::MAX, 0)) };
    }
    pub static EPOCH_WATCH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    fn hook(kind: usize, p: usize, size: usize, q: usize, _old: usize) {
        if IN.with(|g| g.replace(true)) {
            return;
        }
        let k = kind & 0xff;
        if k == 3 || k == 4 {
            LIVE.with(|l| l.borrow_mut().remove(&q));
            BYTAG.with(|l| l.borrow_mut().remove(&q));
        }
        if k != 4 && wiiflash_memory_player::memprof::EPOCH.load(Relaxed) == EPOCH_WATCH.load(Relaxed) {
            let s = SEQ.with(|c| { let v = c.get() + 1; c.set(v); v });
            LIVE.with(|l| l.borrow_mut().insert(p, (s, size)));
            let (tg, tsz) = TAGSZ.with(|c| c.get());
            if size == tsz && ruffle_core::memtag::current() as usize == tg {
                let bt = std::backtrace::Backtrace::force_capture().to_string();
                let keep: Vec<&str> = bt.lines().filter(|l| l.contains("overlays") || l.contains("avm1-m96") || l.contains(": ")).take(70).collect();
                BYTAG.with(|l| l.borrow_mut().insert(p, format!("seq {s} size {size}
{}", keep.join("
"))));
            }
            if let Some(sz) = WANT.with(|w| w.borrow().get(&s).copied()) {
                let bt = std::backtrace::Backtrace::force_capture().to_string();
                let keep: Vec<&str> = bt.lines().filter(|l| !l.contains("rust-src") && !l.contains("library\\") ).take(60).collect();
                GOT.with(|g| g.borrow_mut().push((s, sz, format!("size {size} (first run {sz})
{}", keep.join("
")))));
            }
        }
        IN.with(|g| g.set(false));
    }
    /// Mission 96: M96_EV_FILE=<path> writes every allocation event in the M54/M57 event-log format for the newlib
    /// replay model (frame = global step: games run one after another, unload steps included).
    pub static STEP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static OUT: std::sync::Mutex<Option<std::io::BufWriter<std::fs::File>>> = std::sync::Mutex::new(None);
    fn ev_hook(kind: usize, p: usize, size: usize, q: usize, old: usize) {
        use std::io::Write;
        if IN.with(|g| g.replace(true)) {
            return;
        }
        if let Ok(mut g) = OUT.try_lock() {
            if let Some(w) = g.as_mut() {
                let f = STEP.load(Relaxed);
                let (gt, ct) = (wiiflash_gx::memtag::current(), ruffle_core::memtag::current());
                let _ = writeln!(w, "{f} {} {p:x} {size} {q:x} {old} {gt} {ct} 0 0 {}", kind & 0xff, kind >> 8);
            }
        }
        IN.with(|g| g.set(false));
    }
    pub fn flush() {
        use std::io::Write;
        IN.with(|g| g.set(true));
        if let Ok(mut g) = OUT.lock() {
            if let Some(w) = g.as_mut() {
                let _ = w.flush();
            }
        }
        IN.with(|g| g.set(false));
    }
    pub fn install() -> bool {
        if let Some(path) = std::env::var_os("M96_EV_FILE") {
            *OUT.lock().unwrap() = Some(std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(path).unwrap()));
            wiiflash_memory_player::m45::M54_EV_HOOK.store(ev_hook as fn(usize, usize, usize, usize, usize) as usize, Relaxed);
            wiiflash_memory_player::m45::M54_EV_MIN.store(0, Relaxed);
            println!("M96: allocation event log ON");
            return false;
        }
        let on = std::env::var_os("M96_SURV").is_some() || std::env::var_os("M96_SURV_SEQ").is_some();
        if let Ok(v) = std::env::var("M96_SURV_SEQ") {
            for it in v.split(',') {
                let mut x = it.split(':');
                if let (Some(a), Some(b)) = (x.next(), x.next()) {
                    WANT.with(|w| w.borrow_mut().insert(a.parse().unwrap(), b.parse().unwrap()));
                }
            }
        }
        if let (Ok(t), Ok(z)) = (std::env::var("M96_SURV_TAG"), std::env::var("M96_SURV_SIZE")) {
            TAGSZ.with(|c| c.set((t.parse().unwrap(), z.parse().unwrap())));
        }
        if on {
            wiiflash_memory_player::m45::M54_EV_HOOK.store(hook as fn(usize, usize, usize, usize, usize) as usize, Relaxed);
            wiiflash_memory_player::m45::M54_EV_MIN.store(0, Relaxed);
        }
        on
    }
    pub fn report(e: usize) {
        IN.with(|g| g.set(true));
        let mut v: Vec<(u64, usize)> = LIVE.with(|l| l.borrow().values().copied().collect());
        v.sort();
        println!("M96 survivors born in epoch {e} and live now: {} blocks, {} B", v.len(), v.iter().map(|x| x.1).sum::<usize>());
        println!("M96_SURV_SEQ={}", v.iter().map(|(s, z)| format!("{s}:{z}")).collect::<Vec<_>>().join(","));
        GOT.with(|g| for (s, _, t) in g.borrow().iter() { println!("--- survivor seq {s}: {t}"); });
        BYTAG.with(|g| for t in g.borrow().values() { println!("--- tagged survivor {t}"); });
        IN.with(|g| g.set(false));
    }
}

#[cfg(feature = "memprof")]
fn run() -> i32 {
    use std::sync::atomic::Ordering::Relaxed;
    std::thread::add_spawn_hook(|_| {
        SPAWNED.fetch_add(1, Relaxed);
        || {}
    });
    let a: Vec<String> = std::env::args().collect();
    let saves = a[1].clone();
    let frames: u32 = a[2].parse().unwrap();
    let budget: usize = a[3].parse::<usize>().unwrap() * 1024;
    let paths = &a[4..];
    wiiflash_gx::backend::HARDWARE_AA.store(std::env::var_os("M25_FORCE_AA").is_some(), Relaxed);
    // Mission 49 copy: WIIFLASH_M49_OFF=1 = the M47 bitmap registration path (A/B in the same binary).
    let m49_off = std::env::var_os("WIIFLASH_M49_OFF").is_some();
    let force_at: Option<u32> = std::env::var("M49_FORCE_DECODE").ok().and_then(|s| s.parse().ok());
    let force_mode: u8 = std::env::var("M49_FORCE_MODE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    if force_at.is_some() {
        println!("M49 variant: forced registration mode {force_mode} (0 all largest-first, 1 all largest-last, 2 largest only)");
    }
    wiiflash_gx::backend::M49_RGB_DIRECT.store(!m49_off, Relaxed);
    ruffle_render::utils::WIIFLASH_M49_JPEG_ALPHA_IN_PLACE.store(!m49_off, Relaxed);
    println!("M49 variant: {}", if m49_off { "M47 path (RGB direct OFF)" } else { "M49 (RGB direct ON)" });
    // Mission 54 copy: WIIFLASH_M54_OFF=1 = the M53 geometry behaviour (no scale sharing, no idle eviction).
    if std::env::var_os("WIIFLASH_M54_OFF").is_some() {
        wiiflash_gx::backend::M54_SHARE.store(false, Relaxed);
        wiiflash_gx::backend::M54_EVICT.store(false, Relaxed);
    }
    println!("M54 variant: share {} evict {}", wiiflash_gx::backend::M54_SHARE.load(Relaxed), wiiflash_gx::backend::M54_EVICT.load(Relaxed));
    // Mission 96: M96_SESSION_OFF=1 = the M95 behaviour (no warm-up, no release at unload)
    g::m96::set_session(std::env::var_os("M96_SESSION_OFF").is_none());
    g::m96::warm_up();
    println!("M96 session rules {} | warm-up decoded {} samples", g::m96::SESSION.load(Relaxed), g::m96::WARM_SAMPLES.load(Relaxed));
    let surv_on = surv::install();
    g::diag::install(None);
    g::set_heap_limit(budget);
    let controls = Controls::default();
    let mut scratch = Box::new([0i16; g::audio::MIX_CHUNK * 2]);
    let mut float = Box::new([0f32; g::audio::MIX_CHUNK * 2]);
    // Mission 57: WIIFLASH_M57_PCREGION=<MiB> runs the GX DMA region against a simulated arena (region line per cycle)
    if let Some(m) = std::env::var("WIIFLASH_M57_PCREGION").ok().and_then(|v| v.parse::<usize>().ok()) {
        println!("M57 region simulation installed: {}", g::dmaregion::install_pc_simulation(m << 20));
    }
    let baseline = g::heap_current();
    let (ws0, pv0) = win::mem();
    println!("M48 lifecycle | budget {} KiB | baseline Rust heap {} KiB, {} blocks | OS threads {} | WS {} KiB private {} KiB",
             budget / 1024, g::kib(baseline), g::memprof::BLOCKS.load(Relaxed), win::threads(), ws0, pv0);
    let t0 = std::time::Instant::now();
    let mut failures = 0;
    for (k, path) in paths.iter().enumerate() {
        let name = std::path::Path::new(path).file_name().unwrap().to_string_lossy().to_string();
        let e_game = 2 * k + 1;
        g::memprof::EPOCH.store(e_game, Relaxed);
        g::reset_heap_peak();
        // Mission 49: per-load bitmap decode counters, largest decode-tagged block and the per-tag snapshot at the peak.
        g::memprof::reset_peaks();
        for x in g::memprof::MAX_ONE.iter() {
            x.store(0, Relaxed);
        }
        let dec0 = (ruffle_core::memtag::counters::get(&ruffle_core::memtag::counters::BITMAP_DECODES),
                    ruffle_core::memtag::counters::get(&ruffle_core::memtag::counters::BITMAP_DECODE_BYTES));
        let started = g::heap_current();
        let spawned0 = SPAWNED.load(Relaxed);
        let lt = std::time::Instant::now();
        let mut hashes = (0u64, 0u64);
        surv::STEP.fetch_add(1, Relaxed);
        println!("   M96 step {} = load of game {}", surv::STEP.load(Relaxed), k + 1);
        let result: Result<u32, String> = (|| {
            let url = g::movie_url(&format!("sd:/wiiflash/games/{name}"));
            let s = g::load_movie_file(std::path::Path::new(path), url.clone(), |head, _| {
                let need = head.declared + (10 << 20);
                let room = g::heap_limit().saturating_sub(g::heap_current());
                if g::heap_limit() != 0 && need > room {
                    return Err(("checking free memory", format!("needs at least {} KiB, {} KiB free", need / 1024, room / 1024)));
                }
                g::check_parse_room_for(head.declared).map_err(|e| ("checking free memory", e))
            }).map_err(|(stage, e)| format!("{stage}: {e}"))?;
            let movie = s.movie;
            let fs_root = std::fs::canonicalize(path).ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default();
            let mut built = g::build_player(SoftDevice::new(640, 480), movie, Box::new(g::storage::SdStorage::new(&saves)),
                                            None, true, &url, "sd:/wiiflash/games", fs_root);
            let (player, proxy) = (built.player.clone(), built.proxy.take());
            if let Some(px) = proxy {
                g::audio::start_session(px);
            }
            let mut input = g::InputState::default();
            {
                let mut p = player.lock().unwrap();
                for f in 0..frames {
                    surv::STEP.fetch_add(1, Relaxed);
                    ruffle_core::wiiflash_profile::set_bench_time(Some(f * 33));
                    let x = 40.0 + (f as f64 * 37.0) % 560.0;
                    let y = 60.0 + (f as f64 * 23.0) % 400.0;
                    let held = if f % 10 < 2 { bit::A } else { 0 };
                    input.update(&mut p, &controls, held, Some((x, y)), t0 + std::time::Duration::from_millis(f as u64 * 33));
                    g::run_frame(&mut p);
                    // Mission 49 (PC measurement only, opt-in): at frame M49_FORCE_DECODE, every bitmap character of
                    // the loaded movies is registered through BitmapCharacter::bitmap_handle (the renderer's own
                    // path, handles kept as the player keeps them), largest compressed JPEG first, so the whole-game
                    // peak includes the large JPEG decodes on top of the resident game.
                    if force_at == Some(f) {
                        let (n, t) = p.mutate_with_update_context(|ctx| {
                            let t = std::time::Instant::now();
                            let n = ruffle_core::wiiflash_m49_probe::register_all_bitmaps(ctx, force_mode);
                            (n, t.elapsed().as_millis())
                        });
                        println!("   m49 | frame {f}: forced registration of {} bitmap characters ({} ok) in {t} ms; heap now {} KiB, peak so far {} KiB",
                                 n.0, n.1, g::kib(g::heap_current()), g::kib(g::heap_peak()));
                    }
                    g::render(&mut p);
                    if f + 1 == frames / 2 || f + 1 == frames {
                        let h = g::backend::<SoftDevice>(&mut p).map(|b| fnv(&b.device().rgb_bytes())).unwrap_or(0);
                        if f + 1 == frames { hashes.1 = h } else { hashes.0 = h }
                    }
                    drop(p);
                    built.run_loads();
                    p = player.lock().unwrap();
                    g::audio::pump(&mut scratch, &mut float);
                    let mut dma = [0u8; g::audio::DMA_FRAMES as usize * 4];
                    for _ in 0..(48000 / 30 / g::audio::DMA_FRAMES as usize) {
                        unsafe { g::audio::wiiflash_audio_fill(dma.as_mut_ptr(), g::audio::DMA_FRAMES) };
                    }
                }
                p.flush_shared_objects();
            }
            ruffle_core::wiiflash_profile::set_bench_time(None);
            surv::STEP.fetch_add(1, Relaxed);
            println!("   M96 step {} = unload of game {}", surv::STEP.load(Relaxed), k + 1);
            g::audio::end_session();
            drop(player);
            drop(built);
            ruffle_core::shape_cache::clear();
            g::diag::release();
            g::m96::session_end();
            Ok(frames)
        })();
        if surv_on && k == 0 {
            surv::report(e_game);
            surv::EPOCH_WATCH.store(usize::MAX, Relaxed);
        }
        let secs = lt.elapsed().as_secs_f64();
        let peak = g::heap_peak();
        g::memprof::EPOCH.store(e_game + 1, Relaxed);
        let (n, b, tags) = pins(e_game);
        let spawned = SPAWNED.load(Relaxed) - spawned0;
        {
            let decs = ruffle_core::memtag::counters::get(&ruffle_core::memtag::counters::BITMAP_DECODES) - dec0.0;
            let decb = ruffle_core::memtag::counters::get(&ruffle_core::memtag::counters::BITMAP_DECODE_BYTES) - dec0.1;
            let bd = ruffle_core::memtag::BITMAP_DECODE as usize;
            let mut at: Vec<(usize, &str)> = (0..g::memprof::N)
                .map(|t| (g::memprof::AT_PEAK[t].load(Relaxed), ruffle_core::memtag::NAMES[t]))
                .filter(|x| x.0 >= 1 << 20)
                .collect();
            at.sort_by(|a, b| b.0.cmp(&a.0));
            let at = at.iter().map(|(b, n)| format!("{n} {} KiB", b / 1024)).collect::<Vec<_>>().join(", ");
            println!("   m49 | bitmaps decoded {decs} ({} KiB as RGBA) | largest bitmap-decode block {} KiB | peak of bitmap-decode tag {} KiB | at total peak: {at}",
                     decb / 1024, g::memprof::MAX_ONE[bd].load(Relaxed) / 1024, g::memprof::PEAK[bd].load(Relaxed).saturating_sub(0) / 1024);
        }
        std::thread::sleep(std::time::Duration::from_millis(200)); // let finished detached threads leave the OS list
        let (ws, pv) = win::mem();
        let thr = win::threads();
        match &result {
            Ok(fr) => println!("{:>2} {:<34} OK {fr} fr {secs:6.1}s | peak {:>6} KiB | after unload {:>5} KiB (start {:>5}), {} blocks | born+alive {n} blocks {b} B [{tags}] | std threads started {spawned} | OS threads now {thr} | WS {ws} KiB private {pv} KiB | hash mid {:016x} end {:016x}",
                               k + 1, name, g::kib(peak), g::kib(g::heap_current()), g::kib(started), g::memprof::BLOCKS.load(Relaxed), hashes.0, hashes.1),
            Err(e) => {
                failures += 1;
                println!("{:>2} {:<34} LOAD FAILED (handled): {} | after {:>5} KiB (start {:>5}) | born+alive {n} blocks {b} B [{tags}] | std threads started {spawned} | OS threads now {thr}",
                         k + 1, name, g::load_error::strip_paths(e), g::kib(g::heap_current()), g::kib(started))
            }
        }
        if g::dmaregion::installed() {
            println!("   after unload: {}", g::dmaregion::report_line());
        }
    }
    let (mut n, mut b) = (0, 0);
    for k in 0..paths.len() {
        let (pn, pb, _) = pins(2 * k + 1);
        n += pn;
        b += pb;
    }
    surv::flush();
    let (ws, pv) = win::mem();
    println!("END heap {} KiB (baseline {}), blocks born during any game still alive: {n} ({b} B); handled load failures {failures}; std threads started in total {}; OS threads now {}; WS {ws} KiB private {pv} KiB",
             g::kib(g::heap_current()), g::kib(baseline), SPAWNED.load(Relaxed), win::threads());
    let _ = bit::HOME;
    0
}
