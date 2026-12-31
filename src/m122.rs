//! Mission 122 ("Sustained AS3 gameplay, graphics memory architecture, forwarder Exit-to-HBC").
//! - rttres (gx_renderer s3d.rs): Stage3D render-target residency. A render target that a presented frame still holds
//!   is written into its own second set of tiles (the twin, free again once the frame before was replaced) instead of
//!   a new full-size allocation at every copy on write; a full clear writes without copying the held tiles first; the
//!   target keeps its depth/stencil buffers between binds (reset exactly as new ones); a draw whose target cannot be
//!   made writable (no memory) is skipped and counted instead of the Mission 121 aborting 1 MiB fallback copy.
//!   Same pixels. Switch m122-rttres-off.txt.
//! - hbcexit (host.c wiiflash_m122_*): Exit to the Homebrew Channel when SWFii was started without the Homebrew
//!   Channel's reload stub (a Wii Menu forwarder channel): the installed Homebrew Channel is started by title ID
//!   (newest ID first), else the Wii Menu. With the stub (started from the HBC) nothing changes. Switch
//!   m122-hbcexit-off.txt (= Mission 121: the Wii Menu when there is no stub).
//! - s3dslots (gx_renderer s3d.rs SetVertexBufferAt): free vertex-buffer slots are reused and trailing ones dropped
//!   (M114 appended every new buffer for the whole session: Run 3 reached 15,964 slots in ~1 min of Dolphin play and
//!   every draw copied the slot list twice -> 190 KiB temporaries per draw, the c3b2 OOM). Switch m122-s3dslots-off.txt.
//! - jpegrows (ruffle_render utils.rs, core bitmap_data.rs m118_decode): BitmapData pixels from a JPEG library image
//!   are decoded row by row into the colours (no whole RGB24 image, no decoded Bitmap copy; same pixels). Switch
//!   m122-jpegrows-off.txt.
//! m122-off.txt turns every Mission 122 change off. All switches are empty files in SD:/wiiflash/.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);
pub static HBCEXIT_ON: AtomicBool = AtomicBool::new(true);

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    static mut wiiflash_m122_hbcexit_on: u32;
}

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

fn apply(on: bool, off: &dyn Fn(&str) -> bool) {
    ON.store(on, Relaxed);
    wiiflash_gx::s3d::M122_RTTRES.store(on && !off("rttres"), Relaxed);
    wiiflash_gx::s3d::M122_S3DSLOTS.store(on && !off("s3dslots"), Relaxed);
    ruffle_render::utils::WIIFLASH_M122_JPEG_ROWS.store(on && !off("jpegrows"), Relaxed);
    let hbc = on && !off("hbcexit");
    HBCEXIT_ON.store(hbc, Relaxed);
    #[cfg(target_os = "rvl-ios")]
    unsafe {
        // read by host.c only on the exit paths (after the player thread has ended)
        std::ptr::addr_of_mut!(wiiflash_m122_hbcexit_on).write_volatile(hbc as u32);
    }
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let on = !sw_at(dir, "m122-off.txt");
    apply(on, &|n| sw_at(dir, &format!("m122-{n}-off.txt")));
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M122_OFF / WIIFLASH_M122_<NAME>_OFF (NAME upper case, e.g. RTTRES).
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let on = std::env::var_os("WIIFLASH_M122_OFF").is_none();
    apply(on, &|n| std::env::var_os(format!("WIIFLASH_M122_{}_OFF", n.to_ascii_uppercase())).is_some());
}

/// One line for logs: which Mission 122 changes are on.
pub fn line() -> String {
    format!("m122: on {} rttres {} s3dslots {} jpegrows {} hbcexit {} | Stage3D vertex-buffer slots max {}", ON.load(Relaxed) as u8,
            wiiflash_gx::s3d::M122_RTTRES.load(Relaxed) as u8, wiiflash_gx::s3d::M122_S3DSLOTS.load(Relaxed) as u8,
            ruffle_render::utils::WIIFLASH_M122_JPEG_ROWS.load(Relaxed) as u8, HBCEXIT_ON.load(Relaxed) as u8,
            wiiflash_gx::s3d::M122_SLOTS_MAX.load(Relaxed))
}

/// Where Exit to the Homebrew Channel goes: the stub the Homebrew Channel left (0x80001800, "STUBHAXX" at 0x80001804),
/// else (forwarder) the installed Homebrew Channel by title ID, else the Wii Menu. Pure decision (host.c does it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExitRoute {
    Stub,
    LaunchHbc,
    WiiMenu,
}

