//! Mission 121 ("Breaking the AS3 performance barrier").
//! - B1 HOME escape (core wiiflash_m121.rs, src/wii.rs watchdog + m121_escape, host.c): while "STILL LOADING" (or the
//!   no-progress screen) is shown, holding HOME on a Wii Remote / Classic Controller or START on a GameCube controller
//!   for 2 seconds returns to the game list through the clean restart. The watchdog only asks; the player thread leaves
//!   at its next safe point (an ActionScript call, a script-timeout check, the frame loop), stops the game's audio and
//!   the mixer thread (it reads the SD card), and runs the normal silent restart. Saves already on the card are not
//!   touched; the game's unsaved progress is not written (as when the console is switched off). In normal play (the
//!   frame loop running) nothing changes: HOME opens the pause menu as before. Switch m121-escape-off.txt.
//! - C BitmapData.draw window (core bitmap/operations.rs + wiiflash_m121.rs, render backend.rs, gx_renderer backend.rs):
//!   a draw into a BitmapData renders only its own region; the target's earlier pending area is read from the GX
//!   texture only if the game reads the pixels back (lazy sync). Before, every draw re-rendered the union of both
//!   (PvZ: 3.1 Gpx rendered for 0.5 Gpx drawn). Same pixels. Switch m121-drawwin-off.txt.
//! - C clip passes (gx_renderer backend.rs m121_clip_content): a draw's clipRect mask that covers its whole render
//!   window is not drawn (twice); the content is drawn unmasked. Same pixels. Switch m121-clipskip-off.txt.
//! - C raster (gx_renderer soft.rs): the software rasteriser's texture sampling without floorf/roundf calls and no
//!   vertex-colour interpolation for textured draws. Same pixels (exhaustive/random unit tests). Switch m121-raster-off.txt.
//! - nocopy (core backend/audio/mixer.rs SoundBytes::Read): sound bytes read from the SD card are not copied again.
//! - avm2stack (core avm2/stack.rs): the AVM2 value stack in 256 KiB segments made when needed (not 3.2 MB at start).
//! - I1 diagnostics (opt-in, empty file SD:/wiiflash/m121-diag.txt; not part of m121-off): SD:/wiiflash/m121-diag-log.txt,
//!   a header per game (the file starts again above 48 KiB), each line appended and the file closed again (a crash or
//!   an escape keeps it), at most DIAG_MAX lines per game: game start, first frame, frames slower than 2 s, script progress every 10 s inside one long
//!   script, memory-pressure refusals, HOME escape, Exit to HBC. Nothing is written without the switch file.
//! m121-off.txt turns every Mission 121 change off. All switches are empty files in SD:/wiiflash/.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;

pub static ON: AtomicBool = AtomicBool::new(true);
pub static ESCAPE_ON: AtomicBool = AtomicBool::new(true);
/// The game being played (its list name), for the hand-off of an escape (the list selects it again).
pub static CUR_GAME: Mutex<Option<String>> = Mutex::new(None);
/// The player thread is escaping: the watchdog stops drawing and parks (it sets WD_PARKED).
pub static ESCAPING: AtomicBool = AtomicBool::new(false);
pub static WD_PARKED: AtomicBool = AtomicBool::new(false);
/// Escape requests made by the watchdog in this process (diagnostics).
pub static REQUESTS: AtomicU32 = AtomicU32::new(0);
/// I1: opt-in diagnostics log (see the module comment).
pub static DIAG: AtomicBool = AtomicBool::new(false);
static DIAG_LINES: AtomicU32 = AtomicU32::new(0);
pub const DIAG_MAX: u32 = 400;
pub const DIAG_LOG: &str = "sd:/wiiflash/m121-diag-log.txt";
/// I1: above this size the log starts again at the next game start.
pub const DIAG_FILE_MAX: u64 = 48 << 10;
pub(crate) static DIAG_T0: Mutex<Option<std::time::Instant>> = Mutex::new(None);

