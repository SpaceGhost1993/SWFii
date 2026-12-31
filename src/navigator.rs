//! WiiFlash navigator backend (Mission #6): resource loading for SWFs.
//!
//! Why: with no navigator given, Ruffle uses `NullNavigatorBackend::new()`,
//! whose executor is dropped immediately, so every future Ruffle spawns never
//! runs: AVM1 loadMovie/unloadMovie/LoadVars/XML.load/MovieClipLoader/
//! Sound.loadSound, AVM2 Loader.load/URLLoader/Sound.load, and ImportAssets
//! (which blocks the importing movie's preloader forever). Its fetch would also
//! read ANY local path. This backend keeps an executor that the play loop runs
//! every frame and serves local files from a sandbox.
//!
//! Sandbox: only `file:` URLs below `url_root` (on the Wii file:///sd/wiiflash/games/,
//! the games folder incl. sub-folders) are served, from `fs_root`. Relative URLs
//! resolve against the movie's URL, as in Flash. ".." that would leave the root,
//! encoded separators, drive prefixes and NUL are refused. The query string is
//! ignored for local files (Flash does the same). Files are capped at
//! MAX_FETCH_BYTES. Network URLs (http/https/rtmp/...) are refused with a load
//! error - there is no network access - and the movie receives Flash's normal
//! IO error events; nothing is faked. getURL/navigateToURL only log.
//!
//! Mission 117 (multi-file games; switch m117-multifile-off.txt = the rules above exactly):
//! - M1 a missing file is looked up again without regard to letter case, one folder at a time, below the games folder
//!   only (games made on Windows often load "Data/Level1.SWF" for "data/level1.swf").
//! - M2 a web URL (http://site/games/x/level1.swf) or an absolute path outside the games folder is never fetched from
//!   a network: it is mapped to the main SWF's folder by its path tail - first the part after the folder's spoofed
//!   base_url (swfii.txt), then games/x/level1.swf, x/level1.swf, level1.swf - and the first existing file is served.
//!   ".." in a tail is refused, so a mapping can only reach files inside the main SWF's folder.
//! - M4 one log line per request: "M117 fetch <requested> -> <file> -> <result> <bytes>" (diag ring + SD load log).
//!
//! Mission 133 (S1, switch m133-pageref-off.txt = the rules above exactly): a relative reference WITHOUT a path - empty,
//! "?query" or "#fragment" only - names the embedding web page in Flash Player (relative URLs of a browser-embedded movie
//! resolve against the page), never a SWF; SWFii has no host page, so such a load fails with Flash's normal "file not
//! found" error. Before, RFC 3986 resolution against the movie's own URL turned it into the game SWF itself and a second
//! copy of the game was loaded (Samurai Jack: holder.loadMovie(_root.trackerPath + "?id=" + time) with the page's
//! trackerPath FlashVar missing -> "?id=..." -> the whole game again, parked on its title curtain above the HUD).
use crate::diag;
use ruffle_core::backend::navigator::{
    ErrorResponse, NavigationMethod, NavigatorBackend, NullExecutor, NullSpawner, OwnedFuture, Request,
    SuccessResponse, async_return, create_specific_fetch_error,
};
use ruffle_core::indexmap::IndexMap;
use ruffle_core::loader::Error;
use ruffle_core::socket::{ConnectionState, SocketAction, SocketHandle};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::{ParseError, Url};

pub const MAX_FETCH_BYTES: u64 = 32 << 20;
pub const URL_ROOT: &str = "/sd/wiiflash/games/";

pub struct SandboxNavigator {
    spawner: NullSpawner,
    base: Url,
    url_root: String,
    fs_root: PathBuf,
    /// Mission 117 (M3): the folder of the game's spoofed base URL, tried first by the tail mapping.
    spoof_dir: Option<Url>,
}

impl SandboxNavigator {
    /// `movie_url` is the movie's URL (file:///sd/wiiflash/games/...); local
    /// URLs below URL_ROOT map to `fs_root`.
    /// `url_root` is the URL path of the sandbox folder ("/sd/wiiflash/games/").
    pub fn new(executor: &NullExecutor, movie_url: &str, url_root: &str, fs_root: PathBuf) -> Self {
        let base = Url::parse(movie_url).unwrap_or_else(|_| Url::parse("file:///sd/wiiflash/games/").unwrap());
        let mut url_root = url_root.to_string();
        if !url_root.ends_with('/') {
            url_root.push('/');
        }
        Self { spawner: executor.spawner(), base, url_root, fs_root, spoof_dir: None }
    }

