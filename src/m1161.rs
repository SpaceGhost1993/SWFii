//! Mission 116.1: the real-Wii hang after "Return to Game List" (stuck on the boot text, menu music playing).
//!
//! The owner's beta 1.16 restarted cleanly (log complete up to the game browser, music started by the mixer thread),
//! but the browser's first frame never reached the TV: the render thread stopped in a GPU or VI wait that has no
//! timeout. The fixes are in crates/gx_renderer/c/wiigx.c and host.c (bounded waits, GPU quiesce before the jump,
//! GP reset + sync probe after a restart); this file holds the Rust side:
//! - switches (SD:/wiiflash/, empty files): m1161-off.txt (all), m1161-gxreset-off.txt (no quiesce / start-up GP
//!   reset), m1161-gxwait-off.txt (libogc's unbounded waits), m1161-watchdog-off.txt (no recovery watchdog);
//!   m1161-test-stall.txt = TEST ONLY (H7): the first browser frame after a restart never completes;
//! - start-up breadcrumbs after a restart: console + SD:/wiiflash/restart-log.txt, each line written and closed at
//!   once (libfat writes the size only on close);
//! - the recovery watchdog (H5), armed only after a clean restart, until the game list has run 60 loops (then both watchdog threads end and are joined):
//!   1) log the last breadcrumb, 2) one more clean restart (hand-off rc=1, so it can never loop), 3) a plain text
//!   screen "Graphics did not start. Press HOME to return to the Homebrew Channel." with HOME (or GameCube Start)
//!   exiting through a path that needs no GX and has no unbounded wait.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code, unused_imports))]

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::{Acquire, Relaxed, Release}};
use std::sync::Mutex;
use std::time::Duration;

pub static ON: AtomicBool = AtomicBool::new(true);
pub static GXRESET: AtomicBool = AtomicBool::new(true);
pub static GXWAIT: AtomicBool = AtomicBool::new(true);
pub static WATCHDOG: AtomicBool = AtomicBool::new(true);
pub static TEST_STALL: AtomicBool = AtomicBool::new(false);
/// The H7 test hook exists in dev builds only.
pub const TEST_HOOK: bool = option_env!("WIIFLASH_TESTER").is_none();
/// The game browser is running (set on entry, cleared when it returns).
pub static IN_BROWSER: AtomicBool = AtomicBool::new(false);
/// Game-browser loop iterations (each one polls input and waits for a retrace, drawing only when something changed):
/// the watchdog's progress measure.
pub static LOOPS: AtomicU32 = AtomicU32::new(0);
/// Breadcrumbs already logged (bit per id); FOLLOW_ON = this process follows them (started by a clean restart).
static FOLLOWED: AtomicU32 = AtomicU32::new(1);
pub static FOLLOW_ON: AtomicBool = AtomicBool::new(false);
/// Marks the browser as running until dropped.
pub struct BrowserGuard;
impl Drop for BrowserGuard {
    fn drop(&mut self) {
        IN_BROWSER.store(false, Relaxed);
    }
}
pub fn enter_browser() -> BrowserGuard {
    IN_BROWSER.store(true, Relaxed);
    BrowserGuard
}
/// Watchdog state for Measure Gameplay / the log: 0 off, 1 armed, 2 disarmed (browser healthy), 3 recovering.
pub static STATE: AtomicU32 = AtomicU32::new(0);

pub const LOG: &str = "sd:/wiiflash/restart-log.txt";
const LOG_MAX: u64 = 128 << 10;

/// Breadcrumb names (ids match crates/gx_renderer/c/wiigx.c m1161_crumb).
pub const CRUMBS: [&str; 10] = ["process start", "GX init done", "first frame submitted", "first DrawDone returned",
    "first framebuffer flip", "first input poll", "first frame visible", "watchdog: stall detected",
    "watchdog: recovery restart", "watchdog: message shown"];

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wgx_m1161_set_bounded(on: i32);
    fn wgx_m1161_set_test_stall(on: i32);
    fn wgx_m1161_mark(id: u32);
    fn wgx_m1161_stats(out: *mut u32);
    fn wgx_m1161_crumbs(us: *mut u32, probe: *mut u32);
    fn wgx_m1161_now_us() -> u32;
    fn wiiflash_m105_timebase() -> u64;
    fn wgx_m1161_freeze();
    fn wgx_m1161_force_console();
    fn wiiflash_m1161_restart_now() -> i32;
    fn wiiflash_m1161_home_pressed() -> i32;
    fn wiiflash_m1161_exit_hbc();
    fn wiiflash_host_watchdog_prio();
    static mut wiiflash_m1161_gxreset_on: u32;
}

