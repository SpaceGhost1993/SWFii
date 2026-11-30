//! WiiFlash Mission 76: frame pacing policy (pure functions and one small value type; no I/O, no globals).
//!
//! Used by the Wii main loop (src/wii.rs) and, unchanged, by the PC timing simulator (tools/pacing_sim_m76.rs
//! includes this very file with `#[path]`), so the simulated policy is the shipped one.
//!
//! How the Wii loop paces a game (Mission 75 and earlier): each loop polls input, calls Ruffle `tick(dt)` with the
//! real time since the previous loop, renders, and presents. Ruffle runs a Flash frame inside `tick` only when its
//! time accumulator holds a whole frame interval, at most `max_frames_per_tick` frames (1 when frames take more than
//! half the interval) and throws away a whole leftover interval ("prevent turbo"). After rendering, the present waits
//! for the next display refresh unless the previous loop's work was longer than one Flash frame (Mission 69).
//!
//! The limit this mission removes: when a frame's work (tick + render, without waits) fits in the Flash frame
//! interval but NOT in the whole number of refreshes below it, waiting for the refresh rounds every frame up to
//! more than one Flash interval. Line Rider (36 FPS, 27.78 ms) does about 26.9 ms of work: on 60 Hz each loop becomes
//! 2 refreshes = 33.4 ms (about 30 updates/s), on 50 Hz 2 refreshes = 40 ms (25 updates/s). Ruffle then drops the
//! time it could not use, so the game runs slower than requested, although the CPU had time for 36.
//!
//! Mission 76 "deadline mode" (only when the M69 no-wait present is available and the game's frame rate is below the
//! refresh rate): if the recent frames' work, rounded up to whole refreshes, exceeds the Flash frame interval by more
//! than DEADLINE_MARGIN_US, then
//!   1. a loop that ran a Flash frame presents without waiting for the refresh (the M69 no-wait present: the next
//!      frame copy still waits for the retrace that shows this one, so a framebuffer on screen is never written), and
//!   2. the next loop, if its frame is due within one refresh, sleeps until it is due (a real sleep, never a spin)
//!      instead of rendering an unchanged picture and then waiting for a refresh.
//! Every other case is decided exactly as in Mission 75, so games that already keep up keep their pacing. Game speed
//! is still set only by Ruffle's accumulator and real elapsed time; nothing here advances or skips Flash frames.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Mission 76 switch: sd:/wiiflash/m76-off.txt (read once at startup by src/wii.rs) turns deadline mode off, which
/// restores the Mission 75 presentation decisions exactly. Not shown in the HOME menu.
static M76_ON: AtomicBool = AtomicBool::new(true);
pub fn m76_on() -> bool {
    M76_ON.load(Relaxed)
}
pub fn set_m76_on(on: bool) {
    M76_ON.store(on, Relaxed)
}

/// One line for reports: video format and scan type from `rmode->viTVMode`, the refresh rate in use and whether it
/// was measured.
pub fn display_line(vi_tv_mode: u32, refresh_us: f64, mode_us: f64) -> String {
    let fmt = match vi_tv_mode >> 2 {
        0 => "NTSC",
        1 => "PAL 50 Hz",
        2 => "PAL-M",
        3 => "DEBUG",
        4 => "DEBUG PAL",
        5 => "EURGB60 (PAL 60 Hz)",
        _ => "unknown",
    };
    let scan = match vi_tv_mode & 3 {
        0 => "interlaced",
        1 => "non-interlaced",
        2 => "progressive",
        _ => "?",
    };
    format!(
        "{fmt}, {scan} (VI mode {vi_tv_mode}); refresh {:.3} Hz {}; M76 pacing {}",
        1e6 / refresh_us.max(1.0),
        if refresh_us == mode_us { "(video-mode value)" } else { "(measured)" },
        if m76_on() { "on" } else { "OFF (m76-off.txt)" }
    )
}

/// Extra time by which rounded-up work must exceed the Flash interval before deadline mode applies. Keeps a game
/// whose rate equals the display rate apart from 59.94/60 rounding (e.g. 30 FPS on a 59.94 Hz display: 33.37 vs
/// 33.33 ms) on the Mission 75 path.
pub const DEADLINE_MARGIN_US: f64 = 1_000.0;
/// Busy-time samples (whole loop without refresh waits and the pre-tick sleep) of the last loops that ran a Flash
/// frame; the largest is used, so one light frame does not flip the mode.
pub const WORK_WINDOW: usize = 4;
/// Rule 2 sleeps at most this many times per loop (a sleep that returned early is completed by the next one).
pub const SLEEP_ROUNDS: usize = 3;

/// Refresh period of a libogc VI TV format (`rmode->viTVMode >> 2`, as VIDEO_GetCurrentTvMode): VI_NTSC 0, VI_PAL 1,
/// VI_MPAL 2, VI_DEBUG 3, VI_DEBUG_PAL 4, VI_EURGB60 5. PAL and DEBUG_PAL scan 50 fields per second; NTSC, PAL-M,
/// EURGB60 ("PAL 60") and the 480p modes 60/1.001. Only a fallback until the period has been measured.
pub fn mode_refresh_us(tv_format: u32) -> f64 {
    match tv_format {
        1 | 4 => 20_000.0,
        _ => 1_001_000.0 / 60.0,
    }
}