    /// Mission 117 (M3): the spoofed URL the movie reports (swfii.txt base_url); loads below its folder map to the
    /// main SWF's folder.
    pub fn with_spoof(mut self, spoofed_movie_url: Option<&str>) -> Self {
        self.spoof_dir = spoofed_movie_url.and_then(|u| Url::parse(u).ok()).and_then(|u| u.join("./").ok());
        self
    }

    /// The main SWF's folder on disk (where M2 mappings point).
    fn main_dir(&self) -> Option<PathBuf> {
        let p = self.sandbox_path(&self.base).ok()?;
        p.parent().map(Path::to_path_buf)
    }

    /// Mission 117 (M1): `path` (below fs_root), with each missing part found again regardless of letter case.
    pub fn find_any_case(&self, path: &Path) -> Option<PathBuf> {
        if path.is_file() {
            return Some(path.to_path_buf());
        }
        let rel = path.strip_prefix(&self.fs_root).ok()?;
        let mut cur = self.fs_root.clone();
        for comp in rel.components() {
            let name = comp.as_os_str().to_str()?;
            let exact = cur.join(name);
            if exact.exists() {
                cur = exact;
                continue;
            }
            let lower = name.to_lowercase();
            let hit = std::fs::read_dir(&cur)
                .ok()?
                .filter_map(|e| e.ok())
                .find(|e| e.file_name().to_str().is_some_and(|n| n.to_lowercase() == lower))?;
            cur = hit.path();
        }
        cur.is_file().then_some(cur)
    }

    /// Mission 117 (M2): files a URL outside the games folder may stand for, best first: the part after the spoofed
    /// base folder, then the path tails (longest first, at most 8 parts), all inside the main SWF's folder.
    pub fn tail_candidates(&self, url: &Url) -> Vec<PathBuf> {
        let Some(dir) = self.main_dir() else { return Vec::new() };
        fn parts_of(path: &str) -> Option<Vec<String>> {
            let mut v = Vec::new();
            for seg in path.split(['/', '\\']) {
                let d = percent_encoding::percent_decode_str(seg).decode_utf8().ok()?;
                if d.is_empty() || d == "." {
                    continue;
                }
                if d == ".." || d.contains(['/', '\\', ':', '\0']) || d.len() > 255 {
                    return None; // never step out of the main SWF's folder
                }
                v.push(d.into_owned());
            }
            Some(v)
        }
        let join = |parts: &[String]| {
            let mut p = dir.clone();
            for s in parts {
                p.push(s);
            }
            p
        };
        let mut out = Vec::new();
        if let Some(sd) = &self.spoof_dir {
            if url.scheme() == sd.scheme() && url.host_str() == sd.host_str() {
                if let Some(parts) = url.path().strip_prefix(sd.path()).and_then(parts_of).filter(|p| !p.is_empty()) {
                    out.push(join(&parts));
                }
            }
        }
        // Tails: ".." anywhere refuses the whole URL; a part that cannot be a file name here (a drive "C:", a
        // backslash, NUL) only rules out the tails that contain it.
        let mut segs: Vec<Option<String>> = Vec::new();
        for seg in url.path().split(['/', '\\']) {
            let Ok(d) = percent_encoding::percent_decode_str(seg).decode_utf8() else { return out };
            if d.is_empty() || d == "." {
                continue;
            }
            if d == ".." || d.split(['/', '\\']).any(|x| x == "..") {
                return out;
            }
            let ok = !d.contains(['/', '\\', ':', '\0']) && d.len() <= 255;
            segs.push(ok.then(|| d.into_owned()));
        }
        let n = segs.len();
        for k in (1..=n.min(8)).rev() {
            let Some(parts) = segs[n - k..].iter().cloned().collect::<Option<Vec<String>>>() else { continue };
            let p = join(&parts);
            if !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }

    /// Shown in the log: the file relative to the games folder.
    fn shown_path(&self, p: &Path) -> String {
        p.strip_prefix(&self.fs_root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| p.display().to_string())
    }

    /// Maps a resolved URL to a file below the sandbox root, or explains why not.
    pub fn sandbox_path(&self, url: &Url) -> Result<PathBuf, String> {
        if url.scheme() != "file" {
            return Err(format!("network access is disabled in WiiFlash ({} URL)", url.scheme()));
        }
        if url.host_str().is_some_and(|h| !h.is_empty()) {
            return Err("file URL with a host name is outside the games folder".into());
        }
        let path = url.path();
        let rest = path.strip_prefix(self.url_root.as_str()).ok_or("outside the games folder")?;
        let mut out = self.fs_root.clone();
        let mut n = 0;
        for seg in rest.split('/') {
            let seg = percent_encoding::percent_decode_str(seg).decode_utf8().map_err(|_| "invalid characters in path")?;
            if seg.is_empty() || seg == "." {
                continue;
            }
            if seg == ".." || seg.contains(['\\', ':', '\0']) || seg.len() > 255 {
                return Err("path not allowed (\"..\", \\, : or NUL)".into());
            }
            out.push(seg.as_ref());
            n += 1;
        }
        if n == 0 {
            return Err("no file name".into());
        }
        Ok(out)
    }
}

struct FileResponse {
    url: String,
    data: Option<Vec<u8>>,
}

impl SuccessResponse for FileResponse {
    fn url(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.url)
    }
    fn set_url(&mut self, url: String) {
        self.url = url;
    }
    fn body(self: Box<Self>) -> OwnedFuture<Vec<u8>, Error> {
        let d = self.data.unwrap_or_default();
        Box::pin(async move { Ok(d) })
    }
    fn text_encoding(&self) -> Option<&'static encoding_rs::Encoding> {
        None
    }
    fn status(&self) -> u16 {
        0 // local file, as Flash Player reports it
    }
    fn redirected(&self) -> bool {
        false
    }
    fn next_chunk(&mut self) -> OwnedFuture<Option<Vec<u8>>, Error> {
        let d = self.data.take();
        Box::pin(async move { Ok(d) })
    }
    fn expected_length(&self) -> Result<Option<u64>, Error> {
        Ok(self.data.as_ref().map(|d| d.len() as u64))
    }
}

