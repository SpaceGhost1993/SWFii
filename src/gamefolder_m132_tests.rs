//! Mission 132 (B1): multifile folder detection with dependency SWFs and deeper wrapper folders.
use super::*;
use std::io::Write;

struct Tree {
    root: PathBuf,
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
}

impl Tree {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("m132_{tag}_{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        Self { root, files: Vec::new(), dirs: Vec::new() }
    }
    fn file(&mut self, rel: &str, bytes: &[u8]) {
        let p = self.root.join(rel);
        let mut d = p.parent().unwrap().to_path_buf();
        let mut chain = Vec::new();
        while !d.exists() {
            chain.push(d.clone());
            d = d.parent().unwrap().to_path_buf();
        }
        for c in chain.iter().rev() {
            std::fs::create_dir(c).unwrap();
            self.dirs.push(c.clone());
        }
        std::fs::write(&p, bytes).unwrap();
        self.files.push(p);
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        for f in &self.files {
            let _ = std::fs::remove_file(f);
        }
        for d in self.dirs.iter().rev() {
            let _ = std::fs::remove_dir(d);
        }
        let _ = std::fs::remove_dir(&self.root);
    }
}

/// An uncompressed SWF-like file whose body holds `text` (only the bytes matter to the scan).
fn fws(text: &str) -> Vec<u8> {
    let mut v = b"FWS\x08\0\0\0\0".to_vec();
    v.extend_from_slice(b"\x00\x96");
    v.extend_from_slice(text.as_bytes());
    v.push(0);
    v
}

/// The same, zlib-compressed (CWS), with the reference far into the body.
fn cws(text: &str, pad: usize) -> Vec<u8> {
    let mut body = vec![0u8; pad];
    body.extend_from_slice(text.as_bytes());
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(&body).unwrap();
    let mut v = b"CWS\x08\0\0\0\0".to_vec();
    v.extend(e.finish().unwrap());
    v
}

fn none(_: &Path) -> Option<String> {
    None
}

#[test]
fn loader_folder_of_only_swfs_is_one_game() {
    // Shadow-style: loader -> Interface -> Shadow + music; all top-level, nothing else in the folder.
    let mut t = Tree::new("loader");
    t.file("g/loader.swf", &fws("loadMovie Interface.swf"));
    t.file("g/Interface.swf", &cws("Shadow.swf Title_Music.swf Level_Music.swf", 300_000));
    t.file("g/Shadow.swf", &fws("level code"));
    t.file("g/Title_Music.swf", &fws("music"));
    t.file("g/Level_Music.swf", &fws("music"));
    let (c, notes) = classify(&t.root.join("g"), true, true, &none);
    match c {
        Classified::Game(g) => {
            assert_eq!((g.kind, g.main.as_str()), (Kind::Multi, "loader.swf"));
            assert!(!g.needs_pick());
            assert_eq!(g.choices.len(), 5, "the start file stays changeable");
        }
        x => panic!("{x:?}"),
    }
    assert!(notes.iter().any(|n| n.contains("start file loader.swf")));
}

#[test]
fn main_plus_resources_and_folders_picks_the_main() {
    // PvZ / Sea Monsters style: main.swf loads resources.swf; asset folders beside them.
    let mut t = Tree::new("res");
    t.file("pvz/pvz_8_21.swf", &cws("x resources.swf y", 1000));
    t.file("pvz/resources.swf", &cws("pictures", 10));
    t.file("pvz/video/clip.swf", &fws("v"));
    match classify(&t.root.join("pvz"), true, true, &none).0 {
        Classified::Game(g) => assert_eq!((g.kind, g.main.as_str(), g.needs_pick()), (Kind::Multi, "pvz_8_21.swf", false)),
        x => panic!("{x:?}"),
    }
    // A remembered choice still wins.
    let picked = |_: &Path| Some("resources.swf".to_string());
    match classify(&t.root.join("pvz"), true, true, &picked).0 {
        Classified::Game(g) => assert_eq!(g.main, "resources.swf"),
        x => panic!("{x:?}"),
    }
}

