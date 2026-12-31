//! Mission 155.1 (H1): "Export Diagnostic Bundle" (HOME > Diagnostics, and Settings > Developer Settings in the game
//! list): every diagnostic file SWFii keeps on the card, copied into ONE text file, `SD:/SWFii_Diagnostic_Bundle.txt`
//! (`_2`, `_3` ... when it exists: an earlier bundle is never overwritten).
//!
//! Only on request, never automatic. The originals are opened for reading only. The copy goes through one small buffer
//! (8 KiB, or 512 bytes on the stack when even that is refused), so it works with a full heap; no file is held in memory.
//! Contents are copied byte for byte. A file over its limit keeps its newest part (logs) or its beginning (reports), and
//! the section says which bytes are left out. Missing files are listed as unavailable. Nothing else is read: no saves,
//! no games, no browser or controller settings. The bundle is written as `.part` and renamed when complete, so a file
//! with the final name always ends with "END OF BUNDLE".
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

pub const NAME: &str = "SWFii_Diagnostic_Bundle";
/// Newest `export N.txt` files taken.
pub const EXPORTS: usize = 8;
pub const TOTAL_MAX: u64 = 3 << 20;
const BUF: usize = 8 << 10;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Keep {
    /// the end of the file (logs)
    Tail,
    /// the beginning (reports)
    Head,
}

#[derive(Debug, Default, PartialEq)]
pub struct Done {
    pub path: String,
    pub files: usize,
    pub missing: usize,
    pub unreadable: usize,
    pub cut: usize,
    pub bytes: u64,
}
impl Done {
    pub fn text(&self) -> String {
        let mut s = format!("Saved {}: {} files, {} KiB", self.path.replacen("sd:", "SD:", 1), self.files, self.bytes.div_ceil(1024));
        if self.cut > 0 {
            s += &format!(", {} shortened", self.cut);
        }
        if self.unreadable > 0 {
            s += &format!(", {} NOT readable", self.unreadable);
        }
        s
    }
}

fn names(dir: &str, want: impl Fn(&str) -> bool) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<String> = rd.flatten().take(4000).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| want(n)).collect();
    v.sort();
    v
}

/// Copies `path` into `w` with its section borders. Err = the bundle itself cannot be written.
fn section(w: &mut File, title: &str, path: &str, limit: u64, keep: Keep, buf: &mut [u8], d: &mut Done) -> std::io::Result<()> {
    let limit = limit.min(TOTAL_MAX.saturating_sub(d.bytes));
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            d.missing += 1;
            return writeln!(w, "\n===== UNAVAILABLE: {title} (no such file) =====");
        }
        Err(e) => {
            d.unreadable += 1;
            return writeln!(w, "\n===== UNAVAILABLE: {title} (cannot be opened: {e}) =====");
        }
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let n = len.min(limit);
    let from = if keep == Keep::Tail { len - n } else { 0 };
    writeln!(w, "\n===== BEGIN FILE: {title} ({len} bytes) =====")?;
    if n < len {
        d.cut += 1;
        writeln!(w, "[bundle: shortened; bytes {from}..{} of {len} follow, {} bytes left out {}]", from + n, len - n,
            if keep == Keep::Tail { "before them" } else { "after them" })?;
    }
    let mut left = n;
    let mut bad = f.seek(SeekFrom::Start(from)).err();
    let mut last = b'\n';
    while left > 0 && bad.is_none() {
        let k = (buf.len() as u64).min(left) as usize;
        match f.read(&mut buf[..k]) {
            Ok(0) => bad = Some(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(k) => {
                w.write_all(&buf[..k])?;
                last = buf[k - 1];
                left -= k as u64;
                d.bytes += k as u64;
            }
            Err(e) => bad = Some(e),
        }
    }
    if last != b'\n' {
        writeln!(w)?;
    }
    if let Some(e) = bad {
        d.unreadable += 1;
        writeln!(w, "[bundle: reading stopped {left} bytes early: {e}]")?;
    } else {
        d.files += 1;
    }
    writeln!(w, "===== END FILE: {title} =====")
}

