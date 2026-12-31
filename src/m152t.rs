//! Mission 152 (D1): automatic summaries of loading episodes, in the existing session log
//! (SD:/wiiflash/diagnostics/session-log.txt, bounded there; only while automatic diagnostics are on: tester builds by
//! default, public builds only when the user turns them on). Switch m152-episodes-off.txt.
//!
//! The engine cannot know a game's level names, so nothing is called a level here: a "loading episode" starts with a
//! play loop (one update + picture) of LONG_MS or more and ends after QUIET_MS without another one. At its end one line
//! says how long it took, how many long loops it had and the longest, where the time went (differences of counters that
//! exist anyway + what the watchdog thread saw running every 100 ms), and what was refused or lost. Written by the player
//! thread between two loops, file opened and closed for the one line, never during the episode; at most MAX_LINES per
//! process. No allocation while an episode runs.
//!
//! A freeze inside an episode leaves no line (nothing can be written then): the crash checkpoint (m144k) carries `live()`,
//! which says "in progress" - an episode without its summary line is an interrupted one, not a proven failed one.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);
/// The current play loop contained a pause menu, a keyboard or a report (play-loop phase 5): its time does not count.
pub static NOT_PLAY: AtomicBool = AtomicBool::new(false);
pub const LONG_MS: u32 = 1000;
pub const QUIET_MS: u32 = 4000;
pub const MAX_LINES: u32 = 80;
const CATS: usize = 32;
/// 100 ms samples of the running engine category (ruffle wiiflash_profile::CURRENT) taken by the watchdog thread.
static SAMPLES: [AtomicU32; CATS] = [const { AtomicU32::new(0) }; CATS];
/// Set while an episode runs: [1 = in progress, ms so far, long loops, longest ms, episodes finished, lines written]
static LIVE: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];

/// Watchdog thread, every 100 ms: one relaxed load and one relaxed add.
pub fn sample() {
    if ON.load(Relaxed) {
        let c = ruffle_core::wiiflash_profile::CURRENT.load(Relaxed) as usize;
        SAMPLES[c.min(CATS - 1)].fetch_add(1, Relaxed);
    }
}

const NC: usize = 26;
const LABEL: [&str; NC] = ["draws", "draw ms", "raster ms", "encode ms", "cells kept", "cells uniform", "windowed draws", "windowed draws refused",
    "shape build ms", "texture build ms", "texture rebuild ms", "reclaim ms", "shape rebuild ms", "filter ms", "cache ms", "GPU wait ms",
    "drawing DROPPED", "drawing LOST", "bitmap operations not done", "watchdog notices", "drawing deferred",
    "GC ms", "GC forced by memory ms", "tiles restored", "low-res cell pictures (counted every frame)", "cell pictures NOT SHOWN (counted every frame)"];

fn counters() -> [u32; NC] {
    use wiiflash_gx::backend as gb;
    let p = |i: usize| gb::m92_phase::US[i].load(Relaxed);
    let t = |i: usize| ruffle_core::wiiflash_m150::DRAW_T[i].load(Relaxed) as u32;
    let s = |i: usize| gb::M150_STREAM_US[i].load(Relaxed) as u32;
    let b = |i: usize| gb::m152_band::BANDS_N[i].load(Relaxed);
    [t(4), t(3), s(2), s(4), wiiflash_gx::soft::m152::CELLS_N[0].load(Relaxed), wiiflash_gx::soft::m152::CELLS_N[1].load(Relaxed), b(0), b(5),
        p(gb::m92_phase::SHAPE), p(gb::m92_phase::BITMAP), p(gb::m92_phase::REBUILD), p(gb::m92_phase::RECLAIM), p(gb::m92_phase::REGEN),
        p(gb::m92_phase::FILTER), p(gb::m92_phase::CACHE), p(gb::m92_phase::END_FRAME),
        ruffle_core::wiiflash_m151r::DRAW_DROPPED.load(Relaxed), ruffle_core::wiiflash_m151r::DRAW_LOST.load(Relaxed),
        ruffle_core::wiiflash_m139::NOT_DONE.iter().map(|a| a.load(Relaxed)).fold(0, u32::wrapping_add), crate::m115::WD_NOTICES.load(Relaxed), ruffle_core::wiiflash_m138::BMP_DRAW_DEFERRED.load(Relaxed),
        ruffle_core::wiiflash_profile::m106_gc::M124_TOTAL_US.load(Relaxed), ruffle_core::wiiflash_profile::m106_gc::M124_FORCED_US.load(Relaxed), wiiflash_gx::m142tile::STATS[wiiflash_gx::m142tile::RESTORED].load(Relaxed), gb::M151R_STATS[4].load(Relaxed), gb::M151R_STATS[5].load(Relaxed)]
}

