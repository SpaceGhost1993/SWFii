//! Mission 134: rendering accuracy, texture memory and physical Wii stability (beta 1.34). Runtime switches (empty
//! files in SD:/wiiflash/; PC harness: environment variables WIIFLASH_M134_OFF / WIIFLASH_M134_<NAME>_OFF):
//!   m134-off.txt          every M134 runtime change off
//!   m134-inframe-off.txt  B1 (crates/gx_renderer backend.rs m134r): a refused/failed texture rebuild leaves the bitmap
//!                         out of the frame again and memory is made at the next safe point (1.33)
//!   m134-shaperetry-off.txt E1 (backend.rs m134e): a shape tessellated while memory was refused keeps its missing
//!                         draws for good again (1.33) instead of being tessellated again later
//!   m134-pieces-off.txt   C1 (src/dmaregion.rs): no 96 KiB emergency reserve pieces when the whole 384 KB reserve
//!                         cannot be taken back (1.33)
//!   m134-bbox-off.txt     B2 (backend.rs m134b): textures rebuilt after an eviction hold the whole sampled area again,
//!                         transparent margins included (1.33)
//!   m134-holdfb-off.txt   D1 (crates/gx_renderer/c/wiigx.c): a frame whose GPU wait timed out (GPU aborted, display
//!                         copy possibly not run) is put on the TV again (1.33) instead of keeping the last good picture
//! D2 (no switch): the last 8 GPU timeouts are recorded (registers, FIFO, last draw), shown in the diagnostics export
//! ("M134 GPU events") and each one logged once (at most 8 per session) to the M116.1 restart log on the SD card.
//! The diagnostics chord (A1: Wii Remote 1 + 2 + D-pad Down + B) has no switch.
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU32};

pub static HOLDFB: AtomicBool = AtomicBool::new(true);
static LOGGED: AtomicU32 = AtomicU32::new(0);

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wgx_m134_events(out: *mut u32) -> u32;
    fn wgx_m134_set_hold(on: i32);
    fn wgx_m134_held_frames() -> u32;
    fn wgx_m134_set_test_timeouts(every: u32);
}

/// (events recorded in this process, the last <= 8 of them, 24 words each, oldest first)
#[cfg(target_os = "rvl-ios")]
pub fn gpu_events() -> (u32, Vec<[u32; 24]>) {
    let mut o = [0u32; 8 * 24];
    let n = unsafe { wgx_m134_events(o.as_mut_ptr()) };
    let k = (n as usize).min(8);
    (n, (0..k).map(|i| { let mut e = [0u32; 24]; e.copy_from_slice(&o[i * 24..i * 24 + 24]); e }).collect())
}
#[cfg(not(target_os = "rvl-ios"))]
pub fn gpu_events() -> (u32, Vec<[u32; 24]>) {
    (0, Vec::new())
}
fn held() -> u32 {
    #[cfg(target_os = "rvl-ios")]
    return unsafe { wgx_m134_held_frames() };
    #[cfg(not(target_os = "rvl-ios"))]
    0
}

/// One GPU timeout event as text.
pub fn event_text(e: &[u32; 24]) -> String {
    format!("#{} at {} ms frame {} stage {} | draws {} idx {} op {} | CP status {:04x} control {:04x} FIFO rd {:08x} wr {:08x} bytes {} | PI cause {:08x} PE {:04x} token {:04x} finish IRQs {} | last draw tex {:08x} {}x{} verts {} idx {} op {} | FIFO@rd {:08x} {:08x}",
        e[0], e[2], e[1], e[3], e[5], e[6], e[7], e[8], e[9], e[10], e[11], e[12], e[13], e[14], e[15], e[16], e[17], e[18] >> 16,
        e[18] & 0xffff, e[19], e[20], e[21], e[22], e[23])
}

/// The "M134 GPU events" export lines (empty list = "none").
pub fn events_lines() -> String {
    let (n, ev) = gpu_events();
    if n == 0 {
        return "none (no GPU finish timeout in this process)".into();
    }
    let mut s = format!("{n} GPU finish timeouts, frames kept off the TV {}; last {}:", held(), ev.len());
    for e in &ev {
        s += "
                   ";
        s += &event_text(e);
    }
    s
}

/// Once per play-loop iteration: each new GPU timeout event is written once to the restart log (at most 8 per session).
#[cfg(target_os = "rvl-ios")]
pub fn log_new_events(swf: &str, game_no: u32) {
    let logged = LOGGED.load(Relaxed);
    if logged >= 8 {
        return;
    }
    let (n, ev) = gpu_events();
    if n <= logged {
        return;
    }
    for e in ev.iter().filter(|e| e[0] > logged && e[0] <= 8) {
        // Mission 137: attributed (build stamp, SWF, game number in this process, the M137 FIFO line)
        crate::m1161::log_line(&format!("[M134 GPU event] {} #{} | swf {} | game {} in this process | {} | {}", crate::recorder::BUILD_ID,
            crate::recorder::BUILD_STAMP, swf, game_no, event_text(e), crate::m137::line()));
    }
    LOGGED.store(n.min(8), Relaxed);
}

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    wiiflash_gx::backend::m134r::ON.store(all && !off("inframe"), Relaxed);
    wiiflash_gx::backend::m134e::ON.store(all && !off("shaperetry"), Relaxed);
    crate::dmaregion::m134_pieces_set(all && !off("pieces"));
    wiiflash_gx::backend::m134b::ON.store(all && !off("bbox"), Relaxed);
    HOLDFB.store(all && !off("holdfb"), Relaxed);
    #[cfg(target_os = "rvl-ios")]
    unsafe { wgx_m134_set_hold(HOLDFB.load(Relaxed) as i32) };
    // D1 test hook, dev builds only (not tester/release): every 90th GPU finish wait is treated as timed out
    #[cfg(target_os = "rvl-ios")]
    if crate::m1161::TEST_HOOK && crate::devcfg::marker("m134-test-timeout.txt") {
        unsafe { wgx_m134_set_test_timeouts(90) };
    }
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| {
        let f = if n.is_empty() { "m134-off.txt".to_string() } else { format!("m134-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &format!("{f}"))
    });
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    apply(&|n| {
        let v = if n.is_empty() { "WIIFLASH_M134_OFF".to_string() } else { format!("WIIFLASH_M134_{}_OFF", n.to_ascii_uppercase()) };
        std::env::var_os(v).is_some()
    });
}

/// The M134 line for diagnostics exports.
pub fn line() -> String {
    format!("m134: {} | {} | {} | {} | holdfb {} (GPU timeouts {}, failed frames kept off the TV {})", wiiflash_gx::backend::m134r::line(),
        wiiflash_gx::backend::m134e::line(), crate::dmaregion::m134_pieces_line(), wiiflash_gx::backend::m134b::line(),
        HOLDFB.load(Relaxed) as u8, gpu_events().0, held())
}
