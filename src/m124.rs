//! Mission 124: session memory recovery, allocator, Run 3 spikes, AVM2, Stage3D, BitmapData, SWF storage.
//!
//! - Slow-loop attribution (E2, always on, read-only counters): Measure Gameplay's slowest loops show what the Ruffle
//!   tick of that loop contained: GC time and cycles (incremental `collect_debt` and the M116 pressure GC), GC-managed
//!   allocations, Stage3D vertex/fragment/raster time, draws, vertices, render-to-texture draws, texture and buffer
//!   uploads, program changes. AVM2 + the rest of the tick = tick minus the timed parts.
//! Switches: empty files in SD:/wiiflash/: m124-off.txt = every Mission 124 change off; m124-<name>-off.txt one change.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);

/// The switch names (m124-<name>-off.txt), in `line()` order.
pub const NAMES: &[&str] = &["session", "allocator", "avm2", "s3d", "bitmap", "swfstorage", "memstep", "saves"];
/// One flag per name (true = that change is on).
pub static SW: [AtomicBool; 8] = [const { AtomicBool::new(true) }; 8];
pub const SESSION: usize = 0;
pub const ALLOCATOR: usize = 1;
pub const AVM2: usize = 2;
pub const S3D: usize = 3;
pub const BITMAP: usize = 4;
pub const SWFSTORAGE: usize = 5;
pub const MEMSTEP: usize = 6;
pub const SAVES: usize = 7;

#[inline]
pub fn on(i: usize) -> bool {
    SW[i].load(Relaxed)
}

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

fn apply(all: bool, off: &dyn Fn(&str) -> bool) {
    ON.store(all, Relaxed);
    for (i, n) in NAMES.iter().enumerate() {
        SW[i].store(all && !off(n), Relaxed);
    }
    crate::storage::m124c::SKIP_SAME.store(SW[SAVES].load(Relaxed), Relaxed);
    wiiflash_gx::s3d::WIIFLASH_M124_FRAG_FAST.store(SW[S3D].load(Relaxed), Relaxed);
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let all = !sw_at(dir, "m124-off.txt");
    apply(all, &|n| sw_at(dir, &format!("m124-{n}-off.txt")));
    GC_SLICES_OPT_IN.store(all && sw_at(dir, "m124-gc-slices-on.txt"), Relaxed);
    // D: pool threshold m124-pool-<N>.txt (64..1024; the first found), else the default
    let lim = [64usize, 128, 256, 512, 1024].into_iter().find(|n| sw_at(dir, &format!("m124-pool-{n}.txt")));
    pool_apply(lim);
}

/// D: the small-object pool follows the allocator switch; `lim` = a threshold chosen for a test (else POOL_DEFAULT).
fn pool_apply(lim: Option<usize>) {
    let on = SW[ALLOCATOR].load(Relaxed) && (POOL_DEFAULT_ON || lim.is_some());
    // Mission 134: not in unit tests. switches() turned the pool on for the whole test binary's global allocator, so
    // blocks of tests running in parallel were counted by the pool tests' LIVE_BLOCKS checks (failures depended on
    // test timing). The pool tests call m124pool::alloc directly; nothing else in the tests needs the pool.
    #[cfg(not(test))]
    crate::m124pool::set(on, lim.unwrap_or(crate::m124pool::DEFAULT_LIMIT));
    #[cfg(test)]
    let _ = (on, lim);
}
/// D4 adoption decision (see notes/M124_JOURNAL.md): the pool is on by default.
pub const POOL_DEFAULT_ON: bool = true;

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M124_OFF / WIIFLASH_M124_<NAME>_OFF (NAME upper case, e.g. MEMSTEP).
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let all = std::env::var_os("WIIFLASH_M124_OFF").is_none();
    apply(all, &|n| std::env::var_os(format!("WIIFLASH_M124_{}_OFF", n.to_ascii_uppercase())).is_some());
    // K test (PC only): start a pressure collection every N memory steps (the PC harness has no memory pressure)
    GC_SLICES_OPT_IN.store(std::env::var_os("WIIFLASH_M124_GC_SLICES").is_some(), Relaxed);
    if let Some(n) = std::env::var("WIIFLASH_M124_GC_TEST_EVERY").ok().and_then(|v| v.parse::<u32>().ok()) {
        GC_TEST_EVERY.store(n, Relaxed);
    }
    pool_apply(std::env::var("WIIFLASH_M124_POOL").ok().and_then(|v| v.parse::<usize>().ok()));
}
/// K test (PC harness only, WIIFLASH_M124_GC_TEST_EVERY): 0 = off; N = the memory step acts as if under pressure every
/// N loops (bounded slices, or the full cycle with m124-memstep off). Never set on the Wii.
pub static GC_TEST_EVERY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// K (diagnosis only, default off): the memory step's pressure GC in bounded slices (see m94.rs: approach failed).
pub static GC_SLICES_OPT_IN: AtomicBool = AtomicBool::new(false);