#[cfg(target_os = "rvl-ios")]
fn diag_write(line: &str, truncate: bool) {
    use std::io::Write;
    let f = std::fs::OpenOptions::new().create(true).write(true).append(!truncate).truncate(truncate).open(DIAG_LOG);
    if let Ok(mut f) = f {
        let _ = f.write_all(line.as_bytes());
        let _ = f.write_all(b"\r\n");
    }
}
#[cfg(not(target_os = "rvl-ios"))]
fn diag_write(_line: &str, _truncate: bool) {}

/// I1: one diagnostics line (only with m121-diag.txt), prefixed with the seconds since the game started.
pub fn diag(line: impl FnOnce() -> String) {
    if !DIAG.load(Relaxed) {
        return;
    }
    let n = DIAG_LINES.fetch_add(1, Relaxed);
    if n > DIAG_MAX {
        return;
    }
    let t = DIAG_T0.lock().unwrap_or_else(|e| e.into_inner()).map(|t| t.elapsed().as_millis() as u64).unwrap_or(0);
    let text = if n == DIAG_MAX { "(diagnostics log full: later lines are not written)".to_string() } else { line() };
    diag_write(&format!("{:>7}.{:01} s  {text}", t / 1000, (t % 1000) / 100), false);
}

/// I1: a game starts: a header line is appended (the lines of the previous game, e.g. a HOME escape before a clean
/// restart, stay); the file starts again only when it is larger than DIAG_FILE_MAX.
pub fn diag_start(game: &str, heap_kib: usize) {
    if !DIAG.load(Relaxed) {
        return;
    }
    *DIAG_T0.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
    DIAG_LINES.store(0, Relaxed);
    let big = std::fs::metadata(DIAG_LOG).map(|m| m.len() > DIAG_FILE_MAX).unwrap_or(false);
    diag_write(&format!("SWFii Mission 121 diagnostics: {game} (Rust heap {heap_kib} KiB at start)"), big);
}

/// I1: called by core (limits.rs) once per 10 s inside one long script run.
fn diag_progress(ms: u64) {
    diag(|| format!("one script has been running for {} s (the script time limit is {} s)", ms / 1000,
        crate::m118::script_time_limit().as_secs()));
}

/// Samples of 100 ms the escape buttons must be held (2 s).
pub const HOLD_SAMPLES: u32 = 20;

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

fn apply(on: bool, off: &dyn Fn(&str) -> bool) {
    ON.store(on, Relaxed);
    ESCAPE_ON.store(on && !off("escape"), Relaxed);
    let win = on && !off("drawwin");
    ruffle_core::wiiflash_m121::DRAW_OWN.store(win, Relaxed);
    wiiflash_gx::backend::M121_DRAW_WINDOW.store(win, Relaxed);
    wiiflash_gx::backend::M121_CLIP_SKIP.store(on && !off("clipskip"), Relaxed);
    wiiflash_gx::soft::M121_RASTER.store(on && !off("raster"), Relaxed);
    ruffle_core::backend::audio::wiiflash_m119::M121_NOCOPY.store(on && !off("nocopy"), Relaxed);
    ruffle_core::wiiflash_m121::AVM2_STACK_SEGMENTED.store(on && !off("avm2stack"), Relaxed);
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let on = !sw_at(dir, "m121-off.txt");
    apply(on, &|n| sw_at(dir, &format!("m121-{n}-off.txt")));
    // I1: opt-in, independent of m121-off
    let d = sw_at(dir, "m121-diag.txt");
    DIAG.store(d, Relaxed);
    if d {
        ruffle_core::wiiflash_m121::set_progress(diag_progress);
    }
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M121_OFF / WIIFLASH_M121_<NAME>_OFF (NAME upper case, e.g. ESCAPE).
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let on = std::env::var_os("WIIFLASH_M121_OFF").is_none();
    apply(on, &|n| std::env::var_os(format!("WIIFLASH_M121_{}_OFF", n.to_ascii_uppercase())).is_some());
}

