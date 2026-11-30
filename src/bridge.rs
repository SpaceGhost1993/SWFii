//! Mission 28, the diagnostic bridge: configuration, session files, and the sender's side of the protocol.
//! No Wii or Ruffle dependency here, so all of it runs in PC tests against the real receiver. See DIAGNOSTIC_FORMAT.md.
//! Read-only by design: the Wii sends finished files and reads acknowledgements. No message can change the Wii's state.
use std::fmt::Write as _;
use std::net::Ipv4Addr;

pub const DEFAULT_PORT: u16 = 47128;
pub const CONFIG_PATHS: [&str; 2] = ["sd:/wiiflash/diagnostics/bridge.ini", "sd:/wiiflash/diagnostics/bridge.ini.txt"];
pub const SESSION_ROOT: &str = "sd:/wiiflash/diagnostics";
const MAX_CONFIG_BYTES: usize = 2048;

pub const MAGIC: &[u8; 4] = b"WFDB";
pub const VERSION: u16 = 1;
pub const HEADER_BYTES: usize = 28;
pub const SESSION_ID_BYTES: usize = 12;
pub const HELLO: u16 = 1;
pub const FILE_BEGIN: u16 = 2;
pub const FILE_DATA: u16 = 3;
pub const FILE_END: u16 = 4;
pub const SESSION_END: u16 = 5;
pub const ACK: u16 = 0x80;
pub const DATA_CHUNK: usize = 16 << 10;
pub const ACK_OK: u16 = 0;
pub const ACK_DUPLICATE: u16 = 1;
pub const MAX_SESSION_BYTES: usize = 3 << 20;

/// The only files a session can hold. The protocol carries the number, never a name.
pub const FILE_NAMES: [(u16, &str); 7] = [(1, "manifest.json"), (2, "performance.csv"), (3, "audio.json"), (4, "graphics.json"), (5, "framebuffer.wfb"), (6, "notes.txt"), (7, "report.txt")];
pub const FILE_MANIFEST: u16 = 1;
pub const FILE_PERFORMANCE: u16 = 2;
pub const FILE_AUDIO: u16 = 3;
pub const FILE_GRAPHICS: u16 = 4;
pub const FILE_FRAMEBUFFER: u16 = 5;
pub const FILE_NOTES: u16 = 6;
pub const FILE_REPORT: u16 = 7;

/// A frame at the largest libogc mode (PAL 640x574), plus its header.
pub const MAX_FRAME_BYTES: usize = 640 * 574 * 2;
pub const FB_HEADER_BYTES: usize = 24;

// ------------------------------------------------------------------ configuration
#[derive(Clone, Debug, PartialEq)]
pub enum Config {
    /// No file, or enabled=0.
    Disabled,
    Enabled { host: [u8; 4], port: u16 },
    /// enabled=1 with something wrong. Never tries the network; the reason is shown.
    Invalid(String),
}

fn is_local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

/// `missing` means the file does not exist. Unknown keys are refused, so a typing mistake is reported instead of ignored.
pub fn parse_config(text: Option<&[u8]>) -> Config {
    let Some(bytes) = text else { return Config::Disabled };
    if bytes.len() > MAX_CONFIG_BYTES {
        return Config::Invalid("bridge.ini is too long".into());
    }
    let Ok(text) = std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)) else {
        return Config::Invalid("bridge.ini is not plain text".into());
    };
    let (mut host, mut port, mut enabled) = (None, DEFAULT_PORT, false);
    let mut error = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            error.get_or_insert_with(|| format!("line without =: {}", short(line)));
            continue;
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        match key.as_str() {
            "host" => host = Some(value.to_string()),
            "port" => match value.parse::<u16>() {
                Ok(p) if p != 0 => port = p,
                _ => {
                    error.get_or_insert_with(|| format!("bad port: {}", short(value)));
                }
            },
            "enabled" => match value {
                "1" => enabled = true,
                "0" => enabled = false,
                _ => {
                    error.get_or_insert_with(|| format!("enabled must be 0 or 1: {}", short(value)));
                }
            },
            _ => {
                error.get_or_insert_with(|| format!("unknown setting: {}", short(&key)));
            }
        }
    }
    if let Some(e) = error {
        return Config::Invalid(e);
    }
    if !enabled {
        return Config::Disabled;
    }
    let Some(host) = host else { return Config::Invalid("host is missing".into()) };
    match host.parse::<Ipv4Addr>() {
        Ok(ip) if is_local(ip) => Config::Enabled { host: ip.octets(), port },
        Ok(_) => Config::Invalid(format!("not a home network address: {}", short(&host))),
        Err(_) => Config::Invalid(format!("not an IPv4 address: {}", short(&host))),
    }
}