pub struct Tracker {
    base: Option<([u32; NC], [u32; CATS], u32)>,
    /// Mission 153 (F2): the counters when the last long loop ended: time and work describe the same span. Before, the work
    /// also covered the quiet seconds after it ("GPU wait 2,975 ms" in an episode of 1.0 s, beta 1.52).
    end: ([u32; NC], [u32; CATS]),
    total: u32,
    quiet: u32,
    loops: u32,
    long: u32,
    worst: u32,
    seq: u32,
}

impl Tracker {
    pub const fn new() -> Self {
        Tracker { base: None, end: ([0; NC], [0; CATS]), total: 0, quiet: 0, loops: 0, long: 0, worst: 0, seq: 0 }
    }

    /// `before` = counters when the loop that took `ms` began. Some(line) = an episode ended. Pure (tests).
    fn step(&mut self, ms: u32, prev: &([u32; NC], [u32; CATS]), now: &dyn Fn() -> ([u32; NC], [u32; CATS]), kib: u32) -> Option<String> {
        if self.base.is_none() {
            if ms < LONG_MS {
                return None;
            }
            self.base = Some((prev.0, prev.1, kib));
            (self.total, self.quiet, self.loops, self.long, self.worst) = (0, 0, 0, 0, 0);
            self.seq += 1;
        }
        self.total = self.total.saturating_add(ms);
        self.loops += 1;
        if ms >= LONG_MS {
            self.long += 1;
            self.worst = self.worst.max(ms);
            self.quiet = 0;
            self.end = now();
            return None;
        }
        self.quiet += ms;
        if self.quiet < QUIET_MS {
            return None;
        }
        let (c0, s0, k0) = self.base.take()?;
        let (c1, s1) = self.end;
        let mut o = format!("loading episode {} | {:.1} s ({} loops, {} of 1 s or more, longest {:.1} s)", self.seq,
            self.total.saturating_sub(self.quiet) as f32 / 1000.0, self.loops, self.long, self.worst as f32 / 1000.0);
        let mut seen: Vec<(u32, usize)> = (0..CATS).map(|i| (s1[i].wrapping_sub(s0[i]), i)).filter(|x| x.0 > 0).collect();
        seen.sort_by(|a, b| b.0.cmp(&a.0));
        o += " | running (100 ms samples):";
        for (n, i) in seen.iter().take(5) {
            o += &format!(" {} {},", ruffle_core::wiiflash_profile::NAMES.get(*i).copied().unwrap_or("outside the player"), n);
        }
        o += " | work:";
        for i in 0..NC {
            let d = c1[i].wrapping_sub(c0[i]);
            let d = if LABEL[i].ends_with(" ms") { d / 1000 } else { d };
            if d > 0 {
                o += &format!(" {} {d},", LABEL[i]);
            }
        }
        o += &format!(" | obtainable {} -> {} KiB", show(k0), show(avail()));
        // Mission 153 (F1): the memory this loading left behind (region and what it lends below 64 KiB)
        let (r, l) = (crate::dmaregion::stats(), crate::dmaregion::m153_live());
        o += &format!(" | region span {} live {} free {} KiB in {} gaps (largest {}), of it lent {} KiB", r[0] >> 10, r[1] >> 10, r[3] >> 10, r[4], r[5] >> 10, l[0] >> 10);
        Some(o)
    }
}

fn show(k: u32) -> String {
    if k == u32::MAX { "?".into() } else { k.to_string() }
}
fn avail() -> u32 {
    wiiflash_gx::backend::m102s::AVAIL_KIB.load(Relaxed)
}

pub struct Episodes {
    t: Tracker,
    prev: ([u32; NC], [u32; CATS]),
    prev_kib: u32,
    last: std::time::Instant,
    began: bool,
    /// Mission 154 (A2): the slowest draws of the episode that just ended (at most 3, of 0.25 s or more)
    pub draws: Vec<String>,
}

