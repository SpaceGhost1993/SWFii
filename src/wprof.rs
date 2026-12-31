//! Mission 104: sampling profiler for Record Performance (OFF by default).
//!
//! On: create `SD:/wiiflash/m104-profiler.txt` (any content; a first line with a number 200..20000 sets the samples per
//! second, default 1000). Every Record Performance capture then also samples the player thread's program counter and
//! link register from the decrementer interrupt (host.c `wiiflash_prof_sample`: integer-only, no calls, no locks, no
//! allocation; link.py checks its instructions) and saves `export N profile.txt` beside the report, once, after the
//! capture (no per-frame file writes). Symbolize on the PC with
//! `python -I tools/wprof_symbolize_m104.py "export N profile.txt" out/memory-player.elf` (the ELF of the same build).
//!
//! The sample buffer (`CAP` samples x 8 B = 128 KiB) is allocated the first time a profiled capture starts and is never
//! freed, so an interrupt can never write into freed memory, even if a capture is cancelled before `stop`.

/// Samples kept per capture at the M104 stride of 2 words (more are counted as dropped). The buffer is always
/// `2 * CAP` words (128 KiB); Mission 123 stack samples use more words each, so fewer fit.
pub const CAP: usize = 16384;
/// Mission 123 (B3): words per sample with `stack` in the option file: pc, lr and 10 return addresses.
pub const STACK_STRIDE: usize = 12;

/// Mission 123: words per sample from the option file's text: `stack` anywhere = STACK_STRIDE, else 2.
pub fn parse_stride(text: &str) -> usize {
    if text.to_ascii_lowercase().contains("stack") { STACK_STRIDE } else { 2 }
}

/// Samples that fit the buffer at a stride.
pub fn cap_for(stride: usize) -> usize {
    2 * CAP / stride.clamp(2, 16)
}
pub const DEFAULT_HZ: u32 = 1000;

/// Counters returned by `stop`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub stored: u32,
    pub ticks: u32,
    pub other_thread: u32,
    pub dropped: u32,
    pub hz: u32,
    /// Mission 123: words per sample (2 = pc lr; more = pc lr and return addresses).
    pub stride: u32,
}

/// Samples per second from the option file's text (first number on the first line, 200..=20000), else the default.
pub fn parse_hz(text: &str) -> u32 {
    let first = text.lines().next().unwrap_or("");
    let digits: String = first.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
    match digits.parse::<u32>() {
        Ok(v) if (200..=20000).contains(&v) => v,
        _ => DEFAULT_HZ,
    }
}

/// The text saved as `export N profile.txt`: a header, then one `pc lr` pair (hex) per stored sample, in order.
/// `samples` is the buffer (2 words per sample); only the first `st.stored` samples (at most CAP) are written.
pub fn export_text(build: &str, swf: &str, st: &Stats, samples: &[u32]) -> String {
    let w = (st.stride as usize).clamp(2, 16);
    let n = (st.stored as usize).min(cap_for(w)).min(samples.len() / w);
    let mut o: Vec<u8> = Vec::with_capacity(1024 + n * 9 * w);
    let _ = write_text(&mut o, build, swf, st, samples);
    String::from_utf8(o).unwrap_or_default()
}