/// One line for logs: which Mission 121 changes are on.
pub fn line() -> String {
    let st = |i: usize| wiiflash_gx::backend::M121_STATS[i].load(Relaxed);
    format!("m121: on {} escape {} (hook {}, requests {}) drawwin {} (own-window draws {}, {} kpx rendered, {} kpx of earlier pending areas not re-rendered; lazy syncs resolved {}, {} kpx)",
            ON.load(Relaxed) as u8, ESCAPE_ON.load(Relaxed) as u8, ruffle_core::wiiflash_m121::hook_installed() as u8,
            REQUESTS.load(Relaxed), wiiflash_gx::backend::M121_DRAW_WINDOW.load(Relaxed) as u8, st(0), st(1) / 1000,
            st(2) / 1000, st(3), st(4) / 1000) + &{
        let ph = |i: usize| wiiflash_gx::backend::M121_PHASE_US[i].load(Relaxed) / 1000;
        format!(" | windowed render ms: untile {} setup {} commands {} merge {} retile {} | clipskip {} ({} draws)", ph(0), ph(1),
                ph(2), ph(3), ph(4), wiiflash_gx::backend::M121_CLIP_SKIP.load(Relaxed) as u8,
                wiiflash_gx::backend::M121_CLIP_SKIPS.load(Relaxed)) + &format!(" | raster {} | nocopy {}", wiiflash_gx::soft::M121_RASTER.load(Relaxed) as u8,
                ruffle_core::backend::audio::wiiflash_m119::M121_NOCOPY.load(Relaxed) as u8)
            + &format!(" | avm2stack {} ({} segments, {} KiB)", ruffle_core::wiiflash_m121::AVM2_STACK_SEGMENTED.load(Relaxed) as u8,
                ruffle_core::wiiflash_m121::AVM2_STACK[0].load(Relaxed), ruffle_core::wiiflash_m121::AVM2_STACK[1].load(Relaxed) / 64)
    }
}

/// What the watchdog shows about the escape.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Escape {
    /// Not available (switch off or no hook).
    Off,
    /// Available; the buttons are held for this many 100 ms samples (0 = not held).
    Ready(u32),
    /// Requested: the player thread leaves at its next safe point.
    Requested,
}

/// Watchdog thread, every 100 ms while a stall screen is shown: counts consecutive samples with the escape buttons
/// held (`held` = the controller reading: Some(true/false), None = not readable right now = no change) and requests
/// the escape after HOLD_SAMPLES. Pure logic (unit-tested); `request` performs the request.
pub fn escape_step(state: Escape, held: Option<bool>, request: &mut dyn FnMut() -> bool) -> Escape {
    match state {
        Escape::Off | Escape::Requested => state,
        Escape::Ready(n) => {
            let n = match held {
                Some(true) => n + 1,
                Some(false) => 0,
                None => n,
            };
            if n >= HOLD_SAMPLES {
                if request() {
                    REQUESTS.fetch_add(1, Relaxed);
                    Escape::Requested
                } else {
                    Escape::Off
                }
            } else {
                Escape::Ready(n)
            }
        }
    }
}

/// The initial state when a stall screen appears.
pub fn escape_start() -> Escape {
    if ESCAPE_ON.load(Relaxed) && ruffle_core::wiiflash_m121::hook_installed() {
        Escape::Ready(0)
    } else {
        Escape::Off
    }
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wiiflash_m121_escape_held() -> i32;
}

/// Watchdog thread: are the escape buttons held? None while the player thread reads the controllers itself.
#[cfg(target_os = "rvl-ios")]
pub fn buttons_held() -> Option<bool> {
    match unsafe { wiiflash_m121_escape_held() } {
        -1 => None,
        0 => Some(false),
        _ => Some(true),
    }
}

