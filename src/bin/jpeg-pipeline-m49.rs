//! Mission 49 (PC only, needs the memprof feature): the real JPEG-to-texture path of the player, measured per image.
//! Each image goes through ruffle_render::utils::decode_define_bits_jpeg (the function CompressedBitmap::decode calls,
//! including remove_invalid_jpeg_data, CMYK/L8 conversion and DefineBitsJPEG3 alpha) and then the GX backend's
//! register_bitmap on a SoftDevice backend (the same backend code the Wii runs; only the device differs), first with
//! M49_RGB_DIRECT off (= the M47 path) and then on (= M49). Memory figures are Rust heap figures from the memprof
//! counting allocator (block headers excluded): they are not Wii heap figures, and say nothing about newlib's
//! fragmentation.
//! usage:
//!   jpeg-pipeline-m49 ab <corpus_dir> <alpha_dir> <out.tsv> [name-filter]
//!   jpeg-pipeline-m49 timeline <jpeg> [alpha.zlib]      (allocation events >= 64 KiB, both variants)
//!   jpeg-pipeline-m49 repeat <corpus_dir> <alpha_dir> <times> <name>...   (drift check)
#![cfg_attr(feature = "memprof", feature(thread_spawn_hook))]
#[cfg(not(feature = "memprof"))]
fn main() {
    eprintln!("jpeg-pipeline-m49 needs the memprof feature");
    std::process::exit(2);
}

#[cfg(feature = "memprof")]
mod run {
    use ruffle_render::backend::RenderBackend;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use wiiflash_gx::backend::{GxRenderBackend, M49_RGB_DIRECT, texture_fingerprint};
    use wiiflash_gx::soft::SoftDevice;
    use wiiflash_memory_player as g;

    pub static SPAWNED: AtomicUsize = AtomicUsize::new(0);

