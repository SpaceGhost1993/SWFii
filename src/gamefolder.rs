//! Mission 117 (M5/M3): game folders. A folder in the games folder that holds a valid `swfii.txt` is ONE game in the
//! list (its main SWF); its other SWFs are not listed. Without swfii.txt a folder is not listed at all (as before).
//!
//! swfii.txt (UTF-8 text, at most 4 KiB; `#` starts a comment line; keys are not case-sensitive):
//!   main = Game.swf                                   required: the SWF to start (a file in this folder or below it)
//!   title = My Game                                   optional: the name shown in the list (default: the folder name)
//!   base_url = http://www.example.com/games/mygame/   optional: the address the game believes it was loaded from
//! base_url is for sitelocked games: the movie reports <base_url><main file> (or base_url itself when it ends in .swf)
//! as its URL (_url, loaderInfo.url). Loads below that address are served from this folder (src/navigator.rs M2);
//! nothing is ever fetched from the network.
//! An invalid swfii.txt (no main, main missing, not a .swf, "..") leaves the folder as before and the reason is logged.
//! Switch: m117-swfii-off.txt (or m117-off.txt) = folders are ignored again.
use std::path::{Path, PathBuf};

pub const FILE: &str = "swfii.txt";
pub const MAX_BYTES: u64 = 4096;
pub const MAX_TITLE: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderGame {
    /// the game folder
    pub dir: PathBuf,
    /// the folder's own name
    pub folder: String,
    /// main SWF relative to the folder, '/'-separated (a part whose case differs is replaced by the name on the card)
    pub main: String,
    pub title: Option<String>,
    /// the URL the movie reports (from base_url), if any
    pub spoof_url: Option<String>,
    /// remarks (ignored keys or values) for the log
    pub notes: Vec<String>,
    /// Mission 118: the folder as listed in the games folder (differs from `dir` for a wrapper folder)
    pub top: PathBuf,
    /// Mission 118: how the folder became a game
    pub kind: Kind,
    /// Mission 118 (Kind::Multi): the top-level .swf files the start file is chosen from
    pub choices: Vec<String>,
}

/// Mission 118: how a folder became a game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// swfii.txt (Mission 117)
    Swfii,
    /// exactly one top-level .swf
    Single,
    /// several top-level .swf files plus other game files: the start file is chosen once (`main` empty until then)
    Multi,
}

impl FolderGame {
    pub fn main_path(&self) -> PathBuf {
        let mut p = self.dir.clone();
        for s in self.main.split('/') {
            p.push(s);
        }
        p
    }
    /// List label: the title, else the folder name.
    pub fn label(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.folder)
    }
    /// Mission 118: several .swf files and no start file chosen yet.
    pub fn needs_pick(&self) -> bool {
        self.kind == Kind::Multi && self.main.is_empty()
    }
    /// Mission 118: the same game with `main` as its start file.
    pub fn with_main(&self, main: &str) -> Self {
        Self { main: main.to_string(), ..self.clone() }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub main: Option<String>,
    pub title: Option<String>,
    pub base_url: Option<String>,
    pub notes: Vec<String>,
}

pub fn parse(text: &str) -> Parsed {
    let mut p = Parsed::default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            p.notes.push(format!("line {}: no '=' (ignored)", i + 1));
            continue;
        };
        let v = v.trim().trim_matches('"').trim().to_string();
        match k.trim().to_ascii_lowercase().as_str() {
            "main" => p.main = Some(v),
            "title" => p.title = (!v.is_empty()).then(|| v.chars().take(MAX_TITLE).collect()),
            "base_url" | "baseurl" | "url" => p.base_url = (!v.is_empty()).then_some(v),
            other => p.notes.push(format!("line {}: unknown key \"{other}\" (ignored)", i + 1)),
        }
    }
    p
}