/// Mission 133 (S1): a relative reference without a path (empty, "?..." or "#..." only) = the embedding web page.
pub fn is_page_reference(raw: &str) -> bool {
    let t = raw.trim();
    t.is_empty() || t.starts_with('?') || t.starts_with('#')
}

fn denied(url: &str, why: &str) -> OwnedFuture<Box<dyn SuccessResponse>, ErrorResponse> {
    diag::net(&format!("WiiFlash fetch DENIED {url}: {why}"));
    async_return(Err(create_specific_fetch_error("WiiFlash: not loaded:", url, why)))
}

impl NavigatorBackend for SandboxNavigator {
    fn navigate_to_url(&self, url: &str, target: &str, _vars: Option<(NavigationMethod, IndexMap<String, String>)>) {
        diag::net(&format!("WiiFlash navigate ignored (no web browser): {url} target {target}"));
    }

    fn fetch(&self, request: Request) -> OwnedFuture<Box<dyn SuccessResponse>, ErrorResponse> {
        let raw = request.url().to_string();
        if is_page_reference(&raw) && crate::m133::pageref_on() {
            let m = format!("M133 fetch {raw:?} -> page-relative URL (no host web page) -> not found 0");
            crate::m117::load_log(&m);
            diag::net(&m);
            return async_return(Err(create_specific_fetch_error("File not found:", &raw, "")));
        }
        let url = match self.resolve_url(&raw) {
            Ok(u) => u,
            Err(e) => return denied(&raw, &format!("invalid URL ({e})")),
        };
        let mf = crate::m117::multifile();
        let mut clean = url.clone();
        clean.set_query(None);
        clean.set_fragment(None);
        let shown = clean.to_string();
        let log = |m: String| {
            crate::m117::load_log(&m);
            diag::net(&m);
        };
        let path = match self.sandbox_path(&url) {
            Ok(p) if mf => self.find_any_case(&p).unwrap_or(p),
            Ok(p) => p,
            Err(why) if mf => {
                // Mission 117 (M2): never the network; the same file inside the game's own folder, if there is one.
                let cands = self.tail_candidates(&url);
                match cands.iter().find_map(|c| self.find_any_case(c)) {
                    Some(p) => {
                        log(format!("M117 map {shown} -> {} ({why})", self.shown_path(&p)));
                        p
                    }
                    None => {
                        log(format!("M117 fetch {raw} -> - -> not found ({why}; {} local candidates) 0", cands.len()));
                        return async_return(Err(create_specific_fetch_error("File not found:", &shown, "")));
                    }
                }
            }
            Err(why) => return denied(url.as_str(), &why),
        };
        let rel = self.shown_path(&path);
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() && m.len() <= MAX_FETCH_BYTES => {}
            Ok(m) if m.is_file() => {
                if mf {
                    log(format!("M117 fetch {raw} -> {rel} -> too large {}", m.len()));
                }
                return denied(&shown, &format!("file too large ({} KiB, limit {} MiB)", m.len() / 1024, MAX_FETCH_BYTES >> 20));
            }
            Ok(_) => return denied(&shown, "not a file"),
            Err(_) => {
                if mf {
                    log(format!("M117 fetch {raw} -> {rel} -> not found 0"));
                } else {
                    diag::net(&format!("WiiFlash fetch MISSING {shown}"));
                }
                return async_return(Err(create_specific_fetch_error("File not found:", &shown, "")));
            }
        }
        let url_s = url.to_string();
        Box::pin(async move {
            match std::fs::read(&path) {
                Ok(d) => {
                    if mf {
                        let m = format!("M117 fetch {raw} -> {rel} -> ok {}", d.len());
                        crate::m117::load_log(&m);
                        diag::net(&m);
                    } else {
                        diag::net(&format!("WiiFlash fetch ok {shown} ({} bytes)", d.len()));
                    }
                    Ok(Box::new(FileResponse { url: url_s, data: Some(d) }) as Box<dyn SuccessResponse>)
                }
                Err(e) => {
                    diag::net(&format!("WiiFlash fetch FAILED {shown}: {e}"));
                    Err(create_specific_fetch_error("Could not read", &shown, e))
                }
            }
        })
    }

    /// Mission 119 (S2): the file `fetch` would serve (same URL resolution, sandbox, letter-case and folder mapping
    /// rules, size cap), for a sound streamed in place. Misses return None, so `fetch` runs and logs them as before.
    fn wiiflash_local_file(&self, request: &Request) -> Option<(PathBuf, u64)> {
        let raw = request.url().to_string();
        if is_page_reference(&raw) && crate::m133::pageref_on() {
            return None; // Mission 133 (S1): fetch reports it
        }
        let url = self.resolve_url(&raw).ok()?;
        let mf = crate::m117::multifile();
        let path = match self.sandbox_path(&url) {
            Ok(p) if mf => self.find_any_case(&p).unwrap_or(p),
            Ok(p) => p,
            Err(_) if mf => self.tail_candidates(&url).iter().find_map(|c| self.find_any_case(c))?,
            Err(_) => return None,
        };
        let m = std::fs::metadata(&path).ok()?;
        if !m.is_file() || m.len() > MAX_FETCH_BYTES {
            return None;
        }
        let line = format!("M117 fetch {raw} -> {} -> streamed {}", self.shown_path(&path), m.len());
        crate::m117::load_log(&line);
        diag::net(&line);
        Some((path, m.len()))
    }

    fn resolve_url(&self, url: &str) -> Result<Url, ParseError> {
        match Url::parse(url) {
            Err(ParseError::RelativeUrlWithoutBase) => self.base.join(url),
            r => r,
        }
    }

    fn spawn_future(&mut self, future: OwnedFuture<(), Error>) {
        self.spawner.spawn_local(future);
    }

    fn pre_process_url(&self, url: Url) -> Url {
        url
    }

    fn connect_socket(
        &mut self,
        host: String,
        port: u16,
        _timeout: Duration,
        handle: SocketHandle,
        _receiver: async_channel::Receiver<Vec<u8>>,
        sender: async_channel::Sender<SocketAction>,
    ) {
        diag::net(&format!("WiiFlash socket {host}:{port} refused (network access is disabled)"));
        let _ = sender.try_send(SocketAction::Connect(handle, ConnectionState::Failed));
    }
}