    fn fnv(b: &[u8]) -> u64 {
        b.iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3))
    }
    fn sum(a: &[AtomicUsize]) -> usize {
        a.iter().map(|x| x.load(Relaxed)).sum()
    }
    fn max_one() -> usize {
        g::memprof::MAX_ONE.iter().map(|x| x.load(Relaxed)).max().unwrap_or(0)
    }

    #[derive(Default, Clone)]
    pub struct M {
        pub outcome: String,
        pub fmt: String,
        pub w: u32,
        pub h: u32,
        pub pix: u64,
        pub peak_decode: usize,
        pub peak_total: usize,
        pub allocs: usize,
        pub bytes: usize,
        pub max_one: usize,
        pub retained: usize,
        pub after: usize,
        pub t_dec: u128,
        pub t_reg: u128,
        pub tex: String,
        pub threads: usize,
    }

    /// One pass of the player's path. `measure` = record memory (first run); timings always.
    pub fn one(data: &[u8], alpha: Option<&[u8]>, direct: bool, ev: Option<&mut Vec<(usize, &'static str)>>) -> M {
        M49_RGB_DIRECT.store(direct, Relaxed);
        ruffle_render::utils::WIIFLASH_M49_JPEG_ALPHA_IN_PLACE.store(direct, Relaxed);
        let mut be = GxRenderBackend::new(SoftDevice::new(1, 1));
        let mut m = M::default();
        for x in g::memprof::MAX_ONE.iter() {
            x.store(0, Relaxed);
        }
        let mut marks = ev;
        let start = g::heap_current();
        g::reset_heap_peak();
        let (a0, b0, s0) = (sum(&g::memprof::ALLOCS), sum(&g::memprof::BYTES_IN), SPAWNED.load(Relaxed));
        if let Some(v) = marks.as_mut() {
            v.push((g::memprof::EV_N.load(Relaxed), "decode starts"));
        }
        let t = std::time::Instant::now();
        let decoded = {
            let _tag = ruffle_core::memtag::scope(ruffle_core::memtag::BITMAP_DECODE);
            ruffle_render::utils::decode_define_bits_jpeg(data, alpha)
        };
        m.t_dec = t.elapsed().as_micros();
        m.peak_decode = g::heap_peak() - start;
        if let Some(v) = marks.as_mut() {
            v.push((g::memprof::EV_N.load(Relaxed), "decoded; register_bitmap starts"));
        }
        match decoded {
            Err(e) => {
                m.outcome = format!("ERR {e}");
                m.peak_total = m.peak_decode;
            }
            Ok(bm) => {
                m.fmt = format!("{:?}", bm.format());
                m.w = bm.width();
                m.h = bm.height();
                m.pix = fnv(bm.data());
                let t = std::time::Instant::now();
                let h = {
                    let _tag = ruffle_core::memtag::scope(ruffle_core::memtag::TEXTURE);
                    be.register_bitmap(bm)
                };
                m.t_reg = t.elapsed().as_micros();
                m.peak_total = g::heap_peak() - start;
                if let Some(v) = marks.as_mut() {
                    v.push((g::memprof::EV_N.load(Relaxed), "registered (texture kept)"));
                }
                match h {
                    Ok(h) => {
                        m.outcome = "ok".into();
                        m.retained = g::heap_current() - start;
                        m.tex = format!("{:?}", texture_fingerprint(&h).unwrap());
                        drop(h);
                    }
                    Err(e) => m.outcome = format!("REG-ERR {e}"),
                }
            }
        }
        drop(be);
        if let Some(v) = marks.as_mut() {
            v.push((g::memprof::EV_N.load(Relaxed), "texture and backend dropped"));
        }
        m.after = g::heap_current().wrapping_sub(start);
        m.allocs = sum(&g::memprof::ALLOCS) - a0;
        m.bytes = sum(&g::memprof::BYTES_IN) - b0;
        m.max_one = max_one();
        m.threads = SPAWNED.load(Relaxed) - s0;
        m
    }

    pub fn timed(data: &[u8], alpha: Option<&[u8]>, direct: bool) -> M {
        let mut m = one(data, alpha, direct, None);
        let mut td = vec![m.t_dec];
        let mut tr = vec![m.t_reg];
        for _ in 0..2 {
            let x = one(data, alpha, direct, None);
            td.push(x.t_dec);
            tr.push(x.t_reg);
        }
        td.sort();
        tr.sort();
        m.t_dec = td[1];
        m.t_reg = tr[1];
        m
    }

    pub fn load(corpus: &str, alpha_dir: &str, rel: &str) -> (Vec<u8>, Option<Vec<u8>>) {
        let data = std::fs::read(format!("{corpus}/{rel}")).unwrap();
        let name = std::path::Path::new(rel).file_name().unwrap().to_string_lossy().to_string();
        let a = std::fs::read(format!("{alpha_dir}/{name}.alpha")).ok();
        (data, a)
    }

    pub fn main() {
        std::thread::add_spawn_hook(|_| {
            SPAWNED.fetch_add(1, Relaxed);
            || {}
        });
        g::diag::install(None);
        let a: Vec<String> = std::env::args().collect();
        match a[1].as_str() {
            "ab" => {
                let (corpus, alpha_dir, out) = (&a[2], &a[3], &a[4]);
                let filter = a.get(5).cloned().unwrap_or_default();
                let idx = std::fs::read_to_string(format!("{corpus}/index.tsv")).unwrap();
                let mut o = String::from("name\tkind\thas_alpha\tfmt\tw\th\toutcome_eq\tpix_eq\ttex_eq\tm47_outcome\tm49_outcome\tpix\ttex_m47\ttex_m49\tm47_peak_dec\tm49_peak_dec\tm47_peak\tm49_peak\tm47_allocs\tm49_allocs\tm47_bytes\tm49_bytes\tm47_max1\tm49_max1\tm47_kept\tm49_kept\tm47_after\tm49_after\tm47_tdec\tm49_tdec\tm47_treg\tm49_treg\tm47_thr\tm49_thr\n");
                let mut n = 0;
                for line in idx.lines() {
                    let f: Vec<&str> = line.split('\t').collect();
                    if !f[0].contains(filter.as_str()) {
                        continue;
                    }
                    let (data, alpha) = load(corpus, alpha_dir, f[0]);
                    // M49_SWAP=1: run the M49 variant first (checks that first-run effects are order, not code).
                    let (x, y) = if std::env::var_os("M49_SWAP").is_some() {
                        let y = timed(&data, alpha.as_deref(), true);
                        (timed(&data, alpha.as_deref(), false), y)
                    } else {
                        let x = timed(&data, alpha.as_deref(), false);
                        (x, timed(&data, alpha.as_deref(), true))
                    };
                    let out_eq = x.outcome == y.outcome;
                    let pix_eq = x.pix == y.pix && x.fmt == y.fmt && (x.w, x.h) == (y.w, y.h);
                    let tex_eq = x.tex == y.tex;
                    o += &format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:016x}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                        f[0], f[1], alpha.is_some(), y.fmt, y.w, y.h, out_eq, pix_eq, tex_eq,
                        x.outcome.replace('\t', " "), y.outcome.replace('\t', " "), y.pix, x.tex, y.tex,
                        x.peak_decode, y.peak_decode, x.peak_total, y.peak_total, x.allocs, y.allocs, x.bytes, y.bytes,
                        x.max_one, y.max_one, x.retained, y.retained, x.after as isize, y.after as isize,
                        x.t_dec, y.t_dec, x.t_reg, y.t_reg, x.threads, y.threads);
                    n += 1;
                    if !(out_eq && pix_eq && tex_eq) {
                        println!("DIFF {} | {} | {}", f[0], x.outcome, y.outcome);
                    }
                }
                std::fs::write(out, o).unwrap();
                println!("ab done: {n} images -> {out}");
            }
            "timeline" => {
                let data = std::fs::read(&a[2]).unwrap();
                let alpha = a.get(3).map(|p| std::fs::read(p).unwrap());
                for direct in [false, true] {
                    g::memprof::EV_N.store(0, Relaxed);
                    let min = std::env::var("M49_EV_MIN").ok().and_then(|s| s.parse().ok()).unwrap_or(64 << 10);
                    g::memprof::EV_MIN.store(min, Relaxed);
                    let base = g::heap_current();
                    let mut marks = Vec::new();
                    let m = one(&data, alpha.as_deref(), direct, Some(&mut marks));
                    g::memprof::EV_MIN.store(0, Relaxed);
                    let n = g::memprof::EV_N.load(Relaxed).min(g::memprof::EV_CAP);
                    println!("== {} | {} {}x{} {} | peak above start {} KiB (decode stage {} KiB) | texture kept {} KiB | after drop {} B | allocs {} bytes {} KiB largest {} KiB | decode {} us register {} us",
                             if direct { "M49 (RGB direct + JPEG3 alpha in place)" } else { "M47 path" }, a[2], m.w, m.h, m.fmt, m.peak_total / 1024, m.peak_decode / 1024,
                             m.retained / 1024, m.after as isize, m.allocs, m.bytes / 1024, m.max_one / 1024, m.t_dec, m.t_reg);
                    let mut mi = 0;
                    for i in 0..n {
                        while mi < marks.len() && marks[mi].0 <= i {
                            println!("   -- {}", marks[mi].1);
                            mi += 1;
                        }
                        let e: Vec<usize> = g::memprof::EV[i].iter().map(|x| x.load(Relaxed)).collect();
                        let kind = ["?", "alloc", "free", "realloc"][e[0].min(3)];
                        let sz = if e[1].max(e[2]) < 65536 {
                            if e[0] == 3 { format!("{} -> {} B", e[2], e[1]) } else { format!("{} B", e[1]) }
                        } else if e[0] == 3 { format!("{} -> {} KiB", e[2] / 1024, e[1] / 1024) } else { format!("{} KiB", e[1] / 1024) };
                        println!("   {:>3} {:<7} {:<22} live {:>7} KiB  [{}]", i, kind, sz, (e[3] - base) / 1024, ruffle_core::memtag::NAMES[e[4] % g::memprof::N]);
                    }
                    while mi < marks.len() {
                        println!("   -- {}", marks[mi].1);
                        mi += 1;
                    }
                }
            }
            "repeat" => {
                let (corpus, alpha_dir) = (&a[2], &a[3]);
                let times: usize = a[4].parse().unwrap();
                for rel in &a[5..] {
                    let (data, alpha) = load(corpus, alpha_dir, rel);
                    let order = if std::env::var_os("M49_SWAP").is_some() { [true, false] } else { [false, true] };
                    for direct in order {
                        let first = one(&data, alpha.as_deref(), direct, None);
                        let h0 = g::heap_current();
                        let mut same = true;
                        let mut thr = first.threads;
                        for _ in 1..times {
                            let x = one(&data, alpha.as_deref(), direct, None);
                            same &= x.tex == first.tex && x.pix == first.pix && x.outcome == first.outcome && x.peak_total == first.peak_total;
                            thr += x.threads;
                        }
                        println!("{rel}\t{}\t{times}x\toutput+peak constant {same}\theap drift {} B\tthreads {thr}\tpeak {} KiB",
                                 if direct { "m49" } else { "m47" }, g::heap_current() as isize - h0 as isize, first.peak_total / 1024);
                    }
                }
            }
            _ => panic!("mode"),
        }
    }
}

#[cfg(feature = "memprof")]
fn main() {
    let code = std::thread::Builder::new().stack_size(16 << 20).spawn(|| run::main()).unwrap().join();
    std::process::exit(if code.is_ok() { 0 } else { 1 });
}