/// Mission 127: the same text streamed to `o` (no whole-profile String: the M127 w7 Run 3 route ran out of memory at the
/// replay end when export_text's String outgrew its estimate and asked for one 590 KB realloc).
pub fn write_text(o: &mut dyn std::io::Write, build: &str, swf: &str, st: &Stats, samples: &[u32]) -> std::io::Result<()> {
    let w = (st.stride as usize).clamp(2, 16);
    let n = (st.stored as usize).min(cap_for(w)).min(samples.len() / w);
    writeln!(o, "SWFii sampling profile (Mission 104)")?;
    writeln!(o, "build: {build}")?;
    writeln!(o, "swf: {swf}")?;
    writeln!(o, "rate: {} samples per second (decrementer tick task)", st.hz)?;
    writeln!(o, "ticks: {} (player thread {}, other threads {}, dropped when full {})", st.ticks,
        st.ticks.wrapping_sub(st.other_thread), st.other_thread, st.dropped)?;
    writeln!(o, "samples: {n}")?;
    if w > 2 {
        writeln!(o, "stack: {} return addresses per sample (Mission 123; 0 = end of the chain)", w - 2)?;
        writeln!(o, "# pc lr ra1 ra2 ... (player thread: interrupted instruction, link register, back-chain return addresses)")?;
    } else {
        writeln!(o, "# pc lr (player thread, interrupted instruction and link register)")?;
    }
    for i in 0..n {
        let row = &samples[w * i..w * i + w];
        for (k, v) in row.iter().enumerate() {
            if k == 0 { write!(o, "{v:08x}")? } else { write!(o, " {v:08x}")? }
        }
        o.write_all(b"\n")?;
    }
    Ok(())
}

/// Mission 123: the header of a stack profile (stride > 2). The samples themselves are saved as raw big-endian u32
/// words in `export N profile.bin` straight from the sampler's buffer: no large text is built (the M123 Run 3 run
/// ran out of memory growing a 300 KB profile String on a fragmented heap).
pub fn export_header_bin(build: &str, swf: &str, st: &Stats, bin_name: &str) -> String {
    let w = (st.stride as usize).clamp(2, 16);
    let n = (st.stored as usize).min(cap_for(w));
    format!(
        "SWFii sampling profile (Mission 104; stack samples Mission 123)
build: {build}
swf: {swf}
rate: {} samples per second (decrementer tick task)
ticks: {} (player thread {}, other threads {}, dropped when full {})
samples: {n}
stack: {} return addresses per sample (0 = end of the chain)
binary: {bin_name} ({n} samples x {w} big-endian u32: pc lr ra1 ra2 ...)
",
        st.hz, st.ticks, st.ticks.wrapping_sub(st.other_thread), st.other_thread, st.dropped, w - 2
    )
}

/// Mission 123: "export 7.txt" -> "export 7 profile.bin".
pub fn profile_bin_name(report_name: &str) -> String {
    format!("{} profile.bin", report_name.strip_suffix(".txt").unwrap_or(report_name))
}

/// The export name for the profile of report `report_name` ("export 7.txt" -> "export 7 profile.txt").
pub fn profile_name(report_name: &str) -> String {
    format!("{} profile.txt", report_name.strip_suffix(".txt").unwrap_or(report_name))
}

