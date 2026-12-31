//! Mission 118: automatic game folders (F), fonts folder (N, packaging only), Run 3 / Stage3D work (R).
//! - F automatic game folders (src/gamefolder.rs classify): a folder in the games folder is listed without a swfii.txt:
//!   one top-level .swf = one entry; several .swf + other game files = one entry whose start file is chosen once
//!   ("Which file starts the game?") and remembered in SD:/wiiflash/config/start-files.txt; only several .swf files =
//!   a category folder (each .swf listed as its own game); a folder holding only one sub-folder is looked through once.
//!   swfii.txt still wins. Switch m118-autofolders-off.txt = Mission 117 behaviour (only swfii.txt folders).
//! - R4 media on demand (src/spill.rs): large sound/bitmap payloads of the root SWF live in SD:/wiiflash/cache/<sha>.media
//!   and are read when used. Switch m118-media-ondemand-off.txt.
//! - R6 BitmapData of library images decoded on first use, dropped again while never written (core bitmap_data.rs
//!   WIIFLASH_M118_SYMBOL_LAZY). Switch m118-bitmapdata-off.txt.
//! - R2 dead closures: the AVM2 peephole optimizer removes NewFunction immediately followed by Pop (unobservable; an
//!   obfuscator pattern that made Run 3 create 170,000 garbage objects in one frame). Switch m118-deadfunc-off.txt.
//! - R9-R13 Stage3D on the GPU (crates/gx_renderer/src/s3dgx.rs): fragment programs as TEV recipes, vertices shaded and
//!   clipped on the CPU, drawn by GX in the frame. Switch m118-stage3d-gx-off.txt = the Mission 114 CPU rasteriser.
//! - R16 script time limit: the "script has taken too long" limit is 120 s instead of 15 s. Flash's 15 s is wall time
//!   on desktop CPUs; Broadway runs ActionScript many times slower, so Run 3's 'init' handler (well under 1 s on the PC)
//!   was terminated half-way on the Wii and its menu's Play button never worked. The freeze watchdog (M115) shows
//!   "still loading" during such a long script. Switch m118-script-time-off.txt = 15 s.
//! - R16 property order: AVM2 dynamic property keys hash the same bytes on every platform (core avm2/dynamic_map.rs
//!   WIIFLASH_M118_HASH_ORDER), so for..in order on the Wii equals Ruffle's on a desktop (Run 3's shaders depend on
//!   it). Switch m118-hashorder-off.txt = native hashing (Mission 117 order).
//! - R16 regex: the vendored regress crate (regress-m118, Cargo [patch]) searched character classes 4 bytes at a time
//!   in little-endian order on the big-endian Wii (positions up to 3 off: Run 3's AGAL assembler failed). Switch
//!   m118-regex-off.txt = the old (broken) order; little-endian results are the same either way.
//! - R16 texture uploads: Stage3D uploads of never-written library images decode into a temporary, not into the
//!   BitmapData (an RGBA decode is used as it is). Switch m118-texupload-off.txt.
//! m118-off.txt turns every Mission 118 change off. All switches are empty files in SD:/wiiflash/.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;

pub static ON: AtomicBool = AtomicBool::new(true);
pub static AUTO_FOLDERS: AtomicBool = AtomicBool::new(true);
/// R16: the longer script time limit (see the module notes).
pub static SCRIPT_TIME: AtomicBool = AtomicBool::new(true);

