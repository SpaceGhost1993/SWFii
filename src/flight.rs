//! Mission 99: flight recorder. The last `N` main loops of the play loop, always on, in one static ring (no allocation,
//! no locks, no file or network access): written once per loop with plain stores, read by the FATAL screen (last rows,
//! formatted into a fixed stack buffer) and by Record Performance (the whole ring, appended to its report after the
//! capture). The FATAL handler never writes to the SD card or the network; what the screen shows is all it does.
//!
//! One entry = 10 u32: loop number, loop / tick / render / display-list microseconds, heap refusals and failed texture
//! rebuilds during the loop, the root timeline frame, the controller bits that went down, and the Rust heap in KiB.
use core::cell::UnsafeCell;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub const N: usize = 256;
pub const W: usize = 10;
pub const LOOP: usize = 0;
pub const LOOP_US: usize = 1;
pub const TICK_US: usize = 2;
pub const RENDER_US: usize = 3;
pub const LIST_US: usize = 4;
pub const REFUSALS: usize = 5;
pub const RB_FAILS: usize = 6;
pub const FRAME: usize = 7;
pub const INPUT: usize = 8;
pub const HEAP_KIB: usize = 9;

/// Entries written by the play loop thread only; readers (FATAL screen, report) copy rows out. A torn row read while the
/// writer runs on another thread is possible only on the FATAL screen of another thread and is harmless (numbers).
pub struct Ring {
    rows: UnsafeCell<[[u32; W]; N]>,
    /// Rows written in all (wrapping); the next row goes to `count % N`.
    count: AtomicU32,
}
// SAFETY: see the comment on `Ring`: one writer; readers copy plain integers.
unsafe impl Sync for Ring {}

pub static RING: Ring = Ring { rows: UnsafeCell::new([[0; W]; N]), count: AtomicU32::new(0) };

impl Ring {
    #[inline]
    pub fn push(&self, row: [u32; W]) {
        let c = self.count.load(Relaxed);
        // SAFETY: only the play loop thread writes.
        unsafe { (*self.rows.get())[c as usize % N] = row };
        self.count.store(c.wrapping_add(1), Relaxed);
    }
    pub fn count(&self) -> u32 {
        self.count.load(Relaxed)
    }
    /// Row `back` loops ago (0 = the newest), if it exists.
    pub fn back(&self, back: usize) -> Option<[u32; W]> {
        let c = self.count.load(Relaxed) as usize;
        if back >= N || back >= c {
            return None;
        }
        // SAFETY: plain copy of integers (see `Ring`).
        Some(unsafe { (*self.rows.get())[(c - 1 - back) % N] })
    }
    pub fn clear(&self) {
        self.count.store(0, Relaxed);
    }
}

/// Per-loop deltas of cumulative counters (the loop keeps the previous values).
#[derive(Default, Clone, Copy)]
pub struct Prev {
    pub refusals: u32,
    pub rb_fails: u32,
    pub list_us: u32,
}

/// Fixed-capacity text for the FATAL screen (no heap).
pub struct Line {
    buf: [u8; 96],
    len: usize,
}
impl Line {
    pub const fn new() -> Self {
        Self { buf: [0; 96], len: 0 }
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}
impl core::fmt::Write for Line {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let b = s.as_bytes();
        let n = b.len().min(self.buf.len() - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&b[..n]);
        self.len += n;
        Ok(())
    }
}

/// FATAL screen row (under 80 characters): the last 2 loops as loop ms (tick/display list), refusals r, failed
/// rebuilds f, root frame; and the number of loops recorded.
pub fn fatal_row() -> Line {
    use core::fmt::Write;
    let mut l = Line::new();
    let _ = write!(l, " fl{}", RING.count());
    for b in 0..2 {
        if let Some(r) = RING.back(b) {
            let _ = write!(l, " | {}({}/{})r{}f{}@{}", r[LOOP_US] / 1000, r[TICK_US] / 1000, r[LIST_US] / 1000, r[REFUSALS], r[RB_FAILS], r[FRAME]);
        }
    }
    l
}

/// Record Performance section: the whole ring, oldest first (allocates; after the capture only).
pub fn report_section() -> String {
    use std::fmt::Write;
    let n = (RING.count() as usize).min(N);
    let mut o = String::with_capacity(160 + n * 64);
    let _ = writeln!(o, "FLIGHT RECORDER (Mission 99; the last {n} main loops before the report, always recorded, also shown on the FATAL screen)");
    let _ = writeln!(o, "loop,loop_ms,tick_ms,render_ms,display_list_ms,heap_refusals,failed_texture_rebuilds,root_frame,buttons_down,heap_kib");
    for b in (0..n).rev() {
        if let Some(r) = RING.back(b) {
            let _ = writeln!(o, "{},{:.2},{:.2},{:.2},{:.2},{},{},{},{:08x},{}", r[LOOP], r[LOOP_US] as f64 / 1000.0, r[TICK_US] as f64 / 1000.0,
                r[RENDER_US] as f64 / 1000.0, r[LIST_US] as f64 / 1000.0, r[REFUSALS], r[RB_FAILS], r[FRAME], r[INPUT], r[HEAP_KIB]);
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ring_wraps_and_formats() {
        // one test touches the global ring (tests run in parallel)
        RING.clear();
        assert!(RING.back(0).is_none());
        for i in 0..(N as u32 + 5) {
            let mut r = [0u32; W];
            r[LOOP] = i;
            r[LOOP_US] = 177_320;
            r[TICK_US] = 5_250;
            r[LIST_US] = 163_780;
            r[REFUSALS] = 58;
            r[RB_FAILS] = 9;
            r[FRAME] = 485;
            RING.push(r);
        }
        assert_eq!(RING.back(0).unwrap()[LOOP], N as u32 + 4);
        assert_eq!(RING.back(N - 1).unwrap()[LOOP], 5);
        assert!(RING.back(N).is_none());
        let f = fatal_row();
        assert!(f.as_str().len() < 80, "{}", f.as_str());
        assert!(f.as_str().starts_with(" fl261 | 177(5/163)r58f9@485"), "{}", f.as_str());
        let s = report_section();
        assert_eq!(s.lines().count(), 2 + N);
        assert!(s.lines().nth(2).unwrap().starts_with("5,177.32,5.25,0.00,163.78,58,9,485,00000000,0"));
        RING.clear();
    }
}
