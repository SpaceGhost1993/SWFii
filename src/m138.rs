//! Mission 138: engine-wide memory architecture, allocation resilience, session reliability. Runtime switches (empty
//! files in SD:/wiiflash/; PC harness: environment variables WIIFLASH_M138_OFF / WIIFLASH_M138_<NAME>_OFF):
//!   m138-off.txt            every M138 runtime change off
//!   m138-optional-off.txt   B: optional caches (audio PCM recordings) allocate infallibly again (1.37: SM63 level 2
//!                           intro "580490 B a2" FATAL)
//!   m138-bmpretry-off.txt   B: a refused BitmapData texture ends the program again (1.37: FPA World 2 "Failed to
//!                           register bitmap") instead of one recovery + retry, then a deferred draw
//!   m138-cpubuf-off.txt    B: the renderer's CPU render planes (BitmapData.draw, filters, cache fallback) are
//!                           reserved infallibly again (a refusal = FATAL) instead of skipping that render
//!   m138-cmdreuse-off.txt  A/B: each frame's render command list is a new vector again (M137) instead of the vector
//!                           of the previous frame (cleared, capacity kept, at most 4,096 commands)
//!   m138-pathfit-off.txt   A/B: shape conversion reserves 512 paths (20 KiB) again instead of one per style
//!   m138-jpegreuse-off.txt  G: JPEG decoding allocates new upsampler line buffers per output row and a new zeroed
//!                           coefficient row per MCU row again (upstream behaviour)
//!   m138-window-off.txt    A: a texture rebuild refused for want of one contiguous block frees idle textures oldest
//!                           first again (M134) instead of first freeing the cheapest address-adjacent run of idle
//!                           textures that, with the free gaps between them, forms one block of the size needed
//!   m138-restart-trace.txt  C (opt-in diagnostic, physical Wii): Return to Game List shows every hand-off step on the
//!                           TV (the old process keeps the picture on instead of going black; the new process shows its
//!                           start-up steps before Rust starts). A freeze then leaves its last step on the screen.
use std::sync::atomic::Ordering::Relaxed;

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    ruffle_core::wiiflash_m138::OPTIONAL_ON.store(all && !off("optional"), Relaxed);
    ruffle_core::wiiflash_m138::BMP_ON.store(all && !off("bmpretry"), Relaxed);
    ruffle_render::utils::WIIFLASH_M138_JPEG_REUSE.store(all && !off("jpegreuse"), Relaxed);
    ruffle_render::utils::WIIFLASH_M138_CPU_BUF.store(all && !off("cpubuf"), Relaxed);
    ruffle_render::commands::WIIFLASH_M138_CMD_REUSE.store(all && !off("cmdreuse"), Relaxed);
    ruffle_render::shape_utils::WIIFLASH_M138_PATH_FIT.store(all && !off("pathfit"), Relaxed);
    wiiflash_gx::backend::m138w::ON.store(all && !off("window"), Relaxed);
}

/// PC harness: WIIFLASH_M138_OFF / WIIFLASH_M138_<NAME>_OFF.
pub fn read_env() {
    apply(&|n| {
        let k = if n.is_empty() { "WIIFLASH_M138_OFF".to_string() } else { format!("WIIFLASH_M138_{}_OFF", n.to_uppercase()) };
        std::env::var_os(k).is_some()
    });
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| {
        let f = if n.is_empty() { "m138-off.txt".to_string() } else { format!("m138-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &format!("{f}"))
    });
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    static mut wiiflash_m138_restart_trace: u32;
}

/// C (opt-in): restart trace on the TV (see the module text).
pub static RESTART_TRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
    let tr = crate::devcfg::marker("m138-restart-trace.txt");
    RESTART_TRACE.store(tr, Relaxed);
    if tr {
        // the restart text must be visible (and the hand-off's txt=1 makes the next process show its start-up text)
        crate::m1162::SILENT.store(false, Relaxed);
    }
    unsafe { wiiflash_m138_restart_trace = tr as u32 };
}

pub fn line() -> String {
    format!("{} | jpeg reuse {} (allocations avoided {})", ruffle_core::wiiflash_m138::line(),
        if ruffle_render::utils::WIIFLASH_M138_JPEG_REUSE.load(Relaxed) { "on" } else { "off" },
        ruffle_render::utils::WIIFLASH_M138_JPEG_SAVED.load(Relaxed))
        + &format!(" | command vector {} (frames reused {})",
            if ruffle_render::commands::WIIFLASH_M138_CMD_REUSE.load(Relaxed) { "reused" } else { "new each frame" },
            ruffle_render::commands::WIIFLASH_M138_CMD_REUSED.load(Relaxed))
        + " | " + &wiiflash_gx::backend::m138w::line()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::Relaxed;

    fn decode(bytes: &[u8]) -> (Vec<u8>, u32, u32) {
        let b = ruffle_render::utils::decode_define_bits_jpeg(bytes, None).expect("decode");
        (b.data().to_vec(), b.width(), b.height())
    }

    /// Mission 138 (G4): the reused upsampler lines and in-place coefficient rows give exactly the pixels of the M137
    /// decoder (switch off = the original code paths) for every chroma layout, odd sizes, greyscale and progressive.
    #[test]
    fn m138_jpeg_reuse_is_byte_identical() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/m138-jpeg");
        let mut n = 0;
        for e in std::fs::read_dir(&dir).expect("fixtures") {
            let p = e.unwrap().path();
            if p.extension().and_then(|x| x.to_str()) != Some("jpg") {
                continue;
            }
            let bytes = std::fs::read(&p).unwrap();
            ruffle_render::utils::WIIFLASH_M138_JPEG_REUSE.store(false, Relaxed);
            let off = decode(&bytes);
            ruffle_render::utils::WIIFLASH_M138_JPEG_REUSE.store(true, Relaxed);
            let saved0 = ruffle_render::utils::WIIFLASH_M138_JPEG_SAVED.load(Relaxed);
            let on = decode(&bytes);
            assert_eq!((off.1, off.2), (on.1, on.2), "{p:?} size");
            assert!(off.0 == on.0, "{p:?}: pixels differ with reuse on");
            assert!(ruffle_render::utils::WIIFLASH_M138_JPEG_SAVED.load(Relaxed) >= saved0);
            n += 1;
        }
        assert!(n >= 8, "fixtures found: {n}");
    }
}
