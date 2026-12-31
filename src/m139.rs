//! Mission 139: engine-wide allocation safety, memory architecture, physical Wii performance. Runtime switches (empty
//! files in SD:/wiiflash/; PC harness: environment variables WIIFLASH_M139_OFF / WIIFLASH_M139_<NAME>_OFF):
//!   m139-off.txt            every M139 runtime change off
//!   m139-recovery-off.txt   A: allocation-failure recovery as in M138 (operations that cannot run are skipped as if
//!                           done; texture update / read-back failures mark the bitmap clean; whole-region read-back)
//!   m139-prepare-off.txt    B: no fallible preparation of BitmapData CPU memory before writes (M138: infallible inside)
use std::sync::atomic::Ordering::Relaxed;

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    ruffle_core::wiiflash_m139::A_ON.store(all && !off("recovery"), Relaxed);
    ruffle_core::wiiflash_m139::B_ON.store(all && !off("prepare"), Relaxed);
    ruffle_render::tessellator::WIIFLASH_M139_TESS.store(all && !off("prepare"), Relaxed);
    wiiflash_gx::backend::M139_SCALED_DRAW.store(all && !off("scaleddraw"), Relaxed);
    ruffle_render::bitmap::WIIFLASH_M139_FUSED_TILE.store(all && !off("fusedtile"), Relaxed);
    if !all || off("poolchunk") {
        crate::m139pool::CHUNK_PAGES.store(0, Relaxed);
    }
}

/// PC harness: WIIFLASH_M139_OFF / WIIFLASH_M139_<NAME>_OFF.
pub fn read_env() {
    if let Some(n) = std::env::var("WIIFLASH_M139_POOLCHUNK").ok().and_then(|v| v.parse::<usize>().ok()) {
        crate::m139pool::CHUNK_PAGES.store(n.min(32), Relaxed);
    }
    apply(&|n| {
        let k = if n.is_empty() { "WIIFLASH_M139_OFF".to_string() } else { format!("WIIFLASH_M139_{}_OFF", n.to_uppercase()) };
        std::env::var_os(k).is_some()
    });
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| {
        let f = if n.is_empty() { "m139-off.txt".to_string() } else { format!("m139-{n}-off.txt") };
        crate::devcfg::marker_in(dir, &format!("{f}"))
    });
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// D4: durable breadcrumbs of the clean-restart hand-off AFTER the M137 trail's last step ("restart hand-off"): the
/// owner's beta 1.37 freezes (Papa's Burgeria, Samurai Jack) ended there with nothing more on the card, so a hang in the
/// player-thread join, the mixer join or host.c's network / USB keyboard / Wii Remote shutdown could not be told apart
/// from a hang after the SD card is unmounted (IOS reload, loader, new process). One open-append-close per step (5 per
/// restart, never during play); same switch as the M137 trail (m137-exittrail-off.txt).
pub const HANDOFF: [&str; 7] = ["", "player thread joined", "audio mixer joined", "network shut down", "USB keyboard closed",
    "Wii Remotes shut down (next: GPU stop)", "GPU stopped (next: SD/USB unmount, IOS reload, new process)"]; // 6: Mission 155.1

pub fn handoff_crumb(n: usize) {
    if n == 0 || n >= HANDOFF.len() || !crate::m137::exit::ON.load(Relaxed) || !crate::m116::planned() {
        return;
    }
    #[cfg(target_os = "rvl-ios")]
    crate::m1161::log_line(&format!("[M139 hand-off] {} #{} | {n} {} +{} ms", crate::recorder::BUILD_ID, crate::recorder::BUILD_STAMP,
        HANDOFF[n], crate::m137::exit::since_t0_ms()));
}

/// D4: host.c's hand-off steps 3-5 (src/m139.rs HANDOFF); only for a restart with a plan (not the watchdog recovery,
/// not Exit to HBC).
#[cfg(target_os = "rvl-ios")]
#[unsafe(no_mangle)]
pub extern "C" fn wiiflash_m139_handoff_crumb(n: u32) {
    handoff_crumb(n as usize);
}

