//! Load/unload stress test (PC): repeatedly builds a Ruffle player for each SWF,
//! runs it with simulated pointer input, flushes saves, destroys it, and
//! records the Rust heap after every unload — exactly the selector's
//! play -> back-to-list cycle on the Wii, minus the GX hardware.
//! Usage: player-stress <cycles> <frames_per_load> <saves_dir> <swf>...
use wiiflash_gx::soft::SoftDevice;
use wiiflash_memory_player as g;
use wiiflash_memory_player::controls::{Controls, bit};

fn main() { wiiflash_gx::backend::HARDWARE_AA.store(std::env::var_os("M25_FORCE_AA").is_some(), std::sync::atomic::Ordering::Relaxed);
    // Mission 30: changes the preset, and now and then AA itself, while games run. The renderer reads them at frame boundaries, as it does for the menu.
    if std::env::var_os("M30_AA_CYCLE").is_some() {
        std::thread::spawn(|| {
            use std::sync::atomic::Ordering::Relaxed;
            use wiiflash_gx::backend::{AA_PRESET, AA_PRESETS, HARDWARE_AA};
            for i in 0u32.. {
                AA_PRESET.store((i as usize % AA_PRESETS.len()) as u8, Relaxed);
                if i % 7 == 6 { HARDWARE_AA.store(!HARDWARE_AA.load(Relaxed), Relaxed); }
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
        });
    }
    let a: Vec<String> = std::env::args().collect();
    let cycles: usize = a[1].parse().unwrap();
    let frames: u32 = a[2].parse().unwrap();
    let saves = a[3].clone();
    let swfs: Vec<(String, Vec<u8>)> = a[4..].iter().map(|p| (p.clone(), std::fs::read(p).unwrap())).collect();
    g::diag::install(None);
    if std::env::var_os("WIIFLASH_GLYPH_COVERAGE").is_some() {
        wiiflash_gx::backend::GLYPH_AA.store(40,std::sync::atomic::Ordering::Relaxed);
    }
    let controls = Controls::default();
    let baseline = g::heap_current();
    println!("baseline Rust heap {} KiB (SWF bytes held by the test: {} KiB)", g::kib(baseline),
             g::kib(swfs.iter().map(|s| s.1.len()).sum()));
    let mut after: Vec<Vec<usize>> = vec![Vec::new(); swfs.len()];
    let t0 = std::time::Instant::now();
    let mut scratch = Box::new([0i16; g::audio::MIX_CHUNK * 2]); let mut float = Box::new([0f32; g::audio::MIX_CHUNK * 2]);
    for c in 0..cycles {
        for (i, (path, data)) in swfs.iter().enumerate() {
            g::reset_heap_peak();
            let url = g::movie_url(&format!("sd:/wiiflash/games/{}", std::path::Path::new(path).file_name().unwrap().to_string_lossy()));
            // Mission 21: a file that fails to parse takes the same path as the Wii's failed load.
            let (movie, _) = match g::parse_movie(data, url.clone()) {
                Ok(x) => x,
                Err(e) => {
                    if c == 0 || c == cycles - 1 {
                        println!("cycle {c:>3} {:<28} load failed as expected: {}", std::path::Path::new(path).file_name().unwrap().to_string_lossy(), g::load_error::strip_paths(&e.to_string()));
                    }
                    after[i].push(g::heap_current());
                    continue;
                }
            };
            let fs_root = std::fs::canonicalize(path).ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default();
            let mut built = g::build_player(SoftDevice::new(640, 480), movie, Box::new(g::storage::SdStorage::new(&saves)),
                                            None, true, &url, "sd:/wiiflash/games", fs_root);
            let (player, proxy) = (built.player.clone(), built.proxy.take());
            // Same session protocol as the Wii: proxy into the mixer slot, pumped below.
            if let Some(px) = proxy {
                g::audio::start_session(px);
            }
            let mut input = g::InputState::default();
            {
                let mut p = player.lock().unwrap();
                for f in 0..frames {
                    // sweep the pointer and click every 10 frames
                    let x = 40.0 + (f as f64 * 37.0) % 560.0;
                    let y = 60.0 + (f as f64 * 23.0) % 400.0;
                    let held = if f % 10 < 2 { bit::A } else { 0 };
                    input.update(&mut p, &controls, held, Some((x, y)), t0 + std::time::Duration::from_millis(f as u64 * 33));
                    g::run_frame(&mut p);
                    g::render(&mut p);
                    drop(p);
                    built.run_loads();
                    p = player.lock().unwrap();
                    // what the mixer thread + DMA interrupt would do during this frame
                    g::audio::pump(&mut scratch, &mut float);
                    let mut dma = [0u8; g::audio::DMA_FRAMES as usize * 4];
                    for _ in 0..(48000 / 30 / g::audio::DMA_FRAMES as usize) {
                        unsafe { g::audio::wiiflash_audio_fill(dma.as_mut_ptr(), g::audio::DMA_FRAMES) };
                    }
                }
                p.flush_shared_objects();
            }
            let peak = g::heap_peak();
            g::audio::end_session();
            drop(player);
            drop(built);
            ruffle_core::shape_cache::clear(); // parsed shapes of the unloaded game
            let now = g::heap_current();
            after[i].push(now);
            if c == 0 || c == cycles - 1 {
                println!("cycle {c:>3} {:<28} peak {:>6} KiB, after unload {:>6} KiB (GX bufs {} KiB)",
                         std::path::Path::new(path).file_name().unwrap().to_string_lossy(), g::kib(peak), g::kib(now),
                         g::kib(wiiflash_gx::device_bytes_live()));
            }
        }
    }
    println!("--- heap after unload, per SWF: first cycle -> last cycle (delta)");
    let mut worst = 0isize;
    for (i, (path, _)) in swfs.iter().enumerate() {
        let (f, l) = (after[i][0], *after[i].last().unwrap());
        let second = after[i].get(1).copied().unwrap_or(f);
        let d = l as isize - second as isize;
        worst = worst.max(d);
        println!("{:<28} {:>6} -> {:>6} KiB  (growth after warm-up cycle: {:+} bytes)",
                 std::path::Path::new(path).file_name().unwrap().to_string_lossy(), g::kib(f), g::kib(l), d);
    }
    println!(
        "audio: {} frames mixed in the last session, ring fill {} frames after end_session",
        g::audio::STATS.frames_mixed.load(std::sync::atomic::Ordering::Relaxed),
        g::audio::RING.fill()
    );
    println!("final heap {} KiB vs baseline {} KiB; worst per-SWF growth after warm-up: {:+} bytes over {} cycles",
             g::kib(g::heap_current()), g::kib(baseline), worst, cycles.saturating_sub(2));
    let _ = bit::HOME;
}