/// E2: cumulative counters read at every loop start (wrapping differences give one loop's share).
pub const NT: usize = 21;
pub mod t {
    pub const GC_US: usize = 0;
    pub const GC_CYCLES: usize = 1;
    pub const GC_FORCED: usize = 2;
    pub const GC_ALLOCS: usize = 3;
    pub const S3D_VERTEX_US: usize = 4;
    pub const S3D_SHADE_US: usize = 5;
    pub const S3D_RASTER_US: usize = 6;
    pub const S3D_DRAWS: usize = 7;
    pub const S3D_VERTS: usize = 8;
    pub const S3D_RTT_DRAWS: usize = 9;
    pub const S3D_TEX_UPLOADS: usize = 10;
    pub const S3D_BUF_UPLOADS: usize = 11;
    pub const S3D_PROGRAMS: usize = 12;
    pub const S3D_TRIS: usize = 13;
    pub const SAVE_PUTS: usize = 14;
    pub const SAVE_SAME: usize = 15;
    pub const SAVE_US: usize = 16;
    pub const MS_FORCED_US: usize = 17;
    pub const MS_SLICE_US: usize = 18;
    pub const MS_SLICES: usize = 19;
    pub const S3D_CMD_US: usize = 20;
}

/// The E2 counters now. A handful of relaxed atomic loads (called once per main loop while Measure Gameplay runs).
pub fn tick_counters() -> [u32; NT] {
    use ruffle_core::wiiflash_profile::m106_gc as g;
    use wiiflash_gx::s3d::{c, CMDS};
    let s = |i: usize| c::C[i].load(Relaxed);
    let cmd = |i: usize| CMDS[i].load(Relaxed);
    [
        g::M124_TOTAL_US.load(Relaxed),
        g::M124_CYCLES.load(Relaxed),
        g::M124_FORCED.load(Relaxed),
        m124_total_allocs(),
        s(c::VERTEX_US),
        s(c::SHADE_US),
        s(c::RASTER_US),
        s(c::DRAWS),
        s(c::VERTS),
        s(c::RTT_DRAWS),
        cmd(11), // uploadTexture
        cmd(4).wrapping_add(cmd(5)), // uploadIndexBuffer + uploadVertexBuffer
        cmd(8), // setProgram
        s(c::TRIS_IN),
        crate::storage::m124c::PUTS.load(Relaxed),
        crate::storage::m124c::SAME.load(Relaxed),
        crate::storage::m124c::US.load(Relaxed),
        g::M124_FORCED_US.load(Relaxed),
        g::M124_SLICE_US.load(Relaxed),
        g::M124_SLICES.load(Relaxed),
        s(c::CMD_US),
    ]
}

fn m124_total_allocs() -> u32 {
    ruffle_core::wiiflash_profile::m106_gc::M124_ALLOCS.load(Relaxed)
}

