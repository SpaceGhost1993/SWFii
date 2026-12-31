//! Mission 137: memory architecture, rendering integrity, physical Wii performance. Runtime switches (empty files in
//! SD:/wiiflash/; PC harness: environment variables WIIFLASH_M137_OFF / WIIFLASH_M137_<NAME>_OFF):
//!   m137-off.txt             every M137 runtime change off
//!   m137-charback-off.txt    A1: SWF character bitmaps larger than the texture limit keep a full-resolution CPU copy
//!                            again and are decoded as one whole RGBA image (1.36; the SM63 "1760000 B a1" FATAL)
//!   m137-deferdecode-off.txt A2: a character bitmap whose whole decode is still refused after the renderer released
//!                            memory takes the must-succeed decode again (a refusal there is the FATAL screen) instead of
//!                            a deferred texture built at a later draw
//!   m137-gxthread-off.txt    D1: the GX FIFO high-watermark backpressure suspends host.c's main thread again (1.36)
//!                            instead of the "ruffle" thread that writes every GX command
//!   m137-gxresume-off.txt    D2: a GPU recovery (abort) during a FIFO-overflow suspend leaves the GX thread suspended
//!   m137-pretex-off.txt      C1: a rebuilt texture is reserved only after its row source (JPEG decode) was built (1.36)
//!   m137-exittrail-off.txt   F: no durable game-exit trail in SD:/wiiflash/restart-log.txt
//!   m137-gxwatch-off.txt     D3: no flip-thread watch for a GX thread suspended by a GPU that stopped mid-frame
use std::sync::atomic::Ordering::Relaxed;

/// Games started in this process (diagnostic attribution of GPU events and breadcrumbs).
pub static GAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// F: the game-exit trail (Return to Game List / restart). 1.36 wrote the exit's transitions to SD:/wiiflash/restart-log.txt
/// only at the restart plan, after everything had worked: a freeze on the way left nothing on the card. Each step is
/// timed in memory; at the durable steps (before the operations that can wait on hardware) the steps reached since the
/// last line are appended to the restart log (one short open-append-close each, about 6 per exit, never during play).
/// Steps 16-19 (new process, GX, first frame, browser) are the M116.1 start-up breadcrumbs the new process logs.
pub mod exit {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    pub const NAMES: [&str; 16] = ["", "return requested", "game work stopped", "save flush started", "save flush completed",
        "audio stop started", "audio stop completed", "GPU drain started", "GPU drain completed", "GPU recovery during drain",
        "player destruction started", "player destruction completed", "region cleanup completed", "allocator cleanup completed",
        "restart plan ready", "restart hand-off"];
    static AT_MS: [AtomicU32; 16] = [const { AtomicU32::new(0) }; 16];
    static REACHED: AtomicU32 = AtomicU32::new(0);
    static WRITTEN: AtomicU32 = AtomicU32::new(0);
    static T0: AtomicU32 = AtomicU32::new(0); // ms, wrapping (no 64-bit atomics on the Wii's 32-bit PowerPC)
    pub static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

    fn now_ms() -> u32 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u32).unwrap_or(0)
    }
    /// Step 1 starts a new trail (one per game exit).
    pub fn step(n: usize, durable: bool, swf: &str) {
        if n == 0 || n >= NAMES.len() {
            return;
        }
        let t = now_ms();
        if n == 1 {
            T0.store(t, Relaxed);
            REACHED.store(0, Relaxed);
            WRITTEN.store(0, Relaxed);
        }
        AT_MS[n].store(t.wrapping_sub(T0.load(Relaxed)), Relaxed);
        REACHED.fetch_or(1 << n, Relaxed);
        if durable && ON.load(Relaxed) {
            let new = REACHED.load(Relaxed) & !WRITTEN.load(Relaxed);
            let mut s = format!("[M137 exit] {} #{} | swf {} | game {} |", crate::recorder::BUILD_ID, crate::recorder::BUILD_STAMP, swf,
                super::GAMES.load(Relaxed));
            for i in 1..NAMES.len() {
                if new & (1 << i) != 0 {
                    s += &format!(" {i} {} +{} ms;", NAMES[i], AT_MS[i].load(Relaxed));
                }
            }
            WRITTEN.fetch_or(new, Relaxed);
            #[cfg(target_os = "rvl-ios")]
            crate::m1161::log_line(&s);
            #[cfg(not(target_os = "rvl-ios"))]
            let _ = s;
        }
    }
    /// Mission 139 (D4): ms since step 1 of this exit (0 when no exit trail was started).
    pub fn since_t0_ms() -> u32 {
        if REACHED.load(Relaxed) == 0 {
            return 0;
        }
        now_ms().wrapping_sub(T0.load(Relaxed))
    }
    /// The last step reached in this exit (0 = none) and the bit set, for the exports.
    pub fn reached() -> u32 { REACHED.load(Relaxed) }
}

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    ruffle_render::utils::WIIFLASH_M137_CHARBACK.store(all && !off("charback"), Relaxed);
    ruffle_render::utils::WIIFLASH_M137_DEFER_DECODE.store(all && !off("deferdecode"), Relaxed);
    exit::ON.store(all && !off("exittrail"), Relaxed);
    ruffle_render::utils::WIIFLASH_M137_PRETEX.store(all && !off("pretex"), Relaxed);
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| {
        let f = if n.is_empty() { "m137-off.txt".to_string() } else { format!("m137-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &format!("{f}"))
    });
}

