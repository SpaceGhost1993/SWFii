//! Mission 117: compatibility (multi-file games), Wii Remote pointer with the USB keyboard, silent first boot.
//! - M1/M2/M4 multi-file loading: src/navigator.rs (case-insensitive fallback, web URL -> game folder mapping, per-request
//!   log line). Switch m117-multifile-off.txt = the Mission 6 sandbox rules exactly.
//! - M5/M3 game-folder entries: src/gamefolder.rs (swfii.txt: main / title / base_url). Switch m117-swfii-off.txt =
//!   every folder lists its SWFs as before and no spoofed URL.
//! - K2 Wii Remote 1 = mouse with the USB keyboard profile (src/gamepad.rs Mapper::remote_mouse). Switch
//!   m117-kbd-pointer-off.txt.
//! - B1 silent first boot (host.c / wiigx.c, same black hold as the M116.2 restart). m117-show-boot-text.txt shows the
//!   boot text again; m117-silent-boot-off.txt is accepted as the same thing.
//! - C3 lazy game classes are built in their own ABC's domain (Cut the Rope green screen). m117-abcdomain-off.txt.
//! - C4 optional extra font for device text: SD:/wiiflash/fonts/<first .ttf/.otf/.ttc>, loaded by a game only when its
//!   device text has a character the built-in font lacks (ruffle core html/layout.rs). m117-font-off.txt.
//! - M4 SD:/wiiflash/load-log.txt (every load request of the last game); opt-in m117-trace-log.txt -> trace-log.txt.
//! m117-off.txt turns every Mission 117 change off. All switches are empty files in SD:/wiiflash/.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);
pub static MULTIFILE: AtomicBool = AtomicBool::new(true);
pub static SWFII_TXT: AtomicBool = AtomicBool::new(true);
pub static KBD_POINTER: AtomicBool = AtomicBool::new(true);
pub static SILENT_BOOT: AtomicBool = AtomicBool::new(true);

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let on = !sw_at(dir, "m117-off.txt");
    ON.store(on, Relaxed);
    MULTIFILE.store(on && !sw_at(dir, "m117-multifile-off.txt"), Relaxed);
    SWFII_TXT.store(on && !sw_at(dir, "m117-swfii-off.txt"), Relaxed);
    KBD_POINTER.store(on && !sw_at(dir, "m117-kbd-pointer-off.txt"), Relaxed);
    SILENT_BOOT.store(
        on && !sw_at(dir, "m117-show-boot-text.txt") && !sw_at(dir, "m117-silent-boot-off.txt"),
        Relaxed,
    );
    TRACE_LOG.store(sw_at(dir, "m117-trace-log.txt"), Relaxed); // opt-in (not part of m117-off)
    // Mission 118 (diagnostic): with the trace log on, each mouse press/release also logs the objects it found
    ruffle_core::WIIFLASH_M118_PICK_LOG.store(sw_at(dir, "m117-trace-log.txt"), Relaxed);
    // C3: lazy game classes are built in their own ABC's domain (ruffle core avm2/script.rs)
    ruffle_core::WIIFLASH_M117_CLASS_DOMAIN.store(on && !sw_at(dir, "m117-abcdomain-off.txt"), Relaxed);
    ruffle_core::font::WIIFLASH_M117_EXTRA_FONT.store(on && !sw_at(dir, "m117-font-off.txt"), Relaxed);
    TEST_KBD.store(crate::m1161::TEST_HOOK && sw_at(dir, "m117-test-kbd-present.txt"), Relaxed); // dev builds only
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M117_OFF / WIIFLASH_M117_MULTIFILE_OFF / WIIFLASH_M117_SWFII_OFF environment variables.
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let on = std::env::var_os("WIIFLASH_M117_OFF").is_none();
    ON.store(on, Relaxed);
    MULTIFILE.store(on && std::env::var_os("WIIFLASH_M117_MULTIFILE_OFF").is_none(), Relaxed);
    SWFII_TXT.store(on && std::env::var_os("WIIFLASH_M117_SWFII_OFF").is_none(), Relaxed);
    ruffle_core::WIIFLASH_M117_CLASS_DOMAIN.store(on && std::env::var_os("WIIFLASH_M117_ABCDOMAIN_OFF").is_none(), Relaxed);
    ruffle_core::font::WIIFLASH_M117_EXTRA_FONT.store(on && std::env::var_os("WIIFLASH_M117_FONT_OFF").is_none(), Relaxed);
}