/// E2: one slow loop's tick attribution (`d` = the loop's counter differences, `tick_us` = its Ruffle tick).
pub fn slow_line(d: &[u32; NT], tick_us: u32) -> String {
    let ms = |us: u32| us as f64 / 1000.0;
    // all Context3D commands (both paths); the CPU path's vertex/fragment/raster parts are inside it (PC only)
    let s3d = d[t::S3D_CMD_US];
    let rest = (tick_us as i64 - d[t::GC_US] as i64 - s3d as i64 - d[t::SAVE_US] as i64).max(0) as u32;
    format!(
        "M124 tick parts: GC {:.2} ms ({} cycles ended, {} forced by the memory step; {} GC allocations) | Stage3D {:.2} ms (vertex {:.2}, fragment {:.2}, raster {:.2}; {} draws, {} triangles, {} vertices, {} to textures; uploads: {} textures, {} buffers; {} program changes) | SharedObject saves {:.2} ms ({} flushes, {} unchanged so not written) | AVM2 + rest of the tick {:.2} ms || memory step GC (outside the tick): full cycles {:.2} ms, bounded slices {:.2} ms ({} slices)",
        ms(d[t::GC_US]), d[t::GC_CYCLES], d[t::GC_FORCED], d[t::GC_ALLOCS], ms(s3d), ms(d[t::S3D_VERTEX_US]),
        ms(d[t::S3D_SHADE_US]), ms(d[t::S3D_RASTER_US]), d[t::S3D_DRAWS], d[t::S3D_TRIS], d[t::S3D_VERTS],
        d[t::S3D_RTT_DRAWS], d[t::S3D_TEX_UPLOADS], d[t::S3D_BUF_UPLOADS], d[t::S3D_PROGRAMS], ms(d[t::SAVE_US]), d[t::SAVE_PUTS],
        d[t::SAVE_SAME], ms(rest), ms(d[t::MS_FORCED_US]), ms(d[t::MS_SLICE_US]), d[t::MS_SLICES]
    )
}

/// C2: session transition points (memory recorded at each; `rec`).
pub mod pt {
    pub const STARTUP: u8 = 0; // process start, before the game list (after a clean restart: the new process)
    pub const LIST: u8 = 1; // game list ready
    pub const BEFORE_LOAD: u8 = 2; // a game was chosen: before the SWF is read (after the M98 trim)
    pub const LOADED: u8 = 3; // SWF body in memory
    pub const PLAYING: u8 = 4; // first frame shown
    pub const UNLOAD: u8 = 5; // the play loop ended (game still loaded)
    pub const PLAYER_GONE: u8 = 6; // the player (Ruffle, renderer, AVM) dropped
    pub const AUDIO_DONE: u8 = 7; // mixer stopped / audio cleaned
    pub const TRIMMED: u8 = 8; // after the M98 trim at unload
    pub const PLAN: u8 = 9; // clean restart plan prepared (just before the restart)
    pub const PLAN_FAILED: u8 = 10; // clean restart not possible (in-process return)
    /// Mission 144 (A4): after play() returned (its own locals dropped too) and a second M98 trim: the settled reading
    pub const SETTLED: u8 = 11;
    /// Mission 155 (I1): the reading ~2 s and ~10 s later on the game list, after its trim (what the launch check sees)
    pub const SETTLED_LATE: u8 = 12;
    pub const NAMES: [&str; 13] = ["startup", "game list", "before load", "loaded", "playing", "unload", "player dropped",
        "audio stopped", "trimmed", "restart plan", "restart refused", "settled", "settled late"];
}

/// C2: one transition record (KiB unless noted): newlib heap, in use, largest free piece (top excluded), top, MEM1 and
/// MEM2 arena not handed out, the largest block malloc can give now, Rust live, in-use blocks splitting >= 1 MiB of free
/// memory (count), restart number and session number of the process.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rec {
    pub point: u8,
    pub restart: u16,
    pub session: u16,
    pub heap: u32,
    pub used: u32,
    pub big_free: u32,
    pub top: u32,
    pub mem1: u32,
    pub mem2: u32,
    pub obtainable: u32,
    pub rust: u32,
    pub pins: u32,
}

impl Rec {
    pub fn text(&self) -> String {
        format!("{} (restart {}, session {}): heap {} KiB, in use {}, largest free piece {}, top {}, MEM1 left {}, MEM2 left {}, largest obtainable {}, Rust {}, split points {}",
            pt::NAMES.get(self.point as usize).copied().unwrap_or("?"), self.restart, self.session, self.heap, self.used,
            self.big_free, self.top, self.mem1, self.mem2, self.obtainable, self.rust, self.pins)
    }
    /// Compact form for the clean-restart hand-off (hex fields joined by '.').
    pub fn encode(&self) -> String {
        format!("{:x}.{:x}.{:x}.{:x}.{:x}.{:x}.{:x}.{:x}.{:x}.{:x}.{:x}.{:x}", self.point, self.restart, self.session, self.heap,
            self.used, self.big_free, self.top, self.mem1, self.mem2, self.obtainable, self.rust, self.pins)
    }
    pub fn decode(s: &str) -> Option<Rec> {
        let v: Vec<u32> = s.split('.').map(|x| u32::from_str_radix(x, 16).ok()).collect::<Option<Vec<u32>>>()?;
        if v.len() != 12 || v[0] as usize >= pt::NAMES.len() {
            return None;
        }
        Some(Rec { point: v[0] as u8, restart: v[1] as u16, session: v[2] as u16, heap: v[3], used: v[4], big_free: v[5], top: v[6],
            mem1: v[7], mem2: v[8], obtainable: v[9], rust: v[10], pins: v[11] })
    }
}