#[cfg(target_os = "rvl-ios")]
fn sw(name: &str) -> bool {
    std::fs::metadata(format!("sd:/wiiflash/{name}")).is_ok()
}

#[cfg(target_os = "rvl-ios")]
/// Reads the switches (after the SD card is mounted) and applies them to the C side.
pub fn read_switches() {
    let on = !sw("m1161-off.txt");
    ON.store(on, Relaxed);
    GXRESET.store(on && !sw("m1161-gxreset-off.txt"), Relaxed);
    GXWAIT.store(on && !sw("m1161-gxwait-off.txt"), Relaxed);
    WATCHDOG.store(on && !sw("m1161-watchdog-off.txt"), Relaxed);
    // H7 test hook: compiled out of the release build (build.py variant "tester" sets WIIFLASH_TESTER)
    TEST_STALL.store(TEST_HOOK && on && sw("m1161-test-stall.txt"), Relaxed);
    unsafe {
        wiiflash_m1161_gxreset_on = GXRESET.load(Relaxed) as u32;
        wgx_m1161_set_bounded(GXWAIT.load(Relaxed) as i32);
    }
}

#[cfg(target_os = "rvl-ios")]
pub fn mark(id: u32) {
    unsafe { wgx_m1161_mark(id) }
}

#[cfg(target_os = "rvl-ios")]
/// [GPU timeouts, retrace timeouts, GP recoveries, frames completed, ticks, tick running, last breadcrumb, frozen]
pub fn stats() -> [u32; 8] {
    let mut o = [0u32; 8];
    unsafe { wgx_m1161_stats(o.as_mut_ptr()) };
    o
}

#[cfg(target_os = "rvl-ios")]
/// Breadcrumb times in microseconds since this process started (0 = not reached) and the start-up probe record.
pub fn crumbs() -> ([u32; 12], [u32; 8]) {
    let (mut c, mut p) = ([0u32; 12], [0u32; 8]);
    unsafe { wgx_m1161_crumbs(c.as_mut_ptr(), p.as_mut_ptr()) };
    (c, p)
}

/// Appends one line to the restart log and closes the file (so it is on the card even if SWFii hangs next). Starts the
/// file again when it is over 128 KiB. Errors are ignored (the log is optional).
pub fn log_line(s: &str) {
    let _ = std::fs::create_dir_all("sd:/wiiflash");
    let restart = std::fs::metadata(LOG).map(|m| m.len() > LOG_MAX).unwrap_or(false);
    let f = if restart {
        std::fs::File::create(LOG)
    } else {
        std::fs::OpenOptions::new().create(true).append(true).open(LOG)
    };
    if let Ok(mut f) = f {
        let _ = writeln!(f, "{s}");
    }
}

/// The watchdog's log writer: one thread that never exits (libogc has no thread detach, so no thread here ends), fed
/// through a channel; each line waits at most 1.5 s for the write, so a stuck SD card cannot stop the recovery.
#[cfg(target_os = "rvl-ios")]
struct Logger {
    tx: Option<std::sync::mpsc::Sender<String>>,
    ack: std::sync::mpsc::Receiver<()>,
}
#[cfg(target_os = "rvl-ios")]
impl Logger {
    fn line(&self, s: String) {
        if let Some(tx) = &self.tx {
            if tx.send(s).is_ok() {
                let _ = self.ack.recv_timeout(Duration::from_millis(1500));
            }
        }
    }
}

/// The hand-off of this process (kept for the watchdog's recovery restart).
pub static STARTUP: Mutex<Option<crate::m116::Handoff>> = Mutex::new(None);