/// R16: the player's limit for one ActionScript run before "script has taken too long" (read at each player build).
pub fn script_time_limit() -> std::time::Duration {
    std::time::Duration::from_secs(if SCRIPT_TIME.load(Relaxed) { 120 } else { 15 })
}

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let on = !sw_at(dir, "m118-off.txt");
    ON.store(on, Relaxed);
    AUTO_FOLDERS.store(on && !sw_at(dir, "m118-autofolders-off.txt"), Relaxed);
    crate::spill::ON.store(on && !sw_at(dir, "m118-media-ondemand-off.txt"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M118_SYMBOL_LAZY.store(on && !sw_at(dir, "m118-bitmapdata-off.txt"), Relaxed);
    ruffle_core::wiiflash_profile::M118_DEADFUNC.store(on && !sw_at(dir, "m118-deadfunc-off.txt"), Relaxed);
    wiiflash_gx::s3dgx::ON.store(on && !sw_at(dir, "m118-stage3d-gx-off.txt"), Relaxed);
    SCRIPT_TIME.store(on && !sw_at(dir, "m118-script-time-off.txt"), Relaxed);
    ruffle_core::WIIFLASH_M118_HASH_ORDER.store(on && !sw_at(dir, "m118-hashorder-off.txt"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M118_TEXUPLOAD.store(on && !sw_at(dir, "m118-texupload-off.txt"), Relaxed);
    ruffle_core::WIIFLASH_M118_REGEX.store(on && !sw_at(dir, "m118-regex-off.txt"), Relaxed);
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M118_OFF / WIIFLASH_M118_AUTOFOLDERS_OFF.
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let on = std::env::var_os("WIIFLASH_M118_OFF").is_none();
    ON.store(on, Relaxed);
    AUTO_FOLDERS.store(on && std::env::var_os("WIIFLASH_M118_AUTOFOLDERS_OFF").is_none(), Relaxed);
    // PC: media on demand only when a cache folder is given (WIIFLASH_M118_CACHE_DIR); the default runs are unchanged
    crate::spill::ON.store(on && std::env::var_os("WIIFLASH_M118_CACHE_DIR").is_some(), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M118_SYMBOL_LAZY
        .store(on && std::env::var_os("WIIFLASH_M118_BITMAPDATA_OFF").is_none(), Relaxed);
    ruffle_core::wiiflash_profile::M118_DEADFUNC.store(on && std::env::var_os("WIIFLASH_M118_DEADFUNC_OFF").is_none(), Relaxed);
    wiiflash_gx::s3dgx::ON.store(on && std::env::var_os("WIIFLASH_M118_STAGE3D_GX_OFF").is_none(), Relaxed);
    SCRIPT_TIME.store(on && std::env::var_os("WIIFLASH_M118_SCRIPT_TIME_OFF").is_none(), Relaxed);
    ruffle_core::WIIFLASH_M118_HASH_ORDER.store(on && std::env::var_os("WIIFLASH_M118_HASHORDER_OFF").is_none(), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M118_TEXUPLOAD
        .store(on && std::env::var_os("WIIFLASH_M118_TEXUPLOAD_OFF").is_none(), Relaxed);
    ruffle_core::WIIFLASH_M118_REGEX.store(on && std::env::var_os("WIIFLASH_M118_REGEX_OFF").is_none(), Relaxed);
    ruffle_core::WIIFLASH_M118_PICK_LOG.store(std::env::var_os("WIIFLASH_M118_PICK_LOG").is_some(), Relaxed);
}

/// R6 counters (one line for logs / Measure).
pub fn bitmapdata_line() -> String {
    let c: Vec<u32> = ruffle_core::bitmap::bitmap_data::WIIFLASH_M118_STATS.iter().map(|a| a.load(Relaxed)).collect();
    format!(
        "M118 BitmapData from library images: {} made ({} KiB), {} decodes kept ({} KiB), {} temporary decodes for textures ({} KiB), {} dropped ({} KiB), {} decode failures",
        c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[8]
    ) + &{
        let d = |i: usize| ruffle_core::bitmap::bitmap_data::WIIFLASH_M118_DIAG[i].load(Relaxed);
        format!(" (decode counts are totals; at the last check {} live, {} holding pixels, most held at once {} KiB; {} links ended by writes; Stage3D uploads handed over without a copy {}) | dead NewFunction+Pop removed: {}",
            d(4), d(7), d(6), d(0), ruffle_core::bitmap::bitmap_data::WIIFLASH_M118_TEXUP_DIRECT.load(Relaxed),
            ruffle_core::wiiflash_profile::M118_DEADFUNC_COUNT.load(Relaxed))
    } + &format!(" | M122 JPEG row decodes {}", ruffle_core::bitmap::bitmap_data::WIIFLASH_M122_JPEG_ROW_DECODES.load(Relaxed))
      + &{
        // Mission 123 (N): row-band storage of never-written library pixels (totals since boot)
        let b = |i: usize| ruffle_core::bitmap::bitmap_data::WIIFLASH_M123_BAND_STATS[i].load(Relaxed);
        format!(" | M123 row bands: {} images ({} bands, {} KiB), {} made contiguous later, {} row reads, {} pixel reads, {} dropped, {} refused",
            b(0), b(1), b(2), b(3), b(4), b(5), b(6), b(7))
    }
}

pub fn auto_folders() -> bool {
    AUTO_FOLDERS.load(Relaxed)
}

// ---- F1 remembered start files: "<folder key>\t<main file>" per line. Key = the game folder's path in lower case
// (e.g. "sd:/wiiflash/games/plants vs zombies"); main = '/'-separated path inside the folder. Bounded.
pub const PICKS_FILE: &str = "sd:/wiiflash/config/start-files.txt";
pub const PICKS_MAX: usize = 500;
pub(crate) static PICKS: Mutex<Option<BTreeMap<String, String>>> = Mutex::new(None);

pub fn parse_picks(text: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('\t') {
            let (k, v) = (k.trim(), v.trim());
            if !k.is_empty() && !v.is_empty() && m.len() < PICKS_MAX {
                m.insert(k.to_string(), v.to_string());
            }
        }
    }
    m
}

pub fn format_picks(m: &BTreeMap<String, String>) -> String {
    let mut s = String::from("# SWFii: the file that starts each game folder with several .swf files: folder, TAB, file\n");
    for (k, v) in m.iter().take(PICKS_MAX) {
        s.push_str(k);
        s.push('\t');
        s.push_str(v);
        s.push('\n');
    }
    s
}

pub fn folder_key(dir: &std::path::Path) -> String {
    dir.to_string_lossy().replace('\\', "/").to_lowercase()
}

fn picks_path() -> String {
    #[cfg(not(target_os = "rvl-ios"))]
    if let Some(p) = std::env::var_os("WIIFLASH_M118_PICKS") {
        return p.to_string_lossy().into_owned();
    }
    PICKS_FILE.to_string()
}

/// (Re)reads the remembered start files (at every list scan).
pub fn load_picks() {
    let m = std::fs::read(picks_path()).map(|b| parse_picks(&String::from_utf8_lossy(&b))).unwrap_or_default();
    if let Ok(mut g) = PICKS.lock() {
        *g = Some(m);
    }
}

pub fn pick_for(dir: &std::path::Path) -> Option<String> {
    PICKS.lock().ok()?.as_ref()?.get(&folder_key(dir)).cloned()
}

/// Remembers `main` for the folder and rewrites the file (temporary file + rename). Returns an error text on failure.
pub fn remember_pick(dir: &std::path::Path, main: &str) -> Result<(), String> {
    let text = {
        let mut g = PICKS.lock().map_err(|_| "lock".to_string())?;
        let m = g.get_or_insert_with(BTreeMap::new);
        let k = folder_key(dir);
        if !m.contains_key(&k) && m.len() >= PICKS_MAX {
            return Err(format!("more than {PICKS_MAX} remembered folders"));
        }
        m.insert(k, main.to_string());
        format_picks(m)
    };
    let path = picks_path();
    if let Some(d) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = format!("{path}.tmp");
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| format!("cannot write {tmp}: {e}"))?;
    let _ = std::fs::remove_file(&path);
    std::fs::rename(&tmp, &path).map_err(|e| format!("cannot rename {tmp}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks_roundtrip() {
        let mut m = BTreeMap::new();
        m.insert("sd:/wiiflash/games/pvz".to_string(), "bin/Main.swf".to_string());
        m.insert("usb:/wiiflash/games/two words".to_string(), "b.swf".to_string());
        let t = format_picks(&m);
        assert_eq!(parse_picks(&t), m);
        assert!(parse_picks("no tab line\n\t\nk\t\n").is_empty());
        assert_eq!(folder_key(std::path::Path::new("SD:/wiiflash/games/PvZ")), "sd:/wiiflash/games/pvz");
    }
}
