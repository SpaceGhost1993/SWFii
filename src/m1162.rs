//! Mission 116.2: polish for beta 1.16.2.
//! - S2 silent restart: from "Return to Game List" (or any return to the list that restarts SWFii) until the first
//!   game-list frame is presented, the TV shows a black framebuffer, never the text console. The console still
//!   receives every line (and SD:/wiiflash/restart-log.txt every breadcrumb); only FATAL/OOM/exception screens and
//!   the watchdog's final "Graphics did not start" message make text visible. C side: crates/gx_renderer/c/wiigx.c
//!   (wgx_m1162_*), host.c (hand-off " txt=1", go()).
//! - B2 scrollbar handle centred on GAME_SCROLLBAR (src/browser.rs Layout::track, M1162_CENTRED).
//! Switches (SD:/wiiflash/, empty files): m1162-off.txt (both off = Mission 116.1), m1162-show-restart-text.txt (S3:
//! the restart text is visible again, for debugging), m1162-scrollbar-off.txt (the Mission 78 6 px / 8 px inset).
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);
/// true = restarts stay black (no visible start-up text)
pub static SILENT: AtomicBool = AtomicBool::new(true);

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wgx_m1162_hold();
    fn wgx_m1162_reveal();
}

#[cfg(target_os = "rvl-ios")]
fn sw(name: &str) -> bool {
    std::fs::metadata(format!("sd:/wiiflash/{name}")).is_ok()
}

#[cfg(target_os = "rvl-ios")]
/// Reads the switches (after the SD card is mounted).
pub fn read_switches() {
    let on = !sw("m1162-off.txt");
    ON.store(on, Relaxed);
    SILENT.store(on && !sw("m1162-show-restart-text.txt"), Relaxed);
    crate::browser::M1162_CENTRED.store(on && !sw("m1162-scrollbar-off.txt"), Relaxed);
}

/// The hand-off's txt= key: the next process shows its start-up text.
pub fn show_text() -> bool {
    !SILENT.load(Relaxed)
}

#[cfg(target_os = "rvl-ios")]
/// The TV goes black (a black framebuffer stands in for the console) until the next game frame is presented.
/// Render thread only (it settles the overlap and flip threads first). No effect when the restart text is on.
pub fn hold() {
    if SILENT.load(Relaxed) {
        unsafe { wgx_m1162_hold() }
    }
}

#[cfg(target_os = "rvl-ios")]
/// Text that must be seen (a menu shown as text, the watchdog's message): the console is shown again.
pub fn reveal() {
    unsafe { wgx_m1162_reveal() }
}

#[cfg(not(target_os = "rvl-ios"))]
pub fn hold() {}
#[cfg(not(target_os = "rvl-ios"))]
pub fn reveal() {}