#[cfg(target_os = "rvl-ios")]
/// Probe/evidence line written at start-up after a restart.
pub fn startup_text(h: &crate::m116::Handoff) -> String {
    let (_, p) = crumbs();
    format!("[M116.1] {} | restart #{} recovery {} | switches gxreset {} gxwait {} watchdog {}{} | start-up GPU probe: tries {} {} in {} us | found CP status {:04x} control {:04x}, PE interrupt reg {:04x}, PI cause {:08x}",
        crate::recorder::BUILD_ID, h.n, h.rc, on_off(GXRESET.load(Relaxed)), on_off(GXWAIT.load(Relaxed)),
        on_off(WATCHDOG.load(Relaxed)), if TEST_STALL.load(Relaxed) { " | TEST STALL ON" } else { "" },
        p[1], if p[2] == 1 { "ok" } else { "FAILED" }, p[3], p[4], p[5], p[6], p[7])
}

#[cfg(target_os = "rvl-ios")]
fn on_off(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

#[cfg(target_os = "rvl-ios")]
/// Follows the start-up breadcrumbs after a restart: every milestone reached since the last call is printed and logged
/// once. Called by the game browser once per loop; does nothing once all are logged (or without a restart).
pub fn follow_step(say: &mut dyn FnMut(&str)) {
    if !FOLLOW_ON.load(Relaxed) {
        return;
    }
    let (c, _) = crumbs();
    let mut logged = FOLLOWED.load(Relaxed);
    for (i, &us) in c.iter().enumerate().take(7) {
        if us != 0 && logged & (1 << i) == 0 {
            logged |= 1 << i;
            let s = format!("[M116.1] breadcrumb {i} {} at +{}.{:03} s", CRUMBS[i], us / 1_000_000, us / 1000 % 1000);
            say(&s);
            log_line(&s);
        }
    }
    FOLLOWED.store(logged, Relaxed);
    if logged & 0x7f == 0x7f {
        FOLLOW_ON.store(false, Relaxed);
        let st = stats();
        let s = format!("[M116.1] start-up complete: GPU timeouts {}, retrace timeouts {}, GP recoveries {}", st[0], st[1], st[2]);
        say(&s);
        log_line(&s);
    }
}

/// What the watchdog does next.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Act {
    Wait,
    Disarm,
    Stall(&'static str),
}

/// Game-list loops after the first visible frame that prove the restart healthy (about 1 s).
pub const DISARM_LOOPS: u32 = 60;

/// Pure decision (unit-tested). Times in ms since this process started. `submit` / `visible`: when the first frame
/// was submitted / became visible; `frames`: browser loop iterations since it became visible; `progress`: last time
/// the loop count changed.
pub fn decide(now: u64, submit: Option<u64>, visible: Option<u64>, frames: u32, progress: u64, in_browser: bool, started_browser: bool) -> Act {
    if started_browser && !in_browser {
        return Act::Disarm; // the browser returned (a game was launched, or exit)
    }
    match visible {
        None => match submit {
            Some(t) if now.saturating_sub(t) >= 5000 => Act::Stall("the first frame was submitted but never shown (5 s)"),
            None if now >= 20_000 => Act::Stall("no frame was submitted within 20 s of the restart"),
            _ => Act::Wait,
        },
        Some(_) if frames >= DISARM_LOOPS => Act::Disarm,
        Some(_) if now.saturating_sub(progress) >= 5000 => Act::Stall("the game list stopped for 5 s right after the restart"),
        Some(_) => Act::Wait,
    }
}

#[cfg(target_os = "rvl-ios")]
/// Starts the watchdog thread (after a clean restart only). `dol` builds the recovery plan.
pub fn start_watchdog(prepare: fn(&crate::m116::Handoff) -> Result<String, String>) {
    if !WATCHDOG.load(Relaxed) {
        return;
    }
    STATE.store(1, Relaxed);
    // Both threads are created once per process (only after a clean restart). libogc has no thread detach, so neither
    // is ever detached: once the restart is healthy the watchdog closes the logger's channel and joins it, then ends,
    // and the game list joins the watchdog (reap); their stacks go back to the heap (Dolphin H8: +101 KiB in use at
    // the game list otherwise). In recovery neither ends (the process restarts or exits). Reviewed in
    // tools/thread_guard_m1161.py.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let (atx, ack) = std::sync::mpsc::channel::<()>();
    let logger = std::thread::Builder::new().name("m1161-log".into()).stack_size(32 << 10).spawn(move || {
        for l in rx {
            log_line(&l);
            let _ = atx.send(());
        }
    });
    let (log, logger) = match logger {
        Ok(h) => (Logger { tx: Some(tx), ack }, Some(h)),
        Err(_) => (Logger { tx: None, ack }, None),
    };
    let wd = std::thread::Builder::new().name("m1161-watchdog".into()).stack_size(64 << 10).spawn(move || {
        unsafe { wiiflash_host_watchdog_prio() };
        let ms_of = |us: u32| -> Option<u64> { (us != 0).then(|| us as u64 / 1000) };
        let (mut last_frames, mut progress, mut first_frames, mut started_browser) = (0u32, 0u64, None::<u32>, false);
        loop {
            std::thread::sleep(Duration::from_millis(250)); // libogc alarm (decrementer interrupt)
            let now = unsafe { wgx_m1161_now_us() } as u64 / 1000;
            let st = stats();
            let loops = LOOPS.load(Relaxed);
            if loops != last_frames {
                last_frames = loops;
                progress = now;
            }
            let (c, _) = crumbs();
            let visible = ms_of(c[6]);
            if visible.is_some() && first_frames.is_none() {
                first_frames = Some(loops);
            }
            let in_browser = IN_BROWSER.load(Relaxed);
            started_browser |= in_browser;
            let frames = first_frames.map_or(0, |f| loops.wrapping_sub(f));
            match decide(now, ms_of(c[2]), visible, frames, progress, in_browser, started_browser) {
                Act::Wait => continue,
                Act::Disarm => {
                    STATE.store(2, Relaxed);
                    log.line(format!("[M116.1] watchdog disarmed at +{now} ms (game list healthy: {frames} loops after the first visible frame)"));
                    drop(log); // closes the channel: the logger's loop ends
                    if let Some(h) = logger {
                        let _ = h.join();
                    }
                    WD_DONE.store(true, Release);
                    return;
                }
                Act::Stall(why) => {
                    STATE.store(3, Relaxed);
                    recover(why, &c, &st, prepare, &log);
                }
            }
        }
    });
    if let Ok(h) = wd {
        *WD_HANDLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
    }
}

#[cfg(target_os = "rvl-ios")]
static WD_HANDLE: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static WD_DONE: AtomicBool = AtomicBool::new(false);

/// Joins the watchdog once it has finished (called by the game list every loop; one atomic load until then).
#[cfg(target_os = "rvl-ios")]
pub fn reap() {
    if WD_DONE.load(Acquire) {
        WD_DONE.store(false, Relaxed);
        if let Some(h) = WD_HANDLE.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = h.join();
        }
    }
}