/// `main` as a safe relative path: '/' separated, no "..", no drive or absolute path, ends in .swf.
pub fn clean_main(main: &str) -> Result<String, String> {
    let m = main.replace('\\', "/");
    if m.is_empty() {
        return Err("\"main =\" is empty".into());
    }
    if m.starts_with('/') || m.contains(':') {
        return Err(format!("main \"{main}\" must be a file in this folder, not an absolute path"));
    }
    let parts: Vec<&str> = m.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
    if parts.is_empty() || parts.iter().any(|s| *s == ".." || s.contains('\0')) {
        return Err(format!("main \"{main}\" may not leave the folder"));
    }
    if !m.to_ascii_lowercase().ends_with(".swf") {
        return Err(format!("main \"{main}\" is not a .swf file"));
    }
    Ok(parts.join("/"))
}

/// The movie URL reported for a base_url: base_url itself when it names a .swf, else base_url + "/" + main.
pub fn spoof_url(base_url: &str, main: &str) -> Result<String, String> {
    let u = url::Url::parse(base_url).map_err(|e| format!("base_url \"{base_url}\" is not a web address ({e})"))?;
    if u.scheme() != "http" && u.scheme() != "https" {
        return Err(format!("base_url \"{base_url}\" must start with http:// or https://"));
    }
    if u.path().to_ascii_lowercase().ends_with(".swf") {
        return Ok(u.to_string());
    }
    let mut dir = u.clone();
    if !dir.path().ends_with('/') {
        let p = format!("{}/", dir.path());
        dir.set_path(&p);
    }
    dir.set_query(None);
    dir.set_fragment(None);
    dir.join(main).map(|x| x.to_string()).map_err(|e| format!("base_url: {e}"))
}

/// Finds `rel` ('/' separated) below `dir`, exactly or ignoring letter case. Returns the path as found.
fn find_rel(dir: &Path, rel: &str) -> Option<(PathBuf, String)> {
    let mut cur = dir.to_path_buf();
    let mut found = Vec::new();
    for part in rel.split('/') {
        let exact = cur.join(part);
        if exact.exists() {
            cur = exact;
            found.push(part.to_string());
            continue;
        }
        let lower = part.to_lowercase();
        let hit = std::fs::read_dir(&cur).ok()?.filter_map(|e| e.ok()).find(|e| {
            e.file_name().to_str().is_some_and(|n| n.to_lowercase() == lower)
        })?;
        found.push(hit.file_name().to_string_lossy().into_owned());
        cur = hit.path();
    }
    cur.is_file().then(|| (cur, found.join("/")))
}

/// None: the folder has no swfii.txt (it is not a game folder). Some(Err): swfii.txt is invalid (reason).
pub fn read(dir: &Path) -> Option<Result<FolderGame, String>> {
    let f = dir.join(FILE);
    let md = std::fs::metadata(&f).ok()?;
    Some(read_inner(dir, &f, md.len()))
}

