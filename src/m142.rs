//! Mission 142: session memory, tiled BitmapData, AVM1, JFC textures, remaining fatal allocations. Runtime switches
//! (empty files in SD:/wiiflash/ or Developer Settings; PC harness: WIIFLASH_M142_OFF / WIIFLASH_M142_<NAME>_OFF) are
//! listed where they are added.
//!   m142-off.txt            every M142 runtime switch off
//!   m142-png-rows-off.txt   E3: a large PNG (DefineBitsJPEG2/3) is decoded whole before it is split into bands (M141)
//!   m142-tess-off.txt       E1: shapes are tessellated without fallible reservations (M141)
//!   m142-pool-order-off.txt A2: small-object pool pages are filled last-freed first (M141) instead of lowest first
//!   m142-prewarm-off.txt    A2: the program's lazily made locks are made at their first use (M141), not at boot
//!   m142-band-z-off.txt     E4: a banded BitmapData draw makes its depth plane mid-render, infallibly (M141)
//!   m142-tilecode-off.txt  B2: a large BitmapData's idle full-resolution tiles are untiled (M141), not compressed
//!   m142-jpegstream-off.txt D3: a JPEG texture rebuild decodes the whole image into component planes first (M133)
//!   m142-restartveto-off.txt G: Automatic return may restart even when the previous restart froze (M141)
//!   m142-boxcrop-off.txt    D: an evicted image's visible-box crop only when it is <= 60 % of the image (M141)
use std::sync::atomic::Ordering::Relaxed;

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    ruffle_core::wiiflash_m142::PNG_ROWS_ON.store(all && !off("png-rows"), Relaxed);
    ruffle_render::wiiflash_m142::TESS_ON.store(all && !off("tess"), Relaxed);
    crate::m124pool::ORDERED.store(all && !off("pool-order"), Relaxed);
    PREWARM_ON.store(all && !off("prewarm"), Relaxed);
    wiiflash_gx::backend::M142_BAND_Z.store(all && !off("band-z"), Relaxed);
    ruffle_render::utils::WIIFLASH_M142_JPEG_STREAM.store(all && !off("jpegstream"), Relaxed);
    wiiflash_gx::m142tile::ON.store(all && !off("tilecode"), Relaxed);
    RESTART_VETO_ON.store(all && !off("restartveto"), Relaxed);
    wiiflash_gx::backend::M142_BOX_CROP.store(all && !off("boxcrop"), Relaxed);
}

/// A2: see `prewarm`.
pub static PREWARM_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 142 (A2): objects that live for the whole program must be MADE before the first game, so they sit in the
/// heap's boot area instead of among a game's freed memory. On the Wii a std `Mutex`/`Condvar` allocates its OS object
/// at its first lock and a static never frees it; when that first lock happens during a game, the box outlives the
/// game wherever it was placed. Dolphin, M141, SM63 -> game list: the 16-byte box of the gx renderer's M116_RECYCLE
/// lock (first locked by SM63's first windowed BitmapData draw) kept a 16 KiB pool page alive at 0x90b3d678 and with
/// it 11.8 MB of freed MEM2 below the heap top: largest obtainable block 41 MB instead of 53 MB (78 % < the 85 %
/// return-policy threshold, so the next launch restarted SWFii). Locks every such static of this program and of the
/// engine crates once (nothing else is changed; each is locked and released at once). Called at boot.
/// Mission 155.1 (B2): the player thread's thread-locals, at the start of that thread.
pub fn prewarm_thread() {
    if PREWARM_ON.load(Relaxed) {
        wiiflash_gx::backend::m1551_prewarm_thread();
        ruffle_core::wiiflash_m142::prewarm_thread();
    }
}
pub fn prewarm() {
    if !PREWARM_ON.load(Relaxed) {
        return;
    }
    wiiflash_gx::backend::m142_prewarm();
    ruffle_core::wiiflash_m142::prewarm();
    drop(crate::audio::SLOT.lock());
    drop(crate::audio::CONFIG_STATUS.lock());
    drop(crate::inputrec::SAVES_SEEN.lock());
    drop(crate::m110::PREV.lock());
    drop(crate::m111::PREV.lock());
    drop(crate::m112::PREV.lock());
    drop(crate::m113::WIN.lock());
    drop(crate::m114::WIN.lock());
    drop(crate::m116::STARTUP.lock());
    crate::m116::m142_prewarm();
    drop(crate::m1161::STARTUP.lock());
    #[cfg(target_os = "rvl-ios")]
    drop(crate::m1161::WD_HANDLE.lock());
    drop(crate::m117::SPOOF.lock());
    drop(crate::m118::PICKS.lock());
    drop(crate::m121::CUR_GAME.lock());
    drop(crate::m121::DIAG_T0.lock());
    drop(crate::m124::TABLE.lock());
    drop(crate::m124::LAST_PLAN.lock());
    #[cfg(feature = "census")]
    drop(crate::m130::PLAN.lock());
    drop(crate::m141::ret::LAST.lock());
    drop(crate::music::PLAYER.lock());
    drop(crate::music::SEED.lock());
    drop(crate::music::LOG.lock());
    drop(crate::spill::GAME.lock());
    drop(crate::spill::SND_FILES.lock());
    crate::spill::m142_prewarm();
    drop(crate::devcfg::STATE.lock());
    drop(crate::appdir::ARGV0.lock());
    drop(crate::twips_selftest::RESULT.lock());
    drop(crate::diag::DIAG.lock());
    crate::m139::progress::m142_prewarm();
}

