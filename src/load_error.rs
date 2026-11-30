//! Mission 21: a load failure stays on screen until it is dismissed, and can be saved to the SD card.
//! Text only, so the wording, the path stripping and the file limit are tested on the PC.
use crate::recorder::{ReportStore, WriteError};

/// Saved reports never exceed this many files; the oldest are never overwritten.
pub const MAX_REPORTS: u32 = 20;
const MAX_DETAIL: usize = 300;

pub struct LoadFailure {
    /// Where the game came from and its file name, such as `sd:chronotron.swf`.
    pub game: String,
    pub stage: &'static str,
    pub detail: String,
}

/// Keeps only the last part of anything that looks like a path, and limits the length.
pub fn strip_paths(s: &str) -> String {
    let mut o = String::new();
    for (i, word) in s.split(' ').enumerate() {
        if i > 0 {
            o.push(' ');
        }
        o.push_str(word.rsplit(['/', '\\']).next().unwrap_or(word));
    }
    let mut o: String = o.chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect();
    o.truncate(MAX_DETAIL);
    o
}

impl LoadFailure {
    pub fn new(game: &str, stage: &'static str, detail: impl std::fmt::Display) -> Self {
        Self { game: strip_paths(game), stage, detail: strip_paths(&detail.to_string()) }
    }

    pub fn screen(&self) -> Vec<String> {
        vec![
            "This game could not be loaded.".into(),
            String::new(),
            format!("Game:   {}", self.game),
            format!("Stage:  {}", self.stage),
            format!("Error:  {}", self.detail),
            String::new(),
        ]
    }

    /// One line for the game list, after this screen is dismissed.
    pub fn summary(&self) -> String {
        format!("Last load failed: {} ({})", self.game, self.stage)
    }

    pub fn report(&self, build: &str, memory: &str) -> String {
        format!("SWFii load error\nBuild:  {build}\nGame:   {}\nStage:  {}\nError:  {}\nMemory: {}\n", self.game, self.stage, self.detail, strip_paths(memory))
    }
}

pub fn report_name(n: u32) -> String {
    format!("wiiflash-error-{n:02}.txt")
}

/// Writes to the first free name. Returns the name used.
pub fn save_report(store: &dyn ReportStore, report: &str) -> Result<String, String> {
    for n in 1..=MAX_REPORTS {
        let name = report_name(n);
        match store.write_new(&name, report.as_bytes()) {
            Ok(()) => return Ok(name),
            Err(WriteError::Exists) => continue,
            Err(WriteError::Failed(e)) => return Err(e),
        }
    }
    Err(format!("{MAX_REPORTS} error reports already on the SD card; delete some first"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Store {
        names: RefCell<Vec<String>>,
        fail: Option<&'static str>,
    }
    impl ReportStore for Store {
        fn highest_export(&self) -> Result<u32, String> {
            Ok(0)
        }
        fn write_new(&self, name: &str, _data: &[u8]) -> Result<(), WriteError> {
            if let Some(e) = self.fail {
                return Err(WriteError::Failed(e.into()));
            }
            let mut n = self.names.borrow_mut();
            if n.iter().any(|x| x == name) {
                return Err(WriteError::Exists);
            }
            n.push(name.into());
            Ok(())
        }
    }

    #[test]
    fn paths_keep_only_the_file_name() {
        assert_eq!(strip_paths("cannot open sd:/private/folder/game.swf now"), "cannot open game.swf now");
        assert_eq!(strip_paths(r"C:\Users\someone\game.swf"), "game.swf");
        assert_eq!(strip_paths("sd:game.swf"), "sd:game.swf");
    }

    #[test]
    fn detail_is_bounded_and_printable() {
        let f = LoadFailure::new("sd:a.swf", "parsing the SWF", "\u{e9}".repeat(5000));
        assert!(f.detail.len() <= MAX_DETAIL);
        assert!(f.detail.chars().all(|c| (' '..='~').contains(&c)));
    }

    #[test]
    fn screen_and_report_carry_the_real_error() {
        let f = LoadFailure::new("sd:a.swf", "reading the file", "No such file");
        assert!(f.screen().iter().any(|l| l.contains("No such file")));
        assert!(f.screen().iter().any(|l| l.contains("reading the file")));
        let r = f.report("build", "Heap: 1 KiB");
        for want in ["build", "sd:a.swf", "reading the file", "No such file", "Heap: 1 KiB"] {
            assert!(r.contains(want), "{want}");
        }
        assert!(f.summary().contains("sd:a.swf"));
    }

    #[test]
    fn reports_use_new_names_and_stop_at_the_limit() {
        let s = Store::default();
        assert_eq!(save_report(&s, "x").unwrap(), "wiiflash-error-01.txt");
        assert_eq!(save_report(&s, "x").unwrap(), "wiiflash-error-02.txt");
        for _ in 2..MAX_REPORTS {
            save_report(&s, "x").unwrap();
        }
        assert_eq!(s.names.borrow().len(), MAX_REPORTS as usize);
        assert!(save_report(&s, "x").unwrap_err().contains("already"));
        assert_eq!(s.names.borrow().len(), MAX_REPORTS as usize);
    }

    #[test]
    fn write_errors_are_reported_without_retrying() {
        let s = Store { fail: Some("SD card is full"), ..Default::default() };
        assert_eq!(save_report(&s, "x").unwrap_err(), "SD card is full");
    }
}
