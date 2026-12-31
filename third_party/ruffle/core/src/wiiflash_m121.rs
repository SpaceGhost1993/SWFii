//! WiiFlash Mission 121 (B1): cooperative escape from long work inside one frame ("STILL LOADING").
//!
//! SWFii's watchdog thread asks for an escape (HOME held for about 2 s while STILL LOADING is shown); the player thread
//! itself then leaves at its next safe point and returns to the game list through SWFii's clean restart (the hook,
//! installed by SWFii, never returns). Nothing is interrupted asynchronously: the player thread is never stopped from
//! outside, so no file write, allocation, GX command or audio call is cut in half.
//!
//! Safe points (all on the player thread, between ActionScript operations or native calls):
//! - every AVM1 and AVM2 function call: a request lowers the Mission 99 stack guard's limit to "always", so the call's
//!   existing stack check (one compare, already on every call) takes its cold path, which runs the hook before
//!   anything else. The hot path is unchanged.
//! - the periodic script-timeout checks (AVM2 every 10,000 actions, AVM1 every 2,000), for loops that make no call;
//! - SWFii's own frame loop.
//! A single native operation that runs for a long time (one huge filter, one decode) finishes first.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

/// An escape was requested (set by the watchdog thread, never cleared: the hook restarts the process).
pub static ESCAPE: AtomicBool = AtomicBool::new(false);
/// The hook (a `fn() -> !` as usize; 0 = none installed = escape impossible, requests ignored).
static HOOK: AtomicUsize = AtomicUsize::new(0);
/// Mission 99 stack-guard limit saved when a request lowered it (0 = not lowered).
static SAVED_LIMIT: AtomicUsize = AtomicUsize::new(0);

/// SWFii installs the restart (player thread only; never returns).
pub fn set_hook(f: fn() -> !) {
    HOOK.store(f as usize, Relaxed);
}

pub fn hook_installed() -> bool {
    HOOK.load(Relaxed) != 0
}

/// Any thread: ask the player thread to escape at its next safe point. False when no hook is installed.
pub fn request() -> bool {
    if !hook_installed() {
        return false;
    }
    ESCAPE.store(true, Relaxed);
    use crate::wiiflash_profile::M99_STACK_LIMIT as LIM;
    let lim = LIM.load(Relaxed);
    if lim != 0 && lim != usize::MAX {
        SAVED_LIMIT.store(lim, Relaxed);
        LIM.store(usize::MAX, Relaxed); // every guarded call takes the cold path (m99_stack_trip -> on_trip)
    }
    true
}

/// A safe point (the timeout checks, SWFii's frame loop): one relaxed load unless an escape is pending.
#[inline(always)]
pub fn point() {
    if ESCAPE.load(Relaxed) {
        escape_now();
    }
}

/// Mission 99's cold path, on the guarded (player) thread only: runs the hook when an escape is pending. Returns false
/// when the stack is not really low (the limit was lowered only for the escape request).
#[cold]
#[inline(never)]
pub fn on_trip(sp: usize) -> bool {
    if ESCAPE.load(Relaxed) {
        escape_now();
    }
    let saved = SAVED_LIMIT.load(Relaxed);
    saved == 0 || sp < saved
}

#[cold]
#[inline(never)]
fn escape_now() {
    let h = HOOK.load(Relaxed);
    if h != 0 {
        // SAFETY: HOOK only ever holds a `fn() -> !` stored by set_hook.
        let f: fn() -> ! = unsafe { std::mem::transmute::<usize, fn() -> !>(h) };
        f();
    }
}

/// Withdraws a pending request (the Mission 99 limit goes back). Used by tests and when an escape is not possible.
pub fn cancel() {
    ESCAPE.store(false, Relaxed);
    let saved = SAVED_LIMIT.swap(0, Relaxed);
    if saved != 0 {
        crate::wiiflash_profile::M99_STACK_LIMIT.store(saved, Relaxed);
    }
}

/// Removes the hook (tests).
pub fn clear_hook() {
    HOOK.store(0, Relaxed);
}

