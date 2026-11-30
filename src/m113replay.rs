//! Mission 113 (O2): Wii REPLAY of a Mission 105 input recording, so two builds (or a switch on/off) can be measured
//! over identical gameplay.
//!
//! Off by default. If `SD:/wiiflash/m113-replay.txt` exists when a game starts, the recording named on its first line
//! (a plain file name in `SD:/wiiflash/`; empty = `m105-input.log`) is read ONCE (at most `inputrec::MAX_FILE` bytes,
//! parsed into a bounded step list) and, if its header names this SWF, the game is driven only by the file, exactly as
//! the PC harness's WIIFLASH_REPLAY: per main loop, the recorded events up to the next recorded update are delivered,
//! then that update runs with the recorded tick length, the recorded frame count and the recorded getTimer value; the
//! Math.random seed and the per-frame preload caps are the recorded ones. The controllers do not reach Flash while the
//! replay runs (HOME still opens the menu). Saves: the SharedObjects the recording read are given to the game from
//! memory and its writes stay in memory (nothing is written to the SD card; the real saves are never touched).
//! Recording (m105-inputrec.txt) is off for a replayed game, so the log being replayed is never overwritten.
//! Optional second line `measure_at=<update>`: Measure Gameplay starts by itself when that recorded update is reached
//! (same starting point in every run). When the recording ends the game continues live (controllers, real clock).
use crate::inputrec::{self, Step};
use std::collections::VecDeque;

pub const SWITCH: &str = "sd:/wiiflash/m113-replay.txt";
const DIR: &str = "sd:/wiiflash/";

pub struct Replay {
    pub file: String,
    steps: VecDeque<Step>,
    keys: Vec<ruffle_core::events::KeyDescriptor>,
    /// Recorded updates (T and F steps) in all / replayed so far.
    pub total: u32,
    pub done: u32,
    /// Flash frames the recording ran / replayed so far.
    pub frames_total: u64,
    pub frames_done: u64,
    pub bad_events: u32,
    pub finished: bool,
    pub seed: Option<u32>,
    caps: Vec<u32>,
    pub saves: Vec<(String, Option<Vec<u8>>)>,
    pub header: String,
    pub notes: String,
    pub measure_at: Option<u32>,
}

/// The file name the switch file names (a plain name inside SD:/wiiflash/; anything else = the default log).
pub fn named_file(switch_text: &str) -> String {
    let first = switch_text.lines().next().unwrap_or("").trim();
    let ok = !first.is_empty() && !first.contains(['/', '\\', ':']) && !first.contains("..") && !first.contains('=');
    if ok { format!("{DIR}{first}") } else { inputrec::LOG.to_string() }
}

/// `measure_at=<n>` on any line of the switch file.
pub fn measure_at(switch_text: &str) -> Option<u32> {
    switch_text.lines().find_map(|l| l.trim().strip_prefix("measure_at=").and_then(|v| v.trim().parse().ok()))
}

/// Ok(None): no switch file. Err: switch present but the recording is missing, too large, unreadable or for another SWF.
pub fn load(swf_name: &str) -> Result<Option<Replay>, String> {
    let Ok(sw) = std::fs::read_to_string(SWITCH) else { return Ok(None) };
    let file = named_file(&sw);
    let len = std::fs::metadata(&file).map_err(|e| format!("{file}: {e}"))?.len();
    if len > inputrec::MAX_FILE {
        return Err(format!("{file}: {len} bytes, more than the {} byte limit", inputrec::MAX_FILE));
    }
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
    from_text(&file, &text, swf_name, measure_at(&sw)).map(Some)
}

pub fn from_text(file: &str, text: &str, swf_name: &str, measure_at: Option<u32>) -> Result<Replay, String> {
    let sc = inputrec::parse(text)?;
    let want = format!("swf={}", swf_name.replace(' ', "%20"));
    if !sc.header.split(' ').any(|f| f == want) {
        return Err(format!("{file} is a recording of another SWF ({})", sc.header.split(' ').next().unwrap_or("?")));
    }
    let (mut total, mut frames_total) = (0u32, 0u64);
    for s in &sc.steps {
        match s {
            Step::Tick { frames, .. } => { total += 1; frames_total += *frames as u64; }
            Step::Frame => { total += 1; frames_total += 1; }
            _ => {}
        }
    }
    let notes = format!("{} bad lines{}", sc.bad_lines, sc.ended.as_ref().map(|e| format!(", recording ended: {e}")).unwrap_or_default());
    Ok(Replay { file: file.trim_start_matches(DIR).to_string(), steps: sc.steps.into(), keys: inputrec::key_table(), total, done: 0,
        frames_total, frames_done: 0, bad_events: 0, finished: false, seed: sc.seed, caps: sc.caps, saves: sc.saves,
        header: sc.header, notes, measure_at })
}