pub fn multifile() -> bool {
    MULTIFILE.load(Relaxed)
}
pub fn swfii_txt() -> bool {
    SWFII_TXT.load(Relaxed)
}
pub fn kbd_pointer() -> bool {
    KBD_POINTER.load(Relaxed)
}

// ---- M4 load log (SD:/wiiflash/load-log.txt, rewritten at every game start) and the opt-in Flash trace log
// (m117-trace-log.txt -> SD:/wiiflash/trace-log.txt). Each line is appended and the file closed again, so a crash
// keeps every line before it. Capped per game (a game that loads thousands of files cannot fill the card).
use std::sync::atomic::AtomicU32;
pub static TRACE_LOG: AtomicBool = AtomicBool::new(false);
static LOAD_LINES: AtomicU32 = AtomicU32::new(0);
static TRACE_LINES: AtomicU32 = AtomicU32::new(0);
pub const LOAD_LOG_MAX: u32 = 500;
pub const TRACE_LOG_MAX: u32 = 3000;

#[cfg(target_os = "rvl-ios")]
fn append(path: &str, line: &str, truncate: bool) {
    use std::io::Write;
    let f = std::fs::OpenOptions::new().create(true).write(true).append(!truncate).truncate(truncate).open(path);
    if let Ok(mut f) = f {
        let _ = f.write_all(line.as_bytes());
        let _ = f.write_all(b"\r\n");
    }
}

/// A game starts: the load log is rewritten with a header naming the main SWF (and its spoofed URL, if any).
pub fn session_start(main: &str, spoof: Option<&str>) {
    LOAD_LINES.store(0, Relaxed);
    TRACE_LINES.store(0, Relaxed);
    #[cfg(target_os = "rvl-ios")]
    if multifile() && crate::m145d::auto_on() {
        let mut h = format!("SWFii load log: {main}");
        if let Some(s) = spoof {
            h.push_str(&format!(" (reported URL {s})"));
        }
        append("sd:/wiiflash/load-log.txt", &h, true);
        if TRACE_LOG.load(Relaxed) {
            append("sd:/wiiflash/trace-log.txt", &format!("SWFii trace log: {main}"), true);
        }
    }
    #[cfg(not(target_os = "rvl-ios"))]
    let _ = (main, spoof);
}

pub fn load_log(line: &str) {
    let n = LOAD_LINES.fetch_add(1, Relaxed);
    #[cfg(target_os = "rvl-ios")]
    if !crate::m145d::auto_on() {
        // Mission 145 (I): no automatic load log
    } else if n < LOAD_LOG_MAX {
        append("sd:/wiiflash/load-log.txt", line, false);
    } else if n == LOAD_LOG_MAX {
        append("sd:/wiiflash/load-log.txt", "(load log full: later requests are not written)", false);
    }
    #[cfg(not(target_os = "rvl-ios"))]
    let _ = (n, line);
}

/// Mission 118: whether the opt-in trace log is on.
pub fn trace_log_on() -> bool {
    TRACE_LOG.load(Relaxed)
}
pub fn trace_log(line: &str) {
    if !TRACE_LOG.load(Relaxed) {
        return;
    }
    let n = TRACE_LINES.fetch_add(1, Relaxed);
    #[cfg(target_os = "rvl-ios")]
    if n < TRACE_LOG_MAX {
        append("sd:/wiiflash/trace-log.txt", line, false);
    }
    #[cfg(not(target_os = "rvl-ios"))]
    let _ = (n, line);
}

