//! Mission 116: clean game switching by a controlled self-relaunch ("option A").
//!
//! When a game is closed (Return to Game List, or a failed load), SWFii does not go back to its menu in the same
//! process any more. It reads its own boot.dol from the SD card, checks it, and restarts itself from it, exactly as the
//! Homebrew Channel starts it: every byte of memory that the game, Ruffle, the allocator, GX, audio and the threads used
//! is gone, and the menu (and the next game) starts with the memory of a fresh boot. The menu position and the session
//! settings (Display & Audio toggles, classic/GX list) travel in argv[1] ("hand-off").
//!
//! How the restart works (clean-room; only the documented DOL format, the libogc argv structure from gctypes.h and
//! libogc's public exit path are used):
//! 1. Rust (this file, on the player thread, after the game's full unload): read boot.dol, validate its header, check
//!    that its code (text sections) is byte-identical to the running program (the restart code runs from .text while
//!    the same bytes are copied over it), build the "plan" (one buffer: loader parameters, command line, a slot for the
//!    Homebrew Channel's reload stub, the DOL image with libogc's argv structure filled in). Any problem: no restart,
//!    the M115 in-process path is used and the reason is shown.
//! 2. host.c (main thread, after the player and mixer threads ended): network, USB keyboard, Wii Remotes, SD/USB
//!    unmounted and closed, GX aborted, video black, IOS reloaded (as the Homebrew Channel does before it starts an app;
//!    this ends every IOS request still pending), then libogc's own exit(): its reset path (DSP, PAD, reset callbacks,
//!    IOS subsystems, interrupts off, locked cache off) jumps to 0x80001800, where host.c put a small trampoline in place
//!    of the Homebrew Channel's stub (whose bytes are kept in the plan).
//! 3. The loader (assembly, no stack, no data): copies every DOL section, puts the Homebrew Channel's stub back,
//!    clears the BSS, writes every copied line back to memory and invalidates the instruction cache, and jumps to the
//!    entry point. libogc's start-up code then finds the argv structure as if the Homebrew Channel had written it.
//!
//! Switches: SD:/wiiflash/m116-relaunch-off.txt (or m116-off.txt) = the M115 in-process return to the game list.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;

/// Self-relaunch on game exit (m116-relaunch-off.txt / m116-off.txt = off).
pub static RELAUNCH_ON: AtomicBool = AtomicBool::new(true);
/// Mission 116 changes as a whole (m116-off.txt = off).
pub static ON: AtomicBool = AtomicBool::new(true);
/// Restarts in a row (from the hand-off), for the menu note and Measure Gameplay.
pub static COUNT: AtomicU32 = AtomicU32::new(0);

pub const ARGV_MAGIC: u32 = 0x5f61_7267; // '_arg' (libogc gctypes.h)
pub const STUB_ADDR: u32 = 0x8000_1800; // the Homebrew Channel's reload stub (libogc exit() jumps here)
pub const STUB_LEN: u32 = 0x1800; // up to 0x80003000 (libogc's OS globals start there)
const MEM1_LO: u32 = 0x8000_3000;
const MEM1_HI: u32 = 0x8180_0000;