#[test]
fn independent_swfs_stay_a_category_and_ambiguous_folders_ask() {
    let mut t = Tree::new("cat");
    t.file("cat/one.swf", &fws("one game"));
    t.file("cat/two.swf", &cws("another game, not two.swf of itself", 50));
    match classify(&t.root.join("cat"), true, true, &none).0 {
        Classified::Category(v) => assert_eq!(v.len(), 2),
        x => panic!("{x:?}"),
    }
    // Two roots that both load a shared library: a category of the two roots (the library is hidden).
    t.file("two/a.swf", &fws("lib.swf"));
    t.file("two/b.swf", &fws("lib.swf"));
    t.file("two/lib.swf", &fws("code"));
    match classify(&t.root.join("two"), true, true, &none).0 {
        Classified::Category(v) => {
            let n: Vec<_> = v.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
            assert_eq!(n, ["a.swf", "b.swf"]);
        }
        x => panic!("{x:?}"),
    }
    // Several roots with game files: the one-time choice as in M118.
    t.file("multi/a.swf", &fws("lib.swf"));
    t.file("multi/b.swf", &fws("nothing"));
    t.file("multi/lib.swf", &fws("code"));
    t.file("multi/data.xml", b"<x/>");
    match classify(&t.root.join("multi"), true, true, &none).0 {
        Classified::Game(g) => assert!(g.needs_pick()),
        x => panic!("{x:?}"),
    }
}

#[test]
fn name_boundaries_and_cycles() {
    let mut t = Tree::new("edge");
    // "bigshadow.swf" must not count as a reference to "shadow.swf".
    t.file("b/main.swf", &fws("bigshadow.swf"));
    t.file("b/shadow.swf", &fws("x"));
    match classify(&t.root.join("b"), true, true, &none).0 {
        Classified::Category(v) => assert_eq!(v.len(), 2),
        x => panic!("{x:?}"),
    }
    // A path before the name is fine ("games/x/Level.swf" -> Level.swf).
    t.file("p/main.swf", &fws("loadMovie(\"assets/../LEVEL.SWF\")"));
    t.file("p/Level.swf", &fws("x"));
    match classify(&t.root.join("p"), true, true, &none).0 {
        Classified::Game(g) => assert_eq!(g.main, "main.swf"),
        x => panic!("{x:?}"),
    }
    // Every file loaded by another (a cycle): no root -> the M118 rules.
    t.file("cy/a.swf", &fws("b.swf"));
    t.file("cy/b.swf", &fws("a.swf"));
    match classify(&t.root.join("cy"), true, true, &none).0 {
        Classified::Category(v) => assert_eq!(v.len(), 2),
        x => panic!("{x:?}"),
    }
}

#[test]
fn deeper_wrappers_with_docs_are_looked_through_and_bounded() {
    let mut t = Tree::new("wrap");
    t.file("w/readme.txt", b"hello");
    t.file("w/Game/index.html", b"<html>");
    t.file("w/Game/swf/content/game.swf", &fws("x"));
    match classify(&t.root.join("w"), true, true, &none).0 {
        Classified::Game(g) => {
            assert_eq!((g.kind, g.main.as_str(), g.label()), (Kind::Single, "game.swf", "w"));
            assert!(g.dir.ends_with("content"));
        }
        x => panic!("{x:?}"),
    }
    t.file("deep/a/b/c/d/game.swf", &fws("x"));
    assert!(matches!(classify(&t.root.join("deep"), true, true, &none).0, Classified::Skip(Some(_))), "bounded depth");
    // A wrapper level with a non-document file is not a wrapper (as in M118).
    t.file("mixed/data.bin", b"x");
    t.file("mixed/sub/game.swf", &fws("x"));
    assert!(matches!(classify(&t.root.join("mixed"), true, true, &none).0, Classified::Skip(Some(_))));
}

#[test]
fn scan_is_bounded() {
    let mut t = Tree::new("big");
    // The reference sits beyond REF_FILE_MAX: not seen (bounded), the folder keeps the M118 rule.
    t.file("big/main.swf", &cws("other.swf", REF_FILE_MAX + 4096));
    t.file("big/other.swf", &fws("x"));
    match classify(&t.root.join("big"), true, true, &none).0 {
        Classified::Category(v) => assert_eq!(v.len(), 2),
        x => panic!("{x:?}"),
    }
}