/// The text line a stall screen shows for the escape.
pub fn hint(state: Escape) -> Option<String> {
    match state {
        Escape::Off => None,
        Escape::Ready(0) => Some("  Hold HOME (GameCube: START) for 2 seconds to return to the game list.".into()),
        Escape::Ready(n) => Some(format!("  Keep holding ... {} s", (HOLD_SAMPLES.saturating_sub(n) + 9) / 10)),
        Escape::Requested => Some("  Returning to the game list (as soon as the current step ends) ...".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_needs_two_seconds_of_continuous_hold() {
        let asked = std::cell::Cell::new(0);
        let mut req = || { asked.set(asked.get() + 1); true };
        let mut s = Escape::Ready(0);
        for _ in 0..19 {
            s = escape_step(s, Some(true), &mut req);
        }
        assert_eq!(s, Escape::Ready(19));
        s = escape_step(s, Some(false), &mut req); // released: starts again
        assert_eq!(s, Escape::Ready(0));
        for _ in 0..10 {
            s = escape_step(s, Some(true), &mut req);
        }
        s = escape_step(s, None, &mut req); // controller busy: no change
        assert_eq!(s, Escape::Ready(10));
        for _ in 0..10 {
            s = escape_step(s, Some(true), &mut req);
        }
        assert_eq!(s, Escape::Requested);
        assert_eq!(asked.get(), 1);
        s = escape_step(s, Some(true), &mut req); // only once
        assert_eq!((s, asked.get()), (Escape::Requested, 1));
    }

    #[test]
    fn escape_off_when_the_request_is_refused() {
        let mut req = || false;
        let mut s = Escape::Ready(HOLD_SAMPLES - 1);
        s = escape_step(s, Some(true), &mut req);
        assert_eq!(s, Escape::Off);
        assert_eq!(escape_step(Escape::Off, Some(true), &mut req), Escape::Off);
    }

    #[test]
    fn hints() {
        assert!(hint(Escape::Off).is_none());
        assert!(hint(Escape::Ready(0)).unwrap().contains("2 seconds"));
        assert!(hint(Escape::Ready(5)).unwrap().contains("2 s"));
        assert!(hint(Escape::Ready(15)).unwrap().contains("1 s"));
        assert!(hint(Escape::Requested).unwrap().contains("Returning"));
    }

    /// The core mechanism (single test: it uses the global hook and the Mission 99 guard of this thread): a request
    /// makes the next guarded call run the hook; without a request the guard behaves as before.
    #[test]
    fn request_runs_the_hook_at_the_next_guarded_call() {
        use ruffle_core::wiiflash_m121 as c;
        use ruffle_core::wiiflash_profile as p;
        fn hook() -> ! {
            panic!("m121-escape-hook");
        }
        let r = std::thread::Builder::new().stack_size(1 << 20).spawn(|| {
            assert_eq!(p::M99_STACK_LIMIT.load(Relaxed), 0, "no other guard installed in this test process");
            p::m99_stack_guard_install(1 << 20, 64 << 10);
            assert!(!p::m99_stack_low(), "deep stack: no trip before the request");
            c::set_hook(hook);
            assert!(c::request());
            let caught = std::panic::catch_unwind(|| p::m99_stack_low());
            let msg = caught.err().and_then(|e| e.downcast_ref::<&str>().map(|s| s.to_string()));
            assert_eq!(msg.as_deref(), Some("m121-escape-hook"));
            // a safe point also runs it
            let caught = std::panic::catch_unwind(c::point);
            assert!(caught.is_err());
            // back to the state before the test (other tests run in this process)
            c::cancel();
            c::clear_hook();
            assert!(!p::m99_stack_low(), "after cancel: the guard as before");
            p::M99_STACK_LIMIT.store(0, Relaxed);
            p::M99_STACK_LO.store(0, Relaxed);
            p::M99_STACK_SIZE.store(0, Relaxed);
            p::M99_STACK_MIN_SP.store(usize::MAX, Relaxed);
        }).unwrap().join();
        assert!(r.is_ok(), "{r:?}");
    }
}
