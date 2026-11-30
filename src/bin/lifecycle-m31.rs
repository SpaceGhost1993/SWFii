//! Mission 31 (PC only, needs the memprof feature): load -> play -> unload sequences in ONE process, following
//! wii.rs play()'s memory steps in order: size check, whole-file read, budget check, [M31 one-block check],
//! parse, drop file bytes, build player, audio session, frames, end session, drop player, clear shape cache,
//! [M31 diag release]. After every unload it reports the Rust heap and, exactly, the blocks that were born
//! while that game was loaded and are still alive: on the Wii those sit inside the freed game heap and split it.
//! It cannot show addresses or newlib's fragmentation: the PC heap is not the Wii heap.
//! usage: lifecycle-m31 <saves_dir> <frames> <budget KiB, 0 = none> <m30|m31> <swf>...
use wiiflash_gx::soft::SoftDevice;
use wiiflash_memory_player as g;
use wiiflash_memory_player::controls::{Controls, bit};

#[cfg(not(feature = "memprof"))]
fn main() {
    eprintln!("lifecycle-m31 needs the memprof feature");
    std::process::exit(2);
}

#[cfg(feature = "memprof")]
fn main() {
    // Same 4 MiB Ruffle thread as the Wii.
    let code = std::thread::Builder::new().stack_size(4 << 20).spawn(run).unwrap().join().unwrap();
    std::process::exit(code);
}

#[cfg(feature = "memprof")]
fn pins(e: usize) -> (usize, usize, String) {
    use g::memprof as m;
    use std::sync::atomic::Ordering::Relaxed;
    let mut tags: Vec<(usize, usize, &str)> = (0..m::N)
        .map(|t| (m::EP_TAG_B[e][t].load(Relaxed), m::EP_TAG_N[e][t].load(Relaxed), ruffle_core::memtag::NAMES[t]))
        .filter(|x| x.1 > 0)
        .collect();
    tags.sort_by(|a, b| b.1.cmp(&a.1));
    let s = tags.iter().take(6).map(|(b, n, name)| format!("{name} {n}/{b}B")).collect::<Vec<_>>().join(", ");
    (m::EP_N[e].load(Relaxed), m::EP_B[e].load(Relaxed), s)
}