/// PC harness: WIIFLASH_M142_OFF / WIIFLASH_M142_<NAME>_OFF.
pub fn read_env() {
    if std::env::var_os("WIIFLASH_M142_TILE_MEASURE").is_some() {
        wiiflash_gx::backend::M142_TILE_MEASURE.store(true, Relaxed); // B: PC measurement only
    }
    if std::env::var_os("WIIFLASH_M142_TILE_STRESS").is_some() {
        wiiflash_gx::m142tile::STRESS.store(true, Relaxed); // B2: PC exactness stress only
    }
    if let Some(n) = std::env::var("WIIFLASH_M142_EVICT_STRESS").ok().and_then(|v| v.parse::<u32>().ok()) {
        wiiflash_gx::m142tile::EVICT_STRESS.store(n, Relaxed); // D: PC rebuild-path stress only
    }
    apply(&|n| {
        let k = if n.is_empty() { "WIIFLASH_M142_OFF".to_string() } else { format!("WIIFLASH_M142_{}_OFF", n.to_uppercase().replace('-', "_")) };
        std::env::var_os(k).is_some()
    });
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| {
        let f = if n.is_empty() { "m142-off.txt".to_string() } else { format!("m142-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &f)
    });
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// Mission 142 (H): crash reports kept on the card (SD:/wiiflash/diagnostics/crash-*.txt). M141 wrote one per FATAL
/// screen and never removed any; a console that keeps failing filled the folder without bound.
pub const CRASH_KEEP: usize = crate::m145d::CRASH_KEEP; // Mission 145 (I): 16 -> 8
pub static CRASH_ROTATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Removes the oldest crash reports beyond `keep` in `dir` (oldest = earliest modification time; files without one,
/// or with equal times, by name). Never anything but `crash-*.txt`. Returns how many were removed. Called at boot,
/// never on the FATAL path (no card work there beyond the one write).
pub fn rotate_crash_reports_in(dir: &str, keep: usize) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut v: Vec<(Option<std::time::SystemTime>, String)> = rd.filter_map(|e| e.ok()).filter_map(|e| {
        let n = e.file_name().to_string_lossy().to_string();
        (n.starts_with("crash-") && n.ends_with(".txt") && e.file_type().map(|t| t.is_file()).unwrap_or(false))
            .then(|| (e.metadata().ok().and_then(|m| m.modified().ok()), n))
    }).collect();
    if v.len() <= keep {
        return 0;
    }
    v.sort();
    let mut removed = 0;
    for (_, n) in &v[..v.len() - keep] {
        if std::fs::remove_file(format!("{dir}/{n}")).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Boot: see `rotate_crash_reports_in`.
pub fn rotate_crash_reports() {
    if !crate::m141::diag::CRASH_ON.load(Relaxed) {
        return;
    }
    let n = rotate_crash_reports_in(crate::m141::diag::DIR, CRASH_KEEP);
    CRASH_ROTATED.fetch_add(n as u32, Relaxed);
}

/// Mission 142 (G): what a normal start (not a restart hand-off) found at the end of SD:/wiiflash/restart-log.txt.
/// Every restart writes its request line before the jump (M124/M141/M121/watchdog) and the new process writes its
/// start-up line and breadcrumbs up to "[M116.1] start-up complete" (M116.1). A log that ENDS inside that sequence
/// means the last restart froze (the owner had to power off or return to the Homebrew Channel): before the new process
/// ran (hand-off / loader / old process shutdown) or during its start-up (after the last breadcrumb shown). M141 never
/// read the log back, so such a freeze could recur unnoticed; now it is reported once (screen, restart log, export).
pub static PREVIOUS_RESTART: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The verdict for the last non-empty line of the restart log (None = the last restart completed, or none was made).
pub fn restart_verdict(log: &str) -> Option<String> {
    let last = log.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    let cut = |s: &str| s.chars().take(160).collect::<String>();
    let request = (last.contains("automatic restart before") && !last.contains("not possible"))
        || (last.starts_with("[M124] restart plan:"))
        || last.contains("HOME escape: clean restart")
        || last.starts_with("[M139 hand-off]") // Mission 155.1 (A2): its steps are written after the request
        || last.contains("watchdog: recovery restart")
        || (last.starts_with("[M116.1 watchdog]") && last.contains("recovery"));
    if request {
        return Some(format!("the last restart did not reach the new SWFii (froze in the hand-off, loader or shutdown); request: {}", cut(last)));
    }
    if last.starts_with("[M116.1] breadcrumb") || (last.starts_with("[M116.1] ") && last.contains("| restart #")) {
        return Some(format!("the last restart froze during start-up; last step logged: {}", cut(last)));
    }
    if last.starts_with("[M116.1 watchdog] STALL") {
        return Some(format!("the last restart stalled and its recovery did not finish: {}", cut(last)));
    }
    None
}

/// Normal start: reads the end of the restart log; a verdict is printed with `say`, logged once (the log then ends with
/// this line, so the next start is clean) and kept for the export.
pub fn check_previous_restart(say: &mut dyn FnMut(&str)) {
    use std::io::{Read, Seek, SeekFrom};
    if !crate::m145d::auto_on() {
        // Mission 145 (I): no restart log (public default): the one-line restart state decides
        if let Some(v) = crate::m145d::previous_restart_from_state_in("sd:/wiiflash") {
            say(&format!("[M142] previous restart: {v}"));
            crate::m145d::restart_state("reported");
            *PREVIOUS_RESTART.lock().unwrap_or_else(|e| e.into_inner()) = v;
        }
        return;
    }
    let Ok(mut f) = std::fs::File::open(crate::m1161::LOG) else { return };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(4096)));
    let mut b = Vec::new();
    if (&mut f).take(4096).read_to_end(&mut b).is_err() {
        return;
    }
    drop(f);
    if let Some(v) = restart_verdict(&String::from_utf8_lossy(&b)) {
        let line = format!("[M142] previous restart: {v}");
        say(&line);
        crate::m1161::log_line(&line);
        crate::m1551::keep_failed_restart(crate::m141::diag::DIR, &v, &String::from_utf8_lossy(&b));
        *PREVIOUS_RESTART.lock().unwrap_or_else(|e| e.into_inner()) = v;
    }
}

/// G: see `veto_restart`.
pub static RESTART_VETO_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// G: automatic restarts not made because the previous restart froze.
pub static RESTART_VETOED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Mission 142 (G): true = the Automatic return policy's restart (reason `why`) is NOT made: this process started after
/// a restart that did not complete (check_previous_restart found it in the restart log: the owner had to power-cycle).
/// Launching directly can fail for memory (a controlled, reported failure); restarting again could repeat the black-
/// screen freeze, which leaves no evidence until the next power-on. Said on screen and logged (never silent).
/// "Always restart" is the owner's explicit choice and is not affected.
pub fn veto_restart(game: &str, why: &str, say: &mut dyn FnMut(&str)) -> bool {
    if !RESTART_VETO_ON.load(Relaxed) {
        return false;
    }
    let prev = PREVIOUS_RESTART.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if prev.is_empty() {
        return false;
    }
    RESTART_VETOED.fetch_add(1, Relaxed);
    let line = format!("[M142] automatic restart before {game} NOT made ({why}): the previous restart froze; launching directly this session");
    say(&line);
    crate::m1161::log_line(&line);
    true
}

/// The export / harness line.
pub fn line() -> String {
    use ruffle_render::utils::m142_jpeg_stream_stats as js;
    format!("{} | pool order {} (walks cut {}) | prewarm {} | band z {} | jpeg stream {} (streams {}, declined {}, stopped {})",
        ruffle_core::wiiflash_m142::line() + " | M1552 " + &crate::m1552::session::line() + " | " + &ruffle_core::wiiflash_m1552::line() + " | " + &wiiflash_gx::m1552parts::line() + " | " + &ruffle_render::wiiflash_pieces::line() + " | M156 " + &crate::m156::line(),
        if crate::m124pool::ORDERED.load(Relaxed) { "low-first" } else { "off" }, crate::m124pool::ORDER_CUT.load(Relaxed),
        if PREWARM_ON.load(Relaxed) { "on" } else { "off" },
        wiiflash_gx::backend::M142_BAND_Z.load(Relaxed) as u8,
        ruffle_render::utils::WIIFLASH_M142_JPEG_STREAM.load(Relaxed) as u8,
        js::STREAMS.load(Relaxed), js::DECLINED.load(Relaxed), js::STOPPED.load(Relaxed))
        + &format!(" | {} | box crops {} ({} above the 60 % limit) | {} | restarts vetoed after a frozen restart {} | old crash reports removed {}", wiiflash_gx::m142tile::line(),
            wiiflash_gx::backend::M142_BOX_CROP.load(Relaxed) as u8, wiiflash_gx::backend::M142_BOX_CROPS.load(Relaxed), wiiflash_gx::backend::m142_blend_line(), RESTART_VETOED.load(Relaxed), CRASH_ROTATED.load(Relaxed))
        + &{
            let p = PREVIOUS_RESTART.lock().unwrap_or_else(|e| e.into_inner());
            if p.is_empty() { String::new() } else { format!(" | previous restart: {}", *p) }
        }
}

#[cfg(test)]
mod tests {
    use ruffle_render::bitmap::WiiflashRows;
    use ruffle_render::utils::M133JpegRows;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::sync::Arc;

    fn rows_all(r: &mut M133JpegRows, upto: u32) -> Result<Vec<u8>, ()> {
        let w = r.width() as usize;
        let mut out = vec![0u8; w * 4 * upto as usize];
        for chunk in out.chunks_mut(w * 4) {
            r.next_rows(chunk)?;
        }
        Ok(out)
    }

    /// E3: PNG rows equal the whole-image decode (decode_define_bits_jpeg on PNG data = decode_png), for RGB, RGBA,
    /// grey, grey+alpha and indexed with tRNS; an interlaced PNG and non-PNG data are declined (Ok(None)).
    #[test]
    fn m142_png_rows_equal_whole_image_decode() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/m142-png");
        let mut n = 0;
        for e in std::fs::read_dir(&dir).expect("fixtures") {
            let p = e.unwrap().path();
            if p.extension().and_then(|x| x.to_str()) != Some("png") {
                continue;
            }
            let data = std::fs::read(&p).unwrap();
            assert!(ruffle_render::utils::wiiflash_is_png(&data));
            let mut rows: Vec<u32> = Vec::new();
            let r = ruffle_render::utils::wiiflash_decode_png_rows(&data, &mut |l| rows.extend_from_slice(l)).unwrap();
            if data[28] != 0 {
                assert_eq!(r, None, "{p:?}: interlaced must be declined");
                continue;
            }
            let whole = ruffle_render::utils::decode_define_bits_jpeg(&data, None).unwrap();
            let want: Vec<u32> = whole.as_colors().collect();
            assert_eq!(r, Some((whole.width(), whole.height())), "{p:?}");
            assert!(rows == want, "{p:?}: rows differ");
            n += 1;
        }
        assert!(n >= 5, "fixtures {n}");
        assert_eq!(ruffle_render::utils::wiiflash_decode_png_rows(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0], &mut |_| ()).unwrap(), None);
    }

    /// G: the restart-log verdicts (real line shapes from wii.rs / m1161.rs).
    #[test]
    fn m142_restart_veto_only_after_a_frozen_restart() {
        let mut said = Vec::new();
        super::PREVIOUS_RESTART.lock().unwrap().clear();
        assert!(!super::veto_restart("G", "83 %", &mut |l| said.push(l.to_string())), "no frozen restart: the policy decides");
        *super::PREVIOUS_RESTART.lock().unwrap() = "the last restart froze during start-up".into();
        assert!(super::veto_restart("G", "83 %", &mut |l| said.push(l.to_string())));
        assert!(said.last().unwrap().contains("NOT made"), "said on screen");
        super::RESTART_VETO_ON.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(!super::veto_restart("G", "83 %", &mut |_| {}), "switch off = M141");
        super::RESTART_VETO_ON.store(true, std::sync::atomic::Ordering::Relaxed);
        super::PREVIOUS_RESTART.lock().unwrap().clear();
    }

    #[test]
    fn m142_restart_verdicts() {
        use super::restart_verdict as v;
        assert_eq!(v(""), None);
        let ok = "[M141] automatic restart before SM63: largest 41000 KiB < 85 % | plan 3 | x\n\n[M116.1] SWFii b1.42 | restart #1 recovery 0 | switches\n[M116.1] breadcrumb 0 process start at +0.010 s\n[M116.1] start-up complete: GPU timeouts 0, retrace timeouts 0, GP recoveries 0\n";
        assert_eq!(v(ok), None);
        assert!(v("x\n[M141] automatic restart before SM63: largest 1 KiB | plan 3 | y\n").unwrap().contains("did not reach"));
        assert!(v("[M124] restart plan: ok | a\n\n").unwrap().contains("did not reach"));
        // Mission 155.1 (A2): the owner's beta 1.55 log ended like this after the black screen
        assert!(v("[M141] automatic restart before x | plan\n[M139 hand-off] SWFii beta 1.55 #1 | 5 Wii Remotes shut down (next: SD/USB unmount) +9896 ms\n").unwrap().contains("did not reach"));
        assert_eq!(v("[M139 hand-off] S | 5 Wii\n[M137 exit] S | swf y.swf | game 1 | 13 allocator cleanup completed\n"), None);
        assert!(v("[M121] HOME escape: clean restart (note)\n").unwrap().contains("did not reach"));
        assert_eq!(v("[M141] automatic restart not possible (e); launching directly\n"), None);
        assert!(v("[M116.1] breadcrumb 2 first frame submitted at +0.5 s\n").unwrap().contains("during start-up"));
        assert!(v("[M116.1] SWFii b1.42 | restart #2 recovery 0 | switches on\n").unwrap().contains("during start-up"));
        assert!(v("[M116.1 watchdog] STALL: no frame. Last breadcrumb: x\n").unwrap().contains("stalled"));
        assert_eq!(v("[M142] previous restart: the last restart froze during start-up; x\n"), None);
    }

    /// H: only crash-*.txt files beyond the newest `keep` are removed; other files stay.
    #[test]
    fn m142_crash_rotation_keeps_newest() {
        let dir = std::env::temp_dir().join(format!("m142-rot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap().to_string();
        for i in 0..20 {
            std::fs::write(format!("{d}/crash-{i:016x}.txt"), b"x").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        std::fs::write(format!("{d}/session-log.txt"), b"keep").unwrap();
        assert_eq!(super::rotate_crash_reports_in(&d, 16), 4);
        assert_eq!(super::rotate_crash_reports_in(&d, 16), 0);
        for i in 0..20 {
            assert_eq!(std::path::Path::new(&format!("{d}/crash-{i:016x}.txt")).exists(), i >= 4, "{i}");
        }
        assert!(std::path::Path::new(&format!("{d}/session-log.txt")).exists());
        for e in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(e.unwrap().path()).unwrap();
        }
        std::fs::remove_dir(&dir).unwrap();
    }

    /// D3: a streamed rebuild source gives exactly the planes source's RGBA rows (whole image and a prefix), with and
    /// without a JPEG3 alpha plane, for every M138/M142 fixture; data the stream does not handle (more data after the
    /// scan) ends in Err and marks the bitmap, whose next source uses the planes (same rows as M141).
    #[test]
    fn m142_streamed_jpeg_rows_equal_planes() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut streamed = 0;
        for d in ["tests/m138-jpeg", "tests/m142-jpeg"] {
            for e in std::fs::read_dir(root.join(d)).expect("fixtures") {
                let p = e.unwrap().path();
                if p.extension().and_then(|x| x.to_str()) != Some("jpg") {
                    continue;
                }
                let bytes = std::fs::read(&p).unwrap();
                let Some(mut planes) = M133JpegRows::new(&bytes, None) else { continue };
                let (w, h) = (planes.width(), planes.height());
                let want = rows_all(&mut planes, h).expect("planes rows");
                let mut alpha = vec![0u8; (w * h) as usize];
                for (i, a) in alpha.iter_mut().enumerate() {
                    *a = (i * 37 % 256) as u8;
                }
                let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                std::io::Write::write_all(&mut z, &alpha).unwrap();
                let za = z.finish().unwrap();
                let want_a = rows_all(&mut M133JpegRows::new(&bytes, Some(&za)).unwrap(), h).unwrap();
                let owner: Arc<dyn AsRef<[u8]>> = Arc::new(bytes.clone());
                let s0 = ruffle_render::utils::m142_jpeg_stream_stats::STREAMS.load(Relaxed);
                let no = Arc::new(AtomicBool::new(false));
                let mut s = M133JpegRows::new_owned(owner.clone(), None, no.clone()).expect("source");
                let is_stream = ruffle_render::utils::m142_jpeg_stream_stats::STREAMS.load(Relaxed) > s0;
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                if name == "com_after_scan.jpg" {
                    assert!(is_stream, "{name}: streamed");
                    assert!(rows_all(&mut s, h).is_err(), "{name}: data after the scan must end the stream in Err");
                    assert!(no.load(Relaxed), "{name}: bitmap marked");
                    let mut again = M133JpegRows::new_owned(owner.clone(), None, no.clone()).unwrap();
                    assert_eq!(rows_all(&mut again, h).unwrap(), want, "{name}: planes after the mark");
                    continue;
                }
                let got = rows_all(&mut s, h).expect("stream rows");
                assert_eq!(got.len(), want.len());
                assert!(got == want, "{name}: streamed rows differ (stream {is_stream})");
                assert!(!no.load(Relaxed), "{name}");
                let got_a = rows_all(&mut M133JpegRows::new_owned(owner.clone(), Some(&za), no.clone()).unwrap(), h).unwrap();
                assert!(got_a == want_a, "{name}: streamed rows with alpha differ");
                // a prefix (crop rebuilds stop early): the same first rows
                let k = (h / 2).max(1);
                let pre = rows_all(&mut M133JpegRows::new_owned(owner.clone(), None, no.clone()).unwrap(), k).unwrap();
                assert!(pre[..] == want[..pre.len()], "{name}: prefix");
                streamed += is_stream as u32;
            }
        }
        // baseline fixtures (all but greyscale / progressive) were streamed
        assert!(streamed >= 12, "streamed fixtures: {streamed}");
    }
}
