//! Mission 141: physical-hardware evidence of beta 1.40 (FPA2 FATAL, JFC texture rebuilds, direct return memory),
//! Developer Settings. Runtime switches (empty files in SD:/wiiflash/ or Developer Settings; PC harness:
//! WIIFLASH_M141_OFF / WIIFLASH_M141_<NAME>_OFF) are listed where they are added.
//!   m141-off.txt            every M141 runtime change off
//!   m141-tiles-auto-off.txt C2: bitmaps larger than 1024 are not tiled automatically (M139 scaled unless
//!                           m140-tiles-on.txt): Developer Settings "Bitmaps larger than 1024: Memory saving"
//!   m141-return-restart.txt A4: restart SWFii after every game (M116-M140); default: direct return + memory fallback
//!   m141-sessionlog-off.txt I: no SD:/wiiflash/diagnostics/session-log.txt
//!   m141-crashlog-off.txt   I: FATAL screens are not saved to SD:/wiiflash/diagnostics/
//!   m141-bands-off.txt      B: a BitmapData.draw into a downscaled oversized bitmap renders the whole texture at once
//!                           (M139: ~16 bytes per texel at once) instead of in bands of at most 256 KiB
use std::sync::atomic::Ordering::Relaxed;

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    wiiflash_gx::backend::M141_SCALED_BANDS.store(all && !off("bands"), Relaxed);
    wiiflash_gx::backend::M141_TILES_AUTO.store(all && !off("tiles-auto"), Relaxed);
}

/// Wii, Developer Settings saved: the oversized-bitmap mode again (applies at the next game).
pub fn read_tiles_auto() {
    wiiflash_gx::backend::M141_TILES_AUTO.store(!crate::devcfg::marker("m141-off.txt") && !crate::devcfg::marker("m141-tiles-auto-off.txt"), Relaxed);
}