/// Mission 121 (C): BitmapData.draw tells the renderer its own region (wiiflash_m121_draw_region). Switch "drawwin".
pub static DRAW_OWN: AtomicBool = AtomicBool::new(true);

/// Mission 121 (C1, diagnostics only): which path each BitmapData.draw takes (count, dirty-region pixels).
pub mod draw_census {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    /// 64-bit counter from two 32-bit halves (PowerPC 32 has no 64-bit atomics); player thread only, diagnostics.
    pub struct Cnt(AtomicU32, AtomicU32);
    impl Cnt {
        pub const fn new() -> Self {
            Self(AtomicU32::new(0), AtomicU32::new(0))
        }
        #[inline]
        pub fn fetch_add(&self, v: u64, _o: std::sync::atomic::Ordering) {
            let (lo, c) = self.0.load(Relaxed).overflowing_add(v as u32);
            self.0.store(lo, Relaxed);
            self.1.store(self.1.load(Relaxed).wrapping_add((v >> 32) as u32 + c as u32), Relaxed);
        }
        pub fn load(&self, _o: std::sync::atomic::Ordering) -> u64 {
            (self.1.load(Relaxed) as u64) << 32 | self.0.load(Relaxed) as u64
        }
    }
    pub const FAST: usize = 0; // translate-only BitmapData source, both readable on the CPU: upstream CPU blit
    pub const NOT_BITMAP: usize = 1; // source is a display object
    pub const BLEND: usize = 2; // BitmapData source, blend mode other than Normal/Layer
    pub const MATRIX: usize = 3; // BitmapData source, scale/rotation/skew in the matrix
    pub const SRC_GPU: usize = 4; // translate-only, but the source has a pending GPU result in the region
    pub const DST_GPU: usize = 5; // translate-only, but the target has a pending GPU result
    pub const NAMES: [&str; 6] = ["fast", "display-object", "blend", "matrix", "source-gpu", "target-gpu"];
    pub static N: [Cnt; 6] = [const { Cnt::new() }; 6];
    pub static PX: [Cnt; 6] = [const { Cnt::new() }; 6];
    #[inline]
    pub fn note(k: usize, px: u64) {
        N[k].fetch_add(1, Relaxed);
        PX[k].fetch_add(px, Relaxed);
    }
    pub fn line() -> String {
        let mut s = String::from("m121 draw census (count/kpx):");
        for k in 0..6 {
            s += &format!(" {} {}/{}", NAMES[k], N[k].load(Relaxed), PX[k].load(Relaxed) / 1000);
        }
        s
    }
}

/// Mission 121 (avm2/stack.rs): the AVM2 value stack in segments made when needed (switch m121-avm2stack-off.txt =
/// one 200,000-value block at player start, as upstream).
pub static AVM2_STACK_SEGMENTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 121: stack segments made, values allocated in them.
pub static AVM2_STACK: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0) }; 2];

/// Mission 121 (I1): opt-in progress callback for long scripts (the frontend installs it only with m121-diag.txt).
/// Called from the script-limit check (limits.rs, already a periodic check) once per 10 s of one script run.
static PROGRESS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static PROGRESS_BUCKET: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn set_progress(f: fn(u64)) {
    PROGRESS.store(f as usize, std::sync::atomic::Ordering::Relaxed);
}
#[inline]
pub fn progress(elapsed: std::time::Duration) {
    use std::sync::atomic::Ordering::Relaxed;
    let f = PROGRESS.load(Relaxed);
    if f == 0 {
        return;
    }
    let ms = elapsed.as_millis() as u64;
    let b = (ms / 10_000) as u32;
    let last = PROGRESS_BUCKET.load(Relaxed);
    if b < last {
        PROGRESS_BUCKET.store(b, Relaxed); // a new script run
    } else if b > last {
        PROGRESS_BUCKET.store(b, Relaxed);
        // SAFETY: only fn(u64) pointers are stored (set_progress)
        let f: fn(u64) = unsafe { std::mem::transmute::<usize, fn(u64)>(f) };
        f(ms);
    }
}