pub fn exit_route(stub_signature: &[u8], hbcexit_on: bool) -> ExitRoute {
    if stub_signature == b"STUBHAXX" {
        ExitRoute::Stub
    } else if hbcexit_on {
        ExitRoute::LaunchHbc
    } else {
        ExitRoute::WiiMenu
    }
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wiiflash_m122_stub_present() -> i32;
    fn wiiflash_m122_hbc_probe(err: *mut i32) -> i32;
}

/// Was SWFii started with the Homebrew Channel's reload stub in place? (PC: always, there is no loader.)
pub fn stub_present() -> bool {
    #[cfg(target_os = "rvl-ios")]
    return unsafe { wiiflash_m122_stub_present() } != 0;
    #[cfg(not(target_os = "rvl-ios"))]
    true
}

/// L1 (opt-in diagnostics log): where SWFii was started from.
pub fn diag_origin() {
    crate::m121::diag(|| format!("loader origin: {} (m122 hbcexit {})",
        if stub_present() { "Homebrew Channel reload stub present" } else { "no Homebrew Channel stub (forwarder channel or other loader)" },
        HBCEXIT_ON.load(Relaxed) as u8));
}

/// L1: the exit route, written (and the log file closed) before host.c unmounts the SD card.
pub fn diag_exit(from: &str) {
    crate::m121::diag(|| {
        let route = exit_route(if stub_present() { b"STUBHAXX" } else { b"--------" }, HBCEXIT_ON.load(Relaxed));
        let probe = match route {
            ExitRoute::LaunchHbc => {
                #[cfg(target_os = "rvl-ios")]
                {
                    let mut err = 0i32;
                    let i = unsafe { wiiflash_m122_hbc_probe(&mut err) };
                    if i >= 0 {
                        let t = HBC_TITLES[i as usize] as u32;
                        format!(", installed HBC title {:08X} ({})", t, String::from_utf8_lossy(&t.to_be_bytes()))
                    } else {
                        format!(", no HBC title found (ES {err}): the Wii Menu follows if no launch works")
                    }
                }
                #[cfg(not(target_os = "rvl-ios"))]
                String::new()
            }
            _ => String::new(),
        };
        format!("Exit to the Homebrew Channel ({from}): route {route:?}{probe}")
    });
}

/// The Homebrew Channel's title IDs, newest first (WiiBrew "Homebrew Channel": OHBC 1.1.3+, LULZ 1.1.1, 0xAF1BF516
/// 1.0.7, JODI 1.0.5, HAXX 1.0.4 and earlier). host.c holds the same list (HBC_TITLES); a unit test compares them.
pub const HBC_TITLES: [u64; 5] = [0x0001_0001_4F48_4243, 0x0001_0001_4C55_4C5A, 0x0001_0001_AF1B_F516, 0x0001_0001_4A4F_4449, 0x0001_0001_4841_5858];

