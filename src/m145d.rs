//! Mission 145 (I): automatic diagnostics policy (privacy and SD card storage limits).
//!
//! Automatic diagnostic files are the ones SWFii writes without being asked during ordinary use:
//!   diagnostics/session-log.txt (+ session-log-old.txt)   M141 session log (two lines per game)
//!   diagnostics/crash-<timebase>.txt                       M141 crash reports (FATAL screen text, <= 8 KiB each)
//!   diagnostics/checkpoint-a.txt / checkpoint-b.txt        M144 crash checkpoints (<= 12 KiB each, rewritten)
//!   diagnostics/interrupted-<seq>.txt                      M144 copies of the checkpoint of a session that never ended
//!   diagnostics/restart-failed-<n>.txt                     M155.1 restart log end + checkpoint of a restart that froze
//!   restart-log.txt                                        M116.1 restart breadcrumbs, M121/M141/M142 restart lines
//!   load-log.txt / folders-log.txt                         M117 load requests of multi-file games / folder remarks
//! Manual or explicitly requested files are NOT automatic and are never touched here: "export N.txt", profiles,
//! recordings, input logs (m105-inputrec.txt), opt-in traces (m121-diag.txt, m117-trace-log.txt, m138-restart-trace.txt,
//! m98-pin-trace.txt, m130-census.txt), saves, settings, games, artwork, themes, music, fonts, user files.
//!
//! Defaults depend on the build: the internal tester/development builds write automatic diagnostics (bounded), a
//! public build (build.py WIIFLASH_VARIANT=public: compile-time WIIFLASH_PUBLIC) writes none until the user turns
//! "Automatic diagnostics" on in Developer Settings. Configuration migration: the setting's stored value "default"
//! means "this build's default", and every settings file written by 1.41-1.44 lacks the key (= "default"), so a tester
//! card moved to a public build does not keep writing diagnostics without an explicit choice. A user's explicit
//! "On"/"Off" is kept across builds. The older per-item settings (session log, crash checkpoints, crash reports) still
//! turn single items off; they can never turn diagnostics on when the master is off.
//!
//! Safety is independent of this: allocation-failure recovery, the restart watchdog, the HOME escape and the crash
//! reserve stay on. The only state a public build keeps for safety is one line in config/restart-state.txt during an
//! automatic restart (written before the jump, cleared when the new process is up), so a restart that froze is still
//! detected at the next start (M142 restart veto) without the restart log.
//!
//! Retention (tester): crash reports 8 newest, interrupted copies 4, two checkpoints, session log 2 x 64 KiB, restart
//! log <= 128 KiB, load log <= 500 lines; above BUDGET bytes in total the oldest crash reports, interrupted copies and
//! the old session log are removed at boot (browser start, before any game), recognised names only, one directory
//! listing, no recursion.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Compile-time: a public release build (public defaults).
pub const PUBLIC: bool = option_env!("WIIFLASH_PUBLIC").is_some();
/// Total automatic diagnostic storage target (bytes).
pub const BUDGET: u64 = 1 << 20;
/// Crash reports kept (newest).
pub const CRASH_KEEP: usize = 8;

static AUTO: AtomicBool = AtomicBool::new(!PUBLIC);
/// [budget passes, files removed by the budget, bytes found at boot (KiB), restart-state writes]
pub static STATS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

/// Effective master switch from the Developer Settings value ("default" | "on" | "off").
pub fn effective(value: &str, public: bool) -> bool {
    match value {
        "on" => true,
        "off" => false,
        _ => !public,
    }
}

pub fn read_switches_in(dir: &str) {
    let on = if crate::devcfg::marker_in(dir, "m145-diag-on.txt") {
        true
    } else if crate::devcfg::marker_in(dir, "m145-diag-off.txt") {
        false
    } else {
        !PUBLIC
    };
    AUTO.store(on, Relaxed);
}

#[cfg(test)]
pub fn set_for_test(on: bool) {
    AUTO.store(on, Relaxed);
}

/// Whether automatic diagnostic files may be written at all.
pub fn auto_on() -> bool {
    AUTO.load(Relaxed)
}

/// What a file name in diagnostics/ is (None = not an automatic diagnostic file: never removed).
fn diag_kind(n: &str) -> Option<u8> {
    let n = n.to_ascii_lowercase();
    if n.starts_with("crash-") && n.ends_with(".txt") {
        Some(0)
    } else if n.starts_with("interrupted-") && n.ends_with(".txt") {
        Some(1)
    } else if n.starts_with("restart-failed-") && n.ends_with(".txt") {
        Some(4) // Mission 155.1 (H2)
    } else if n == "session-log-old.txt" {
        Some(2)
    } else if n == "session-log.txt" || n == "checkpoint-a.txt" || n == "checkpoint-b.txt" {
        Some(3) // counted, never removed by the budget (rotated by their writers)
    } else {
        None
    }
}