enum Item {
    File(String, u64, Keep),
    Note(String),
}

/// Everything a bundle holds, in its order.
fn plan(root: &str) -> Vec<Item> {
    let dg = format!("{root}/wiiflash/diagnostics");
    let mut v = Vec::new();
    for (rel, kib, keep) in [
        ("wiiflash/config/developer-settings.txt", 32u64, Keep::Head),
        ("wiiflash/config/restart-state.txt", 4, Keep::Tail),
        ("wiiflash/restart-log.txt", 192, Keep::Tail),
        ("wiiflash/diagnostics/session-log.txt", 128, Keep::Tail),
        ("wiiflash/diagnostics/session-log-old.txt", 128, Keep::Tail),
        ("wiiflash/diagnostics/checkpoint-a.txt", 32, Keep::Head),
        ("wiiflash/diagnostics/checkpoint-b.txt", 32, Keep::Head),
    ] {
        v.push(Item::File(rel.into(), kib << 10, keep));
    }
    for (what, prefix, limit) in [("failed restart reports", "restart-failed-", 64u64), ("interrupted-session reports", "interrupted-", 32), ("crash reports", "crash-", 32)] {
        let mut f = names(&dg, |n| n.to_ascii_lowercase().starts_with(prefix) && n.to_ascii_lowercase().ends_with(".txt"));
        if f.is_empty() {
            v.push(Item::Note(format!("===== UNAVAILABLE: {what} (none on the card) =====")));
        }
        let skip = f.len().saturating_sub(12);
        v.extend(f.drain(skip..).map(|n| Item::File(format!("wiiflash/diagnostics/{n}"), limit << 10, Keep::Head)));
    }
    v.push(Item::File("wiiflash/load-log.txt".into(), 48 << 10, Keep::Tail));
    v.push(Item::File("wiiflash/folders-log.txt".into(), 48 << 10, Keep::Tail));
    // the newest measurement exports, oldest of them first
    let mut ex: Vec<(u32, String)> = names(&format!("{root}/"), |n| crate::recorder::export_number(n).is_some())
        .into_iter().filter_map(|n| crate::recorder::export_number(&n).map(|k| (k, n))).collect();
    ex.sort();
    let skip = ex.len().saturating_sub(EXPORTS);
    if skip > 0 {
        v.push(Item::Note(format!("[bundle: {} older export files left out: {} to {}]", skip, ex[0].1, ex[skip - 1].1)));
    }
    if ex.is_empty() {
        v.push(Item::Note("===== UNAVAILABLE: export N.txt (no measurement or recording on the card) =====".into()));
    }
    v.extend(ex.drain(skip..).map(|(_, n)| Item::File(n, 256 << 10, Keep::Head)));
    v
}

/// The version after the last `beta ` or `b` + digit of `t` ("1.55.2"), and the build stamp after `#` when there is one.
fn build_in(t: &str) -> Option<String> {
    let at = t.rfind("beta 1.").map(|i| i + 5).or_else(|| t.rfind("b1.").map(|i| i + 1))?;
    let r = &t[at..];
    let v = r.split(|c: char| !(c.is_ascii_digit() || c == '.')).next()?.trim_end_matches('.');
    let line = r.lines().next().unwrap_or("");
    let stamp = line.split('#').nth(1).map(|s| s.split(|c: char| !(c.is_ascii_digit() || c == '.')).next().unwrap_or("")).filter(|s| s.len() == 9);
    Some(stamp.map_or(v.to_string(), |s| format!("{v} #{s}")))
}
fn game_in(t: &str) -> Option<&str> {
    let r = t.split("SWF file:").nth(1).or_else(|| t.split("| game ").nth(1))?;
    r.lines().next().map(|l| l.split('|').next().unwrap_or("").trim()).filter(|s| !s.is_empty())
}