/// Mission 67R: why `parse_config` returned `Disabled`, for the on-screen message. `text` is what was read (None =
/// neither bridge.ini nor bridge.ini.txt could be read). Only meaningful when the config is `Disabled`.
pub fn off_reason(text: Option<&[u8]>) -> &'static str {
    if text.is_some() { "Bridge off: enabled=0 in bridge.ini" } else { "Bridge off: no bridge.ini" }
}

fn short(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(24).collect()
}

// ------------------------------------------------------------------ checksums and messages
const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}
static CRC_TABLE: [u32; 256] = crc_table();

pub fn crc32_update(state: u32, data: &[u8]) -> u32 {
    let mut c = !state;
    for &b in data {
        c = CRC_TABLE[((c ^ b as u32) & 255) as usize] ^ (c >> 8);
    }
    !c
}
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

fn header(kind: u16, sid: &[u8; SESSION_ID_BYTES], payload: &[u8]) -> [u8; HEADER_BYTES] {
    let mut h = [0u8; HEADER_BYTES];
    h[0..4].copy_from_slice(MAGIC);
    h[4..6].copy_from_slice(&VERSION.to_be_bytes());
    h[6..8].copy_from_slice(&kind.to_be_bytes());
    h[8..20].copy_from_slice(sid);
    h[20..24].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    h[24..28].copy_from_slice(&crc32(payload).to_be_bytes());
    h
}

/// Twelve lowercase hex digits. The receiver accepts nothing else, so it can never form a path.
pub fn session_id(seed: u64) -> [u8; SESSION_ID_BYTES] {
    let mut out = [0u8; SESSION_ID_BYTES];
    for (i, b) in out.iter_mut().enumerate() {
        *b = b"0123456789abcdef"[((seed >> (44 - 4 * i)) & 15) as usize];
    }
    out
}

/// What the sender needs from a connection. Each call has its own time limit and returns when it passes.
pub trait Transport {
    fn send_all(&mut self, data: &[u8], timeout_ms: u32) -> Result<(), String>;
    fn recv_exact(&mut self, out: &mut [u8], timeout_ms: u32) -> Result<(), String>;
}

pub struct Session {
    pub id: [u8; SESSION_ID_BYTES],
    pub build: String,
    pub files: Vec<(u16, Vec<u8>)>,
}

impl Session {
    pub fn total_bytes(&self) -> usize {
        self.files.iter().map(|f| f.1.len()).sum()
    }
    pub fn id_str(&self) -> &str {
        std::str::from_utf8(&self.id).unwrap_or("")
    }
    /// Refuses anything the receiver would refuse, before the network is touched.
    pub fn validate(&self) -> Result<(), String> {
        if self.files.is_empty() || self.files.len() > FILE_NAMES.len() {
            return Err("bad file count".into());
        }
        if self.total_bytes() > MAX_SESSION_BYTES {
            return Err("session too large".into());
        }
        for (i, (id, _)) in self.files.iter().enumerate() {
            if !FILE_NAMES.iter().any(|f| f.0 == *id) || self.files[..i].iter().any(|f| f.0 == *id) {
                return Err("bad file number".into());
            }
        }
        if !self.files.iter().any(|f| f.0 == FILE_MANIFEST) {
            return Err("no manifest".into());
        }
        Ok(())
    }
}

/// Time limits for one message, in milliseconds.
const SEND_LIMIT_MS: u32 = 15_000;
const ACK_LIMIT_MS: u32 = 15_000;
/// A complete session must finish within this. The receiver has its own limit.
pub const TOTAL_LIMIT_MS: u32 = 120_000;