#[cfg(target_os = "rvl-ios")]
unsafe extern "C" {
    fn wgx_m137_set(gxthread: i32, resume: i32, watch: i32);
    fn wgx_m137_gx_thread();
    fn wgx_m137_stats(out: *mut u32);
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    let dir = "sd:/wiiflash";
    read_switches_in(dir);
    let off = |n: &str| crate::devcfg::marker_in(dir, &format!("{n}"));
    let all = !off("m137-off.txt");
    unsafe {
        wgx_m137_set(
            (all && !off("m137-gxthread-off.txt")) as i32,
            (all && !off("m137-gxresume-off.txt")) as i32,
            (all && !off("m137-gxwatch-off.txt")) as i32,
        )
    };
}

/// D1: the calling thread becomes libogc's GX thread (the one the FIFO high-watermark interrupt suspends). Called first
/// thing by the "ruffle" thread, and by wiiflash_player_run after that thread has ended (main issues GX again).
#[cfg(target_os = "rvl-ios")]
pub fn gx_thread_here() {
    unsafe { wgx_m137_gx_thread() };
}

#[cfg(target_os = "rvl-ios")]
fn gx_line() -> String {
    let mut s = [0u32; 8];
    unsafe { wgx_m137_stats(s.as_mut_ptr()) };
    format!(" | gx fifo: gxthread {} resume {} watch {} (GX thread set {}, overflow suspends {}, resumed after abort {}, stopped-GPU recoveries {}, max CP distance {} B, samples over FIFO {} of {})",
        s[7] & 1, (s[7] >> 1) & 1, (s[7] >> 2) & 1, s[0], s[5], s[1], s[2], s[3], s[4], s[6])
}
#[cfg(not(target_os = "rvl-ios"))]
fn gx_line() -> String { String::new() }

#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    apply(&|n| {
        let v = if n.is_empty() { "WIIFLASH_M137_OFF".to_string() } else { format!("WIIFLASH_M137_{}_OFF", n.to_ascii_uppercase()) };
        std::env::var_os(v).is_some()
    });
}

/// The M137 line for diagnostics exports.
pub fn line() -> String {
    use ruffle_render::utils::{m137_stats as s, WIIFLASH_M137_CHARBACK, WIIFLASH_M137_DEFER_DECODE};
    format!("m137: charback {} (character bitmaps without CPU copy, from rows or deferred {}) | deferdecode {} (refused decodes deferred {}, must-succeed {})",
        WIIFLASH_M137_CHARBACK.load(Relaxed) as u8, s::CHAR_ROWS.load(Relaxed),
        WIIFLASH_M137_DEFER_DECODE.load(Relaxed) as u8, s::DEFERRED.load(Relaxed), s::MUST.load(Relaxed)) + &gx_line()
        + &format!(" | pretex {} (rebuilds refused before decoding {})", ruffle_render::utils::WIIFLASH_M137_PRETEX.load(Relaxed) as u8,
            s::PRETEX_REFUSED.load(Relaxed))
        + &format!(" | exit trail {} (steps reached in the last game exit {:#x})", exit::ON.load(Relaxed) as u8, exit::reached())
}
