//! Mission 111: where SWFii's own app folder is (themes/, browser/ and mapping/ live beside boot.dol).
//!
//! Until M110 the three folders were hard-coded as `sd:/apps/SWFii-avm1-m105/...`. Every mission renames the app
//! folder (M89 rule), and from M106 on the constants were no longer updated, so the themes, the browser layouts and
//! the button-mapping artwork were looked up in a folder that is not on the SD card (and the LTO/cgu comparison
//! folders never matched at all). Now the folder comes from the loader's argv[0] (the Homebrew Channel passes
//! `sd:/apps/<folder>/boot.dol`), with this build's own folder name (APP_FOLDER, checked by package.py against the
//! folder it packages) as the fallback when no usable argv[0] is given.
use std::sync::Mutex;

/// This build's app folder name. package.py refuses to package when this differs from the folder it writes.
pub const APP_FOLDER: &str = "SWFii-avm1-m156";
/// Mission 116 (P1): the folder this binary uses as its fallback: "SWFii" in the tester build (WIIFLASH_TESTER set at
/// compile time by build.py variant "tester"), APP_FOLDER otherwise.
pub const APP_FOLDER_BUILD: &str = if option_env!("WIIFLASH_TESTER").is_some() { "SWFii" } else { APP_FOLDER };

/// UI artwork loads (themes, mapping designs, USB keyboard designs) that succeeded / failed since boot (Measure "M111").
static UI_OK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static UI_FAILED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn ui_note(ok: bool) {
    (if ok { &UI_OK } else { &UI_FAILED }).fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}
pub fn ui_counts() -> (u32, u32) {
    (UI_OK.load(std::sync::atomic::Ordering::Relaxed), UI_FAILED.load(std::sync::atomic::Ordering::Relaxed))
}

pub(crate) static ARGV0: Mutex<Option<String>> = Mutex::new(None);

/// Record the loader's argv[0] (bounded; called once at start-up).
pub fn set_argv0(a: &str) {
    if let Ok(mut g) = ARGV0.lock() {
        *g = Some(a.chars().take(255).collect());
    }
}

/// The argv[0] recorded at start-up (for the start-up log).
pub fn argv0() -> Option<String> {
    ARGV0.lock().ok().and_then(|g| g.clone())
}

/// The app folder named by an argv[0] like `sd:/apps/X/boot.dol` (also `/apps/X/boot.dol`, `usb:/...`, backslashes,
/// any case of the extension). None when it is not a path to a .dol/.elf inside a folder.
pub fn app_dir_from_argv0(a: &str) -> Option<String> {
    let a = a.trim().replace('\\', "/");
    let lower = a.to_ascii_lowercase();
    if !(lower.ends_with(".dol") || lower.ends_with(".elf")) {
        return None;
    }
    let cut = a.rfind('/')?;
    let dir = &a[..cut];
    let dir = if dir.starts_with('/') { format!("sd:{dir}") } else { dir.to_string() };
    if dir.ends_with(':') {
        return None; // a file in a device root
    }
    // must be a real folder below a device root, never the root itself
    let after_dev = dir.split_once(":/").map(|(_, r)| r.to_string()).unwrap_or_else(|| dir.clone());
    if after_dev.trim_matches('/').is_empty() {
        return None;
    }
    Some(dir)
}

/// The app folders to try, in order: argv[0]'s folder, then sd:/apps/APP_FOLDER, then usb:/apps/APP_FOLDER.
pub fn app_dirs_for(argv0: Option<&str>) -> Vec<String> {
    let mut v: Vec<String> = Vec::with_capacity(3);
    if let Some(d) = argv0.and_then(app_dir_from_argv0) {
        v.push(d);
    }
    for dev in ["sd", "usb"] {
        let d = format!("{dev}:/apps/{APP_FOLDER_BUILD}");
        if !v.iter().any(|x| x.eq_ignore_ascii_case(&d)) {
            v.push(d);
        }
    }
    v
}

pub fn app_dirs() -> Vec<String> {
    app_dirs_for(argv0().as_deref())
}

/// `<app folder>/<sub>` for every candidate app folder, in order.
pub fn sub_dirs(sub: &str) -> Vec<String> {
    app_dirs().into_iter().map(|d| format!("{d}/{sub}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m111_app_dir_from_argv0() {
        assert_eq!(app_dir_from_argv0("sd:/apps/SWFii-avm1-m156/boot.dol").as_deref(), Some("sd:/apps/SWFii-avm1-m156"));
        assert_eq!(app_dir_from_argv0("usb:/apps/My SWFii/BOOT.DOL").as_deref(), Some("usb:/apps/My SWFii"));
        assert_eq!(app_dir_from_argv0("/apps/SWFii-avm1-m99-lto/boot.elf").as_deref(), Some("sd:/apps/SWFii-avm1-m99-lto"));
        assert_eq!(app_dir_from_argv0("sd:\\apps\\x\\boot.dol").as_deref(), Some("sd:/apps/x"));
        assert_eq!(app_dir_from_argv0("sd:/boot.dol"), None);
        assert_eq!(app_dir_from_argv0(""), None);
        assert_eq!(app_dir_from_argv0("sd:/apps/x/"), None);
        let v = app_dirs_for(Some("sd:/apps/Renamed/boot.dol"));
        assert_eq!(v, ["sd:/apps/Renamed", "sd:/apps/SWFii-avm1-m156", "usb:/apps/SWFii-avm1-m156"]);
        let v = app_dirs_for(Some("sd:/apps/SWFii-avm1-m156/boot.dol"));
        assert_eq!(v, ["sd:/apps/SWFii-avm1-m156", "usb:/apps/SWFii-avm1-m156"]);
        assert_eq!(app_dirs_for(None), ["sd:/apps/SWFii-avm1-m156", "usb:/apps/SWFii-avm1-m156"]);
    }

    /// The packaging folder and this constant must agree (the M106-M110 bug was exactly this drift), and no source
    /// file may hard-code an app folder again. package.py checks the same; this test catches it without packaging.
    #[test]
    fn m111_app_folder_matches_package_py() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let s = std::fs::read_to_string(root.join("package.py")).expect("package.py");
        assert!(s.contains(&format!("'{APP_FOLDER}'")), "package.py does not package the app as {APP_FOLDER}");
        let mut bad = Vec::new();
        for e in std::fs::read_dir(root.join("src")).unwrap().flatten() {
            if e.file_name() == "appdir.rs" {
                continue; // its own tests name example folders
            }
            let t = std::fs::read_to_string(e.path()).unwrap_or_default();
            for (i, l) in t.lines().enumerate() {
                let code = l.split("//").next().unwrap_or("");
                if code.contains(":/apps/SWFii") && !code.contains("assert") {
                    bad.push(format!("{}:{}", e.path().display(), i + 1));
                }
            }
        }
        assert!(bad.is_empty(), "hard-coded app folder paths: {bad:?}");
    }
}