fn read_ack<T: Transport>(t: &mut T, want: u16) -> Result<u16, String> {
    let mut h = [0u8; HEADER_BYTES + 8];
    t.recv_exact(&mut h, ACK_LIMIT_MS)?;
    if &h[0..4] != MAGIC || u16::from_be_bytes([h[6], h[7]]) != ACK || u32::from_be_bytes([h[20], h[21], h[22], h[23]]) != 8 {
        return Err("reply is not an acknowledgement".into());
    }
    let body = &h[HEADER_BYTES..];
    if u32::from_be_bytes([h[24], h[25], h[26], h[27]]) != crc32(body) {
        return Err("reply failed its checksum".into());
    }
    let acked = u16::from_be_bytes([body[0], body[1]]);
    let status = u16::from_be_bytes([body[2], body[3]]);
    if status != ACK_OK && status != ACK_DUPLICATE {
        return Err(format!("receiver refused the session, status {status}"));
    }
    if acked != want {
        return Err("acknowledgement for the wrong message".into());
    }
    Ok(status)
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Delivered {
    Complete,
    AlreadyReceived,
}

/// Sends one session. Success is returned only after the receiver has acknowledged the complete, validated session.
/// `now_ms` gives monotonic time; `progress` gets bytes sent so far and may stop the transfer by returning false.
pub fn send_session<T: Transport>(s: &Session, t: &mut T, now_ms: &mut dyn FnMut() -> u64, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<Delivered, String> {
    s.validate()?;
    let total = s.total_bytes();
    let started = now_ms();
    let mut buf: Vec<u8> = Vec::new();
    buf.try_reserve_exact(HEADER_BYTES + 6 + DATA_CHUNK).map_err(|_| "low memory".to_string())?;
    let mut message = |t: &mut T, kind: u16, parts: &[&[u8]]| -> Result<(), String> {
        buf.clear();
        buf.resize(HEADER_BYTES, 0);
        for p in parts {
            buf.extend_from_slice(p);
        }
        let h = header(kind, &s.id, &buf[HEADER_BYTES..]);
        buf[..HEADER_BYTES].copy_from_slice(&h);
        t.send_all(&buf, SEND_LIMIT_MS)
    };
    let build: Vec<u8> = s.build.bytes().filter(|b| (32..127).contains(b)).take(80).collect();
    message(t, HELLO, &[&(s.files.len() as u16).to_be_bytes(), &(total as u32).to_be_bytes(), &build])?;
    if read_ack(t, HELLO)? == ACK_DUPLICATE {
        return Ok(Delivered::AlreadyReceived);
    }
    let mut sent = 0usize;
    for (id, data) in &s.files {
        let id = id.to_be_bytes();
        message(t, FILE_BEGIN, &[&id, &(data.len() as u32).to_be_bytes(), &crc32(data).to_be_bytes()])?;
        let mut offset = 0usize;
        for chunk in data.chunks(DATA_CHUNK) {
            if now_ms() - started > TOTAL_LIMIT_MS as u64 {
                return Err("transfer took too long".into());
            }
            message(t, FILE_DATA, &[&id, &(offset as u32).to_be_bytes(), chunk])?;
            offset += chunk.len();
            sent += chunk.len();
            if !progress(sent, total) {
                return Err("transfer cancelled".into());
            }
        }
        message(t, FILE_END, &[&id])?;
        read_ack(t, FILE_END)?;
    }
    message(t, SESSION_END, &[])?;
    read_ack(t, SESSION_END)?;
    Ok(Delivered::Complete)
}

// ------------------------------------------------------------------ session files
pub fn json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 32 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The last part of a game's path only: no folders, no device.
pub fn safe_game_name(path: &str) -> String {
    path.rsplit(['/', '\\', ':']).next().unwrap_or("").chars().filter(|c| !c.is_control()).take(80).collect()
}

/// Everything the GX layer can state about the frame, read once at the capture.
#[derive(Clone, Default, Debug)]
pub struct GraphicsInfo {
    pub tv_mode: u32,
    pub widescreen: bool,
    pub efb: (u32, u32),
    pub xfb_lines: u32,
    pub stride_pixels: u32,
    pub vi: (u32, u32, u32),
    pub aa_on: bool,
    pub aa_supported: bool,
    pub adaptive_on: bool,
    pub frames_presented: u32,
    pub vfilter: [u8; 7],
    /// Mission 30: the AA image quality preset's name. Empty with AA off.
    pub aa_preset: &'static str,
    pub sample_pattern: [[u8; 2]; 12],
}

/// The name is one of the fixed preset names, so it needs no escaping.
fn preset_json(name: &str) -> String {
    if name.is_empty() { "null".to_string() } else { format!("\"{name}\"") }
}

impl GraphicsInfo {
    pub fn to_json(&self, frame: Option<&FrameInfo>) -> String {
        let mut o = String::with_capacity(1024);
        let _ = writeln!(o, "{{\n \"source\": \"GX layer state, read at the capture\",");
        let _ = writeln!(o, " \"video_mode\": {{\"vi_tv_mode\": {}, \"widescreen_setting\": {}, \"xfb_lines\": {}, \"vi_width\": {}, \"vi_height\": {}, \"vi_x_origin\": {}}},", self.tv_mode, self.widescreen, self.xfb_lines, self.vi.0, self.vi.1, self.vi.2);
        let _ = writeln!(o, " \"efb\": {{\"width\": {}, \"height\": {}, \"format\": \"{}\"}},", self.efb.0, self.efb.1, if self.aa_on { "RGB565_Z16, 3 samples" } else { "RGB8_Z24" });
        let _ = writeln!(o, " \"xfb\": {{\"stride_pixels\": {}, \"lines\": {}, \"format\": \"YUV 4:2:2\"}},", self.stride_pixels, self.xfb_lines);
        let _ = writeln!(o, " \"hardware_aa\": {}, \"hardware_aa_supported\": {}, \"aa_passes_per_frame\": {}, \"adaptive_resolution\": {},", self.aa_on, self.aa_supported, if self.aa_on { 2 } else { 1 }, self.adaptive_on);
        let _ = writeln!(o, " \"aa_preset\": {},", preset_json(self.aa_preset));
        let _ = write!(o, " \"copy_vertical_filter\": {:?},\n \"sample_pattern\": [", self.vfilter);
        for (i, p) in self.sample_pattern.iter().enumerate() {
            let _ = write!(o, "{}[{},{}]", if i > 0 { "," } else { "" }, p[0], p[1]);
        }
        let _ = writeln!(o, "],\n \"frames_presented\": {},", self.frames_presented);
        match frame {
            Some(f) => {
                let _ = writeln!(o, " \"framebuffer\": {{\"collected\": true, \"source\": \"last completed XFB, read at a frame boundary\", \"width\": {}, \"height\": {}, \"copy_ms\": {}, \"note\": \"pixels as stored; the display shows them {} VI samples wide. Chroma is shared by each pixel pair.\"}}", f.width, f.height, f.copy_ms, self.vi.0);
            }
            None => {
                let _ = writeln!(o, " \"framebuffer\": {{\"collected\": false}}");
            }
        }
        o.push_str("}\n");
        o
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FrameInfo {
    pub width: u32,
    pub height: u32,
    pub copy_ms: u32,
}

/// The fixed header of framebuffer.wfb, followed by stride*height bytes as stored.
pub fn frame_header(width: u32, height: u32, stride_bytes: u32) -> [u8; FB_HEADER_BYTES] {
    let mut h = [0u8; FB_HEADER_BYTES];
    h[0..4].copy_from_slice(b"WFFB");
    h[4..6].copy_from_slice(&1u16.to_be_bytes());
    h[6..8].copy_from_slice(&1u16.to_be_bytes()); // YUYV, BT.601 limited range
    h[8..12].copy_from_slice(&width.to_be_bytes());
    h[12..16].copy_from_slice(&height.to_be_bytes());
    h[16..20].copy_from_slice(&stride_bytes.to_be_bytes());
    h
}

#[derive(Clone, Default)]
pub struct ManifestInput<'a> {
    pub build: &'a str,
    pub session_id: &'a str,
    pub kind: &'a str,
    pub game: &'a str,
    pub stage: Option<(f64, f64)>,
    pub swf_version: Option<u8>,
    pub as3: Option<bool>,
    pub fps: Option<f64>,
    pub duration_us: Option<u64>,
    pub capture_clock_us: u64,
    pub summary_json: Option<&'a str>,
    pub missing: &'a [String],
    pub files: &'a [u16],
}

pub fn manifest(m: &ManifestInput<'_>, g: &GraphicsInfo) -> String {
    let mut o = String::with_capacity(2048);
    o.push_str("{\n \"format\": \"wiiflash-diagnostic-session\",\n \"format_version\": 1,\n");
    let _ = writeln!(o, " \"protocol_version\": {VERSION},");
    let field = |o: &mut String, k: &str, v: &str| {
        let _ = write!(o, " \"{k}\": ");
        json_string(o, v);
        o.push_str(",\n");
    };
    field(&mut o, "wiiflash_version", m.build);
    field(&mut o, "session_id", m.session_id);
    field(&mut o, "session_type", m.kind);
    field(&mut o, "game", &safe_game_name(m.game));
    match m.stage {
        Some((w, h)) => {
            let _ = writeln!(o, " \"swf_stage\": {{\"width\": {w}, \"height\": {h}}},");
        }
        None => o.push_str(" \"swf_stage\": null,\n"),
    }
    match m.swf_version {
        Some(v) => {
            let _ = writeln!(o, " \"swf_version\": {v},");
        }
        None => o.push_str(" \"swf_version\": null,\n"),
    }
    match m.as3 {
        Some(v) => {
            let _ = writeln!(o, " \"actionscript_3\": {v},");
        }
        None => o.push_str(" \"actionscript_3\": null,\n"),
    }
    match m.fps {
        Some(v) => {
            let _ = writeln!(o, " \"swf_frame_rate\": {v},");
        }
        None => o.push_str(" \"swf_frame_rate\": null,\n"),
    }
    let _ = writeln!(o, " \"video_mode\": {{\"vi_tv_mode\": {}, \"xfb_lines\": {}, \"vi_width\": {}, \"vi_height\": {}, \"widescreen_setting\": {}}},", g.tv_mode, g.xfb_lines, g.vi.0, g.vi.1, g.widescreen);
    let _ = writeln!(o, " \"aa_on\": {},\n \"aa_preset\": {},\n \"adaptive_resolution_on\": {},", g.aa_on, preset_json(g.aa_preset), g.adaptive_on);
    let _ = writeln!(o, " \"efb\": {{\"width\": {}, \"height\": {}}},\n \"xfb\": {{\"stride_pixels\": {}, \"lines\": {}}},", g.efb.0, g.efb.1, g.stride_pixels, g.xfb_lines);
    let _ = write!(o, " \"gx_copy_vertical_filter\": {:?},\n \"gx_sample_pattern\": [", g.vfilter);
    for (i, p) in g.sample_pattern.iter().enumerate() {
        let _ = write!(o, "{}[{},{}]", if i > 0 { "," } else { "" }, p[0], p[1]);
    }
    o.push_str("],\n \"wall_clock_start\": null,\n \"wall_clock_end\": null,\n \"wall_clock_note\": \"not collected: the Wii clock may be wrong. receipt.json has the PC's receive time.\",\n");
    let _ = writeln!(o, " \"monotonic_clock_us_at_capture\": {},", m.capture_clock_us);
    match m.duration_us {
        Some(d) => {
            let _ = writeln!(o, " \"capture_duration_us\": {d},");
        }
        None => o.push_str(" \"capture_duration_us\": null,\n"),
    }
    match m.summary_json {
        Some(s) => {
            let _ = writeln!(o, " \"performance_summary\": {s},");
        }
        None => o.push_str(" \"performance_summary\": null,\n"),
    }
    o.push_str(" \"files\": [");
    for (i, id) in m.files.iter().enumerate() {
        let name = FILE_NAMES.iter().find(|f| f.0 == *id).map(|f| f.1).unwrap_or("");
        let _ = write!(o, "{}\"{name}\"", if i > 0 { ", " } else { "" });
    }
    o.push_str("],\n \"missing\": [");
    for (i, text) in m.missing.iter().enumerate() {
        if i > 0 {
            o.push_str(", ");
        }
        json_string(&mut o, text);
    }
    o.push_str("]\n}\n");
    o
}

/// Next free session number on the card. Folder names are session_NNNN.
pub fn next_session_number<'a>(names: impl Iterator<Item = &'a str>) -> u32 {
    names.filter_map(|n| n.strip_prefix("session_")?.parse::<u32>().ok()).max().map_or(1, |n| n.saturating_add(1))
}

/// What the player thread can see of a transfer. One word, so the worker never holds a lock.
pub const ST_IDLE: u32 = 0;
pub const ST_NETWORK: u32 = 1;
pub const ST_CONNECTING: u32 = 2;
pub const ST_TRANSFERRING: u32 = 3;
pub const ST_COMPLETE: u32 = 4;
pub const ST_FAILED: u32 = 5;
pub const ST_FAILED_NO_SD: u32 = 6;

pub fn status_text(state: u32) -> &'static str {
    match state {
        ST_NETWORK => "Bridge: starting network",
        ST_CONNECTING => "Bridge: connecting",
        ST_TRANSFERRING => "Bridge: transferring",
        ST_COMPLETE => "Transfer complete",
        ST_FAILED => "Transfer failed; saved to SD",
        ST_FAILED_NO_SD => "Transfer failed; SD save failed too",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_reason_names_a_missing_file_and_enabled_0() {
        // Mission 67R: the two ways the bridge is Disabled, each with its own message.
        assert_eq!(parse_config(None), Config::Disabled);
        assert_eq!(off_reason(None), "Bridge off: no bridge.ini");
        let ex = include_bytes!("../assets/bridge.ini.example");
        assert_eq!(parse_config(Some(ex)), Config::Disabled);
        assert_eq!(off_reason(Some(ex)), "Bridge off: enabled=0 in bridge.ini");
        let no_enabled = b"host=192.168.1.20\n";
        assert_eq!(parse_config(Some(no_enabled)), Config::Disabled);
        assert_eq!(off_reason(Some(no_enabled)), "Bridge off: enabled=0 in bridge.ini");
        assert!(matches!(parse_config(Some(b"host=192.168.1.20\nenabled=1\n")), Config::Enabled { .. }));
    }

    #[test]
    fn config_is_off_unless_clearly_on() {
        assert_eq!(parse_config(None), Config::Disabled);
        assert_eq!(parse_config(Some(b"")), Config::Disabled);
        assert_eq!(parse_config(Some(b"host=192.168.1.100\nport=47128\nenabled=0\n")), Config::Disabled);
        assert_eq!(parse_config(Some(b"host=192.168.1.100\nport=47128")), Config::Disabled);
    }

    #[test]
    fn config_accepts_a_home_address() {
        assert_eq!(parse_config(Some(b"host=192.168.1.100\r\nport=47128\r\nenabled=1\r\n")), Config::Enabled { host: [192, 168, 1, 100], port: 47128 });
        assert_eq!(parse_config(Some(b"\xef\xbb\xbf# note\n; note\n\n HOST = 10.0.0.8 \nenabled=1")), Config::Enabled { host: [10, 0, 0, 8], port: DEFAULT_PORT });
    }

    #[test]
    fn config_refuses_everything_else() {
        for bad in [
            "enabled=1", "host=8.8.8.8\nenabled=1", "host=127.0.0.1\nenabled=1", "host=0.0.0.0\nenabled=1", "host=255.255.255.255\nenabled=1", "host=224.0.0.1\nenabled=1",
            "host=192.168.1\nenabled=1", "host=192.168.1.300\nenabled=1", "host=my-pc.local\nenabled=1", "host=192.168.1.5\nport=0\nenabled=1", "host=192.168.1.5\nport=70000\nenabled=1",
            "host=192.168.1.5\nport=abc\nenabled=1", "host=192.168.1.5\nenabled=2", "host=192.168.1.5\nenabled=1\nhots=1", "just some words\nenabled=1",
        ] {
            assert!(matches!(parse_config(Some(bad.as_bytes())), Config::Invalid(_)), "{bad}");
        }
        assert!(matches!(parse_config(Some(&[0xff, 0xfe, 0x41])), Config::Invalid(_)));
        assert!(matches!(parse_config(Some(&vec![b'#'; MAX_CONFIG_BYTES + 1])), Config::Invalid(_)));
    }

    #[test]
    fn crc_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32_update(crc32(b"1234"), b"56789"), 0xcbf4_3926);
    }

    #[test]
    fn session_ids_cannot_form_a_path() {
        assert_eq!(&session_id(0x0123_4567_89ab), b"0123456789ab");
        assert_eq!(&session_id(u64::MAX), b"ffffffffffff");
    }

    #[test]
    fn game_name_drops_folders() {
        assert_eq!(safe_game_name("sd:/wiiflash/games/sub/game.swf"), "game.swf");
        assert_eq!(safe_game_name("usb:game.swf"), "game.swf");
        assert_eq!(safe_game_name("a\\b\\..\\evil\n.swf"), "evil.swf");
    }

    #[test]
    fn session_numbers_skip_everything_else() {
        assert_eq!(next_session_number(["bridge.ini", "x"].into_iter()), 1);
        assert_eq!(next_session_number(["session_0009", "session_0002", "session_x", "other_0090"].into_iter()), 10);
    }

    struct Fake {
        sent: Vec<u8>,
        acks: Vec<u16>,
        fail_send_after: Option<usize>,
        fail_recv: bool,
    }
    impl Transport for Fake {
        fn send_all(&mut self, data: &[u8], timeout_ms: u32) -> Result<(), String> {
            assert!(timeout_ms > 0);
            if let Some(n) = self.fail_send_after {
                if self.sent.len() >= n {
                    return Err("connection lost".into());
                }
            }
            self.sent.extend_from_slice(data);
            Ok(())
        }
        fn recv_exact(&mut self, out: &mut [u8], _timeout_ms: u32) -> Result<(), String> {
            if self.fail_recv {
                return Err("timed out".into());
            }
            let want = {
                // Acknowledge the newest unacknowledged kind by reading the last header sent.
                let mut at = 0;
                let mut last = 0;
                while at + HEADER_BYTES <= self.sent.len() {
                    last = u16::from_be_bytes([self.sent[at + 6], self.sent[at + 7]]);
                    at += HEADER_BYTES + u32::from_be_bytes(self.sent[at + 20..at + 24].try_into().unwrap()) as usize;
                }
                last
            };
            let status = self.acks.first().copied().unwrap_or(ACK_OK);
            let mut body = [0u8; 8];
            body[0..2].copy_from_slice(&want.to_be_bytes());
            body[2..4].copy_from_slice(&status.to_be_bytes());
            let h = header(ACK, b"000000000000", &body);
            out[..HEADER_BYTES].copy_from_slice(&h);
            out[HEADER_BYTES..].copy_from_slice(&body);
            Ok(())
        }
    }

    fn session() -> Session {
        Session { id: *b"00000000000a", build: "test\nbuild".into(), files: vec![(FILE_MANIFEST, b"{}".to_vec()), (FILE_FRAMEBUFFER, vec![7u8; DATA_CHUNK * 2 + 5])] }
    }
    fn fake() -> Fake {
        Fake { sent: vec![], acks: vec![], fail_send_after: None, fail_recv: false }
    }
    fn clock() -> impl FnMut() -> u64 {
        let mut t = 0;
        move || {
            t += 1;
            t
        }
    }

    #[test]
    fn a_session_is_framed_exactly_and_succeeds_only_at_the_final_ack() {
        let mut t = fake();
        let mut seen = 0;
        let r = send_session(&session(), &mut t, &mut clock(), &mut |sent, total| {
            assert!(sent <= total);
            seen = sent;
            true
        });
        assert_eq!(r, Ok(Delivered::Complete));
        assert_eq!(seen, 2 + DATA_CHUNK * 2 + 5);
        let (mut at, mut kinds, mut data) = (0, vec![], 0);
        while at < t.sent.len() {
            let h = &t.sent[at..at + HEADER_BYTES];
            assert_eq!(&h[0..4], MAGIC);
            assert_eq!(&h[8..20], b"00000000000a");
            let n = u32::from_be_bytes(h[20..24].try_into().unwrap()) as usize;
            assert!(n <= 32 << 10);
            let p = &t.sent[at + HEADER_BYTES..at + HEADER_BYTES + n];
            assert_eq!(u32::from_be_bytes(h[24..28].try_into().unwrap()), crc32(p));
            let k = u16::from_be_bytes([h[6], h[7]]);
            if k == FILE_DATA {
                data += n - 6;
            }
            if k == HELLO {
                assert!(p[6..].iter().all(|b| (32..127).contains(b)), "no control characters in the build name");
            }
            kinds.push(k);
            at += HEADER_BYTES + n;
        }
        assert_eq!(data, 2 + DATA_CHUNK * 2 + 5);
        assert_eq!(kinds, [HELLO, FILE_BEGIN, FILE_DATA, FILE_END, FILE_BEGIN, FILE_DATA, FILE_DATA, FILE_DATA, FILE_END, SESSION_END]);
    }

    #[test]
    fn failures_are_errors_never_success() {
        let mut t = fake();
        t.fail_recv = true;
        assert!(send_session(&session(), &mut t, &mut clock(), &mut |_, _| true).is_err());
        let mut t = fake();
        t.fail_send_after = Some(HEADER_BYTES + 60);
        assert!(send_session(&session(), &mut t, &mut clock(), &mut |_, _| true).is_err());
        let mut t = fake();
        t.acks = vec![4];
        assert!(send_session(&session(), &mut t, &mut clock(), &mut |_, _| true).unwrap_err().contains("status 4"));
        let mut t = fake();
        assert!(send_session(&session(), &mut t, &mut clock(), &mut |_, _| false).is_err(), "cancelled");
        let mut t = fake();
        let mut time = 0u64;
        assert!(send_session(&session(), &mut t, &mut || {
            time += TOTAL_LIMIT_MS as u64 + 1;
            time
        }, &mut |_, _| true).unwrap_err().contains("too long"));
        let mut t = fake();
        t.acks = vec![ACK_DUPLICATE];
        assert_eq!(send_session(&session(), &mut t, &mut clock(), &mut |_, _| true), Ok(Delivered::AlreadyReceived));
    }

    #[test]
    fn bad_sessions_never_reach_the_network() {
        let mut bad = session();
        bad.files.push((FILE_MANIFEST, vec![]));
        let mut t = fake();
        assert!(send_session(&bad, &mut t, &mut clock(), &mut |_, _| true).is_err());
        assert!(t.sent.is_empty());
        let mut bad = session();
        bad.files[1].0 = 99;
        assert!(bad.validate().is_err());
        bad = session();
        bad.files.remove(0);
        assert!(bad.validate().is_err());
        bad = session();
        bad.files[1].1 = vec![0; MAX_SESSION_BYTES + 1];
        assert!(bad.validate().is_err());
    }

    #[test]
    fn captures_name_the_aa_preset_and_its_coefficients() {
        let on = GraphicsInfo { aa_on: true, aa_preset: "Sharper", vfilter: [2, 4, 14, 24, 14, 4, 2], ..Default::default() };
        let m = manifest(&ManifestInput { build: "b", session_id: "x", kind: "frame", game: "a.swf", ..Default::default() }, &on);
        let j = on.to_json(None);
        for text in [&m, &j] {
            assert!(text.contains("\"aa_preset\": \"Sharper\"") && text.contains("[2, 4, 14, 24, 14, 4, 2]"), "{text}");
        }
        let off = GraphicsInfo::default();
        assert!(off.to_json(None).contains("\"aa_preset\": null"));
    }

    #[test]
    fn manifest_is_honest_about_what_it_lacks() {
        let g = GraphicsInfo { tv_mode: 2, efb: (640, 480), vi: (704, 480, 8), xfb_lines: 480, stride_pixels: 640, vfilter: [4, 8, 12, 16, 12, 8, 4], ..Default::default() };
        let missing = vec!["framebuffer: \"low memory\"".to_string()];
        let m = manifest(&ManifestInput { build: "b", session_id: "x", kind: "frame", game: "sd:/q/a\"b.swf", files: &[1, 4], missing: &missing, ..Default::default() }, &g);
        assert!(m.contains("\"swf_stage\": null") && m.contains("\"wall_clock_start\": null") && m.contains("\"capture_duration_us\": null") && m.contains("\"performance_summary\": null"));
        assert!(m.contains("a\\\"b.swf") && m.contains("low memory") && m.contains("[4, 8, 12, 16, 12, 8, 4]"));
        assert!(!m.contains("sd:/q"), "no card path");
    }
}