/// Top-level automatic files (in SD:/wiiflash itself): counted against the budget, bounded by their writers.
pub const TOP_FILES: [&str; 3] = ["restart-log.txt", "load-log.txt", "folders-log.txt"];

/// Enforces the count limits and the total budget in `root` (SD:/wiiflash) / `root`/diagnostics. Returns (bytes before,
/// files removed). Removes only crash-*.txt beyond `crash_keep`, interrupted-*.txt beyond the M144 KEEP, then (oldest
/// first) crash, interrupted and session-log-old until the total is within `budget`.
pub fn enforce_in(root: &str, crash_keep: usize, interrupted_keep: usize, budget: u64) -> (u64, usize) {
    let dir = format!("{root}/diagnostics");
    // (kind, mtime-or-0, name, size)
    let mut v: Vec<(u8, u64, String, u64)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let Some(k) = diag_kind(&n) else { continue };
            let Ok(m) = e.metadata() else { continue };
            if !m.is_file() {
                continue;
            }
            let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
            v.push((k, t, n, m.len()));
        }
    }
    let mut total: u64 = v.iter().map(|x| x.3).sum();
    for f in TOP_FILES {
        total += std::fs::metadata(format!("{root}/{f}")).map(|m| m.len()).unwrap_or(0);
    }
    let before = total;
    // oldest first within a kind: by mtime, then name (crash names carry the time base, interrupted the sequence)
    v.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    let mut removed = 0usize;
    let mut gone = vec![false; v.len()];
    for (kind, keep) in [(0u8, crash_keep), (1u8, interrupted_keep), (4u8, crate::m1551::FAILED_KEEP)] {
        let idx: Vec<usize> = (0..v.len()).filter(|&i| v[i].0 == kind).collect();
        if idx.len() > keep {
            for &i in &idx[..idx.len() - keep] {
                if std::fs::remove_file(format!("{dir}/{}", v[i].2)).is_ok() {
                    total -= v[i].3;
                    gone[i] = true;
                    removed += 1;
                }
            }
        }
    }
    for kind in [0u8, 1, 2, 4] {
        for i in 0..v.len() {
            if total <= budget {
                break;
            }
            if v[i].0 == kind && !gone[i] && std::fs::remove_file(format!("{dir}/{}", v[i].2)).is_ok() {
                total -= v[i].3;
                gone[i] = true;
                removed += 1;
            }
        }
    }
    (before, removed)
}

/// Boot (game browser start, no game running): count limits + budget. Runs whether or not diagnostics are on, so files
/// left by an earlier tester build are bounded too (it only ever removes, never writes).
pub fn enforce() {
    let (before, n) = enforce_in("sd:/wiiflash", CRASH_KEEP, crate::m144k::KEEP, BUDGET);
    STATS[0].fetch_add(1, Relaxed);
    STATS[1].fetch_add(n as u32, Relaxed);
    STATS[2].store((before >> 10) as u32, Relaxed);
}

pub const RESTART_STATE: &str = "config/restart-state.txt";

/// Safety state of an automatic restart when the restart log is off (public default): "pending" before the jump,
/// "complete" once the new process is up. One short line, overwritten. Errors ignored.
pub fn restart_state_in(root: &str, state: &str) {
    if auto_on() {
        return; // the restart log carries this information
    }
    let _ = std::fs::create_dir_all(format!("{root}/config"));
    if std::fs::write(format!("{root}/{RESTART_STATE}"), format!("{state}\n")).is_ok() {
        STATS[3].fetch_add(1, Relaxed);
    }
}

pub fn restart_state(state: &str) {
    restart_state_in("sd:/wiiflash", state)
}

/// The verdict of `config/restart-state.txt` (used by M142 when the restart log is off): Some = the last automatic
/// restart never reported "complete".
pub fn previous_restart_from_state_in(root: &str) -> Option<String> {
    let t = std::fs::read_to_string(format!("{root}/{RESTART_STATE}")).ok()?;
    if t.trim_start().starts_with("pending") {
        Some("the last automatic restart did not complete (restart state: pending)".into())
    } else {
        None
    }
}