/// Refresh period to use: measured from the retrace counter (`retraces` counted over `elapsed_us` of real time) once
/// at least 120 retraces were seen and the result is plausible (14-22 ms = 45-71 Hz); otherwise the mode's period.
pub fn refresh_us(mode_us: f64, retraces: u32, elapsed_us: f64) -> f64 {
    if retraces >= 120 && elapsed_us > 0.0 {
        let measured = elapsed_us / retraces as f64;
        if (14_000.0..=22_000.0).contains(&measured) {
            return measured;
        }
    }
    mode_us
}

/// `work` rounded up to whole refresh periods: how long a loop with that work takes when it waits for the refresh.
pub fn quantized_us(work_us: f64, refresh_us: f64) -> f64 {
    if refresh_us <= 0.0 {
        return work_us;
    }
    (work_us / refresh_us).ceil().max(1.0) * refresh_us
}

/// Largest busy time of the last WORK_WINDOW loops that ran a Flash frame (microseconds).
#[derive(Clone, Copy, Default, Debug)]
pub struct WorkWindow {
    w: [u32; WORK_WINDOW],
    i: usize,
}
impl WorkWindow {
    pub fn push(&mut self, work_us: u32) {
        self.w[self.i % WORK_WINDOW] = work_us;
        self.i = self.i.wrapping_add(1);
    }
    pub fn max_us(&self) -> f64 {
        *self.w.iter().max().unwrap_or(&0) as f64
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Deadline mode for the coming loop (see the module comment).
pub fn deadline_mode(m76_on: bool, async_ok: bool, frame_work_us: f64, interval_us: f64, refresh_us: f64) -> bool {
    m76_on
        && async_ok
        && frame_work_us > 0.0
        && interval_us > refresh_us
        && quantized_us(frame_work_us, refresh_us) > interval_us + DEADLINE_MARGIN_US
}

/// Whether this loop's present may skip the wait for the refresh.
/// * Mission 69 rule (unchanged): the previous loop's work (`prev_work_us`, tick + render without waits) was longer
///   than one Flash frame. `m69_on` false (m69-present-off.txt) always waits, M76 included.
/// * Mission 76 rule 1: deadline mode and this loop ran at least one Flash frame.
pub fn async_present(m69_on: bool, async_ok: bool, prev_work_us: f64, interval_us: f64, deadline: bool, ran_frame: bool) -> bool {
    m69_on && async_ok && (prev_work_us > interval_us || (deadline && ran_frame))
}

/// Mission 76 rule 2: microseconds to sleep before the tick. `prev_m76_async` = the previous loop presented without
/// waiting because of rule 1; `due_in_us` = time from now until Ruffle's next Flash frame is due.
pub fn pre_tick_sleep_us(prev_m76_async: bool, due_in_us: f64, refresh_us: f64) -> u64 {
    if prev_m76_async && due_in_us > 0.0 && due_in_us < refresh_us {
        due_in_us.ceil() as u64
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const R60: f64 = 1_001_000.0 / 60.0;
    #[test]
    fn modes() {
        assert_eq!(mode_refresh_us(1), 20_000.0);
        assert_eq!(mode_refresh_us(4), 20_000.0);
        for f in [0, 2, 3, 5] {
            assert!((mode_refresh_us(f) - 16_683.3).abs() < 0.1);
        }
        assert_eq!(refresh_us(20_000.0, 10, 1.0), 20_000.0);
        assert!((refresh_us(20_000.0, 600, 10_010_000.0) - 16_683.3).abs() < 1.0);
        assert_eq!(refresh_us(20_000.0, 600, 60_000_000.0), 20_000.0);
    }
    #[test]
    fn rules() {
        let lr = 1_000_000.0 / 36.0;
        // Line Rider: 26.94 ms of work rounds up to 2 refreshes on 60 Hz and on 50 Hz
        assert!(deadline_mode(true, true, 26_940.0, lr, R60));
        assert!(deadline_mode(true, true, 26_940.0, lr, 20_000.0));
        assert!(!deadline_mode(false, true, 26_940.0, lr, R60));
        assert!(!deadline_mode(true, false, 26_940.0, lr, R60));
        // games that fit keep the M75 path
        assert!(!deadline_mode(true, true, 15_000.0, lr, R60)); // 1 refresh < 27.78
        assert!(!deadline_mode(true, true, 20_000.0, 1e6 / 30.0, R60)); // 33.37 vs 33.33: margin
        assert!(!deadline_mode(true, true, 7_000.0, 1e6 / 60.0, R60)); // rate >= refresh rate
        assert!(!deadline_mode(true, true, 19_000.0, 1e6 / 25.0, 20_000.0));
        assert!(deadline_mode(true, true, 21_000.0, 1e6 / 30.0, 20_000.0));
        // presents
        assert!(!async_present(true, true, 26_940.0, lr, false, true)); // = M75
        assert!(async_present(true, true, 30_000.0, lr, false, false)); // M69 behind
        assert!(async_present(true, true, 26_940.0, lr, true, true));
        assert!(!async_present(true, true, 3_000.0, lr, true, false)); // no frame: M75 rule
        assert!(!async_present(false, true, 30_000.0, lr, true, true)); // m69-present-off wins
        // sleeps
        assert_eq!(pre_tick_sleep_us(true, 800.2, R60), 801);
        assert_eq!(pre_tick_sleep_us(true, 17_000.0, R60), 0);
        assert_eq!(pre_tick_sleep_us(false, 800.0, R60), 0);
        assert_eq!(pre_tick_sleep_us(true, -5.0, R60), 0);
        let mut w = WorkWindow::default();
        for v in [10, 30, 20, 5, 6] {
            w.push(v);
        }
        assert_eq!(w.max_us(), 30.0);
        w.push(7);
        assert_eq!(w.max_us(), 20.0);
    }
}
