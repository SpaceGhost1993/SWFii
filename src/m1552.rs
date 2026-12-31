//! Mission 155.2: switch (default on; read at boot like the older ones).
//!   m1552-off.txt   every M155.2 change that has a switch off (= beta 1.55.1 behaviour, except that a refused list copy
//!                   ends in the game's catchable Error #1000 instead of the FATAL screen); PC WIIFLASH_M1552_OFF
use std::sync::atomic::Ordering::Relaxed;

fn set(on: bool) {
    ruffle_core::wiiflash_m1552::ON.store(on, Relaxed);
    crate::m94::M1552_GC.store(on, Relaxed);
    wiiflash_gx::texfmt::SOFT.store(on, Relaxed);
    wiiflash_gx::m1552parts::ON.store(on, Relaxed);
    ruffle_render::wiiflash_pieces::ON.store(on, Relaxed);
}

pub fn read_env() {
    set(std::env::var_os("WIIFLASH_M1552_OFF").is_none());
    if std::env::var_os("WIIFLASH_M1552_SOFT_OFF").is_some() {
        wiiflash_gx::texfmt::SOFT.store(false, Relaxed); // PC comparison of this change alone
    }
    if std::env::var_os("WIIFLASH_M1552_GC_OFF").is_some() {
        crate::m94::M1552_GC.store(false, Relaxed); // the same for the collection rule
    }
}

pub fn read_switches_in(dir: &str) {
    set(!crate::devcfg::marker_in(dir, "m1552-off.txt"));
}

/// J1: what happened in THIS game. The counters of the older export lines run from the start of SWFii; here their values
/// at the start of the game are kept (a fixed table, nothing is allocated or written to the card) and subtracted.
pub mod session {
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
    const N: usize = 18;
    const NAMES: [&str; N] = ["requests refused", "pressure collections", "KiB freed by them", "ms in full collections", "ms in slices",
        "pictures refused", "picture draws put off", "squares refused by the budget", "squares low-res", "squares not shown",
        "squares in pieces", "shapes incomplete", "shapes completed later", "shape parts still missing", "lists sorted in pieces",
        "Error #1000 for lists", "3D textures made on a second try", "3D textures refused"];
    static BASE: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    /// Number of the game since SWFii started (0 = none yet).
    static GAME: AtomicU32 = AtomicU32::new(0);
    static HEAP_HIGH: AtomicUsize = AtomicUsize::new(0);
    static ROOM_LOW: AtomicU32 = AtomicU32::new(u32::MAX);
    /// first refused request of the game: [bytes, play loop, engine part] (bytes 0 = none so far)
    static FIRST: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

    fn now() -> [u32; N] {
        use ruffle_core::{wiiflash_m138 as m138, wiiflash_m1552 as c, wiiflash_profile::m106_gc as g};
        use wiiflash_gx::backend as b;
        let f = |i: usize| crate::m45::FAIL_BY[i].load(Relaxed) as u32;
        [
            f(1).wrapping_add(f(2)),
            crate::m94::M116_GC_COUNT.load(Relaxed), crate::m94::M116_GC_FREED_KIB.load(Relaxed),
            (g::M124_FORCED_US.load(Relaxed) / 1000) as u32, (g::M124_SLICE_US.load(Relaxed) / 1000) as u32,
            m138::BMP_RETRY_FAIL.load(Relaxed), m138::BMP_DRAW_DEFERRED.load(Relaxed),
            b::M144_TB_STATS[2].load(Relaxed), b::M151R_STATS[b::ND_LOW_SHOWN].load(Relaxed), b::M151R_STATS[b::ND_NOT_SHOWN].load(Relaxed),
            wiiflash_gx::m1552parts::STATS[0].load(Relaxed),
            b::m134e::INCOMPLETE.load(Relaxed), b::m134e::COMPLETED.load(Relaxed), b::m134e::STILL_SHORT.load(Relaxed),
            c::SEGMENTED.load(Relaxed), c::ERRORS.load(Relaxed), c::TEX_RETRY[0].load(Relaxed), c::TEX_RETRY[1].load(Relaxed),
        ]
    }
    /// A game starts.
    pub fn begin() {
        for (b, v) in BASE.iter().zip(now()) {
            b.store(v, Relaxed);
        }
        GAME.fetch_add(1, Relaxed);
        HEAP_HIGH.store(0, Relaxed);
        ROOM_LOW.store(u32::MAX, Relaxed);
        FIRST.iter().for_each(|a| a.store(0, Relaxed));
    }
    /// Once per play loop (the memory step): `room` = obtainable bytes, when read.
    pub fn step(heap: usize, room: Option<usize>) {
        HEAP_HIGH.fetch_max(heap, Relaxed);
        if let Some(r) = room {
            ROOM_LOW.fetch_min((r >> 10) as u32, Relaxed);
        }
        if FIRST[0].load(Relaxed) == 0 {
            let refused = (crate::m45::FAIL_BY[1].load(Relaxed) + crate::m45::FAIL_BY[2].load(Relaxed)) as u32;
            if refused != BASE[0].load(Relaxed) {
                for (a, i) in FIRST.iter().zip([0, 5, 6]) {
                    a.store(crate::m45::FAIL[i].load(Relaxed), Relaxed);
                }
            }
        }
    }
    pub fn line() -> String {
        let mut s = format!("this game only (game {} since the start of SWFii): most Rust memory {} KiB", GAME.load(Relaxed), HEAP_HIGH.load(Relaxed) >> 10);
        let lo = ROOM_LOW.load(Relaxed);
        if lo != u32::MAX {
            s += &format!(", least obtainable {lo} KiB");
        }
        for ((n, v), b) in NAMES.iter().zip(now()).zip(&BASE) {
            let d = v.wrapping_sub(b.load(Relaxed));
            if d != 0 {
                s += &format!(", {n} {d}");
            }
        }
        if FIRST[0].load(Relaxed) != 0 {
            s += &format!(", first refused request {} B at loop {} (part {})", FIRST[0].load(Relaxed), FIRST[1].load(Relaxed), FIRST[2].load(Relaxed));
        }
        s + ", everything else 0"
    }
    #[cfg(test)]
    #[test]
    fn m1552_session_line_counts_one_game() {
        let c = &ruffle_core::wiiflash_m1552::TEX_RETRY[1];
        c.fetch_add(5, Relaxed);
        begin();
        assert!(!line().contains("3D textures refused"));
        c.fetch_add(2, Relaxed);
        step(3 << 20, Some(7 << 10));
        step(2 << 20, None);
        let l = line();
        assert!(l.contains("3D textures refused 2") && l.contains("most Rust memory 3072 KiB") && l.contains("least obtainable 7 KiB"), "{l}");
    }
}