fn read_inner(dir: &Path, f: &Path, len: u64) -> Result<FolderGame, String> {
    if len > MAX_BYTES {
        return Err(format!("{FILE} is {len} bytes (at most {MAX_BYTES})"));
    }
    let bytes = std::fs::read(f).map_err(|e| format!("cannot read {FILE}: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    let mut p = parse(&text);
    let main = p.main.as_deref().ok_or_else(|| format!("{FILE} has no \"main = <file>.swf\" line"))?;
    let rel = clean_main(main)?;
    let (_, real) = find_rel(dir, &rel).ok_or_else(|| format!("main file \"{rel}\" not found in the folder"))?;
    let spoof = match p.base_url.as_deref().map(|b| spoof_url(b, &real)) {
        Some(Ok(u)) => Some(u),
        Some(Err(e)) => {
            p.notes.push(format!("{e} (ignored)"));
            None
        }
        None => None,
    };
    Ok(FolderGame {
        dir: dir.to_path_buf(),
        folder: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        main: real,
        title: p.title,
        spoof_url: spoof,
        notes: p.notes,
        top: dir.to_path_buf(),
        kind: Kind::Swfii,
        choices: Vec::new(),
    })
}

// ------------------------------------------------------------------ Mission 118: automatic game folders
/// Entries read per folder; a folder with more is not classified (a big SD card stays fast).
pub const MAX_DIR_ENTRIES: usize = 512;

/// What a folder in the games folder is.
#[derive(Debug, PartialEq, Eq)]
pub enum Classified {
    /// one list entry
    Game(FolderGame),
    /// a category folder: each .swf is its own game (paths, sorted)
    Category(Vec<PathBuf>),
    /// not listed (the reason, when worth a log line)
    Skip(Option<String>),
}

/// Operating-system or archive leftovers that never make a folder a game folder.
fn is_junk(name_lower: &str, is_dir: bool) -> bool {
    name_lower.starts_with('.')
        || (is_dir && name_lower == "__macosx")
        || (!is_dir && matches!(name_lower, "thumbs.db" | "desktop.ini"))
}

fn is_image(name_lower: &str) -> bool {
    [".png", ".jpg", ".jpeg", ".gif"].iter().any(|x| name_lower.ends_with(x))
}

/// Top-level content of a folder: (.swf file names sorted ignoring case, other entries (name, is folder)).
fn top_level(dir: &Path) -> Result<(Vec<String>, Vec<(String, bool)>), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot be read ({e})"))?;
    let mut swfs = Vec::new();
    let mut other = Vec::new();
    for (n, e) in rd.flatten().enumerate() {
        if n >= MAX_DIR_ENTRIES {
            return Err(format!("has more than {MAX_DIR_ENTRIES} entries (not scanned)"));
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        if is_junk(&lower, is_dir) {
            continue;
        }
        if !is_dir && lower.ends_with(".swf") {
            swfs.push(name);
        } else {
            other.push((name, is_dir));
        }
    }
    swfs.sort_by_key(|a| a.to_lowercase());
    Ok((swfs, other))
}

/// Classifies `top`, a folder directly in the games folder. `swfii`: swfii.txt is read (Mission 117 switch);
/// `auto`: the Mission 118 rules apply; `pick`: the remembered start file of a folder (by its path).
/// Rules: swfii.txt (valid) wins; otherwise
/// - exactly one top-level .swf: one entry (that .swf);
/// - several top-level .swf and other game files (any other file or sub-folder except preview images, swfii.txt and
///   operating-system leftovers): one entry, the start file chosen once (Kind::Multi);
/// - only .swf files (and their preview images): a category folder, each .swf its own game;
/// - no .swf and only one sub-folder: that sub-folder is classified instead (once: zip extraction wrappers);
/// - anything else is not listed.
pub fn classify(top: &Path, swfii: bool, auto: bool, pick: &dyn Fn(&Path) -> Option<String>) -> (Classified, Vec<String>) {
    let mut notes = Vec::new();
    let c = classify_at(top, top, swfii, auto, pick, &mut notes, 0);
    (c, notes)
}

fn classify_at(top: &Path, dir: &Path, swfii: bool, auto: bool, pick: &dyn Fn(&Path) -> Option<String>, notes: &mut Vec<String>, depth: u32) -> Classified {
    let top_name = top.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if swfii {
        match read(dir) {
            Some(Ok(mut fg)) => {
                fg.top = top.to_path_buf();
                fg.folder = top_name;
                return Classified::Game(fg);
            }
            Some(Err(why)) if auto => notes.push(format!("{FILE} ignored ({why}); the automatic rules are used")),
            Some(Err(why)) => return Classified::Skip(Some(why)),
            None => {}
        }
    }
    if !auto {
        return Classified::Skip(None);
    }
    let (swfs, other) = match top_level(dir) {
        Ok(x) => x,
        Err(e) => return Classified::Skip(Some(e)),
    };
    let base = |main: String, kind: Kind, choices: Vec<String>| FolderGame {
        dir: dir.to_path_buf(),
        folder: top_name.clone(),
        main,
        title: None,
        spoof_url: None,
        notes: Vec::new(),
        top: top.to_path_buf(),
        kind,
        choices,
    };
    if swfs.is_empty() {
        // Mission 132 (B1): a wrapper level holds one sub-folder and at most documentation files (readme, html page,
        // pictures); up to WRAP_DEPTH levels (M118: one level, nothing else beside the sub-folder).
        let subs: Vec<&String> = other.iter().filter(|(_, d)| *d).map(|(n, _)| n).collect();
        let docs_only = other.iter().all(|(n, d)| *d || is_doc(&n.to_lowercase()));
        if let ([sub], true) = (subs.as_slice(), docs_only) {
            if depth < WRAP_DEPTH {
                return classify_at(top, &dir.join(sub.as_str()), swfii, auto, pick, notes, depth + 1);
            }
            return Classified::Skip(Some(format!("nested more than {WRAP_DEPTH} folders deep (move the game folder up)")));
        }
        return Classified::Skip(if depth == 0 && other.is_empty() { None } else { Some("no .swf file at its top level".into()) });
    }
    if swfs.len() == 1 {
        return Classified::Game(base(swfs[0].clone(), Kind::Single, Vec::new()));
    }
    // Mission 132 (B1): .swf files that another .swf of this folder loads are its dependencies.
    let refd = m132_referenced(dir, &swfs);
    let roots: Vec<String> = swfs.iter().zip(&refd).filter(|(_, r)| !**r).map(|(s, _)| s.clone()).collect();
    let deps = refd.iter().filter(|r| **r).count();
    // game files besides the .swf files: anything but swfii.txt, preview images (preview.*, <swf name>.*) and a
    // "previews" folder
    let stems: Vec<String> = swfs.iter().map(|s| s[..s.len() - 4].to_lowercase()).collect();
    let game_files = other.iter().any(|(n, is_dir)| {
        let l = n.to_lowercase();
        if *is_dir {
            return l != "previews";
        }
        if l == FILE {
            return false;
        }
        let stem = l.rsplit_once('.').map_or(l.as_str(), |(s, _)| s);
        !(is_image(&l) && (stem == "preview" || stems.iter().any(|x| x == stem)))
    });
    if !game_files {
        if deps == 0 || roots.is_empty() {
            return Classified::Category(swfs.iter().map(|s| dir.join(s)).collect());
        }
        if roots.len() == 1 {
            notes.push(format!("{deps} of {} .swf files are loaded by another one: one game, start file {} (the only one no other loads)", swfs.len(), roots[0]));
            let main = pick(top).filter(|m| swfs.iter().any(|s| s == m)).unwrap_or_else(|| roots[0].clone());
            return Classified::Game(base(main, Kind::Multi, swfs));
        }
        notes.push(format!("category: {deps} .swf files loaded by another one are not listed"));
        return Classified::Category(roots.iter().map(|s| dir.join(s)).collect());
    }
    let mut main = pick(top).filter(|m| swfs.iter().any(|s| s == m)).unwrap_or_default();
    if main.is_empty() && deps > 0 && roots.len() == 1 {
        notes.push(format!("start file {} detected (the only .swf no other .swf of the folder loads)", roots[0]));
        main = roots[0].clone();
    }
    Classified::Game(base(main, Kind::Multi, swfs))
}

/// Mission 132 (B1): wrapper levels looked through (zip extraction folders, Flashpoint-style nesting).
pub const WRAP_DEPTH: u32 = 3;
/// Mission 132 (B1): decompressed bytes read per .swf and per folder by m132_referenced.
pub const REF_FILE_MAX: usize = 2 << 20;
pub const REF_FOLDER_MAX: usize = 8 << 20;

/// Mission 132 (B1): files a wrapper level may hold beside its single sub-folder.
fn is_doc(name_lower: &str) -> bool {
    is_image(name_lower) || [".txt", ".htm", ".html", ".pdf", ".url", ".md", ".nfo", ".rtf"].iter().any(|x| name_lower.ends_with(x))
}

/// Mission 132 (B1): for each top-level .swf (same order as `swfs`), whether another one of them loads it: its file
/// name occurs (ignoring case, after a non-name character) in the other's uncompressed bytes, where loadMovie /
/// Loader / MovieClipLoader URLs are string constants. A name built at run time is not seen (the folder then behaves
/// as in M118). Bounded (REF_FILE_MAX / REF_FOLDER_MAX, 32 KiB pieces); smallest files first; every file is scanned
/// (no early stop: a cycle such as a level that loads the menu back must leave no root). A file that is not a
/// readable SWF finds nothing.
pub fn m132_referenced(dir: &Path, swfs: &[String]) -> Vec<bool> {
    let names: Vec<Vec<u8>> = swfs.iter().map(|s| s.to_lowercase().into_bytes()).collect();
    let mut refd = vec![false; swfs.len()];
    let mut order: Vec<usize> = (0..swfs.len()).collect();
    order.sort_by_key(|&i| std::fs::metadata(dir.join(&swfs[i])).map_or(u64::MAX, |m| m.len()));
    let mut budget = REF_FOLDER_MAX;
    for &i in &order {
        if budget == 0 {
            break;
        }
        let cap = REF_FILE_MAX.min(budget);
        budget -= scan_names(&dir.join(&swfs[i]), &names, i, cap, &mut refd);
    }
    refd
}

/// Streams one SWF's uncompressed bytes (FWS as is, CWS through zlib) and marks the other names found. Returns the
/// bytes read.
fn scan_names(path: &Path, names: &[Vec<u8>], own: usize, cap: usize, refd: &mut [bool]) -> usize {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else { return 0 };
    let mut head = [0u8; 8];
    if f.read_exact(&mut head).is_err() {
        return 0;
    }
    let mut r: Box<dyn Read> = match &head[..3] {
        b"FWS" => Box::new(f),
        b"CWS" => Box::new(flate2::read::ZlibDecoder::new(f)),
        _ => return 0,
    };
    let longest = names.iter().map(|n| n.len()).max().unwrap_or(0);
    let mut buf = vec![0u8; (32 << 10) + longest];
    let mut keep = 0usize;
    let mut total = 0usize;
    while total < cap {
        let want = (32 << 10).min(cap - total);
        let n = match r.read(&mut buf[keep..keep + want]) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        total += n;
        let len = keep + n;
        buf[keep..len].make_ascii_lowercase();
        let w = &buf[..len];
        // every ".swf" in the window: compare the bytes before it with each name
        let mut p = 0;
        while let Some(q) = w[p..].windows(4).position(|x| x == b".swf") {
            let end = p + q + 4;
            for (j, name) in names.iter().enumerate() {
                if j != own && !refd[j] && end >= name.len() && &w[end - name.len()..end] == name.as_slice() {
                    let start = end - name.len();
                    let ok = start == 0 || !(w[start - 1].is_ascii_alphanumeric() || matches!(w[start - 1], b'_' | b'-' | b'.'));
                    if ok {
                        refd[j] = true;
                    }
                }
            }
            p = p + q + 1;
        }
        keep = longest.min(len);
        buf.copy_within(len - keep..len, 0);
    }
    total
}

/// Preview images of a folder game, best first, as (folder, file stem): <folder>/preview.*, <folder>/<main stem>.*,
/// then the games-folder rule for the folder name: <games>/<folder>.*, <games>/previews/<folder>.*.
pub fn preview_candidates(g: &FolderGame) -> Vec<(PathBuf, String)> {
    let main_path = g.main_path();
    let mut v = vec![(g.dir.clone(), "preview".to_string())];
    if g.top != g.dir {
        v.push((g.top.clone(), "preview".to_string())); // Mission 118: a wrapper folder's own preview
    }
    if !g.main.is_empty() {
        if let (Some(d), Some(stem)) = (main_path.parent(), main_path.file_stem()) {
            v.push((d.to_path_buf(), stem.to_string_lossy().into_owned()));
        }
    }
    if let Some(root) = g.top.parent() {
        v.push((root.to_path_buf(), g.folder.clone()));
        v.push((root.join("previews"), g.folder.clone()));
    }
    v
}

#[cfg(test)]
#[path = "gamefolder_m132_tests.rs"]
mod m132_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_validate() {
        let p = parse("\u{feff}# comment\nMain = Game.swf\n title=  My \"Game\"  \nbase_url = http://x.com/g/\nfoo = 1\nbad line\n");
        assert_eq!(p.main.as_deref(), Some("Game.swf"));
        assert_eq!(p.title.as_deref(), Some("My \"Game"));
        assert_eq!(p.base_url.as_deref(), Some("http://x.com/g/"));
        assert_eq!(p.notes.len(), 2);
        assert_eq!(clean_main("bin\\Game.SWF").unwrap(), "bin/Game.SWF");
        for bad in ["", "../x.swf", "a/../../x.swf", "/sd/x.swf", "c:/x.swf", "x.txt"] {
            assert!(clean_main(bad).is_err(), "{bad}");
        }
        assert_eq!(spoof_url("http://www.example.com/games/site/", "main.swf").unwrap(), "http://www.example.com/games/site/main.swf");
        assert_eq!(spoof_url("http://www.example.com/games/site", "main.swf").unwrap(), "http://www.example.com/games/site/main.swf");
        assert_eq!(spoof_url("https://a.b/x/Game.swf?x=1", "main.swf").unwrap(), "https://a.b/x/Game.swf?x=1");
        assert!(spoof_url("ftp://a.b/", "m.swf").is_err());
        assert!(spoof_url("www.example.com", "m.swf").is_err());
    }

    #[test]
    fn read_folder() {
        let root = std::env::temp_dir().join(format!("m117_gf_{}", std::process::id()));
        let d = root.join("mygame");
        std::fs::create_dir_all(d.join("bin")).unwrap();
        std::fs::write(d.join("bin/Game.SWF"), b"FWS").unwrap();
        assert_eq!(read(&d), None);
        std::fs::write(d.join(FILE), "main = BIN/game.swf\nbase_url = http://e.com/g/\n").unwrap();
        let g = read(&d).unwrap().unwrap();
        assert_eq!(g.main.to_lowercase(), "bin/game.swf");
        assert_eq!(g.label(), "mygame");
        assert_eq!(g.spoof_url.as_deref().map(str::to_lowercase).as_deref(), Some("http://e.com/g/bin/game.swf"));
        assert!(g.main_path().is_file());
        std::fs::write(d.join(FILE), "title = T\n").unwrap();
        assert!(read(&d).unwrap().unwrap_err().contains("no \"main"));
        std::fs::write(d.join(FILE), "main = nothere.swf\nbase_url = nonsense\n").unwrap();
        assert!(read(&d).unwrap().unwrap_err().contains("not found"));
        std::fs::write(d.join(FILE), "main = bin/Game.swf\nbase_url = nonsense\ntitle = T\n").unwrap();
        let g = read(&d).unwrap().unwrap();
        assert_eq!((g.label(), g.spoof_url.is_none(), g.notes.len()), ("T", true, 1));
        std::fs::write(d.join(FILE), "x".repeat(5000)).unwrap();
        assert!(read(&d).unwrap().is_err());
        for f in [d.join(FILE), d.join("bin/Game.SWF")] {
            let _ = std::fs::remove_file(f);
        }
        let _ = std::fs::remove_dir(d.join("bin"));
        let _ = std::fs::remove_dir(&d);
        let _ = std::fs::remove_dir(&root);
    }

    /// Mission 118 (F1-F5): every rule of classify(). Files are created and removed one by one (no recursive delete).
    #[test]
    fn classify_rules() {
        let root = std::env::temp_dir().join(format!("m118_cl_{}", std::process::id()));
        let mut files: Vec<PathBuf> = Vec::new();
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut mk = |rel: &str| {
            let p = root.join(rel);
            let mut d = p.parent().unwrap().to_path_buf();
            let mut chain = Vec::new();
            while !d.exists() {
                chain.push(d.clone());
                d = d.parent().unwrap().to_path_buf();
            }
            for c in chain.iter().rev() {
                std::fs::create_dir(c).unwrap();
                dirs.push(c.clone());
            }
            if rel.ends_with('/') {
                std::fs::create_dir(&p).unwrap();
                dirs.push(p);
                return;
            }
            std::fs::write(&p, b"x").unwrap();
            files.push(p);
        };
        mk("single/game.swf");
        mk("single/data/level1.swf");
        mk("multi/a.swf");
        mk("multi/B.swf");
        mk("multi/resources/x.png");
        mk("cat/one.swf");
        mk("cat/two.swf");
        mk("cat/one.png");
        mk("cat/previews/two.png");
        mk("wrap/PvZ/main.swf");
        mk("wrap/PvZ/music/a.mp3");
        mk("wrap/__MACOSX/junk");
        mk("deep/a/b/c/d/game.swf"); // M132 B1: wrappers up to 3 levels (M118: 1)
        mk("empty/sub/");
        mk("onlydata/readme.txt");
        mk("bad/game.swf");
        mk("bad/swfii.txt");
        mk("good/x.swf");
        mk("good/y.swf");
        mk("good/swfii.txt");
        std::fs::write(root.join("bad/swfii.txt"), "main = missing.swf\n").unwrap();
        std::fs::write(root.join("good/swfii.txt"), "main = y.swf\ntitle = Good\n").unwrap();
        let none = |_: &Path| None;
        let c = |n: &str| classify(&root.join(n), true, true, &none);
        match c("single").0 {
            Classified::Game(g) => assert_eq!((g.kind, g.main.as_str(), g.label()), (Kind::Single, "game.swf", "single")),
            x => panic!("{x:?}"),
        }
        match c("multi").0 {
            Classified::Game(g) => {
                assert!(g.needs_pick());
                assert_eq!(g.choices, ["a.swf", "B.swf"]);
            }
            x => panic!("{x:?}"),
        }
        let remembered = |p: &Path| p.ends_with("multi").then(|| "B.swf".to_string());
        match classify(&root.join("multi"), true, true, &remembered).0 {
            Classified::Game(g) => assert_eq!((g.needs_pick(), g.main.as_str()), (false, "B.swf")),
            x => panic!("{x:?}"),
        }
        let stale = |_: &Path| Some("gone.swf".to_string());
        match classify(&root.join("multi"), true, true, &stale).0 {
            Classified::Game(g) => assert!(g.needs_pick(), "a remembered file that is gone is asked again"),
            x => panic!("{x:?}"),
        }
        match c("cat").0 {
            Classified::Category(v) => assert_eq!(v.len(), 2),
            x => panic!("{x:?}"),
        }
        match c("wrap").0 {
            Classified::Game(g) => {
                assert_eq!((g.kind, g.main.as_str(), g.label()), (Kind::Single, "main.swf", "wrap"));
                assert!(g.dir.ends_with("PvZ") && g.top.ends_with("wrap"));
            }
            x => panic!("{x:?}"),
        }
        assert!(matches!(c("deep").0, Classified::Skip(Some(r)) if r.contains("nested")));
        assert!(matches!(c("empty").0, Classified::Skip(Some(_))));
        assert!(matches!(c("onlydata").0, Classified::Skip(Some(_))));
        let (bad, notes) = c("bad");
        assert!(matches!(bad, Classified::Game(ref g) if g.kind == Kind::Single), "invalid swfii.txt: automatic rules");
        assert!(notes[0].contains("ignored"));
        match c("good").0 {
            Classified::Game(g) => assert_eq!((g.kind, g.main.as_str(), g.label()), (Kind::Swfii, "y.swf", "Good")),
            x => panic!("{x:?}"),
        }
        // switches: automatic rules off = Mission 117 (only swfii.txt folders)
        assert!(matches!(classify(&root.join("single"), true, false, &none).0, Classified::Skip(None)));
        assert!(matches!(classify(&root.join("good"), true, false, &none).0, Classified::Game(_)));
        for f in files.iter().rev() {
            let _ = std::fs::remove_file(f);
        }
        for d in dirs.iter().rev() {
            let _ = std::fs::remove_dir(d);
        }
        let _ = std::fs::remove_dir(&root);
    }
}