pub fn line() -> String {
    let s: [u32; 4] = std::array::from_fn(|i| STATS[i].load(Relaxed));
    format!("automatic diagnostics {} ({} build default {}); storage at boot {} KiB of {} KiB budget, files removed {}, restart-state writes {}",
        if auto_on() { "ON" } else { "off" }, if PUBLIC { "public" } else { "tester" }, if PUBLIC { "off" } else { "on" },
        s[2], BUDGET >> 10, s[1], s[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("m145d-{name}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(d.join("diagnostics"));
        d.to_string_lossy().replace('\\', "/")
    }

    #[test]
    fn m145d_master_value_mapping() {
        assert!(!effective("default", true), "public default = off");
        assert!(effective("default", false), "tester default = on");
        assert!(effective("on", true), "explicit on in public");
        assert!(!effective("off", false), "explicit off in tester");
        assert!(!effective("", true), "missing key (1.41-1.44 file) in public = off");
    }

    #[test]
    fn m145d_retention_only_recognised_files() {
        let r = tmp("ret");
        let d = format!("{r}/diagnostics");
        for i in 0..20u32 {
            std::fs::write(format!("{d}/crash-{i:016x}.txt"), vec![b'x'; 1000]).unwrap();
        }
        for i in 0..9u32 {
            std::fs::write(format!("{d}/interrupted-{i:06}.txt"), vec![b'y'; 1000]).unwrap();
        }
        for keep in ["session-log.txt", "checkpoint-a.txt", "checkpoint-b.txt", "export 3.txt", "notes.txt", "crash.sol"] {
            std::fs::write(format!("{d}/{keep}"), b"k").unwrap();
        }
        std::fs::write(format!("{r}/export 1.txt"), b"manual").unwrap();
        let (_, n) = enforce_in(&r, 8, 4, BUDGET);
        assert_eq!(n, 12 + 5);
        let names: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.iter().filter(|n| n.starts_with("crash-")).count(), 8);
        assert_eq!(names.iter().filter(|n| n.starts_with("interrupted-")).count(), 4);
        for keep in ["session-log.txt", "checkpoint-a.txt", "checkpoint-b.txt", "export 3.txt", "notes.txt", "crash.sol"] {
            assert!(names.iter().any(|n| n == keep), "{keep} kept");
        }
        // the newest crash reports stay (names sort by time base when mtimes tie)
        assert!(names.iter().any(|n| n == &format!("crash-{:016x}.txt", 19u32)));
        assert!(!names.iter().any(|n| n == &format!("crash-{:016x}.txt", 0u32)));
        assert!(std::path::Path::new(&format!("{r}/export 1.txt")).exists());
        // repeated simulated crashes never grow past the limits
        for round in 0..5u32 {
            for i in 0..6u32 {
                std::fs::write(format!("{d}/crash-{:016x}.txt", 100 + round * 10 + i), vec![b'x'; 1000]).unwrap();
                std::fs::write(format!("{d}/interrupted-{:06}.txt", 100 + round * 10 + i), vec![b'y'; 1000]).unwrap();
            }
            enforce_in(&r, 8, 4, BUDGET);
            let c = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("crash-")).count();
            let i = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("interrupted-")).count();
            assert_eq!((c, i), (8, 4), "round {round}");
        }
        let _ = std::fs::remove_dir_all(&r);
    }

    #[test]
    fn m145d_budget_removes_oldest_diagnostics_only() {
        let r = tmp("budget");
        let d = format!("{r}/diagnostics");
        for i in 0..6u32 {
            std::fs::write(format!("{d}/crash-{i:016x}.txt"), vec![b'x'; 300 << 10]).unwrap();
        }
        std::fs::write(format!("{d}/session-log-old.txt"), vec![b's'; 64 << 10]).unwrap();
        std::fs::write(format!("{d}/session-log.txt"), vec![b's'; 64 << 10]).unwrap();
        std::fs::write(format!("{r}/restart-log.txt"), vec![b'r'; 128 << 10]).unwrap();
        let (before, n) = enforce_in(&r, 8, 4, BUDGET);
        assert!(before > BUDGET);
        let mut total = 0u64;
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            total += e.metadata().unwrap().len();
        }
        total += 128 << 10;
        assert!(total <= BUDGET, "total {total}");
        assert!(n >= 3);
        assert!(std::path::Path::new(&format!("{d}/session-log.txt")).exists());
        assert!(std::path::Path::new(&format!("{r}/restart-log.txt")).exists());
        let _ = std::fs::remove_dir_all(&r);
    }

    #[test]
    fn m145d_restart_state() {
        let r = tmp("rs");
        set_for_test(false);
        restart_state_in(&r, "pending");
        assert!(previous_restart_from_state_in(&r).is_some());
        restart_state_in(&r, "complete");
        assert!(previous_restart_from_state_in(&r).is_none());
        set_for_test(true);
        let _ = std::fs::remove_dir_all(&r);
    }
}