impl Episodes {
    pub fn new() -> Self {
        Episodes { t: Tracker::new(), prev: read(), prev_kib: avail(), last: std::time::Instant::now(), began: false, draws: Vec::new() }
    }
    /// (D2) An episode began with the loop just finished: the play loop writes a crash checkpoint now (state LOADING, at
    /// most one per 3 s), so a freeze during the rest of it leaves "one in progress" on the card.
    pub fn began(&self) -> bool {
        self.began
    }
    /// Player thread, start of every play loop. Some(line) = an episode ended with the previous loop.
    pub fn tick(&mut self) -> Option<String> {
        if !ON.load(Relaxed) {
            return None;
        }
        let ms = self.last.elapsed().as_millis().min(u32::MAX as u128) as u32;
        self.last = std::time::Instant::now();
        let ms = if NOT_PLAY.swap(false, Relaxed) { 0 } else { ms };
        let was = self.t.base.is_some();
        let line = self.t.step(ms, &self.prev, &read, self.prev_kib);
        self.prev = read();
        self.prev_kib = avail();
        self.began = !was && self.t.base.is_some();
        // Mission 154 (A2): the table of slow draws covers one episode; outside of episodes, the loop that just ran
        self.draws.clear();
        if line.is_some() {
            wiiflash_gx::m154::keep();
            self.draws = wiiflash_gx::m154::lines(3, 250_000);
        }
        if self.t.base.is_none() {
            wiiflash_gx::m154::clear();
        }
        LIVE[0].store(self.t.base.is_some() as u32, Relaxed);
        LIVE[1].store(self.t.total, Relaxed);
        LIVE[2].store(self.t.long, Relaxed);
        LIVE[3].store(self.t.worst, Relaxed);
        // an episode's base is the state before its first long loop: only follow the counters while none runs
        note_loop(self.t.base.is_some(), &self.prev.0);
        if line.is_some() {
            LIVE[4].fetch_add(1, Relaxed);
            if LIVE[5].load(Relaxed) >= MAX_LINES {
                return None;
            }
            LIVE[5].fetch_add(1, Relaxed);
        }
        line
    }
}

/// Mission 153 (F2): the counters when the running episode began (none running: when the running loop began), and that
/// loop's start: what a fatal screen needs to say what was interrupted, without memory or file access.
static BASE: [AtomicU32; NC] = [const { AtomicU32::new(0) }; NC];
static LOOP_AT: AtomicU32 = AtomicU32::new(0);
fn clock_ms() -> u32 {
    static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    T0.get_or_init(std::time::Instant::now).elapsed().as_millis() as u32
}
fn note_loop(running: bool, now: &[u32; NC]) {
    if !running {
        for i in 0..NC {
            BASE[i].store(now[i], Relaxed);
        }
    }
    LOOP_AT.store(clock_ms().max(1), Relaxed);
}
/// The loading a fatal error interrupts: [ms since it began, ms of the running loop, long loops finished], or None when
/// the game was running normally.
pub fn interrupted() -> Option<[u32; 3]> {
    let at = LOOP_AT.load(Relaxed);
    if at == 0 || !ON.load(Relaxed) {
        return None;
    }
    let run = clock_ms().saturating_sub(at);
    if LIVE[0].load(Relaxed) == 0 && run < LONG_MS {
        return None;
    }
    let before = if LIVE[0].load(Relaxed) != 0 { LIVE[1].load(Relaxed) } else { 0 };
    Some([before.saturating_add(run), run, LIVE[2].load(Relaxed) * (LIVE[0].load(Relaxed) != 0) as u32])
}
/// Work item `i` since the interrupted loading began (label, amount); None = nothing or past the end. No allocation.
pub fn interrupted_work(i: usize) -> Option<(&'static str, u32)> {
    let d = counters().get(i)?.wrapping_sub(BASE[i].load(Relaxed));
    Some((LABEL[i], if LABEL[i].ends_with(" ms") { d / 1000 } else { d }))
}
pub const WORK_ITEMS: usize = NC;

fn read() -> ([u32; NC], [u32; CATS]) {
    (counters(), std::array::from_fn(|i| SAMPLES[i].load(Relaxed)))
}

/// For the crash checkpoint and the exports.
pub fn live() -> String {
    let l: [u32; 6] = std::array::from_fn(|i| LIVE[i].load(Relaxed));
    format!("loading episodes {} (finished {}, lines {}){}", if ON.load(Relaxed) { "on" } else { "off" }, l[4], l[5],
        if l[0] != 0 { format!(" | one in progress: {} ms so far, {} long loops, longest {} ms", l[1], l[2], l[3]) } else { String::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m152_an_episode_joins_long_loops_and_ends_when_quiet() {
        let mut t = Tracker::new();
        let p = ([0u32; NC], [0u32; CATS]);
        let now = || { let mut c = [0u32; NC]; c[0] = 3; c[2] = 2_500_000; let mut s = [0u32; CATS]; s[1] = 40; (c, s) };
        for _ in 0..100 { assert!(t.step(33, &p, &now, 9000).is_none()); }
        assert!(t.step(15_000, &p, &now, 9000).is_none());
        for _ in 0..60 { assert!(t.step(33, &p, &now, 9000).is_none()); } // 2 s: still the same episode
        assert!(t.step(12_000, &p, &now, 9000).is_none());
        let mut line = None;
        for _ in 0..200 { if let Some(l) = t.step(33, &p, &now, 9000) { assert!(line.is_none()); line = Some(l); } }
        let l = line.expect("one line");
        assert!(l.contains("loading episode 1 | 29.0 s") && l.contains("2 of 1 s or more, longest 15.0 s"), "{l}");
        assert!(l.contains("draws 3,") && l.contains("raster ms 2500,") && l.contains("AVM1 bytecode+other 40"), "{l}");
        assert!(!l.contains("LOST"), "{l}");
    }
}