/// Mission 156 (L1): one line per file, so a bundle shows at once which files belong to the running build, which game each
/// report is about and what is missing. Read from the files' first bytes (logs: also their last ones).
fn manifest(w: &mut File, root: &str, plan: &[Item], buf: &mut [u8]) -> std::io::Result<()> {
    let now = crate::recorder::BUILD_ID;
    let now = build_in(now).unwrap_or_default();
    let ver = now.split(' ').next().unwrap_or("");
    writeln!(w, "===== MANIFEST =====\nRunning build: {now} #{} | file | bytes | written by | game", crate::recorder::BUILD_STAMP)?;
    let (mut missing, mut old) = (0, 0);
    for p in plan {
        let Item::File(rel, _, keep) = p else { continue };
        let Ok(mut f) = File::open(format!("{root}/{rel}")) else {
            missing += 1;
            writeln!(w, "MISSING | {rel}")?;
            continue;
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if *keep == Keep::Tail && len > buf.len() as u64 {
            let _ = f.seek(SeekFrom::End(-(buf.len() as i64)));
        }
        let mut n = 0;
        while n < buf.len() {
            match f.read(&mut buf[n..]) {
                Ok(k) if k > 0 => n += k,
                _ => break,
            }
        }
        // (cut inside a character or raw bytes: up to the first bad byte)
        let mut a = 0;
        while a < n && buf[a] & 0xc0 == 0x80 {
            a += 1;
        }
        let t = match std::str::from_utf8(&buf[a..n]) {
            Ok(t) => t,
            Err(e) => std::str::from_utf8(&buf[a..a + e.valid_up_to()]).unwrap_or(""),
        };
        // a report names its build once near the top; of a log the newest line counts
        let build = if *keep == Keep::Tail { build_in(t) } else { t.lines().find_map(build_in) };
        let mine = build.as_deref().is_some_and(|b| b.split(' ').next() == Some(ver));
        old += (build.is_some() && !mine) as u32;
        writeln!(w, "{} | {rel} | {len} | {} | {}", if mine { "THIS BUILD" } else if build.is_some() { "EARLIER BUILD" } else { "BUILD NOT NAMED" },
            build.as_deref().unwrap_or("-"), if *keep == Keep::Head { game_in(t).unwrap_or("-") } else { "log" })?;
    }
    if !plan.iter().any(|p| matches!(p, Item::File(r, ..) if r.contains("/crash-"))) {
        writeln!(w, "No crash report on the card (after a FATAL screen that could not save one, the newest interrupted-session report or checkpoint is the evidence).")?;
    }
    writeln!(w, "Missing files {missing}, files last written by another build {old}\n===== END OF MANIFEST =====")
}

/// Writes the bundle for the card at `root` ("sd:"). `head` = what this process knows now (build, settings, memory).
pub fn write_in(root: &str, head: &dyn Fn(&mut dyn Write) -> std::io::Result<()>) -> Result<Done, String> {
    let mut small = [0u8; 512];
    let mut big: Vec<u8> = Vec::new();
    if big.try_reserve_exact(BUF).is_ok() {
        big.resize(BUF, 0);
    }
    let buf: &mut [u8] = if big.is_empty() { &mut small } else { &mut big };
    let out = (1..100).map(|k| if k == 1 { format!("{root}/{NAME}.txt") } else { format!("{root}/{NAME}_{k}.txt") })
        .find(|p| matches!(std::fs::metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound))
        .ok_or("the SD card is not available, or it already holds 99 bundles")?;
    let part = format!("{root}/{NAME}.part");
    let mut d = Done { path: out.clone(), ..Done::default() };
    let r = (|| -> std::io::Result<()> {
        let mut w = File::create(&part)?;
        writeln!(w, "SWFii diagnostic bundle\nFiles are copied unchanged between BEGIN FILE and END FILE lines; lines starting with [bundle: are from the exporter.\n\
                     The files can come from different builds and sessions: each one names its own.\n")?;
        head(&mut w)?;
        let plan = plan(root);
        manifest(&mut w, root, &plan, buf)?; // Mission 156 (L1)
        for p in &plan {
            match p {
                Item::File(rel, limit, keep) => section(&mut w, rel, &format!("{root}/{rel}"), *limit, *keep, buf, &mut d)?,
                Item::Note(n) => writeln!(w, "\n{n}")?,
            }
        }
        writeln!(w, "\nEND OF BUNDLE: {} files, {} shortened, {} unavailable, {} not readable, {} bytes copied", d.files, d.cut, d.missing, d.unreadable, d.bytes)?;
        w.flush()?;
        w.sync_all()
    })();
    let r = r.and_then(|()| std::fs::rename(&part, &out));
    if let Err(e) = r {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{e}"));
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn card(tag: &str) -> String {
        let d = std::env::temp_dir().join(format!("m1551-bundle-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(d.join("wiiflash/diagnostics")).unwrap();
        std::fs::create_dir_all(d.join("wiiflash/config")).unwrap();
        d.to_string_lossy().replace('\\', "/")
    }
    #[test]
    fn m1551_bundle() {
        let r = card("a");
        let put = |n: &str, b: &[u8]| std::fs::write(format!("{r}/{n}"), b).unwrap();
        put("wiiflash/diagnostics/session-log.txt", b"line 1\nline 2 no newline");
        let long: Vec<u8> = (0..40_000u32).flat_map(|i| format!("{i:06}\n").into_bytes()).collect();
        put("wiiflash/restart-log.txt", &long);
        put("wiiflash/diagnostics/crash-1.txt", b"FATAL \xff\x00 raw\n");
        put("wiiflash/config/browser.txt", b"theme = SECRET-CHOICE\n");
        put("wiiflash/save.sol", b"SAVEDATA");
        for i in 1..=10 { put(&format!("export {i}.txt"), format!("export body {i}.\nSWF file: SD:g{i}.swf\nbeta 1.20 #1201.0101 \n").as_bytes()); }
        put("export 11.txt.bak", b"NOT AN EXPORT");
        let d = write_in(&r, &|w| writeln!(w, "HEAD")).unwrap();
        let b = std::fs::read(&d.path).unwrap();
        let has = |s: &[u8]| b.windows(s.len()).any(|x| x == s);
        assert!(has(b"MISSING | wiiflash/diagnostics/checkpoint-a.txt") && has(b"EARLIER BUILD | export 3.txt | 57 | 1.20 #1201.0101 | SD:g3.swf\n"));
        assert!(has(b"BUILD NOT NAMED | wiiflash/diagnostics/crash-1.txt") && !has(b"No crash report on the card"));
        assert!(has(b"HEAD") && has(b"line 2 no newline\n===== END FILE") && has(b"FATAL \xff\x00 raw\n"));
        assert!(has(b"UNAVAILABLE: wiiflash/diagnostics/checkpoint-a.txt") && has(b"UNAVAILABLE: interrupted-session reports"));
        assert!(has(b"039999\n") && !has(b"\n000000\n") && has(b"bytes 83392..280000 of 280000 follow, 83392 bytes left out before them"));
        assert!(!has(b"SECRET-CHOICE") && !has(b"SAVEDATA") && !has(b"NOT AN EXPORT"));
        assert!(has(b"export body 10.") && has(b"export body 3.") && !has(b"export body 2.") && has(b"export 1.txt to export 2.txt"));
        assert!(b.ends_with(b"bytes copied\n") && d.cut == 1 && d.unreadable == 0 && d.files == 11, "{d:?}");
        // a second one never replaces the first; the originals are unchanged
        let d2 = write_in(&r, &|_| Ok(())).unwrap();
        assert!(d2.path.ends_with("_2.txt") && std::fs::read(&d.path).unwrap() == b);
        assert_eq!(std::fs::read(format!("{r}/wiiflash/restart-log.txt")).unwrap(), long);
        assert!(!std::path::Path::new(&format!("{r}/{NAME}.part")).exists());
        // no card: an error, nothing left behind
        assert!(write_in(&format!("{r}/nowhere"), &|_| Ok(())).is_err());
        // a write that fails half way: no bundle under the final name
        assert!(write_in(&r, &|_| Err(std::io::ErrorKind::StorageFull.into())).is_err());
        assert!(!std::path::Path::new(&format!("{r}/{NAME}_3.txt")).exists() && !std::path::Path::new(&format!("{r}/{NAME}.part")).exists());
        std::fs::remove_dir_all(&r).unwrap();
    }
}
