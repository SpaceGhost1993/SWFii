//! Mission 155.1: switches (default on; read at boot and at game start like the older ones).
//!   m1551-off.txt          every M155.1 change that has a switch off (= beta 1.55); PC WIIFLASH_M1551_OFF
//!   m1551-iosclose-off.txt the restart leaves STM/ES open in IOS and the DSP/low memory as they are (Wii only)
//!   m1551-pages-off.txt    a game's small blocks and SWFii's own share pages again; WIIFLASH_M1551_PAGES_OFF
//!   m1551-gcadapt-off.txt  the early collection always starts at half of the allowed heap growth; WIIFLASH_M1551_GCADAPT_OFF
//!   m1551-orphans-off.txt  every goto looks at all display objects without a parent again; WIIFLASH_M1551_ORPHANS_OFF
//!   m1551-fields-off.txt   getters that only return a field are called like other methods again; WIIFLASH_M1551_FIELDS_OFF
//!   m1551-fuse-off.txt     without the combined ActionScript 3 steps of Mission 155.1; WIIFLASH_M1551_FUSE_OFF
//!   m1551-labels-off.txt   every frame label list with name strings of its own again; WIIFLASH_M1551_LABELS_OFF
use std::sync::atomic::Ordering::Relaxed;

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    ruffle_core::wiiflash_m155::ORPHANS.store(all && !off("orphans"), Relaxed);
    ruffle_core::wiiflash_m155::FIELDS.store(all && !off("fields"), Relaxed);
    ruffle_core::wiiflash_m155::FUSE.store(all && !off("fuse"), Relaxed);
    ruffle_core::wiiflash_m155::LABELS.store(all && !off("labels"), Relaxed);
    crate::m124pool::KINDS.store(all && !off("pages"), Relaxed);
    crate::m94::M1551_ADAPT.store(all && !off("gcadapt"), Relaxed);
    #[cfg(target_os = "rvl-ios")]
    {
        unsafe extern "C" { static mut wiiflash_m1551_iosclose_on: u32; }
        unsafe { wiiflash_m1551_iosclose_on = (all && !off("iosclose")) as u32 };
    }
}

pub fn read_env() {
    apply(&|n| std::env::var_os(if n.is_empty() { "WIIFLASH_M1551_OFF".to_string() } else { format!("WIIFLASH_M1551_{}_OFF", n.to_uppercase()) }).is_some());
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| crate::devcfg::marker_in(dir, &if n.is_empty() { "m1551-off.txt".to_string() } else { format!("m1551-{n}-off.txt") }));
    if crate::m1161::TEST_HOOK {
        TEST_PREMAIN.store(crate::devcfg::marker_in(dir, "m1551-test-premain.txt"), Relaxed);
        for k in 1..=9u32 {
            if crate::devcfg::marker_in(dir, &format!("m1551-test-theme-{k}.txt")) {
                THEME_TEST.store(k, Relaxed);
            }
        }
    }
}

/// C1: what happened to the game list's theme picture since boot (shown / not shown), for the export and the session log.
static THEME_LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static THEME_FAILS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static THEME_BAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn theme_failed() -> bool {
    THEME_BAD.load(Relaxed)
}
pub fn theme_event(s: &str) {
    let shown = s.starts_with("shown");
    THEME_BAD.store(!shown, Relaxed);
    if s.starts_with("NOT") {
        THEME_FAILS.fetch_add(1, Relaxed);
    }
    crate::m141::diag::session_line(&format!("theme {s}"));
    *THEME_LAST.lock().unwrap_or_else(|e| e.into_inner()) = s.to_string();
}
pub fn theme_line() -> String {
    let l = THEME_LAST.lock().unwrap_or_else(|e| e.into_inner());
    format!("theme picture failures {}{}", THEME_FAILS.load(Relaxed), if l.is_empty() { String::new() } else { format!(" (last event: {l})") })
}
/// Development builds only: `m1551-test-premain.txt` = the next restarted process hangs before `main`.
pub static TEST_PREMAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Development builds only: `m1551-test-theme-N.txt` (N = 1..9) refuses the next N theme reads.
pub static THEME_TEST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn theme_test_fail() -> bool {
    crate::m1161::TEST_HOOK && THEME_TEST.fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1)).is_ok()
}
pub fn line() -> String {
    let (k, s) = (crate::m124pool::kind_counts(), &crate::m124pool::KSTATS);
    format!("orphan lists {} | separate pages {}: SWFii {} pages {} blocks, game {} pages {} blocks; SWFii blocks taken from a bigger class {}, game blocks in SWFii pages for lack of room {} | {}",
        ruffle_core::wiiflash_m155::ORPHANS.load(Relaxed) as u8, crate::m124pool::KINDS.load(Relaxed) as u8, k[0], k[1], k[2], k[3],
        s[0].load(Relaxed), s[2].load(Relaxed), theme_line()) + " | " + &video_line()
}