#[cfg(feature = "memprof")]
fn run() -> i32 {
    use std::sync::atomic::Ordering::Relaxed;
    let a: Vec<String> = std::env::args().collect();
    let saves = a[1].clone();
    let frames: u32 = a[2].parse().unwrap();
    let budget: usize = a[3].parse::<usize>().unwrap() * 1024;
    let m34 = a[4] == "m34"; // Mission 34: streamed loader (old modes keep M32's whole-file read with its 32 MiB limit)
    let m31 = a[4] == "m31" || m34; // M34 keeps M31's unload (diag released) as the Wii does
    let paths = &a[5..];
    wiiflash_gx::backend::HARDWARE_AA.store(std::env::var_os("M25_FORCE_AA").is_some(), Relaxed);
    g::diag::install(None);
    g::set_heap_limit(budget);
    let controls = Controls::default();
    let mut scratch = Box::new([0i16; g::audio::MIX_CHUNK * 2]);
    let mut float = Box::new([0f32; g::audio::MIX_CHUNK * 2]);
    let baseline = g::heap_current();
    println!("mode {} | budget {} KiB | AA {} | baseline Rust heap {} KiB, {} blocks", a[4], budget / 1024,
             if wiiflash_gx::backend::HARDWARE_AA.load(Relaxed) { "on" } else { "off" }, g::kib(baseline), g::memprof::BLOCKS.load(Relaxed));
    let t0 = std::time::Instant::now();
    let mut failures = 0;
    for (k, path) in paths.iter().enumerate() {
        let name = std::path::Path::new(path).file_name().unwrap().to_string_lossy().to_string();
        let e_game = 2 * k + 1;
        g::memprof::EPOCH.store(e_game, Relaxed);
        g::reset_heap_peak();
        let started = g::heap_current();
        let result: Result<u32, String> = (|| {
            // Mission 34 mode: the Wii's streamed loader with the Wii's checks (declared size + engine floor, one-block probe).
            let streamed = if m34 {
                let url = g::movie_url(&format!("sd:/wiiflash/games/{name}"));
                let s = g::load_movie_file(std::path::Path::new(path), url, |head, _| {
                    let need = head.declared + (10 << 20);
                    let room = g::heap_limit().saturating_sub(g::heap_current());
                    if g::heap_limit() != 0 && need > room {
                        return Err(("checking free memory", format!("needs at least {} KiB, {} KiB free", need / 1024, room / 1024)));
                    }
                    g::check_parse_room_for(head.declared).map_err(|e| ("checking free memory", e))
                }).map_err(|(stage, e)| format!("{stage}: {e}"))?;
                Some(s.movie)
            } else {
                None
            };
            let url = g::movie_url(&format!("sd:/wiiflash/games/{name}"));
            let movie = if let Some(m) = streamed { m } else {
            let size = std::fs::metadata(path).map_err(|e| format!("reading the file: {e}"))?.len() as usize;
            if size > (32 << 20) {
                return Err(format!("checking the file size: file too large ({} KiB)", size / 1024));
            }
            let data = std::fs::read(path).map_err(|e| format!("reading the file: {e}"))?;
            let declared = data.get(4..8).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).unwrap_or(0);
            let need = declared.max(data.len()) + (10 << 20);
            let room = g::heap_limit().saturating_sub(g::heap_current());
            if g::heap_limit() != 0 && need > room {
                return Err(format!("checking free memory: needs at least {} KiB, {} KiB free", need / 1024, room / 1024));
            }
            if m31 {
                g::check_parse_room(&data).map_err(|e| format!("checking free memory: {e}"))?;
            }
            let (movie, _) = g::parse_movie(&data, url.clone()).map_err(|e| format!("parsing the SWF: {e}"))?;
            drop(data);
            movie
            };
            let fs_root = std::fs::canonicalize(path).ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default();
            let mut built = g::build_player(SoftDevice::new(640, 480), movie, Box::new(g::storage::SdStorage::new(&saves)),
                                            None, true, &url, "sd:/wiiflash/games", fs_root);
            let (player, proxy) = (built.player.clone(), built.proxy.take());
            if let Some(px) = proxy {
                g::audio::start_session(px);
            }
            let mut input = g::InputState::default();
            {
                let mut p = player.lock().unwrap();
                for f in 0..frames {
                    let x = 40.0 + (f as f64 * 37.0) % 560.0;
                    let y = 60.0 + (f as f64 * 23.0) % 400.0;
                    let held = if f % 10 < 2 { bit::A } else { 0 };
                    input.update(&mut p, &controls, held, Some((x, y)), t0 + std::time::Duration::from_millis(f as u64 * 33));
                    g::run_frame(&mut p);
                    g::render(&mut p);
                    drop(p);
                    built.run_loads();
                    p = player.lock().unwrap();
                    g::audio::pump(&mut scratch, &mut float);
                    let mut dma = [0u8; g::audio::DMA_FRAMES as usize * 4];
                    for _ in 0..(48000 / 30 / g::audio::DMA_FRAMES as usize) {
                        unsafe { g::audio::wiiflash_audio_fill(dma.as_mut_ptr(), g::audio::DMA_FRAMES) };
                    }
                }
                p.flush_shared_objects();
            }
            g::audio::end_session();
            drop(player);
            drop(built);
            ruffle_core::shape_cache::clear();
            if m31 {
                g::diag::release();
            }
            Ok(frames)
        })();
        let peak = g::heap_peak();
        g::memprof::EPOCH.store(e_game + 1, Relaxed);
        let (n, b, tags) = pins(e_game);
        let sound = ruffle_core::memtag::counters::get(&ruffle_core::memtag::counters::SOUND_BYTES);
        match &result {
            Ok(fr) => println!("{:>2} {:<34} OK {fr} frames | peak {:>6} KiB | after unload {:>5} KiB (start {:>5}), {} blocks | born in this game and alive: {n} blocks {b} B [{tags}] | sound counter {sound} B",
                               k + 1, name, g::kib(peak), g::kib(g::heap_current()), g::kib(started), g::memprof::BLOCKS.load(Relaxed)),
            Err(e) => {
                failures += 1;
                println!("{:>2} {:<34} LOAD FAILED (handled): {} | after {:>5} KiB (start {:>5}) | born in this attempt and alive: {n} blocks {b} B [{tags}]",
                         k + 1, name, g::load_error::strip_paths(e), g::kib(g::heap_current()), g::kib(started))
            }
        }
    }
    let (mut n, mut b) = (0, 0);
    for k in 0..paths.len() {
        let (pn, pb, _) = pins(2 * k + 1);
        n += pn;
        b += pb;
    }
    println!("END heap {} KiB (baseline {}), blocks born during any game still alive: {n} ({b} B); handled load failures {failures}",
             g::kib(g::heap_current()), g::kib(baseline));
    let _ = bit::HOME;
    0
}