/// PC harness: WIIFLASH_M141_OFF / WIIFLASH_M141_<NAME>_OFF; WIIFLASH_M141_BAND_KIB = band size.
pub fn read_env() {
    apply(&|n| {
        let k = if n.is_empty() { "WIIFLASH_M141_OFF".to_string() } else { format!("WIIFLASH_M141_{}_OFF", n.to_uppercase().replace('-', "_")) };
        std::env::var_os(k).is_some()
    });
    if std::env::var_os("WIIFLASH_M141_TEXLOG").is_some() {
        wiiflash_gx::backend::M141_TEXLOG.store(true, Relaxed); // D1 working-set trace (stderr)
    }
    if std::env::var_os("WIIFLASH_M141_BAND_NARROW").is_some() {
        wiiflash_gx::backend::M141_BAND_NARROW.store(true, Relaxed); // PC test of the overflow path
    }
    if let Some(k) = std::env::var("WIIFLASH_M141_BAND_KIB").ok().and_then(|v| v.parse::<u32>().ok()) {
        wiiflash_gx::backend::M141_BAND_BYTES.store(k.clamp(4, 4096) << 10, Relaxed);
    }
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| {
        let f = if n.is_empty() { "m141-off.txt".to_string() } else { format!("m141-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &format!("{f}"))
    });
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// The export / harness line.
pub fn line() -> String {
    use wiiflash_gx::backend as b;
    let s = &b::M141_BAND_STATS;
    format!(
        "on: bands {} ({} KiB), tiles auto {} (tiled {} refused for memory {}) | scaled draws in bands {} (bands {}, whole-texture rows needed {}, refused {}, with smaller bands {}, verify mismatches {})",
        b::M141_SCALED_BANDS.load(Relaxed) as u8,
        b::M141_BAND_BYTES.load(Relaxed) >> 10,
        b::M141_TILES_AUTO.load(Relaxed) as u8,
        b::M141_TILES_AUTO_STATS[0].load(Relaxed),
        b::M141_TILES_AUTO_STATS[1].load(Relaxed),
        s[0].load(Relaxed),
        s[1].load(Relaxed),
        s[2].load(Relaxed),
        s[3].load(Relaxed),
        s[5].load(Relaxed),
        s[4].load(Relaxed)
    ) + " | " + &b::m141tex::line()
}

/// Mission 141 (A2): memory census after each unload (TRIMMED point), allocation-free (atomics): the GX region's
/// layout (its lowest live block bounds what newlib can grow into) and the first 16 bytes of each newlib block that
/// splits >= 1 MiB of free memory (M98 pins: a fingerprint of the owner: vtable/pointers, text, f32 data ...).
pub mod census {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    pub static REGION: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
    pub static HEAD: [[AtomicU32; 4]; 4] = [const { [const { AtomicU32::new(0) }; 4] }; 4];
    pub static PIN: [[AtomicU32; 2]; 4] = [const { [const { AtomicU32::new(0) }; 2] }; 4];
    pub static SESSIONS: AtomicU32 = AtomicU32::new(0);

    /// `pins` = (chunk address, chunk size) from the heap walk; the user data starts 8 bytes in.
    pub fn record(region: [u32; 6], pins: &[(u32, u32)]) {
        for (d, v) in REGION.iter().zip(region) {
            d.store(v, Relaxed);
        }
        for i in 0..4 {
            let (a, z) = pins.get(i).copied().unwrap_or((0, 0));
            PIN[i][0].store(a, Relaxed);
            PIN[i][1].store(z, Relaxed);
            for k in 0..4 {
                let v = if a != 0 && z >= 24 {
                    // SAFETY (Wii): an in-use heap chunk found by the walk just now; 16 bytes of its user data.
                    #[cfg(target_os = "rvl-ios")]
                    unsafe { core::ptr::read_volatile((a as usize + 8 + 4 * k) as *const u32) }
                    #[cfg(not(target_os = "rvl-ios"))]
                    0
                } else {
                    0
                };
                HEAD[i][k].store(v, Relaxed);
            }
        }
        SESSIONS.fetch_add(1, Relaxed);
    }

    pub fn line() -> String {
        let r: [u32; 6] = std::array::from_fn(|i| REGION[i].load(Relaxed));
        let mut s = format!(
            "census after unload #{}: region {:08x}-{:08x} lowest live {:08x} ({} KiB below its top), live {} KiB in {} blocks, free inside {} KiB",
            SESSIONS.load(Relaxed), r[0], r[1], r[2], if r[2] != 0 { (r[1] - r[2]) / 1024 } else { 0 }, r[3] / 1024, r[4], r[5] / 1024
        );
        for i in 0..4 {
            let (a, z) = (PIN[i][0].load(Relaxed), PIN[i][1].load(Relaxed));
            if a != 0 {
                let h: [u32; 4] = std::array::from_fn(|k| HEAD[i][k].load(Relaxed));
                s += &format!(" | pin {a:08x} {z} B: {:08x} {:08x} {:08x} {:08x}", h[0], h[1], h[2], h[3]);
            }
        }
        s
    }
}

/// Mission 141 (A4): the return policy. Default (Developer Settings "Return to game list: Auto"): every game ends with a
/// DIRECT return to the game list (no restart). At the NEXT launch, when this process has already run a game, the
/// memory is measured (largest obtainable block, after the M98 trim) and compared with this process's fresh game list
/// and with the game's lower-bound need (uncompressed SWF + MIN_ENGINE_BYTES). Only when it is degraded is SWFii
/// restarted (M116 clean restart) and the chosen game launched at once by the new process (hand-off "go=1"); the
/// reason goes to restart-log.txt, the export and the game list message. "Direct" never restarts; "Restart after
/// every game" is the M116-M140 behaviour.
pub mod ret {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    use std::sync::Mutex;
    /// Auto mode on (Developer Settings return_mode = auto and M116 on).
    pub static AUTO: AtomicBool = AtomicBool::new(false);
    /// Largest obtainable block (KiB) at this process's first game list (0 = not measured).
    pub static FRESH_KIB: AtomicU32 = AtomicU32::new(0);
    /// Games played (and unloaded) in this process.
    pub static GAMES_HERE: AtomicU32 = AtomicU32::new(0);
    /// [launches checked, direct (kept), restarts, restart not possible]
    pub static STATS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
    /// The next hand-off asks the new process to launch the selected game at once.
    pub static GO: AtomicBool = AtomicBool::new(false);
    pub static LAST: Mutex<String> = Mutex::new(String::new());
    /// Below this share of the fresh largest block, a launch restarts first (A4; evidence: owner export 28, beta 1.40:
    /// 21.6 % after one direct return).
    pub const KEEP_PCT: u64 = 85;

    /// None = launch here; Some(reason) = restart first. KiB values; `need` 0 = unknown.
    pub fn decide(fresh: u64, now: u64, need: u64, games_here: u32) -> Option<String> {
        if games_here == 0 || fresh == 0 {
            return None; // a fresh process: a restart cannot give more
        }
        if now >= fresh {
            return None;
        }
        if need != 0 && now < need && fresh >= need {
            return Some(format!("largest block {now} KiB < the game's need {need} KiB (fresh {fresh} KiB)"));
        }
        (now * 100 < fresh * KEEP_PCT).then(|| format!("largest block {now} KiB = {}% of fresh {fresh} KiB (< {KEEP_PCT}%)", now * 100 / fresh))
    }

    pub fn line() -> String {
        let s: [u32; 4] = std::array::from_fn(|i| STATS[i].load(Relaxed));
        format!(
            "return {}: fresh largest {} KiB, games here {}, launches checked {} (direct {}, restarts {}, restart not possible {}){}",
            if AUTO.load(Relaxed) { "auto" } else { "fixed" },
            FRESH_KIB.load(Relaxed),
            GAMES_HERE.load(Relaxed),
            s[0], s[1], s[2], s[3],
            {
                let l = LAST.lock().unwrap_or_else(|e| e.into_inner());
                if l.is_empty() { String::new() } else { format!(" | last: {l}") }
            }
        )
    }

    /// Declared (uncompressed) size of a SWF from its 8-byte header; None if unreadable.
    pub fn swf_declared(path: &std::path::Path) -> Option<u64> {
        use std::io::Read;
        let mut b = [0u8; 8];
        std::fs::File::open(path).ok()?.read_exact(&mut b).ok()?;
        matches!(&b[..3], b"FWS" | b"CWS" | b"ZWS").then(|| u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as u64)
    }

    #[cfg(test)]
    mod tests {
        use super::decide;
        #[test]
        fn policy() {
            assert_eq!(decide(53007, 11427, 0, 0), None, "fresh process never restarts");
            assert!(decide(53007, 11427, 0, 1).unwrap().contains("21%"), "export 28 case restarts");
            assert_eq!(decide(53007, 50000, 20000, 1), None, "94% and room: direct");
            assert_eq!(decide(53007, 46000, 0, 2), None, "86.8% >= 85%: direct");
            assert!(decide(53007, 44000, 0, 2).is_some(), "83%: restart");
            assert!(decide(53007, 50000, 52000, 1).unwrap().contains("need"), "room below the need, fresh has it");
            assert_eq!(decide(30000, 20000, 40000, 1).is_some(), true, "67%: restart anyway (more room)");
            assert_eq!(decide(30000, 29000, 40000, 1), None, "need above fresh and 97%: a restart cannot help");
        }
    }
}

/// Mission 141 (I): automatic diagnostics on the card, bounded. Session log: two lines per game (loaded, after unload)
/// and one per automatic restart, in SD:/wiiflash/diagnostics/session-log.txt (64 KiB, then renamed to
/// session-log-old.txt: at most ~128 KiB on the card). Developer Settings "Automatic session log" (m141-sessionlog-off.txt).
/// Crash reports: the FATAL screen's text (captured without allocation while it is printed) is written to
/// SD:/wiiflash/diagnostics/crash-<time base>.txt by a short-lived thread only when >= 256 KiB can be obtained; the
/// FATAL screen waits at most 2 s for it (a busy card never blocks HOME). m141-crashlog-off.txt = off.
pub mod diag {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static SESSION_ON: AtomicBool = AtomicBool::new(true);
    pub static CRASH_ON: AtomicBool = AtomicBool::new(true);
    /// [session lines written, write failures, crash reports saved, crash reports not saved]
    pub static STATS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
    pub const DIR: &str = "sd:/wiiflash/diagnostics";
    pub const SESSION_LOG: &str = "sd:/wiiflash/diagnostics/session-log.txt";
    pub const SESSION_OLD: &str = "sd:/wiiflash/diagnostics/session-log-old.txt";
    pub const SESSION_MAX: u64 = 64 << 10;

    pub fn read_switches() {
        // Mission 145 (I): only with automatic diagnostics on (public builds: off until the user opts in)
        let auto = crate::m145d::auto_on();
        SESSION_ON.store(auto && !crate::devcfg::marker("m141-sessionlog-off.txt"), Relaxed);
        CRASH_ON.store(auto && !crate::devcfg::marker("m141-crashlog-off.txt"), Relaxed);
    }

    /// One line (prefixed with the build tag) appended to the session log; rotation at SESSION_MAX.
    pub fn session_line(s: &str) {
        if !SESSION_ON.load(Relaxed) {
            return;
        }
        use std::io::Write;
        let _ = std::fs::create_dir_all(DIR);
        if std::fs::metadata(SESSION_LOG).map(|m| m.len() > SESSION_MAX).unwrap_or(false) {
            let _ = std::fs::remove_file(SESSION_OLD);
            let _ = std::fs::rename(SESSION_LOG, SESSION_OLD);
        }
        let ok = std::fs::OpenOptions::new().create(true).append(true).open(SESSION_LOG)
            .and_then(|mut f| writeln!(f, "{} | {s}", crate::recorder::BUILD_TAG));
        STATS[if ok.is_ok() { 0 } else { 1 }].fetch_add(1, Relaxed);
    }

    pub fn line() -> String {
        let s: [u32; 4] = std::array::from_fn(|i| STATS[i].load(Relaxed));
        format!("diagnostics: session log {} ({} lines, {} failed), crash reports {} ({} saved, {} not saved)",
            if SESSION_ON.load(Relaxed) { "on" } else { "off" }, s[0], s[1], if CRASH_ON.load(Relaxed) { "on" } else { "off" }, s[2], s[3])
    }
}