pub fn line() -> String {
    format!(
        "{} | tessellated draws left out (retried) {} | {}",
        ruffle_core::wiiflash_m139::line(),
        wiiflash_gx::backend::M139_TESS_DROPPED.load(Relaxed),
        crate::m139pool::line(),
    ) + &format!(
        " | scaled BitmapData.draw (> 1024) {} (refused {}, upscaled read-backs {})",
        wiiflash_gx::backend::M139_SCALED[0].load(Relaxed),
        wiiflash_gx::backend::M139_SCALED[1].load(Relaxed),
        wiiflash_gx::backend::M139_SCALED[2].load(Relaxed)
    ) + &format!(" | JPEG textures tiled directly {}", wiiflash_gx::backend::M139_FUSED_TILES.load(Relaxed))
}

/// Mission 139 (G3): what still progressed in the last seconds, for an owner export taken DURING a stall (no game
/// knowledge, counting only). One snapshot per second in a ring of 8 (no allocation; main thread only, behind a mutex
/// for the export). The export line compares now with the oldest snapshot (~8 s ago):
/// loops run, root timeline frame changes, clip frame advances (all clips), AVM1 onSoundComplete events, sound starts
/// requested / refused by the decoder (memory or other) / refused by the 32-sound limit / silent stand-ins, allocation
/// refusals (m94 count), plus the root frame now and how long ago it last changed.
/// Distinguishes: timeline frozen (root changes 0 and clip advances 0) vs scripts still running (loops > 0, clip advances
/// > 0) vs waiting for a sound (no completions, starts refused) vs allocation retry storm (refusals rising).
pub mod progress {
    use std::sync::Mutex;
    const N: usize = 8;
    const K: usize = 9;
    struct Ring {
        snaps: [(u32, [u32; K]); N],
        n: usize,
        next_t: u32,
        loops: u32,
        root_changes: u32,
        root: u32,
        root_changed_at: u32,
    }
    static R: Mutex<Ring> = Mutex::new(Ring { snaps: [(0, [0; K]); N], n: 0, next_t: 0, loops: 0, root_changes: 0, root: u32::MAX, root_changed_at: 0 });

    fn values(r: &Ring) -> [u32; K] {
        use std::sync::atomic::Ordering::Relaxed;
        let p = &ruffle_core::wiiflash_m139::PROGRESS;
        let s = ruffle_core::backend::audio::wiiflash_m93_sound::snapshot();
        [r.loops, r.root_changes, p[0].load(Relaxed), p[1].load(Relaxed), s[0], s[2], s[1],
         ruffle_core::wiiflash_m139::SILENT[0].load(Relaxed), crate::m94::refusals()]
    }

    /// Once per play loop (main thread), with the root timeline's current frame.
    fn now() -> u32 {
        static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        T0.get_or_init(std::time::Instant::now).elapsed().as_millis() as u32
    }
    /// Mission 142 (A2): the ring's lock and the clock origin made at boot (see crate::m142::prewarm).
    pub fn m142_prewarm() {
        drop(R.lock());
        let _ = now();
    }
    pub fn tick(root_frame: u32) {
        let now_ms = now();
        let Ok(mut r) = R.lock() else { return };
        r.loops = r.loops.wrapping_add(1);
        if root_frame != r.root {
            r.root = root_frame;
            r.root_changes = r.root_changes.wrapping_add(1);
            r.root_changed_at = now_ms;
        }
        if now_ms.wrapping_sub(r.next_t) as i32 >= 0 {
            r.next_t = now_ms.wrapping_add(1000);
            let v = values(&r);
            let i = r.n % N;
            r.snaps[i] = (now_ms, v);
            r.n += 1;
        }
    }

    pub fn line() -> String {
        let now_ms = now();
        let Ok(r) = R.lock() else { return String::new() };
        if r.n == 0 {
            return "progress: no play loop yet".into();
        }
        let oldest = if r.n > N { r.snaps[r.n % N] } else { r.snaps[0] };
        let v = values(&r);
        let d: Vec<u32> = (0..K).map(|i| v[i].wrapping_sub(oldest.1[i])).collect();
        format!(
            "progress last {} ms: loops {}, root frame changes {}, clip frame advances {}, onSoundComplete {}, sound starts {} (decoder refused {}, 32-sound limit {}, silent stand-ins {}), allocation refusals {} | root frame {} unchanged for {} ms",
            now_ms.wrapping_sub(oldest.0), d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7], d[8], r.root,
            now_ms.wrapping_sub(r.root_changed_at)
        )
    }
}