#[cfg(target_os = "rvl-ios")]
fn recover(why: &str, c: &[u32; 12], st: &[u32; 8], prepare: fn(&crate::m116::Handoff) -> Result<String, String>, log: &Logger) -> ! {
    mark(7);
    // The game list is still 'open' (its thread is stuck), so the menu music still streams its MP3 from the card on
    // the mixer thread. Stop it and wait until the decoder closed its file before anything unmounts or resets the
    // card (Dolphin H7 runs: a read after the unmount jumped through libfat's freed device table).
    let released = crate::music::leave_menu(Duration::from_millis(1500));
    let last = CRUMBS.get(st[6] as usize).copied().unwrap_or("?");
    let reached: Vec<String> = (0..7).filter(|&i| c[i] != 0).map(|i| format!("{i} {}", CRUMBS[i])).collect();
    let h0 = STARTUP.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default();
    let line = format!("[M116.1 watchdog] STALL: {why}. Last breadcrumb: {last}. Reached: {}. GPU timeouts {}, retrace timeouts {}, GP recoveries {}, GPU frames {}, game-list loops {}. Recovery count {}.",
        reached.join(", "), st[0], st[1], st[2], st[3], LOOPS.load(Relaxed), h0.rc);
    let line = format!("{line} Menu music stopped: {}.", if released { "yes" } else { "NOT within 1.5 s" });
    println!("{line}");
    log.line(line);
    if h0.rc == 0 {
        // Step 2: one more clean restart; rc=1 in its hand-off, so a second stall goes to step 3 (never a loop).
        let mut h = h0.clone();
        h.n += 1;
        h.rc = 1;
        h.t0 = unsafe { wiiflash_m105_timebase() };
        h.msg = Some("Graphics did not start after the restart; SWFii restarted once more (recovery)".into());
        h.gxr_off = !GXRESET.load(Relaxed);
        h.gxw_off = !GXWAIT.load(Relaxed);
        h.txt = crate::m1162::show_text(); // Mission 116.2: the recovery restart stays black too
        match prepare(&h) {
            Ok(note) => {
                mark(8);
                log.line(format!("[M116.1 watchdog] step 2: recovery restart ({note})"));
                unsafe { wiiflash_m1161_restart_now() };
                log.line("[M116.1 watchdog] step 2: no plan; showing the message".into());
            }
            Err(e) => log.line(format!("[M116.1 watchdog] step 2 not possible ({e}); showing the message")),
        }
    }
    // Step 3: plain text, HOME exits to the Homebrew Channel.
    mark(9);
    unsafe {
        wgx_m1161_freeze();
    }
    crate::m1162::reveal(); // Mission 116.2: the final message is the one text screen of a silent restart
    unsafe {
        wgx_m1161_force_console();
    }
    print!("\x1b[2J\x1b[1;1H\n\n\n");
    println!("  Graphics did not start.");
    println!("  Press HOME to return to the Homebrew Channel.");
    println!();
    println!("  ({why}; last step: {last})");
    println!("  Log: {LOG}");
    log.line("[M116.1 watchdog] step 3: message shown; waiting for HOME".into());
    loop {
        if unsafe { wiiflash_m1161_home_pressed() } != 0 {
            unsafe { wiiflash_m1161_exit_hbc() };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(target_os = "rvl-ios")]
/// H7 test hook: applied only after a clean restart.
pub fn apply_test_stall(restart: bool) {
    unsafe { wgx_m1161_set_test_stall((restart && TEST_STALL.load(Relaxed)) as i32) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decide_rules() {
        // nothing submitted yet: wait up to 20 s
        assert_eq!(decide(19_000, None, None, 0, 0, false, false), Act::Wait);
        assert!(matches!(decide(20_000, None, None, 0, 0, false, false), Act::Stall(_)));
        // submitted at 2 s, never visible: stall at 7 s
        assert_eq!(decide(6_900, Some(2000), None, 0, 0, true, true), Act::Wait);
        assert!(matches!(decide(7_000, Some(2000), None, 0, 0, true, true), Act::Stall(_)));
        // visible, 120 frames: disarm
        assert_eq!(decide(4_000, Some(2000), Some(2100), DISARM_LOOPS, 3900, true, true), Act::Disarm);
        assert_eq!(decide(4_000, Some(2000), Some(2100), DISARM_LOOPS - 1, 3900, true, true), Act::Wait);
        // visible, frames stopped for 5 s
        assert!(matches!(decide(9_000, Some(2000), Some(2100), 10, 4000, true, true), Act::Stall(_)));
        assert_eq!(decide(8_900, Some(2000), Some(2100), 10, 4000, true, true), Act::Wait);
        // browser returned (game launched): disarm
        assert_eq!(decide(3_000, Some(2000), Some(2100), 10, 2900, false, true), Act::Disarm);
    }

    #[test]
    fn handoff_keys() {
        let h = crate::m116::Handoff { n: 2, rc: 1, gxr_off: true, gxw_off: false, ..Default::default() };
        let s = h.encode();
        assert!(s.contains(" rc=1") && s.contains(" gxr=0") && s.contains(" gxw=1"), "{s}");
        assert_eq!(crate::m116::Handoff::decode(&s), Some(h));
        // a M116 hand-off (no rc/gxr/gxw) decodes with recovery 0 and both switches on
        let old = crate::m116::Handoff::decode("swfii-m116 v=1 n=1 t0=5").unwrap();
        assert_eq!((old.rc, old.gxr_off, old.gxw_off), (0, false, false));
    }
}