#[cfg(test)]
mod tests {
    /// Mission 133 (S1): path-less relative references name the host web page (fixture: Samurai Jack's tracker load).
    #[test]
    fn m133_page_references() {
        for r in ["", " ", "?id=1765330000000", "#top", "?", "  ?x=1"] {
            assert!(super::is_page_reference(r), "{r:?}");
        }
        for r in ["game.swf", "./game.swf?x=1", "levels/l1.swf#a", "/sd/wiiflash/games/a.swf", "http://x/?id=1", "file:///sd/x.swf"] {
            assert!(!super::is_page_reference(r), "{r:?}");
        }
    }

    use super::*;

    #[test]
    fn sandbox_rules() {
        let ex = NullExecutor::new();
        let n = SandboxNavigator::new(&ex, "file:///sd/wiiflash/games/sub/game.swf", URL_ROOT, PathBuf::from("ROOT"));
        let p = |s: &str| n.resolve_url(s).map_err(|e| e.to_string()).and_then(|u| n.sandbox_path(&u));
        assert_eq!(p("level2.swf").unwrap(), PathBuf::from("ROOT/sub/level2.swf"));
        assert_eq!(p("data/a b.xml?x=1").unwrap(), PathBuf::from("ROOT/sub/data/a b.xml"));
        assert_eq!(p("../shared.swf").unwrap(), PathBuf::from("ROOT/shared.swf"));
        assert_eq!(p("data\\x.txt").unwrap(), PathBuf::from("ROOT/sub/data/x.txt"));
        for bad in ["../../secret.txt", "../../../saves/x.sol", "%2e%2e/%2e%2e/x", "a%5c..%5c..%5cx", "/sd/apps/x.dol",
                    "file:///sd/wiiflash/saves/a.sol", "file://host/sd/wiiflash/games/a.swf", "c%3a/x", "a%00b",
                    "http://example.com/a.swf", "https://x/y", "rtmp://x/y"] {
            assert!(p(bad).is_err(), "{bad} must be refused: {:?}", p(bad));
        }
    }