/// B2: SWFii notes that outlive a game were partly written while it ran, so they sat in the game's small-block pages; one
/// 64-character name (Restart Game's note of game and controls) kept 15 MiB of Run 3 in pieces (Dolphin). After the game is
/// gone each is copied once: the copy lies in SWFii's own pages and the game's page is free. Skipped while another thread
/// holds the lock.
pub fn rehome<T: Clone>(m: &std::sync::Mutex<T>) {
    if let Ok(mut g) = m.try_lock() {
        let c = (*g).clone();
        *g = c;
    }
}
/// `rehome` for every such note of the modules built on both sides.
pub fn rehome_notes() {
    if !crate::m124pool::KINDS.load(Relaxed) {
        return;
    }
    rehome(&THEME_LAST);
    rehome(&crate::m121::CUR_GAME);
    rehome(&crate::m124::LAST_PLAN);
    rehome(&crate::m141::ret::LAST);
    rehome(&crate::m142::PREVIOUS_RESTART);
    rehome(&crate::spill::GAME);
    rehome(&crate::audio::CONFIG_STATUS);
    rehome(&crate::inputrec::SAVES_SEEN);
    rehome(&crate::music::LOG);
}

/// H2: reports of restarts that never reached the new SWFii (or froze in its start-up), newest kept.
pub const FAILED_KEEP: usize = 6;
/// The first normal start after such a restart: the end of the restart log and both checkpoints go into a file of their own,
/// `restart-failed-<n>.txt` (n counts up), so later games and log rotation cannot take them away. The checkpoint of the
/// game before was already "ENDED", so `interrupted-*` never kept anything for this case.
pub fn keep_failed_restart(dir: &str, verdict: &str, log: &str) -> Option<String> {
    let num = |n: &str| n.strip_prefix("restart-failed-")?.strip_suffix(".txt")?.parse::<u32>().ok();
    let mut have: Vec<u32> = std::fs::read_dir(dir).ok()?.flatten().filter_map(|e| num(&e.file_name().to_string_lossy())).collect();
    have.sort();
    let n = have.last().map_or(1, |x| x + 1);
    let from = log.char_indices().map(|(i, _)| i).find(|&i| i + 4096 >= log.len()).unwrap_or(0);
    let mut t = format!("SWFii failed restart #{n} | found by {} build #{}\n{verdict}\n\n== end of restart-log.txt ==\n{}\n",
        crate::recorder::BUILD_ID, crate::recorder::BUILD_STAMP, log[from..].trim_end());
    for c in ["checkpoint-a.txt", "checkpoint-b.txt"] {
        if let Ok(b) = std::fs::read(format!("{dir}/{c}")) {
            t += &format!("\n== {c} ==\n{}\n", String::from_utf8_lossy(&b).trim_end());
        }
    }
    let path = format!("{dir}/restart-failed-{n:04}.txt");
    std::fs::write(&path, t).ok()?;
    for old in have.iter().take((have.len() + 1).saturating_sub(FAILED_KEEP)) {
        let _ = std::fs::remove_file(format!("{dir}/restart-failed-{old:04}.txt"));
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn rehomed_notes_keep_their_value_and_move() {
        let m = std::sync::Mutex::new(Some(("3e640dd7".repeat(8), vec![1u8, 2])));
        let (old, at) = { let g = m.lock().unwrap(); (g.clone(), g.as_ref().unwrap().0.as_ptr() as usize) };
        super::rehome(&m);
        {
            let g = m.lock().unwrap();
            assert_eq!(*g, old);
            assert_ne!(g.as_ref().unwrap().0.as_ptr() as usize, at, "a new block, made before the old one was freed");
            super::rehome(&m); // held: left alone, no wait
        }
        super::rehome_notes();
    }

    #[test]
    fn failed_restarts_stay_apart() {
        let d = std::env::temp_dir().join(format!("m1551-failed-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let d = d.to_str().unwrap();
        std::fs::write(format!("{d}/checkpoint-a.txt"), "SWFii checkpoint | seq 2 | state ENDED").unwrap();
        for i in 1..=8 {
            assert!(super::keep_failed_restart(d, &format!("verdict {i}"), &format!("é{}\nlast line {i}\n", "x".repeat(9000))).unwrap().ends_with(&format!("{i:04}.txt")));
        }
        let mut v: Vec<String> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).filter(|n| n.starts_with("restart-")).collect();
        v.sort();
        assert_eq!((v.len(), v[0].as_str(), v[5].as_str()), (super::FAILED_KEEP, "restart-failed-0003.txt", "restart-failed-0008.txt"));
        let t = std::fs::read_to_string(format!("{d}/{}", v[5])).unwrap();
        assert!(t.contains("verdict 8") && t.contains("last line 8") && t.contains("state ENDED") && t.len() < 6000);
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// D2: display offset, aspect / progressive setting and the VI registers (wiigx.c wgx_m1551_vi), for the owner's report of
/// a black bar that stayed outside SWFii: the same line from a good and a bad day shows whether the console's setting or
/// the video registers differ.
pub fn video_line() -> String {
    #[cfg(target_os = "rvl-ios")]
    {
        unsafe extern "C" { fn wgx_m1551_vi(out: *mut u32); }
        let mut o = [0u32; 10];
        unsafe { wgx_m1551_vi(o.as_mut_ptr()) };
        return format!("video: display offset {}, aspect {}, progressive {}, VI {:08x} {:08x} {:08x} {:08x} {:08x} {:08x}, picture x {} width {} y {} height {}",
            if o[0] == 0xffff { "not readable".to_string() } else { (o[0] as i32).to_string() }, o[1] >> 8, o[1] & 0xff, o[2], o[3], o[4], o[5], o[6], o[7],
            o[8] >> 16, o[8] & 0xffff, o[9] >> 16, o[9] & 0xffff);
    }
    #[cfg(not(target_os = "rvl-ios"))]
    String::from("video: Wii only")
}
