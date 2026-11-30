//! Mission 28, PC only: builds one session with the recorder and the same bridge code the Wii uses, and sends it over real TCP to the receiver.
//! The measurements are synthetic and the file says so. It tests the protocol, session files and failure paths, not a Wii.
//! Usage: player-diag-send <host> <port> <session seed, hex> [frame|noframe] [slow]
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use wiiflash_memory_player::bridge::*;
use wiiflash_memory_player::recorder::{LoopInput, Meta, Probe, Recorder};

struct Tcp(TcpStream, bool);
impl Transport for Tcp {
    fn send_all(&mut self, data: &[u8], timeout_ms: u32) -> Result<(), String> {
        self.0.set_write_timeout(Some(Duration::from_millis(timeout_ms as u64))).map_err(|e| e.to_string())?;
        if self.1 {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.0.write_all(data).map_err(|e| format!("send: {e}"))
    }
    fn recv_exact(&mut self, out: &mut [u8], timeout_ms: u32) -> Result<(), String> {
        self.0.set_read_timeout(Some(Duration::from_millis(timeout_ms as u64))).map_err(|e| e.to_string())?;
        self.0.read_exact(out).map_err(|e| format!("receive: {e}"))
    }
}

fn frame() -> (Vec<u8>, FrameInfo) {
    // The same pattern as the Python pretend Wii: colour bars above, a line pattern below.
    const BARS: [(i32, i32, i32); 8] = [(255, 255, 255), (255, 255, 0), (0, 255, 255), (0, 255, 0), (255, 0, 255), (255, 0, 0), (0, 0, 255), (0, 0, 0)];
    let (w, h) = (640u32, 480u32);
    let mut o = frame_header(w, h, w * 2).to_vec();
    for y in 0..h {
        for x in (0..w).step_by(2) {
            let (r, g, b) = if y < h / 2 { BARS[(x as usize) * 8 / w as usize] } else if y % 4 < 2 { (255, 255, 255) } else { (0, 0, 0) };
            let l = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
            let cb = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
            let cr = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
            o.extend_from_slice(&[l as u8, cb as u8, l as u8, cr as u8]);
        }
    }
    (o, FrameInfo { width: w, height: h, copy_ms: 0 })
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: player-diag-send <host> <port> <seed hex> [frame|noframe] [slow]");
        std::process::exit(2);
    }
    let host: IpAddr = a[1].parse().expect("address");
    let port: u16 = a[2].parse().expect("port");
    let id = session_id(u64::from_str_radix(&a[3], 16).expect("seed"));
    let with_frame = a.get(4).map_or(true, |s| s == "frame");
    let slow = a.get(5).is_some_and(|s| s == "slow");

    use ruffle_core::wiiflash_profile as cpu;
    let meta = Meta { swf_file: "sd:synthetic.swf".into(), swf_version: 8, stage: (800.0, 600.0), fps: 30.0, platform: "PC sender, synthetic numbers", audio_enabled: true, audio_queue: true, has_present_times: true, ..Meta::default() };
    let mut r = Recorder::try_new(meta).expect("recorder");
    let start = Instant::now();
    r.start(start, Probe::default(), cpu::snapshot(false));
    let snap = cpu::snapshot(false);
    let mut now = start;
    let mut loops = 0;
    loop {
        now += Duration::from_micros(16_667);
        loops += 1;
        let l = LoopInput { loop_us: 16_667, tick_us: 4_000, render_us: 9_000, input_us: 100, gpu_us: 3_000, vsync_us: 5_000, draws: 120, tris: 3_000, heap: 8 << 20, live_gc: 1000, audio_fill: 4800, ..LoopInput::default() };
        if r.record(now, &l, &snap) || loops > 100_000 {
            break;
        }
    }
    r.set_end_state(Probe { underrun_events: 2, underrun_frames: 512, audio_quality: [7, 1, 32767, 4100, 0], dma: [1875, 3, 1, 700_000], ..Probe::default() });
    let _ = r.format_report();

    let g = GraphicsInfo { tv_mode: 2, widescreen: true, efb: (640, 242), xfb_lines: 480, stride_pixels: 640, vi: (704, 480, 8), aa_on: true, aa_preset: "Balanced", aa_supported: true, adaptive_on: false, frames_presented: 600, vfilter: [4, 8, 12, 16, 12, 8, 4], sample_pattern: [[3, 2], [9, 6], [3, 10], [3, 2], [9, 6], [3, 10], [9, 2], [3, 6], [9, 10], [9, 2], [3, 6], [9, 10]] };
    let shot = with_frame.then(frame);
    let mut order = vec![FILE_MANIFEST, FILE_GRAPHICS, FILE_PERFORMANCE, FILE_AUDIO, FILE_REPORT, FILE_NOTES];
    if shot.is_some() {
        order.push(FILE_FRAMEBUFFER);
    }
    let missing = if shot.is_some() { vec![] } else { vec!["framebuffer: not collected, this run asked for none".to_string()] };
    let id_text = String::from_utf8_lossy(&id).into_owned();
    let summary = r.session_summary_json();
    let manifest_text = manifest(&ManifestInput { build: "PC sender, synthetic numbers", session_id: &id_text, kind: "recording", game: "sd:/games/synthetic.swf", stage: Some(r.meta().stage), swf_version: Some(r.meta().swf_version), as3: Some(r.meta().as3), fps: Some(r.meta().fps), duration_us: Some(r.duration_us()), capture_clock_us: 123_456_789, summary_json: Some(&summary), missing: &missing, files: &order }, &g);
    let mut files = vec![
        (FILE_MANIFEST, manifest_text.into_bytes()),
        (FILE_GRAPHICS, g.to_json(shot.as_ref().map(|f| &f.1)).into_bytes()),
        (FILE_PERFORMANCE, r.session_csv().expect("csv")),
        (FILE_AUDIO, r.session_audio_json().into_bytes()),
        (FILE_REPORT, r.report_bytes().to_vec()),
        (FILE_NOTES, b"synthetic numbers from the PC sender, not a Wii\n".to_vec()),
    ];
    if let Some((f, _)) = shot {
        files.push((FILE_FRAMEBUFFER, f));
    }
    let session = Session { id, build: "PC sender".into(), files };

    let t0 = Instant::now();
    let result = TcpStream::connect_timeout(&SocketAddr::new(host, port), Duration::from_secs(3)).map_err(|e| format!("connect: {e}")).and_then(|s| {
        let mut t = Tcp(s, slow);
        let clock = Instant::now();
        send_session(&session, &mut t, &mut || clock.elapsed().as_millis() as u64, &mut |_, _| true)
    });
    println!("result {result:?} id {} bytes {} in {} ms", session.id_str(), session.total_bytes(), t0.elapsed().as_millis());
    std::process::exit(match result { Ok(Delivered::Complete) => 0, Ok(Delivered::AlreadyReceived) => 10, Err(_) => 1 });
}