/// The menu state and session settings carried to the restarted SWFii.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Handoff {
    /// restarts so far in this chain
    pub n: u32,
    /// time base (60.75 MHz on the Wii) when the restart was requested
    pub t0: u64,
    /// file name of the selected game in the list
    pub sel: Option<String>,
    /// classic console list instead of the GX browser
    pub classic: bool,
    pub glyph_aa: u32,
    pub edge_aa: u32,
    pub adaptive: bool,
    pub hw_aa: bool,
    pub aa_preset: u8,
    pub mute: bool,
    pub right_first: bool,
    pub auto_osk: bool,
    pub cpu: bool,
    /// the menu's message line from the old process (e.g. the game's exit note)
    pub msg: Option<String>,
    /// Mission 116.1: recovery restarts in this chain (the watchdog restarts once at most: rc=1 then the message)
    pub rc: u32,
    /// Mission 116.1: m1161-gxreset-off.txt was present (the new process skips its start-up GP reset)
    pub gxr_off: bool,
    /// Mission 116.1: m1161-gxwait-off.txt was present (libogc's unbounded waits from wgx_init on)
    pub gxw_off: bool,
    /// Mission 116.2 (S3): m1162-show-restart-text.txt (or m1162-off.txt) was present: the new process shows its
    /// start-up text as in Mission 116.1 instead of a black screen until the first game-list frame
    pub txt: bool,
    /// Mission 124 (C2): the old process's memory at its last session points (src/m124.rs Rec::encode, '_'-joined;
    /// only [0-9a-f._]).
    pub pm: Option<String>,
    /// Mission 141 (A4): the new process launches the selected game at once (an automatic restart before a launch)
    pub go: bool,
    /// Mission 155 (I1): that game was closed by Restart Game: the controls in effect are in a one-time file, no question
    pub rg: bool,
    /// Mission 152 (C2): the old process's hand-off step times, two hex digits per HO_NAMES step (host.c ho_store)
    pub ho: Option<String>,
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}
fn unhex(s: &str) -> Option<String> {
    if s.len() % 2 != 0 {
        return None;
    }
    let v: Option<Vec<u8>> = (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect();
    Some(String::from_utf8_lossy(&v?).into_owned())
}

pub const TAG: &str = "swfii-m116";
/// Mission 124: the longest hand-off sent (host.c copies argv[1] into a 512-byte buffer, wf_argv1).
pub const HANDOFF_MAX: usize = 500;

impl Handoff {
    pub fn encode(&self) -> String {
        let b = |v: bool| v as u8;
        let mut s = format!(
            "{TAG} v=1 n={} t0={} list={} gaa={} eaa={} ada={} haa={} aap={} mute={} rf={} osk={} cpu={}",
            self.n, self.t0, b(self.classic), self.glyph_aa, self.edge_aa, b(self.adaptive), b(self.hw_aa), self.aa_preset,
            b(self.mute), b(self.right_first), b(self.auto_osk), b(self.cpu)
        );
        // Mission 116.1 (host.c reads " gxr=0" / " gxw=0" before wgx_init)
        s += &format!(" rc={} gxr={} gxw={}", self.rc, b(!self.gxr_off), b(!self.gxw_off));
        // Mission 116.2 (host.c reads " txt=1" before wgx_init)
        s += &format!(" txt={}", b(self.txt));
        if self.go {
            s += " go=1"; // Mission 141 (A4); before sel/msg/pm, so it always fits
        }
        if self.rg {
            s += " rg=1"; // Mission 155 (I1)
        }
        if crate::m1161::TEST_HOOK && crate::m1551::TEST_PREMAIN.load(std::sync::atomic::Ordering::Relaxed) {
            s += " tb=1"; // Mission 155.1, development builds: the new process stops before main (host.c __wrap_SYS_PreMain)
        }
        // Mission 152 (C2): host.c puts the hand-off step times over these digits (HO_STEPS = 11 since Mission 155.1, two each)
        s += " ho=0000000000000000000000";
        if let Some(x) = &self.sel {
            // Mission 124: a name that cannot fit is left out (the list then opens at its first row)
            if s.len() + 5 + 2 * x.len() <= HANDOFF_MAX {
                s += &format!(" sel={}", hex(x));
            }
        }
        if let Some(x) = &self.msg {
            // bounded: the command line also carries argv[0]
            // Mission 124: and shortened to what fits in HANDOFF_MAX (host.c keeps 511 bytes; a cut hand-off is lost)
            let room = HANDOFF_MAX.saturating_sub(s.len() + 5) / 2;
            let mut m = String::new();
            for c in x.chars().take(160) {
                if m.len() + c.len_utf8() > room {
                    break;
                }
                m.push(c);
            }
            if !m.is_empty() {
                s += &format!(" msg={}", hex(&m));
            }
        }
        // Mission 124 (C2): last, and only whole records that fit: host.c keeps at most HANDOFF_MAX bytes of argv[1]
        // (a cut hand-off fails to decode and the new process would lose the list position and settings)
        if let Some(x) = self.pm.as_ref().filter(|x| x.bytes().all(|b| b.is_ascii_hexdigit() || b == b'.' || b == b'_')) {
            let room = HANDOFF_MAX.saturating_sub(s.len() + 4);
            let mut kept = String::new();
            for r in x.split('_').filter(|r| !r.is_empty()) {
                let add = r.len() + (!kept.is_empty()) as usize;
                if kept.len() + add > room {
                    break;
                }
                if !kept.is_empty() {
                    kept.push('_');
                }
                kept += r;
            }
            if !kept.is_empty() {
                s += &format!(" pm={kept}");
            }
        }
        s
    }
    /// None when `s` is not a Mission 116 hand-off (any other argv[1] is ignored).
    pub fn decode(s: &str) -> Option<Handoff> {
        let mut it = s.split_ascii_whitespace();
        if it.next()? != TAG {
            return None;
        }
        let mut h = Handoff::default();
        let mut version = false;
        for kv in it {
            let (k, v) = kv.split_once('=')?;
            let n = || v.parse::<u64>().ok();
            match k {
                "v" => version = v == "1",
                "n" => h.n = n()? as u32,
                "t0" => h.t0 = n()?,
                "list" => h.classic = n()? != 0,
                "gaa" => h.glyph_aa = n()? as u32,
                "eaa" => h.edge_aa = n()? as u32,
                "ada" => h.adaptive = n()? != 0,
                "haa" => h.hw_aa = n()? != 0,
                "aap" => h.aa_preset = n()? as u8,
                "mute" => h.mute = n()? != 0,
                "rf" => h.right_first = n()? != 0,
                "osk" => h.auto_osk = n()? != 0,
                "cpu" => h.cpu = n()? != 0,
                "sel" => h.sel = Some(unhex(v)?),
                "msg" => h.msg = Some(unhex(v)?),
                "pm" => h.pm = Some(v.to_string()),
                "rc" => h.rc = n()? as u32,
                "gxr" => h.gxr_off = n()? == 0,
                "gxw" => h.gxw_off = n()? == 0,
                "txt" => h.txt = n()? != 0,
                "go" => h.go = n()? != 0,
                "rg" => h.rg = n()? != 0,
                "ho" => h.ho = Some(v.to_string()),
                _ => {} // newer keys are ignored
            }
        }
        version.then_some(h)
    }
}

/// Mission 152 (C2): the supervised hand-off steps of host.c (ho_name), in order.
pub const HO_NAMES: [&str; 11] = ["network", "USB keyboard", "Wii Remotes", "SD unmount", "USB unmount", "SD device", "USB device", "GPU stop", "IOS reload", "IOS check", "IOS close"];

/// The hand-off step times as text; the second value counts the abandoned steps.
pub fn handoff_steps_text(ho: &str) -> (String, usize) {
    let (mut out, mut bad) = (Vec::new(), 0);
    for (k, name) in HO_NAMES.iter().enumerate() {
        let Some(v) = ho.get(2 * k..2 * k + 2).and_then(|x| u32::from_str_radix(x, 16).ok()) else { break };
        out.push(match v {
            0xff => { bad += 1; format!("{name} DID NOT RETURN (abandoned)") }
            0xfe => format!("{name} left out (its device was abandoned)"), // Mission 153 (E3)
            0xfd => format!("{name} >= {} ms", 0xfd * 20),
            _ => format!("{name} {} ms", v * 20),
        });
    }
    (out.join(", "), bad)
}

/// One DOL section: file offset, load address, size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    pub off: u32,
    pub addr: u32,
    pub size: u32,
    pub text: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dol {
    pub sections: Vec<Section>,
    pub bss_addr: u32,
    pub bss_size: u32,
    pub entry: u32,
}

fn be(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The documented DOL header: 7 text + 11 data sections (offsets at 0x00, addresses at 0x48, sizes at 0x90), BSS
/// address/size at 0xD8/0xDC, entry point at 0xE0. Every section must lie in MEM1 above the OS area, inside the file,
/// word-aligned, with no overlaps; the entry point and libogc's argv structure (entry + 8, 24 bytes) inside one text
/// section.
pub fn parse_dol(b: &[u8]) -> Result<Dol, String> {
    parse_dol_head(b, b.len())
}

/// Mission 124 (C5): `parse_dol` from the 0x100-byte header and the file's length (the image itself is not needed).
pub fn parse_dol_head(b: &[u8], file_len: usize) -> Result<Dol, String> {
    if b.len() < 0x100 || file_len < 0x100 {
        return Err(format!("boot.dol too short ({} bytes)", file_len));
    }
    let mut sections = Vec::new();
    for i in 0..18 {
        let off = be(b, i * 4);
        let addr = be(b, 0x48 + i * 4);
        let size = be(b, 0x90 + i * 4);
        if size == 0 {
            continue;
        }
        if off < 0x100 || off as u64 + size as u64 > file_len as u64 {
            return Err(format!("section {i} outside the file"));
        }
        if addr < MEM1_LO || addr as u64 + size as u64 > MEM1_HI as u64 || addr % 4 != 0 || size % 4 != 0 {
            return Err(format!("section {i} at {addr:08x}+{size:x} not loadable"));
        }
        sections.push(Section { off, addr, size, text: i < 7 });
    }
    if sections.is_empty() {
        return Err("no sections".into());
    }
    let mut v: Vec<(u32, u32)> = sections.iter().map(|s| (s.addr, s.addr + s.size)).collect();
    v.sort();
    if v.windows(2).any(|w| w[1].0 < w[0].1) {
        return Err("overlapping sections".into());
    }
    let (bss_addr, bss_size, entry) = (be(b, 0xD8), be(b, 0xDC), be(b, 0xE0));
    if bss_size > 0
        && (bss_addr < MEM1_LO || bss_addr as u64 + bss_size as u64 > MEM1_HI as u64 || bss_addr % 4 != 0 || bss_size % 4 != 0)
    {
        return Err(format!("BSS {bss_addr:08x}+{bss_size:x} not loadable"));
    }
    let t = sections
        .iter()
        .find(|s| s.text && entry >= s.addr && entry as u64 + 32 <= s.addr as u64 + s.size as u64)
        .ok_or_else(|| format!("entry {entry:08x} (+ argv structure) not in a text section"))?;
    if entry % 4 != 0 || t.addr > entry {
        return Err("bad entry point".into());
    }
    Ok(Dol { sections, bss_addr, bss_size, entry })
}

/// The ranges the loader writes (sections, BSS, the stub area), for the overlap checks against the plan buffer.
pub fn written_ranges(d: &Dol) -> Vec<(u32, u32)> {
    let mut v: Vec<(u32, u32)> = d.sections.iter().map(|s| (s.addr, s.addr + s.size)).collect();
    if d.bss_size > 0 {
        v.push((d.bss_addr, d.bss_addr + d.bss_size));
    }
    v.push((STUB_ADDR, STUB_ADDR + STUB_LEN));
    v
}

/// Plan buffer layout (u32 words, big-endian native): [0] entry count n, [1] BSS address, [2] BSS size, [3] entry point,
/// then n entries (dst, src, len); the last entry puts the stub area back. Then the command line, the stub slot and the
/// DOL image. Offsets in bytes from the start of the buffer.
pub struct Layout {
    pub cmd: usize,
    pub stub: usize,
    pub image: usize,
    pub total: usize,
    pub n: usize,
}

pub fn layout(d: &Dol, cmd_len: usize, image_len: usize) -> Layout {
    let n = d.sections.len() + 1;
    let up = |x: usize| (x + 31) & !31;
    let cmd = up(16 + n * 12);
    let stub = up(cmd + cmd_len);
    let image = up(stub + STUB_LEN as usize);
    Layout { cmd, stub, image, total: image + image_len, n }
}

/// Builds the plan into `buf` (already holding the image at `l.image`, allocated by the caller) whose memory address is
/// `base`. Fills the parameters, the command line (argv[0] NUL argv[1] NUL) and libogc's argv structure in the image's
/// text at entry + 8. Fails when the plan buffer overlaps any range the loader writes.
pub fn fill_plan(buf: &mut [u8], base: u32, d: &Dol, l: &Layout, argv0: &str, argv1: &str) -> Result<(), String> {
    let end = base as u64 + buf.len() as u64;
    for (a, b) in written_ranges(d) {
        if (a as u64) < end && (b as u64) > base as u64 {
            return Err(format!("restart buffer {base:08x}+{:x} overlaps {a:08x}..{b:08x}", buf.len()));
        }
    }
    let put = |buf: &mut [u8], at: usize, v: u32| buf[at..at + 4].copy_from_slice(&v.to_be_bytes());
    put(buf, 0, l.n as u32);
    put(buf, 4, d.bss_addr);
    put(buf, 8, d.bss_size);
    put(buf, 12, d.entry);
    for (i, s) in d.sections.iter().enumerate() {
        put(buf, 16 + i * 12, s.addr);
        put(buf, 20 + i * 12, base + (l.image as u32) + s.off);
        put(buf, 24 + i * 12, s.size);
    }
    let i = d.sections.len();
    put(buf, 16 + i * 12, STUB_ADDR);
    put(buf, 20 + i * 12, base + l.stub as u32);
    put(buf, 24 + i * 12, STUB_LEN);
    let mut cmd = Vec::new();
    cmd.extend_from_slice(argv0.as_bytes());
    cmd.push(0);
    cmd.extend_from_slice(argv1.as_bytes());
    cmd.push(0);
    if l.cmd + cmd.len() > l.stub {
        return Err("command line too long".into());
    }
    buf[l.cmd..l.cmd + cmd.len()].copy_from_slice(&cmd);
    // libogc's struct __argv at entry + 8: magic, commandLine, length, argc, argv, endARGV (gctypes.h)
    let t = d.sections.iter().find(|s| s.text && d.entry >= s.addr && d.entry + 32 <= s.addr + s.size).ok_or("no entry")?;
    let at = l.image + (t.off + (d.entry + 8 - t.addr)) as usize;
    for (k, v) in [ARGV_MAGIC, base + l.cmd as u32, cmd.len() as u32, 0, 0, 0].into_iter().enumerate() {
        put(buf, at + k * 4, v);
    }
    Ok(())
}

/// The text sections of the image equal the running program, apart from the argv structure that the loader that
/// started this program filled in (entry + 8, 24 bytes). `mem(addr, len)` copies `len` bytes of the running program
/// (called with chunks of at most 64 KiB).
pub fn text_identical(image: &[u8], d: &Dol, mem: &dyn Fn(u32, usize) -> Vec<u8>) -> Result<(), String> {
    let (skip_lo, skip_hi) = (d.entry + 8, d.entry + 32);
    for s in d.sections.iter().filter(|s| s.text) {
        let mut done = 0u32;
        while done < s.size {
            let n = (s.size - done).min(64 << 10);
            let file = &image[(s.off + done) as usize..(s.off + done + n) as usize];
            let live = mem(s.addr + done, n as usize);
            if live.len() != file.len() {
                return Err("short read of the running program".into());
            }
            if file != &live[..] {
                for (i, (a, b)) in file.iter().zip(live.iter()).enumerate() {
                    let addr = s.addr + done + i as u32;
                    if a != b && !(skip_lo..skip_hi).contains(&addr) {
                        return Err(format!("boot.dol on the SD card differs from the running SWFii at {addr:08x}"));
                    }
                }
            }
            done += n;
        }
    }
    Ok(())
}

/// The hand-off given to this process (argv[1]), if it was started by a Mission 116 restart.
pub static STARTUP: Mutex<Option<Handoff>> = Mutex::new(None);

/// The prepared restart, handed to host.c (never freed: the process ends). Mission 124: `pieces` holds the image in
/// pieces (the plan's copy entries point into them); empty for the Mission 116 one-buffer plan.
struct Plan {
    buf: Vec<u8>,
    off: usize,
    layout: Layout,
    pieces: Vec<Vec<u8>>,
}
pub(crate) static PLAN: Mutex<Option<Plan>> = Mutex::new(None);

/// Reads `dol_path`, validates it and builds the plan. `mem` reads the running program; `addr_of` gives a buffer's
/// address as the loader sees it. Ok = a restart is ready (host.c performs it after the player thread returns).
pub fn prepare(dol_path: &str, argv0: &str, h: &Handoff, mem: &dyn Fn(u32, usize) -> Vec<u8>) -> Result<String, String> {
    let image = std::fs::read(dol_path).map_err(|e| format!("cannot read {dol_path}: {e}"))?;
    let d = parse_dol(&image)?;
    text_identical(&image, &d, mem)?;
    let argv1 = h.encode();
    let cmd_len = argv0.len() + argv1.len() + 2;
    let l = layout(&d, cmd_len, image.len());
    // 32-byte aligned start inside an over-allocated buffer
    let mut buf: Vec<u8> = Vec::new();
    buf.try_reserve_exact(l.total + 32).map_err(|_| format!("no memory for the restart buffer ({} KiB)", (l.total + 32) / 1024))?;
    buf.resize(l.total + 32, 0);
    let addr = buf.as_ptr() as usize as u32;
    let off = (addr.wrapping_add(31) & !31).wrapping_sub(addr) as usize;
    buf[off + l.image..off + l.image + image.len()].copy_from_slice(&image);
    drop(image);
    let base = addr + off as u32;
    let total = l.total;
    fill_plan(&mut buf[off..off + total], base, &d, &l, argv0, &argv1)?;
    let note = format!("{} sections, {} KiB, entry {:08x}", d.sections.len(), image_kib(&d), d.entry);
    *PLAN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Plan { buf, off, layout: l, pieces: Vec::new() });
    crate::m145d::restart_state("pending"); // Mission 145 (I): safety state when the restart log is off
    Ok(note)
}

/// Mission 124 (C5): largest piece of the restart image. Mission 116 needed the whole boot.dol twice in ONE block each
/// (std::fs::read of the file, then the plan buffer: 2 x 11.1 MiB for beta 1.23); after a demanding game the heap can
/// have tens of MiB free but no 11 MiB block, and the restart fell back to the in-process return (fragmented heap kept).
pub const PIECE: usize = 256 << 10;

/// Mission 124 (C5): one copy the loader makes: `data` goes to `dst` (word-aligned, at most PIECE bytes).
pub struct Copy {
    pub dst: u32,
    pub data: Vec<u8>,
}

/// Mission 124 (C5): header-only layout for `n` copy entries (no image inside the buffer).
pub fn layout_header(n: usize, cmd_len: usize) -> Layout {
    let up = |x: usize| (x + 31) & !31;
    let cmd = up(16 + n * 12);
    let stub = up(cmd + cmd_len);
    let image = up(stub + STUB_LEN as usize);
    Layout { cmd, stub, image, total: image, n }
}

/// Mission 124 (C5): libogc's struct __argv for the new process (magic, commandLine, length, argc, argv, endARGV).
pub fn argv_words(cmd_addr: u32, cmd_len: u32) -> Vec<u8> {
    [ARGV_MAGIC, cmd_addr, cmd_len, 0, 0, 0].iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// Mission 124 (C5): fills the header plan: parameters, one entry per copy (src = `addr_of(i)`), the stub entry last,
/// and the command line. Fails when the header or any copy's source overlaps a range the loader writes, or a copy is
/// not word-aligned.
pub fn fill_plan_copies(buf: &mut [u8], base: u32, d: &Dol, l: &Layout, copies: &[Copy], addr_of: &dyn Fn(usize) -> u32,
                        cmd: &[u8]) -> Result<(), String> {
    if copies.len() + 1 != l.n {
        return Err("restart plan: entry count mismatch".into());
    }
    let ranges = written_ranges(d);
    let clash = |a0: u64, a1: u64| ranges.iter().find(|(a, b)| (*a as u64) < a1 && (*b as u64) > a0).copied();
    if let Some((a, b)) = clash(base as u64, base as u64 + buf.len() as u64) {
        return Err(format!("restart buffer {base:08x}+{:x} overlaps {a:08x}..{b:08x}", buf.len()));
    }
    for (i, c) in copies.iter().enumerate() {
        let at = addr_of(i) as u64;
        if let Some((a, b)) = clash(at, at + c.data.len() as u64) {
            return Err(format!("restart piece {i} at {at:08x}+{:x} overlaps {a:08x}..{b:08x}", c.data.len()));
        }
        if at % 4 != 0 || c.dst % 4 != 0 || c.data.len() % 4 != 0 {
            return Err(format!("restart piece {i} not word-aligned"));
        }
    }
    let put = |buf: &mut [u8], at: usize, v: u32| buf[at..at + 4].copy_from_slice(&v.to_be_bytes());
    put(buf, 0, l.n as u32);
    put(buf, 4, d.bss_addr);
    put(buf, 8, d.bss_size);
    put(buf, 12, d.entry);
    for (k, c) in copies.iter().enumerate() {
        put(buf, 16 + k * 12, c.dst);
        put(buf, 20 + k * 12, addr_of(k));
        put(buf, 24 + k * 12, c.data.len() as u32);
    }
    let k = copies.len();
    put(buf, 16 + k * 12, STUB_ADDR);
    put(buf, 20 + k * 12, base + l.stub as u32);
    put(buf, 24 + k * 12, STUB_LEN);
    if l.cmd + cmd.len() > l.stub {
        return Err("command line too long".into());
    }
    buf[l.cmd..l.cmd + cmd.len()].copy_from_slice(cmd);
    Ok(())
}

/// Mission 124 (C5): reads every section of the DOL in `f` in pieces of at most PIECE bytes (each allocated fallibly).
/// Text pieces must equal the running program (`mem`; libogc's argv structure at entry + 8 excepted) and are dropped:
/// the code stays in place. Data pieces become copies. Returns the copies (one spare slot reserved for the argv copy)
/// and the code bytes checked. Errors use "{path}" for the file name.
pub fn read_copies<F: std::io::Read + std::io::Seek>(f: &mut F, d: &Dol, mem: &dyn Fn(u32, usize) -> Vec<u8>) -> Result<(Vec<Copy>, usize), String> {
    use std::io::SeekFrom;
    let rd = |e: std::io::Error| format!("cannot read {{path}}: {e}");
    let (skip_lo, skip_hi) = (d.entry + 8, d.entry + 32);
    let mut copies: Vec<Copy> = Vec::new();
    let data_pieces: usize = d.sections.iter().filter(|s| !s.text).map(|s| (s.size as usize).div_ceil(PIECE)).sum();
    copies.try_reserve_exact(data_pieces + 1).map_err(|_| "no memory for the restart piece list".to_string())?;
    let mut text_checked = 0usize;
    for s in &d.sections {
        let mut done = 0u32;
        while done < s.size {
            let n = (s.size - done).min(PIECE as u32) as usize;
            let mut p: Vec<u8> = Vec::new();
            p.try_reserve_exact(n).map_err(|_| format!("no memory for a restart piece ({} KiB)", n / 1024))?;
            p.resize(n, 0);
            f.seek(SeekFrom::Start((s.off + done) as u64)).map_err(rd)?;
            f.read_exact(&mut p).map_err(rd)?;
            if s.text {
                // the Mission 116 identity check, piece by piece (64 KiB reads of the running program)
                let mut k = 0usize;
                while k < n {
                    let m = (n - k).min(64 << 10);
                    let at = s.addr + done + k as u32;
                    let live = mem(at, m);
                    if live.len() != m {
                        return Err("short read of the running program".into());
                    }
                    if p[k..k + m] != live[..] {
                        for (i, (a, b)) in p[k..k + m].iter().zip(live.iter()).enumerate() {
                            let addr = at + i as u32;
                            if a != b && !(skip_lo..skip_hi).contains(&addr) {
                                return Err(format!("boot.dol on the SD card differs from the running SWFii at {addr:08x}"));
                            }
                        }
                    }
                    k += m;
                }
                text_checked += n;
            } else {
                copies.push(Copy { dst: s.addr + done, data: p });
            }
            done += n as u32;
        }
    }
    Ok((copies, text_checked))
}

/// Mission 124 (C5): `prepare` without any large block. boot.dol is read section by section in pieces of at most PIECE
/// bytes (each allocated fallibly). Text pieces are compared with the running program (as Mission 116 did) and, being
/// identical, need no copy: the loader leaves the code in place, apart from libogc's argv structure at entry + 8 (one
/// 24-byte copy). Every data section is copied in full from its pieces (data can change after this check, so it is
/// never skipped). For beta 1.23: 2.5 MiB in 256 KiB pieces instead of 2 x 11.1 MiB blocks. The loader is unchanged.
pub fn prepare_pieces(dol_path: &str, argv0: &str, h: &Handoff, mem: &dyn Fn(u32, usize) -> Vec<u8>) -> Result<String, String> {
    use std::io::Read;
    let rd = |e: std::io::Error| format!("cannot read {dol_path}: {e}");
    let mut f = std::fs::File::open(dol_path).map_err(rd)?;
    let file_len = f.metadata().map_err(rd)?.len() as usize;
    let mut head = [0u8; 0x100];
    f.read_exact(&mut head).map_err(rd)?;
    let d = parse_dol_head(&head, file_len)?;
    let (mut copies, text_checked) = read_copies(&mut f, &d, mem).map_err(|e| e.replace("{path}", dol_path))?;
    drop(f);
    let argv1 = h.encode();
    let mut cmd = Vec::new();
    cmd.extend_from_slice(argv0.as_bytes());
    cmd.push(0);
    cmd.extend_from_slice(argv1.as_bytes());
    cmd.push(0);
    let l = layout_header(copies.len() + 2, cmd.len());
    let mut buf: Vec<u8> = Vec::new();
    buf.try_reserve_exact(l.total + 32).map_err(|_| format!("no memory for the restart buffer ({} KiB)", (l.total + 32) / 1024))?;
    buf.resize(l.total + 32, 0);
    let addr = buf.as_ptr() as usize as u32;
    let off = (addr.wrapping_add(31) & !31).wrapping_sub(addr) as usize;
    let base = addr + off as u32;
    let total = l.total;
    // the argv structure for the new process (the only change to the code area)
    copies.push(Copy { dst: d.entry + 8, data: argv_words(base + l.cmd as u32, cmd.len() as u32) });
    let addrs: Vec<u32> = copies.iter().map(|c| c.data.as_ptr() as usize as u32).collect();
    fill_plan_copies(&mut buf[off..off + total], base, &d, &l, &copies, &|i| addrs[i], &cmd)?;
    let pieces: Vec<Vec<u8>> = copies.into_iter().map(|c| c.data).collect();
    flush_pieces(&pieces);
    let note = format!("{} sections, {} KiB; code {} KiB in place (identical), data in {} pieces ({} KiB), entry {:08x} (Mission 124)",
        d.sections.len(), image_kib(&d), text_checked / 1024, pieces.len() - 1, pieces.iter().map(|p| p.len()).sum::<usize>() / 1024, d.entry);
    *PLAN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Plan { buf, off, layout: l, pieces });
    crate::m145d::restart_state("pending"); // Mission 145 (I)
    Ok(note)
}

/// Mission 124: writes the pieces' cache lines to memory (host.c flushes the header buffer itself).
#[cfg(target_os = "rvl-ios")]
fn flush_pieces(pieces: &[Vec<u8>]) {
    unsafe extern "C" {
        fn wiiflash_m124_dcflush(p: *mut core::ffi::c_void, len: u32);
    }
    for p in pieces {
        unsafe { wiiflash_m124_dcflush(p.as_ptr() as *mut core::ffi::c_void, p.len() as u32) };
    }
}
#[cfg(not(target_os = "rvl-ios"))]
fn flush_pieces(_: &[Vec<u8>]) {}

/// Mission 124 (C2): the prepared plan's image pieces and their total (0, 0 = none or the one-buffer plan).
pub fn plan_pieces() -> (usize, usize) {
    let g = PLAN.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref().map(|p| (p.pieces.len(), p.pieces.iter().map(|x| x.len()).sum())).unwrap_or((0, 0))
}

fn image_kib(d: &Dol) -> u32 {
    d.sections.iter().map(|s| s.size).sum::<u32>() / 1024
}

/// Mission 139 (D4): a restart plan is prepared (the hand-off follows).
pub fn planned() -> bool {
    PLAN.lock().map(|g| g.is_some()).unwrap_or(false)
}

/// Drops a prepared plan (the restart was not performed).
pub fn cancel() {
    let had = PLAN.lock().map(|g| g.is_some()).unwrap_or(false);
    *PLAN.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if had {
        crate::m145d::restart_state("complete"); // Mission 145 (I): the restart was not made
    }
}

/// For host.c: out = [plan base, plan bytes, stub slot address, command line address]. 1 = a restart is prepared.
/// The plan stays allocated for good (the process is about to be replaced).
#[unsafe(no_mangle)]
pub extern "C" fn wiiflash_m116_plan(out: *mut u32) -> u32 {
    let g = PLAN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = g.as_ref() else { return 0 };
    let base = p.buf.as_ptr() as usize as u32 + p.off as u32;
    unsafe {
        *out.add(0) = base;
        *out.add(1) = p.layout.total as u32;
        *out.add(2) = base + p.layout.stub as u32;
        *out.add(3) = base + p.layout.cmd as u32;
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dol() -> Vec<u8> {
        let mut b = vec![0u8; 0x100 + 0x40 + 0x20];
        let set = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_be_bytes());
        set(&mut b, 0x00, 0x100); // text 0 offset
        set(&mut b, 0x48, 0x8000_3f00); // text 0 address
        set(&mut b, 0x90, 0x40); // text 0 size
        set(&mut b, 0x1C, 0x140); // data 0 offset
        set(&mut b, 0x64, 0x8000_4000);
        set(&mut b, 0xAC, 0x20);
        set(&mut b, 0xD8, 0x8000_4020);
        set(&mut b, 0xDC, 0x100);
        set(&mut b, 0xE0, 0x8000_3f00);
        for i in 0..0x60 {
            b[0x100 + i] = i as u8;
        }
        b
    }

    #[test]
    fn m124_handoff_fits_host_buffer() {
        let rec = "0.1.2.bc68.e12.23b4.0.3c.cf03.cf03.3f.2";
        let h = Handoff { n: 7, t0: u64::MAX, sel: Some("x".repeat(120)), msg: Some("m".repeat(400)), pm: Some(vec![rec; 6].join("_")),
            ..Handoff::default() };
        let e = h.encode();
        assert!(e.len() <= HANDOFF_MAX, "{}", e.len());
        let d = Handoff::decode(&e).expect("decodes");
        assert_eq!(d.n, 7);
        assert_eq!(d.sel, h.sel);
        if let Some(pm) = &d.pm {
            assert!(pm.split('_').all(|r| r == rec), "{pm}");
        }
        assert!(d.msg.as_ref().is_some_and(|m| !m.is_empty() && h.msg.as_ref().unwrap().starts_with(m.as_str())));
        // multi-byte message characters are never split
        let h3 = Handoff { sel: Some("y".repeat(100)), msg: Some("é".repeat(300)), ..Handoff::default() };
        let e3 = h3.encode();
        assert!(e3.len() <= HANDOFF_MAX);
        assert!(Handoff::decode(&e3).unwrap().msg.unwrap().chars().all(|c| c == 'é'));
        // an absurdly long name is left out rather than cutting the hand-off
        let h4 = Handoff { sel: Some("z".repeat(400)), ..Handoff::default() };
        assert!(h4.encode().len() <= HANDOFF_MAX);
        assert_eq!(Handoff::decode(&h4.encode()).unwrap().sel, None);
        let h2 = Handoff { pm: Some(vec![rec; 6].join("_")), ..Handoff::default() };
        assert_eq!(Handoff::decode(&h2.encode()).unwrap().pm, h2.pm);
    }

    #[test]
    fn handoff_roundtrip() {
        let h = Handoff { n: 3, t0: 123456789012, sel: Some("Run 3; x=y.swf".into()), classic: true, glyph_aa: 0xC0, edge_aa: 7,
            adaptive: true, hw_aa: true, aa_preset: 2, mute: true, right_first: false, auto_osk: true, cpu: false,
            msg: Some("Closed SM63 (é)".into()), rc: 1, gxr_off: true, gxw_off: false, txt: true, pm: Some("5.1.2.bc68_8.1.2.10".into()), go: true, rg: false, ho: Some("0".repeat(2 * HO_NAMES.len())) };
        let s = h.encode();
        assert!(s.contains(" go=1")); // Mission 141 (A4)
        assert!(!Handoff { go: false, ..h.clone() }.encode().contains("go="));
        // Mission 155 (I1)
        let rg = Handoff { rg: true, ..h.clone() };
        assert_eq!(Handoff::decode(&rg.encode()), Some(rg));
        assert!(!Handoff { rg: false, ..h.clone() }.encode().contains("rg="));
        // Mission 152 (C2): the digits host.c overwrites are there, two per step, before the variable-length fields
        let e = h.encode();
        let at = e.find(" ho=").expect("reserved step digits") + 4;
        assert!(e[at..].starts_with(&"0".repeat(2 * HO_NAMES.len())) && !e[at + 2 * HO_NAMES.len()..].starts_with('0'));
        assert_eq!(Handoff::decode(&e.replace("ho=000000", "ho=01feff")).unwrap().ho.unwrap(), format!("01feff{}", "0".repeat(16)));
        let (t, bad) = handoff_steps_text("01fdff0000fe0000000000");
        assert!(bad == 1 && t.starts_with("network 20 ms, USB keyboard >= 5060 ms, Wii Remotes DID NOT RETURN") && t.contains("SD device left out") && t.ends_with("IOS reload 0 ms, IOS check 0 ms, IOS close 0 ms"), "{t}");
        assert!(!s.contains(';'));
        assert_eq!(Handoff::decode(&s), Some(h.clone()));
        assert_eq!(Handoff::decode("something else"), None);
        assert_eq!(Handoff::decode("swfii-m116 n=1"), None); // no version
        // Mission 117 (M6): a game folder entry's selection (folder/main path, spaces, non-ASCII) survives the restart
        for sel in ["mf117_as2/main_as2.swf", "My Game/bin/game.swf", "\u{6e38}\u{620f}/main.swf"] {
            let h2 = Handoff { sel: Some(sel.into()), ..h.clone() };
            let e = h2.encode();
            assert!(!e.contains(sel), "sel is encoded, not raw: {e}");
            assert_eq!(Handoff::decode(&e).and_then(|d| d.sel), Some(sel.to_string()));
        }
    }

    #[test]
    fn dol_parse_and_plan() {
        let b = dol();
        let d = parse_dol(&b).unwrap();
        assert_eq!(d.sections.len(), 2);
        assert_eq!(d.entry, 0x8000_3f00);
        let l = layout(&d, 40, b.len());
        let mut buf = vec![0u8; l.total];
        buf[l.image..].copy_from_slice(&b);
        // overlapping the sections: refused
        assert!(fill_plan(&mut buf, 0x8000_3f80, &d, &l, "sd:/apps/x/boot.dol", "a").is_err());
        // overlapping the stub area: refused
        assert!(fill_plan(&mut buf, 0x8000_1000, &d, &l, "sd:/apps/x/boot.dol", "a").is_err());
        let base = 0x8100_0000;
        fill_plan(&mut buf, base, &d, &l, "sd:/apps/x/boot.dol", "swfii-m116 v=1").unwrap();
        assert_eq!(be(&buf, 0), 3);
        assert_eq!(be(&buf, 16), 0x8000_3f00);
        assert_eq!(be(&buf, 20), base + l.image as u32 + 0x100);
        assert_eq!(be(&buf, 16 + 24), STUB_ADDR);
        let argv = l.image + 0x100 + 8;
        assert_eq!(be(&buf, argv), ARGV_MAGIC);
        assert_eq!(be(&buf, argv + 4), base + l.cmd as u32);
        let n = be(&buf, argv + 8) as usize;
        assert_eq!(&buf[l.cmd..l.cmd + n], b"sd:/apps/x/boot.dol\0swfii-m116 v=1\0");
    }

    #[test]
    fn dol_rejects() {
        let mut b = dol();
        b[0xE0..0xE4].copy_from_slice(&0x8000_4000u32.to_be_bytes()); // entry in a data section
        assert!(parse_dol(&b).is_err());
        let mut b = dol();
        b[0x48..0x4C].copy_from_slice(&0x8000_1000u32.to_be_bytes()); // below the OS area
        assert!(parse_dol(&b).is_err());
        assert!(parse_dol(&[0u8; 10]).is_err());
    }

    #[test]
    fn identity_skips_argv() {
        let b = dol();
        let d = parse_dol(&b).unwrap();
        let mut live = b[0x100..0x140].to_vec();
        live[8] = 0x5f; // argv structure written by the loader: ignored
        let l2 = live.clone();
        assert!(text_identical(&b, &d, &move |a, n| l2[(a - 0x8000_3f00) as usize..][..n].to_vec()).is_ok());
        live[0] ^= 1;
        assert!(text_identical(&b, &d, &move |a, n| live[(a - 0x8000_3f00) as usize..][..n].to_vec()).is_err());
    }

    /// Mission 124 (C5): a DOL with a 0x40100-byte text section (two text pieces) and a 0x60004-byte data section
    /// (pieces of 256 KiB + a partial one); the code is left in place, data is copied in pieces, argv is patched, and a
    /// simulated loader run gives exactly the image with the new argv structure.
    fn big_dol() -> Vec<u8> {
        let (tsz, dsz) = (0x40100usize, 0x60004usize);
        let mut b = vec![0u8; 0x100 + tsz + dsz];
        let set = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_be_bytes());
        set(&mut b, 0x00, 0x100);
        set(&mut b, 0x48, 0x8000_3f00);
        set(&mut b, 0x90, tsz as u32);
        set(&mut b, 0x1C, (0x100 + tsz) as u32);
        set(&mut b, 0x64, 0x8010_0000);
        set(&mut b, 0xAC, dsz as u32);
        set(&mut b, 0xD8, 0x8020_0000);
        set(&mut b, 0xDC, 0x1000);
        set(&mut b, 0xE0, 0x8000_3f00);
        for (k, x) in b[0x100..].iter_mut().enumerate() {
            *x = (k * 7 + 3) as u8;
        }
        b
    }

    #[test]
    fn m124_pieces_plan_and_simulated_loader() {
        let b = big_dol();
        let d = parse_dol_head(&b[..0x100], b.len()).unwrap();
        let text = b[0x100..0x100 + 0x40100].to_vec();
        // the running program: same code, an old argv structure at entry + 8
        let mut live = text.clone();
        live[8..32].copy_from_slice(&[0xAA; 24]);
        let lv = live.clone();
        let mem = move |a: u32, n: usize| lv[(a - 0x8000_3f00) as usize..][..n].to_vec();
        let (mut copies, checked) = read_copies(&mut std::io::Cursor::new(&b), &d, &mem).unwrap();
        assert_eq!(checked, 0x40100);
        assert_eq!(copies.len(), 2, "data only: 256 KiB + the rest");
        assert_eq!(copies[0].data.len(), PIECE);
        assert_eq!(copies[1].data.len(), 0x60004 - PIECE);
        assert_eq!(copies[1].dst, 0x8010_0000 + PIECE as u32);
        let cmd = b"sd:/apps/x/boot.dol\0swfii-m116 v=1\0".to_vec();
        let l = layout_header(copies.len() + 2, cmd.len());
        let base = 0x9100_0000u32;
        copies.push(Copy { dst: d.entry + 8, data: argv_words(base + l.cmd as u32, cmd.len() as u32) });
        let src = |i: usize| 0x9200_0000u32 + (i as u32) * 0x10_0000;
        let mut buf = vec![0u8; l.total];
        fill_plan_copies(&mut buf, base, &d, &l, &copies, &src, &cmd).unwrap();
        assert_eq!(be(&buf, 0) as usize, copies.len() + 1);
        // simulated loader: memory = running code + garbage data; apply every entry but the stub
        let mut m_text = live.clone();
        let mut m_data = vec![0x55u8; 0x60004];
        for k in 0..copies.len() {
            let (dst, s_, len) = (be(&buf, 16 + k * 12), be(&buf, 20 + k * 12), be(&buf, 24 + k * 12) as usize);
            let ci = ((s_ - 0x9200_0000) / 0x10_0000) as usize;
            let data = &copies[ci].data[..len];
            if dst >= 0x8010_0000 {
                m_data[(dst - 0x8010_0000) as usize..][..len].copy_from_slice(data);
            } else {
                m_text[(dst - 0x8000_3f00) as usize..][..len].copy_from_slice(data);
            }
        }
        assert_eq!(be(&buf, 16 + copies.len() * 12), STUB_ADDR);
        let mut want_text = text.clone();
        want_text[8..32].copy_from_slice(&argv_words(base + l.cmd as u32, cmd.len() as u32));
        assert_eq!(m_text, want_text);
        assert_eq!(&m_data[..], &b[0x100 + 0x40100..]);
        assert_eq!(&buf[l.cmd..l.cmd + cmd.len()], &cmd[..]);
        // a piece inside a range the loader writes is refused
        let bad = |i: usize| if i == 0 { 0x8010_0000 } else { src(i) };
        assert!(fill_plan_copies(&mut buf, base, &d, &l, &copies, &bad, &cmd).is_err());
    }

    #[test]
    fn m124_pieces_refuse_changed_code() {
        let b = big_dol();
        let d = parse_dol_head(&b[..0x100], b.len()).unwrap();
        let mut live = b[0x100..0x100 + 0x40100].to_vec();
        live[0x40000] ^= 1; // in the second text piece
        let mem = move |a: u32, n: usize| live[(a - 0x8000_3f00) as usize..][..n].to_vec();
        let e = read_copies(&mut std::io::Cursor::new(&b), &d, &mem).err().unwrap();
        assert!(e.contains("differs"), "{e}");
    }
}

/// Mission 142 (A2): make PLAN's lock at boot (see m142::prewarm).
pub(crate) fn m142_prewarm() {
    drop(PLAN.lock());
}