    #[test]
    fn m117_tail_mapping_and_case() {
        let root = std::env::temp_dir().join(format!("m117_nav_{}", std::process::id()));
        let game = root.join("mygame");
        std::fs::create_dir_all(game.join("Levels")).unwrap();
        std::fs::write(game.join("Levels/Level1.SWF"), b"x").unwrap();
        std::fs::write(game.join("main.swf"), b"x").unwrap();
        std::fs::write(root.join("outside.txt"), b"x").unwrap();
        let ex = NullExecutor::new();
        let n = SandboxNavigator::new(&ex, "file:///sd/wiiflash/games/mygame/main.swf", URL_ROOT, root.clone())
            .with_spoof(Some("http://www.example.com/play/mygame/main.swf"));
        // compared without letter case: on a case-insensitive file system (Windows, FAT) the requested spelling is kept
        let lc = |p: Option<PathBuf>| p.map(|p| p.to_string_lossy().to_lowercase());
        let first = |u: &str| lc(n.tail_candidates(&Url::parse(u).unwrap()).iter().find_map(|c| n.find_any_case(c)));
        let want = lc(Some(game.join("Levels").join("Level1.SWF")));
        assert_eq!(first("http://www.example.com/play/mygame/levels/level1.swf"), want);
        assert_eq!(first("http://cdn.other.net/games/mygame/levels/level1.swf?v=2"), want);
        assert_eq!(first("http://cdn.other.net/level1.swf"), None, "a bare name is looked up in the main folder only");
        assert_eq!(first("file:///C:/dev/mygame/Levels/level1.swf"), want);
        assert_eq!(first("http://x/../outside.txt"), None);
        assert_eq!(first("http://x/a/..%2f..%2foutside.txt"), None);
        assert_eq!(first("http://x/a/%2e%2e/outside.txt"), None);
        for c in n.tail_candidates(&Url::parse("http://x/q/w/e/r/t/y/u/i/o/p/level1.swf").unwrap()) {
            assert!(c.starts_with(&game), "{c:?} must stay in the game folder");
        }
        let local = n.sandbox_path(&n.resolve_url("LEVELS/level1.swf").unwrap()).unwrap();
        assert_eq!(lc(n.find_any_case(&local)), want);
        assert_eq!(n.find_any_case(&game.join("nothere.swf")), None);
        for f in [game.join("Levels/Level1.SWF"), game.join("main.swf"), root.join("outside.txt")] {
            let _ = std::fs::remove_file(f);
        }
        let _ = std::fs::remove_dir(game.join("Levels"));
        let _ = std::fs::remove_dir(&game);
        let _ = std::fs::remove_dir(&root);
    }
}