/// C2: the last REC_N records of this process (a fixed table: no allocation when recording) and the previous
/// process's records that came with the clean-restart hand-off.
pub const REC_N: usize = 24;
pub struct Table {
    pub recs: [Rec; REC_N],
    pub n: usize,
    pub prev: [Rec; 8],
    pub prev_n: usize,
    pub session: u16,
}
pub static TABLE: std::sync::Mutex<Table> = std::sync::Mutex::new(Table { recs: [Rec { point: 0, restart: 0, session: 0, heap: 0, used: 0,
    big_free: 0, top: 0, mem1: 0, mem2: 0, obtainable: 0, rust: 0, pins: 0 }; REC_N], n: 0, prev: [Rec { point: 0, restart: 0, session: 0,
    heap: 0, used: 0, big_free: 0, top: 0, mem1: 0, mem2: 0, obtainable: 0, rust: 0, pins: 0 }; 8], prev_n: 0, session: 0 });

/// C3: the last clean-restart plan of this process (its note, or why it was not possible) and refusals since boot.
pub static LAST_PLAN: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
/// C4: Stage3D inventory strings released at the last game end (s3d::end_session).
pub static S3D_RELEASED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static PLAN_FAILS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn push(r: Rec) {
    let mut t = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    let i = t.n % REC_N;
    t.recs[i] = r;
    t.n += 1;
}
pub fn next_session() -> u16 {
    let mut t = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    t.session = t.session.wrapping_add(1);
    t.session
}
pub fn session() -> u16 {
    TABLE.lock().unwrap_or_else(|e| e.into_inner()).session
}
/// The records in order (oldest first).
pub fn records() -> Vec<Rec> {
    let t = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    let k = t.n.min(REC_N);
    (0..k).map(|j| t.recs[(t.n - k + j) % REC_N]).collect()
}
/// The hand-off field: the last session's records from UNLOAD on (at most 6), '_'-joined.
pub fn handoff_field() -> String {
    let v = records();
    let from = v.iter().rposition(|r| r.point == pt::UNLOAD).unwrap_or(v.len().saturating_sub(6));
    v[from..].iter().take(6).map(|r| r.encode()).collect::<Vec<_>>().join("_")
}
pub fn set_prev(field: &str) {
    let mut t = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    t.prev_n = 0;
    for x in field.split('_').filter_map(Rec::decode).take(8) {
        let i = t.prev_n;
        t.prev[i] = x;
        t.prev_n += 1;
    }
}
/// Lines for the exports and the load-failure report: the previous process's unload (from the hand-off) and this
/// process's records.
pub fn session_lines() -> Vec<String> {
    let t = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<String> = t.prev[..t.prev_n].iter().map(|r| format!("previous process: {}", r.text())).collect();
    let k = t.n.min(REC_N);
    v.extend((0..k).map(|j| t.recs[(t.n - k + j) % REC_N].text()));
    v
}

/// C2/O: one line for the exports and the load-failure report: the restart plan of this process (or why it was not
/// possible), then every recorded transition (the previous process's from the hand-off first).
pub fn session_summary(restarts: u32) -> String {
    let plan = LAST_PLAN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    format!("restarts in this chain {restarts}; restart plans refused since start {}; Stage3D strings freed at the last game end {}; last plan: {} || {}",
        PLAN_FAILS.load(Relaxed), S3D_RELEASED.load(Relaxed), if plan.is_empty() { "-" } else { &plan }, session_lines().join(" || "))
}