// ---- M3 spoofed movie URL of the game being started (set by the Wii launcher / PC harness before build_player)
pub(crate) static SPOOF: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
pub fn set_spoof(u: Option<String>) {
    *SPOOF.lock().unwrap_or_else(|e| e.into_inner()) = u;
}
pub fn spoof() -> Option<String> {
    SPOOF.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// M5: game-folder remarks of a list scan (invalid swfii.txt, ignored keys) go to SD:/wiiflash/folders-log.txt.
pub fn folder_notes(notes: &[String]) {
    #[cfg(target_os = "rvl-ios")]
    if (swfii_txt() || crate::m118::auto_folders()) && crate::m145d::auto_on() {
        // Mission 118: also the automatic folder lines ("SD: folder ...") and the scan summary
        let lines: Vec<&String> = notes.iter().filter(|n| n.contains("swfii.txt") || n.contains("is not listed")
            || (crate::m118::auto_folders() && (n.contains(": folder ") || n.starts_with("Mission 118 scan")))).collect();
        if !lines.is_empty() {
            append("sd:/wiiflash/folders-log.txt", "SWFii game folders (last list scan):", true);
            for l in lines.iter().take(200) {
                append("sd:/wiiflash/folders-log.txt", l, false);
            }
        }
    }
    #[cfg(not(target_os = "rvl-ios"))]
    let _ = notes;
}

// ---- C4 optional extra font
/// Largest font file SWFii reads (a full CJK font is 10-20 MB: use a subset; see the README).
pub const FONT_MAX_BYTES: u64 = 12 << 20;
/// Free memory that must remain after the font is read.
pub const FONT_MIN_ROOM_AFTER: usize = 8 << 20;

fn fonts_dir() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "rvl-ios")]
    return Some("sd:/wiiflash/fonts".into());
    #[cfg(not(target_os = "rvl-ios"))]
    return std::env::var_os("WIIFLASH_FONTS_DIR").map(Into::into);
}

/// The first .ttf / .otf / .ttc file (by lower-case name) in the fonts folder, read if it fits; None (logged) otherwise.
pub fn extra_font_file() -> Option<Vec<u8>> {
    let dir = fonts_dir()?;
    let mut files: Vec<(String, std::path::PathBuf, u64)> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            let l = n.to_ascii_lowercase();
            let ok = !l.starts_with('.') && [".ttf", ".otf", ".ttc"].iter().any(|x| l.ends_with(x));
            let len = e.metadata().ok().filter(|m| m.is_file())?.len();
            ok.then_some((l, e.path(), len))
        })
        .collect();
    files.sort();
    let (_, path, len) = files.into_iter().next()?;
    let shown = path.display().to_string();
    if len > FONT_MAX_BYTES {
        load_log(&format!("M117 font {shown} not used: {} KiB (at most {} KiB)", len >> 10, FONT_MAX_BYTES >> 10));
        return None;
    }
    let limit = crate::heap_limit();
    if limit != 0 {
        let room = limit.saturating_sub(crate::heap_current());
        if (len as usize).saturating_add(FONT_MIN_ROOM_AFTER) > room {
            load_log(&format!("M117 font {shown} not used: needs {} KiB, {} KiB free", len >> 10, room >> 10));
            return None;
        }
    }
    match std::fs::read(&path) {
        Ok(d) => {
            load_log(&format!("M117 font {shown} loaded ({} bytes) as the fallback for device text", d.len()));
            #[cfg(not(target_os = "rvl-ios"))]
            println!("M117 font {shown} loaded ({} bytes)", d.len());
            Some(d)
        }
        Err(e) => {
            load_log(&format!("M117 font {shown} could not be read: {e}"));
            None
        }
    }
}

// ---- K4 test switch
static TEST_KBD: AtomicBool = AtomicBool::new(false);
/// Test only (Dolphin): m117-test-kbd-present.txt = the USB keyboard counts as connected (it sends no keys).
pub fn test_kbd_present() -> bool {
    TEST_KBD.load(Relaxed)
}
