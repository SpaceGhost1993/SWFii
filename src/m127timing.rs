//! Mission 127 (B1/B3): per-update timing log of an M113 replay, so the same recorded gameplay can be compared
//! across builds over the WHOLE route (Dolphin now; the owner's Wii with the same files).
//!
//! Opt-in: a line `timing` in `SD:/wiiflash/m113-replay.txt` (with the replay's file name on the first line). Optional
//! line `profile=<hz>` (20..2000) also runs the M104 sampling profiler (pc + lr) for the whole replay.
//! One fixed-size row per replayed update is kept in memory (allocated once when the replay starts, at most `MAX`
//! rows, 15 x u32 = 60 B per row: Run 3 route 4,509 updates = 264 KiB); nothing is written while the replay runs.
//! When the replay ends, the rows are written once to `SD:/wiiflash/m127-timing-NNN.csv` (first free NNN) and the
//! profile to `m127-timing-NNN-profile.txt` (symbolize with tools/wprof_symbolize_m104.py and the same build's ELF).
//!
//! Columns (all per replayed update; times in microseconds of the Wii time base):
//! update, tick_us (Ruffle update incl. GC and Stage3D commands), present_us (render + present incl. vsync wait),
//! vsync_us (the vsync wait inside present), cycles, instructions, l1d_misses (Broadway PMC1/2/3 over the tick; 0 in
//! Dolphin, which does not emulate them), gc_us (GC inside the tick), s3d_us (Context3D commands inside the tick),
//! forced_gc_us (M116/M124 pressure full cycles and M155 slices outside the tick), heap_kib (heap in use after the update),
//! pressure_cycles (cumulative M116 pressure GC count), gc_allocs (GC allocations in the tick), loop_us (the loop up
//! to this row), period_us (wall time since the previous row: includes the memory step and its pressure GC, which run
//! after a row is taken; forced_gc_us is likewise counted since the previous row). Use period_us for updates/s.
//! The log itself costs a handful of loads/stores per update (measured: see M127_JOURNAL, F).
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

pub const MAX: usize = 30_000;
pub const COLS: usize = 15;
pub const HEADER: &str = "update,tick_us,present_us,vsync_us,cycles,instructions,l1d_misses,gc_us,s3d_us,forced_gc_us,heap_kib,pressure_cycles,gc_allocs,loop_us,period_us";

/// Options from the switch file text: (timing on, profiler Hz).
pub fn options(switch_text: &str) -> (bool, Option<u32>) {
    let mut timing = false;
    let mut hz = None;
    for l in switch_text.lines().skip(1) {
        let l = l.trim();
        if l.eq_ignore_ascii_case("timing") {
            timing = true;
        } else if let Some(v) = l.strip_prefix("profile=") {
            hz = v.trim().parse::<u32>().ok().map(|h| h.clamp(20, 2000));
            timing = true;
        }
    }
    (timing, hz)
}

/// Mission 129: `profile_window=<from>-<to>`: the profiler runs only while the replayed update is in from..=to (a
/// whole-rate profile of a matched window, e.g. the 1100-1249 benchmark window).
pub fn window(switch_text: &str) -> Option<(u64, u64)> {
    switch_text.lines().find_map(|l| {
        let (a, b) = l.trim().strip_prefix("profile_window=")?.split_once('-')?;
        Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
    })
}

pub struct Log {
    rows: Vec<[u32; COLS]>,
    pub hz: Option<u32>,
    pub profiling: bool,
    pub dropped: u32,
    /// Mission 129: profile window and the profiler result once the window has ended.
    pub window: Option<(u64, u64)>,
    pub window_stats: Option<crate::wprof::Stats>,
}

impl Log {
    /// None when the rows cannot be reserved (the replay then runs without the log).
    pub fn new(updates: u64, hz: Option<u32>) -> Option<Log> {
        let n = (updates as usize).min(MAX);
        let mut rows = Vec::new();
        rows.try_reserve_exact(n).ok()?;
        Some(Log { rows, hz, profiling: false, dropped: 0, window: None, window_stats: None })
    }
    #[inline]
    pub fn push(&mut self, r: [u32; COLS]) {
        if self.rows.len() < self.rows.capacity() {
            self.rows.push(r);
        } else {
            self.dropped += 1;
        }
    }
    pub fn rows(&self) -> &[[u32; COLS]] {
        &self.rows
    }
    /// Writes the CSV (streamed, small buffer). `head` = comment lines (build, SWF, switches).
    pub fn write_csv(&self, w: &mut dyn std::io::Write, head: &str) -> std::io::Result<()> {
        for l in head.lines() {
            writeln!(w, "# {l}")?;
        }
        writeln!(w, "# rows {} dropped {}", self.rows.len(), self.dropped)?;
        writeln!(w, "{HEADER}")?;
        for r in &self.rows {
            for (i, v) in r.iter().enumerate() {
                if i > 0 {
                    w.write_all(b",")?;
                }
                write!(w, "{v}")?;
            }
            w.write_all(b"\n")?;
        }
        Ok(())
    }
}

/// First free `<dir>m127-timing-NNN.csv` (NNN 000..999).
pub fn free_name(dir: &str) -> Option<String> {
    (0..1000).map(|i| format!("{dir}m127-timing-{i:03}.csv")).find(|p| std::fs::metadata(p).is_err())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn m127_timing_options_and_csv() {
        assert_eq!(options("run.log"), (false, None));
        assert_eq!(options("run.log\ntiming\nmeasure_at=5"), (true, None));
        assert_eq!(options("run.log\nprofile=5"), (true, Some(20)));
        assert_eq!(options("run.log\nprofile=100"), (true, Some(100)));
        assert_eq!(window("run.log\nprofile=1000\nprofile_window=1100-1249"), Some((1100, 1249)));
        assert_eq!(window("run.log\nprofile=1000"), None);
        let mut l = Log::new(2, None).unwrap();
        l.push([1; COLS]);
        l.push([2; COLS]);
        l.push([3; COLS]);
        assert_eq!(l.dropped, 1);
        let mut o = Vec::new();
        l.write_csv(&mut o, "build x\nswf y").unwrap();
        let s = String::from_utf8(o).unwrap();
        assert!(s.starts_with("# build x\n# swf y\n# rows 2 dropped 1\nupdate,"));
        assert!(s.ends_with("2,2,2,2,2,2,2,2,2,2,2,2,2,2,2\n"));
    }
}