#[cfg(target_os = "rvl-ios")]
mod hw {
    use super::*;
    use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering::Relaxed};
    unsafe extern "C" {
        fn wiiflash_prof_start(buf: *mut u32, cap: u32, period_us: u32) -> i32;
        fn wiiflash_prof_stop(out: *mut u32);
        fn wiiflash_prof_set_stride(s: u32);
    }
    static BUF: AtomicPtr<u32> = AtomicPtr::new(std::ptr::null_mut());
    static HZ: AtomicU32 = AtomicU32::new(0);
    static STRIDE: AtomicU32 = AtomicU32::new(2);

    /// Reads the option file (once per capture start, not per frame). None = profiler off.
    pub fn option_hz() -> Option<u32> {
        std::fs::read_to_string("sd:/wiiflash/m104-profiler.txt").ok().map(|t| {
            STRIDE.store(parse_stride(&t) as u32, Relaxed);
            parse_hz(&t)
        })
    }

    /// On the player thread at the capture start. False if the buffer cannot be allocated or a run is active.
    pub fn start(hz: u32) -> bool {
        let mut p = BUF.load(Relaxed);
        if p.is_null() {
            let mut v: Vec<u32> = Vec::new();
            if v.try_reserve_exact(2 * CAP).is_err() {
                return false;
            }
            v.resize(2 * CAP, 0);
            // never freed (see the module comment)
            p = Box::leak(v.into_boxed_slice()).as_mut_ptr();
            BUF.store(p, Relaxed);
        }
        HZ.store(hz, Relaxed);
        let w = STRIDE.load(Relaxed) as usize;
        // the C side switches to this stride inside start (after stopping any active run, interrupts off)
        unsafe {
            wiiflash_prof_set_stride(w as u32);
            wiiflash_prof_start(p, cap_for(w) as u32, 1_000_000 / hz.max(1)) == 0
        }
    }

    /// Stops sampling (harmless when not running) and returns the counters.
    pub fn stop() -> Stats {
        let mut o = [0u32; 4];
        unsafe { wiiflash_prof_stop(o.as_mut_ptr()) };
        Stats { stored: o[0], ticks: o[1], other_thread: o[2], dropped: o[3], hz: HZ.load(Relaxed), stride: STRIDE.load(Relaxed) }
    }

    /// The samples of the last run (valid after `stop`).
    pub fn samples(st: &Stats) -> &'static [u32] {
        let p = BUF.load(Relaxed);
        if p.is_null() {
            return &[];
        }
        let w = (st.stride as usize).clamp(2, 16);
        let n = (st.stored as usize).min(cap_for(w));
        // stopped: the interrupt no longer writes; the buffer (2 * CAP words) lives forever
        unsafe { std::slice::from_raw_parts(p, w * n) }
    }
}
#[cfg(target_os = "rvl-ios")]
pub use hw::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m104_option_rate_parsing() {
        assert_eq!(parse_hz(""), DEFAULT_HZ);
        assert_eq!(parse_hz("on"), DEFAULT_HZ);
        assert_eq!(parse_hz("2000
"), 2000);
        assert_eq!(parse_hz("rate 500 Hz"), 500);
        assert_eq!(parse_hz("50"), DEFAULT_HZ);
        assert_eq!(parse_hz("99999999999999"), DEFAULT_HZ);
        assert_eq!(parse_hz("
3000"), DEFAULT_HZ);
    }

    #[test]
    fn m104_export_is_bounded_and_ordered() {
        let st = Stats { stored: 3, ticks: 10, other_thread: 6, dropped: 1, hz: 1000, stride: 2 };
        let s = [0x8000_1000, 0x8000_2000, 0x8000_1004, 0x8000_2004, 0x8000_1008, 0x8000_2008, 0xdead, 0xbeef];
        let t = export_text("b", "g.swf", &st, &s);
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines.contains(&"samples: 3"));
        assert!(lines.contains(&"ticks: 10 (player thread 4, other threads 6, dropped when full 1)"));
        assert_eq!(&lines[lines.len() - 3..], &["80001000 80002000", "80001004 80002004", "80001008 80002008"]);
        assert!(!t.contains("dead"));
        // stored beyond the buffer or CAP: clamped
        let big = Stats { stored: u32::MAX, ..st };
        assert_eq!(export_text("b", "g", &big, &s).lines().filter(|l| l.len() == 17).count(), 4);
        assert_eq!(profile_name("export 7.txt"), "export 7 profile.txt");
        assert_eq!(profile_name("x"), "x profile.txt");
    }

    #[test]
    fn m123_stack_stride_and_export() {
        assert_eq!(parse_stride("1000"), 2);
        assert_eq!(parse_stride("250 stack"), STACK_STRIDE);
        assert_eq!(cap_for(2), CAP);
        assert_eq!(cap_for(12), 2 * CAP / 12);
        assert!(cap_for(12) * 12 <= 2 * CAP);
        let st = Stats { stored: 2, ticks: 2, other_thread: 0, dropped: 0, hz: 250, stride: 4 };
        let s = [1, 2, 3, 0, 5, 6, 7, 8, 9, 9, 9, 9];
        let t = export_text("b", "g.swf", &st, &s);
        let lines: Vec<&str> = t.lines().collect();
        assert!(t.contains("stack: 2 return addresses per sample"));
        assert_eq!(&lines[lines.len() - 2..], &["00000001 00000002 00000003 00000000", "00000005 00000006 00000007 00000008"]);
    }
}