/// The launch loop host.c runs (here with a stand-in launcher for tests): every ID once, in order, until one launch
/// does not come back; Err(results) when all of them failed (then the caller returns to the Wii Menu). `init` failing
/// skips the launches (bounded: no retries, no recursion).
pub fn launch_hbc(init: &mut dyn FnMut() -> i32, launch: &mut dyn FnMut(u64) -> i32) -> Result<u64, Vec<(u64, i32)>> {
    let mut fails = Vec::new();
    let r = init();
    if r < 0 {
        return Err(vec![(0, r)]);
    }
    for &t in HBC_TITLES.iter() {
        // a launch that works never comes back; whatever it returns is a failure
        fails.push((t, launch(t)));
    }
    Err(fails)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_route_decisions() {
        assert_eq!(exit_route(b"STUBHAXX", true), ExitRoute::Stub);
        assert_eq!(exit_route(b"STUBHAXX", false), ExitRoute::Stub);
        assert_eq!(exit_route(&[0; 8], true), ExitRoute::LaunchHbc);
        assert_eq!(exit_route(b"STUBHAXY", true), ExitRoute::LaunchHbc);
        assert_eq!(exit_route(b"stubhaxx", true), ExitRoute::LaunchHbc);
        assert_eq!(exit_route(&[0xff; 8], false), ExitRoute::WiiMenu);
    }

    #[test]
    fn title_ids_are_the_five_hbc_ids_newest_first() {
        let names: Vec<String> = HBC_TITLES.iter().map(|t| format!("{:016X}", t)).collect();
        assert_eq!(names, ["000100014F484243", "000100014C554C5A", "00010001AF1BF516", "000100014A4F4449", "0001000148415858"]);
        assert_eq!(&(HBC_TITLES[0] as u32).to_be_bytes(), b"OHBC");
        assert_eq!(&(HBC_TITLES[4] as u32).to_be_bytes(), b"HAXX");
    }

    #[test]
    fn launch_tries_every_id_once_in_order_and_reports_failures() {
        let mut tried = Vec::new();
        let r = launch_hbc(&mut || 0, &mut |t| {
            tried.push(t);
            -1017 // ES: title not installed
        });
        assert_eq!(tried, HBC_TITLES.to_vec());
        assert_eq!(r.unwrap_err().len(), 5);
    }

    #[test]
    fn launch_init_failure_tries_nothing() {
        let mut n = 0;
        let r = launch_hbc(&mut || -0x9001, &mut |_| {
            n += 1;
            0
        });
        assert_eq!(n, 0);
        assert_eq!(r.unwrap_err(), vec![(0, -0x9001)]);
    }

    /// F (jpegrows): over the Mission 48 JPEG corpus (real, synthetic, malformed; Mission 49 alpha sidecars), the row
    /// decoder gives exactly `decode_define_bits_jpeg(..).as_colors()` whenever it decodes an image (Some); images it
    /// leaves to the ordinary path (None / error) are counted. Corpus folders from WIIFLASH_JPEG_CORPUS (with real/,
    /// synth/, malformed/) and WIIFLASH_JPEG_ALPHA (<name>.alpha sidecars); skipped when they are not set.
    #[test]
    fn jpeg_rows_equal_the_ordinary_decode_over_the_corpus() {
        let (Some(corpus), Some(alpha_dir)) = (std::env::var_os("WIIFLASH_JPEG_CORPUS"), std::env::var_os("WIIFLASH_JPEG_ALPHA")) else {
            eprintln!("WIIFLASH_JPEG_CORPUS / WIIFLASH_JPEG_ALPHA not set: skipped");
            return;
        };
        let (corpus, alpha_dir) = (std::path::PathBuf::from(corpus), std::path::PathBuf::from(alpha_dir));
        let (mut same, mut left, mut with_alpha) = (0, 0, 0);
        for sub in ["real", "synth", "malformed"] {
            let Ok(rd) = std::fs::read_dir(corpus.join(sub)) else { continue };
            let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            files.sort();
            for f in files {
                let data = std::fs::read(&f).unwrap();
                let name = f.file_name().unwrap().to_string_lossy().to_string();
                let alpha = std::fs::read(alpha_dir.join(format!("{name}.alpha"))).ok();
                let mut rows: Vec<u32> = Vec::new();
                let r = ruffle_render::utils::wiiflash_decode_jpeg_rows(&data, alpha.as_deref(), &mut |l| rows.extend_from_slice(l));
                match r {
                    Ok(Some((w, h))) => {
                        let b = ruffle_render::utils::decode_define_bits_jpeg(&data, alpha.as_deref())
                            .unwrap_or_else(|e| panic!("{name}: rows decoded, ordinary failed: {e}"));
                        assert_eq!((b.width(), b.height()), (w as u32, h as u32), "{name}");
                        let want: Vec<u32> = b.as_colors().collect();
                        assert!(want == rows, "{name}: pixels differ");
                        same += 1;
                        with_alpha += alpha.is_some() as u32;
                    }
                    _ => left += 1,
                }
            }
        }
        eprintln!("jpeg rows: {same} identical ({with_alpha} with alpha), {left} left to the ordinary path");
        assert!(same > 1000);
    }

    #[test]
    fn host_c_holds_the_same_title_list() {
        let c = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/host.c")).unwrap();
        let start = c.find("HBC_TITLES[] = {").expect("host.c HBC_TITLES");
        let body = &c[start..start + c[start..].find("};").unwrap()];
        let ids: Vec<u64> = body
            .split("0x")
            .skip(1)
            .map(|s| u64::from_str_radix(&s[..16], 16).unwrap())
            .collect();
        assert_eq!(ids, HBC_TITLES.to_vec());
    }
}
