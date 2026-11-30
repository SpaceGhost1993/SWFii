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
        if let Some(x) = &self.sel {
            s += &format!(" sel={}", hex(x));
        }
        if let Some(x) = &self.msg {
            // bounded: the command line also carries argv[0]
            let m: String = x.chars().take(160).collect();
            s += &format!(" msg={}", hex(&m));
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
                "rc" => h.rc = n()? as u32,
                "gxr" => h.gxr_off = n()? == 0,
                "gxw" => h.gxw_off = n()? == 0,
                "txt" => h.txt = n()? != 0,
                _ => {} // newer keys are ignored
            }
        }
        version.then_some(h)
    }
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
    if b.len() < 0x100 {
        return Err(format!("boot.dol too short ({} bytes)", b.len()));
    }
    let mut sections = Vec::new();
    for i in 0..18 {
        let off = be(b, i * 4);
        let addr = be(b, 0x48 + i * 4);
        let size = be(b, 0x90 + i * 4);
        if size == 0 {
            continue;
        }
        if off < 0x100 || off as u64 + size as u64 > b.len() as u64 {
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

/// The prepared restart, handed to host.c (never freed: the process ends).
struct Plan {
    buf: Vec<u8>,
    off: usize,
    layout: Layout,
}
static PLAN: Mutex<Option<Plan>> = Mutex::new(None);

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
    *PLAN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Plan { buf, off, layout: l });
    Ok(note)
}

fn image_kib(d: &Dol) -> u32 {
    d.sections.iter().map(|s| s.size).sum::<u32>() / 1024
}

/// Drops a prepared plan (the restart was not performed).
pub fn cancel() {
    *PLAN.lock().unwrap_or_else(|e| e.into_inner()) = None;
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
    fn handoff_roundtrip() {
        let h = Handoff { n: 3, t0: 123456789012, sel: Some("Run 3; x=y.swf".into()), classic: true, glyph_aa: 0xC0, edge_aa: 7,
            adaptive: true, hw_aa: true, aa_preset: 2, mute: true, right_first: false, auto_osk: true, cpu: false,
            msg: Some("Closed SM63 (é)".into()), rc: 1, gxr_off: true, gxw_off: false, txt: true };
        let s = h.encode();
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
}