impl Replay {
    /// In-memory storage holding the saves the recording read (writes stay in memory).
    pub fn storage(&self) -> ruffle_core::backend::storage::MemoryStorageBackend {
        use ruffle_core::backend::storage::StorageBackend;
        let mut m = ruffle_core::backend::storage::MemoryStorageBackend::default();
        for (k, v) in &self.saves {
            if let Some(b) = v {
                m.put(k, b);
            }
        }
        m
    }

    /// Before the first update: the recorded seed and preload caps.
    pub fn begin(&mut self) {
        ruffle_core::wiiflash_inputlog::set_replay(self.seed, std::mem::take(&mut self.caps));
    }

    /// One main loop: delivers the recorded events up to the next recorded update and runs it. Returns false when the
    /// recording has ended (then the replay clock and replay state are cleared: the game continues live).
    pub fn step(&mut self, p: &mut ruffle_core::Player, run_frame: &mut dyn FnMut(&mut ruffle_core::Player),
                tick: &mut dyn FnMut(&mut ruffle_core::Player, ruffle_core::FloatDuration)) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if self.finished {
            return false;
        }
        while let Some(st) = self.steps.pop_front() {
            match st {
                Step::Event(e) => {
                    let keys = &self.keys;
                    match ruffle_core::wiiflash_inputlog::decode_event(&e, &|k| keys.iter().find(|d| ruffle_core::wiiflash_inputlog::encode_key(d) == k).copied()) {
                        Some(ev) => { p.handle_event(ev); }
                        None => self.bad_events += 1,
                    }
                }
                Step::MouseInStage(b) => p.set_mouse_in_stage(b),
                Step::Frame => {
                    run_frame(p);
                    self.done += 1;
                    self.frames_done += 1;
                    return true;
                }
                Step::Tick { dt, timer, frames } => {
                    ruffle_core::wiiflash_profile::M113_REPLAY_TIME.store(timer, Relaxed);
                    ruffle_core::wiiflash_inputlog::set_forced_frames(Some(frames));
                    tick(p, ruffle_core::FloatDuration::from_millis(dt));
                    ruffle_core::wiiflash_inputlog::set_forced_frames(None);
                    self.done += 1;
                    self.frames_done += frames as u64;
                    return true;
                }
            }
        }
        self.end();
        false
    }

    /// Ends the replay (recording finished, or the game closes): real clock, no forced frames, no replay seed/caps.
    pub fn end(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        if !self.finished {
            self.finished = true;
            ruffle_core::wiiflash_profile::M113_REPLAY_TIME.store(u32::MAX, Relaxed);
            ruffle_core::wiiflash_inputlog::set_forced_frames(None);
            ruffle_core::wiiflash_inputlog::clear_replay();
            self.steps = VecDeque::new();
        }
    }

    /// "REPLAY: <file>, update N of M" (+ finished / events not replayable).
    pub fn status(&self) -> String {
        format!("REPLAY: {}, update {} of {}{}{}", self.file, self.done, self.total,
            if self.finished { " (finished; live since)" } else { "" },
            if self.bad_events > 0 { format!(", {} events not replayable", self.bad_events) } else { String::new() })
    }

    /// Export line: status + Flash frames + recording facts.
    pub fn export_line(&self) -> String {
        format!("{} | Flash frames {} of {} | seed {:?} | {} | header {} | measure_at {:?}", self.status(), self.frames_done,
            self.frames_total, self.seed, self.notes, self.header, self.measure_at)
    }
}

impl Drop for Replay {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switch_file_names_and_measure_point() {
        assert_eq!(named_file(""), inputrec::LOG);
        assert_eq!(named_file("sm63.log\nmeasure_at=1300\n"), "sd:/wiiflash/sm63.log");
        assert_eq!(named_file("../x.log"), inputrec::LOG);
        assert_eq!(named_file("sd:/other/x.log"), inputrec::LOG);
        assert_eq!(named_file("measure_at=5"), inputrec::LOG);
        assert_eq!(measure_at("x.log\nmeasure_at=1300"), Some(1300));
        assert_eq!(measure_at("measure_at=7"), Some(7));
        assert_eq!(measure_at("x.log"), None);
    }
    #[test]
    fn recording_must_match_the_swf_and_counts_updates() {
        let t = format!("{} swf=Super%20Mario.swf w=854 h=480\nF\nE mm 1 2\nS 42\nT 31.2 100 1\nT 62.5 160 2\nP 9\n", inputrec::FORMAT);
        let r = from_text("sd:/wiiflash/m105-input.log", &t, "Super Mario.swf", None).unwrap();
        assert_eq!((r.total, r.frames_total, r.seed), (3, 4, Some(42)));
        assert_eq!(r.file, "m105-input.log");
        assert!(r.status().starts_with("REPLAY: m105-input.log, update 0 of 3"));
        assert!(from_text("f", &t, "other.swf", None).is_err());
    }
}