/// One line for logs and the exports: which Mission 124 changes are on.
pub fn line() -> String {
    let mut s = format!("m124: on {}", ON.load(Relaxed) as u8);
    for (i, n) in NAMES.iter().enumerate() {
        s += &format!(" {n} {}", SW[i].load(Relaxed) as u8);
    }
    use crate::storage::m124c as c;
    use ruffle_core::wiiflash_profile::m106_gc as g;
    let w = |i: usize| crate::m94::M124_WHY[i].load(Relaxed);
    s += &format!(" | M116 pressure cycles {} (Rust heap shrank {} KiB over them; triggers: refusal {}, no room {}, low reading {}; M155 put off after cycles that freed little {})",
        crate::m94::M116_GC_COUNT.load(Relaxed), crate::m94::M116_GC_FREED_KIB.load(Relaxed), w(0), w(1), w(2), crate::m94::M155_PUT_OFF.load(Relaxed));
    let lo = crate::m94::M1552_ROOM[1].load(Relaxed);
    if lo != u32::MAX {
        s += &format!(" | M1552 collection limit now {} KiB, least memory left {lo} KiB", crate::m94::M1552_ROOM[0].load(Relaxed));
    }
    s += &format!(" | pressure GC (K): started {}, ended by bounded slices {}, finished at once {}; full cycles {} ({:.1} ms), slices {} ({:.1} ms)",
        crate::m94::M124_STARTED.load(Relaxed), crate::m94::M124_BY_SLICES.load(Relaxed), crate::m94::M124_AT_ONCE.load(Relaxed),
        g::M124_FORCED.load(Relaxed), g::M124_FORCED_US.load(Relaxed) as f64 / 1000.0, g::M124_SLICES.load(Relaxed),
        g::M124_SLICE_US.load(Relaxed) as f64 / 1000.0);
    s += &format!(" | Stage3D fragments on the pre-decoded interpreter (G2) {}", wiiflash_gx::s3d::M124_FRAG_FAST.load(Relaxed));
    s += &format!(" | {}", wiiflash_gx::s3d::m124_rtt_line());
    s += &format!(" | {}", crate::m124pool::line());
    s += &format!(" | SharedObject flushes since start {} ({} unchanged, not written; {} KiB written; {:.1} ms in all)",
        c::PUTS.load(Relaxed), c::SAME.load(Relaxed), c::BYTES.load(Relaxed) / 1024, c::US.load(Relaxed) as f64 / 1000.0);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches() {
        // M126: the pool tests read the global limit this test changes (m124pool::set)
        let _g = crate::m124pool::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("m124sw-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let ds = d.to_string_lossy().to_string();
        read_switches_in(&ds);
        assert!(NAMES.iter().enumerate().all(|(i, _)| on(i)));
        std::fs::write(d.join("m124-memstep-off.txt"), "").unwrap();
        read_switches_in(&ds);
        assert!(!on(MEMSTEP) && on(SESSION));
        std::fs::remove_file(d.join("m124-memstep-off.txt")).unwrap();
        std::fs::write(d.join("m124-off.txt"), "").unwrap();
        read_switches_in(&ds);
        assert!(NAMES.iter().enumerate().all(|(i, _)| !on(i)));
        std::fs::remove_file(d.join("m124-off.txt")).unwrap();
        read_switches_in(&ds);
        assert!(on(MEMSTEP));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn slow_line_rest() {
        let mut d = [0u32; NT];
        d[t::GC_US] = 100_000;
        d[t::S3D_CMD_US] = 50_000;
        let l = slow_line(&d, 400_000);
        assert!(l.contains("GC 100.00 ms"), "{l}");
        assert!(l.contains("AVM2 + rest of the tick 250.00 ms"), "{l}");
    }

    #[test]
    fn rec_roundtrip_and_table() {
        let r = Rec { point: pt::TRIMMED, restart: 3, session: 2, heap: 48232, used: 3604, big_free: 9140, top: 4, mem1: 60, mem2: 17431,
            obtainable: 17427, rust: 42, pins: 2 };
        assert_eq!(Rec::decode(&r.encode()), Some(r));
        assert_eq!(Rec::decode("1.2"), None);
        for p in [pt::BEFORE_LOAD, pt::UNLOAD, pt::PLAYER_GONE, pt::TRIMMED, pt::PLAN] {
            push(Rec { point: p, ..r });
        }
        let f = handoff_field();
        assert_eq!(f.split('_').count(), 4, "from UNLOAD on: {f}");
        set_prev(&f);
        let l = session_lines();
        assert!(l[0].starts_with("previous process: unload"), "{l:?}");
        assert!(l.iter().any(|x| x.contains("largest obtainable 17427")));
        for _ in 0..(REC_N + 5) {
            push(r);
        }
        assert_eq!(records().len(), REC_N);
    }
}
