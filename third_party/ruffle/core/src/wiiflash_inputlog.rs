//! WiiFlash Mission 105: input record / replay hooks inside the player.
//!
//! RECORD (Wii: SD:/wiiflash/m105-inputrec.txt; PC: WIIFLASH_INPUTREC): every Flash-visible input and every
//! non-deterministic value the player consumes is appended as one text line to a bounded in-memory buffer that the
//! host drains and writes to a file every few seconds (never per frame):
//!   `T <dt ms> <getTimer base ms> <frames>`  one effective `Player::tick` (after the is_playing check) and the
//!                                    number of frames it ran (measured frame times and audio skew decide it)
//!   `F`                               one direct `run_frame` (the host's first update; written by the host)
//!   `P <bytes>`                       root movie bytes preloaded after each run_frame's preload (while loading)
//!   `I <0|1>`                         `set_mouse_in_stage` changed
//!   `S <seed>`                        Math.random seed (first use)
//!   `E ...`                           one `handle_event` (see `encode_event`)
//! REPLAY (PC harness, WIIFLASH_REPLAY): the host feeds the events and ticks back in order; this module supplies
//! the recorded seed and caps preloading at the recorded byte counts (one per run_frame), and the host sets
//! getTimer from the `T` line. Off by default; with recording off, each hook is one relaxed atomic load.
use crate::events::{KeyDescriptor, LogicalKey, MouseButton, MouseWheelDelta, PlayerEvent, TextControlCode};
use std::collections::VecDeque;
use std::fmt::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::Relaxed};
use std::sync::Mutex;

/// Recording on.
pub static REC: AtomicBool = AtomicBool::new(false);
/// Recording stopped because the pending buffer was full (the host did not drain it in time).
pub static OVERFLOW: AtomicBool = AtomicBool::new(false);
/// Lines and bytes recorded since the last `start`.
pub static LINES: AtomicU32 = AtomicU32::new(0);
pub static BYTES: AtomicU32 = AtomicU32::new(0);
/// Pending text is bounded: when the host does not drain it, recording stops (OVERFLOW) instead of growing.
pub const MAX_PENDING: usize = 512 * 1024;

static BUF: Mutex<String> = Mutex::new(String::new());
/// Replay: Math.random seed (used when HAS_SEED).
static SEED: AtomicU32 = AtomicU32::new(0);
static HAS_SEED: AtomicBool = AtomicBool::new(false);
static CAPS: Mutex<VecDeque<u32>> = Mutex::new(VecDeque::new());

/// WiiFlash Mission 142 (A2): see crate::wiiflash_m142::prewarm.
pub fn m142_prewarm() {
    drop(BUF.lock());
    drop(CAPS.lock());
}
static REPLAY: AtomicBool = AtomicBool::new(false);
/// last mouse-in-stage state written (2 = none yet)
static LAST_I: AtomicU8 = AtomicU8::new(2);

#[inline]
pub fn on() -> bool {
    REC.load(Relaxed)
}

/// Starts a recording (clears the pending buffer and the counters). `header` is the first line.
pub fn start(header: &str) {
    let mut b = BUF.lock().unwrap();
    b.clear();
    b.push_str(header);
    b.push('\n');
    LINES.store(1, Relaxed);
    BYTES.store(header.len() as u32 + 1, Relaxed);
    OVERFLOW.store(false, Relaxed);
    LAST_I.store(2, Relaxed);
    REC.store(true, Relaxed);
}

pub fn stop() {
    REC.store(false, Relaxed);
}

/// Takes the pending text (the host appends it to its file).
pub fn take() -> String {
    std::mem::take(&mut *BUF.lock().unwrap())
}

/// Appends one line (no-op when recording is off).
pub fn line(f: impl FnOnce(&mut String)) {
    if !on() {
        return;
    }
    let mut b = BUF.lock().unwrap();
    if b.len() >= MAX_PENDING {
        OVERFLOW.store(true, Relaxed);
        REC.store(false, Relaxed);
        return;
    }
    let n0 = b.len();
    f(&mut b);
    b.push('\n');
    LINES.fetch_add(1, Relaxed);
    BYTES.fetch_add((b.len() - n0) as u32, Relaxed);
}

pub fn tick(dt_ms: f64, timer_ms: u32, frames: u32) {
    line(|b| {
        let _ = write!(b, "T {dt_ms} {timer_ms} {frames}");
    });
}

pub fn preload(bytes: u32) {
    line(|b| {
        let _ = write!(b, "P {bytes}");
    });
}

/// Replay: the frame count of the next `Player::tick` (u32::MAX = not forced).
static FORCED: AtomicU32 = AtomicU32::new(u32::MAX);

pub fn set_forced_frames(n: Option<u32>) {
    FORCED.store(n.unwrap_or(u32::MAX), Relaxed);
}

pub fn forced_frames() -> Option<u32> {
    match FORCED.load(Relaxed) {
        u32::MAX => None,
        n => Some(n),
    }
}

pub fn mouse_in_stage(is_in: bool) {
    if on() && LAST_I.swap(is_in as u8, Relaxed) != is_in as u8 {
        line(|b| {
            let _ = write!(b, "I {}", is_in as u8);
        });
    }
}

/// The Math.random seed: the replayed one, else `seed` (recorded).
pub fn seed(seed: u32) -> u32 {
    let s = if HAS_SEED.load(Relaxed) { SEED.load(Relaxed) } else { seed };
    line(|b| {
        let _ = write!(b, "S {s}");
    });
    s
}

pub fn event(e: &PlayerEvent) {
    if on() {
        line(|b| encode_event(e, b));
    }
}

/// Replay setup: seed (None = the player's own) and the preload byte caps, one per run_frame while loading.
pub fn set_replay(seed: Option<u32>, caps: Vec<u32>) {
    SEED.store(seed.unwrap_or(0), Relaxed);
    HAS_SEED.store(seed.is_some(), Relaxed);
    *CAPS.lock().unwrap() = caps.into();
    REPLAY.store(true, Relaxed);
}

pub fn clear_replay() {
    HAS_SEED.store(false, Relaxed);
    CAPS.lock().unwrap().clear();
    REPLAY.store(false, Relaxed);
}

/// Replay: the byte cap for this run_frame's preload (None = no cap: not replaying, or no more recorded caps).
pub fn next_preload_cap() -> Option<u32> {
    if !REPLAY.load(Relaxed) {
        return None;
    }
    CAPS.lock().unwrap().pop_front()
}

fn button_name(b: MouseButton) -> &'static str {
    match b {
        MouseButton::Left => "Left",
        MouseButton::Right => "Right",
        MouseButton::Middle => "Middle",
        MouseButton::Unknown => "Unknown",
    }
}

fn button_from(s: &str) -> Option<MouseButton> {
    Some(match s {
        "Left" => MouseButton::Left,
        "Right" => MouseButton::Right,
        "Middle" => MouseButton::Middle,
        "Unknown" => MouseButton::Unknown,
        _ => return None,
    })
}

/// The key's text form (also the lookup key of the replaying host's key table).
pub fn encode_key(k: &KeyDescriptor) -> String {
    let l = match k.logical_key {
        LogicalKey::Character(c) => format!("c{}", c as u32),
        LogicalKey::Named(n) => format!("n{n:?}"),
        LogicalKey::Unknown => "u".to_string(),
    };
    format!("{:?}/{l}/{:?}", k.physical_key, k.key_location)
}

pub const TEXT_CONTROL_CODES: [TextControlCode; 25] = {
    use TextControlCode::*;
    [MoveLeft, MoveLeftWord, MoveLeftLine, MoveLeftDocument, MoveRight, MoveRightWord, MoveRightLine,
     MoveRightDocument, SelectLeft, SelectLeftWord, SelectLeftLine, SelectLeftDocument, SelectRight, SelectRightWord,
     SelectRightLine, SelectRightDocument, SelectAll, Copy, Paste, Cut, Backspace, BackspaceWord, Enter, Delete,
     DeleteWord]
};

/// `E ...` line body for one event (f64 values in Rust's shortest round-trip form).
pub fn encode_event(e: &PlayerEvent, b: &mut String) {
    let _ = match e {
        PlayerEvent::MouseMove { x, y } => write!(b, "E mm {x} {y}"),
        PlayerEvent::MouseDown { x, y, button, index } => match index {
            Some(i) => write!(b, "E md {x} {y} {} {i}", button_name(*button)),
            None => write!(b, "E md {x} {y} {} -", button_name(*button)),
        },
        PlayerEvent::MouseUp { x, y, button } => write!(b, "E mu {x} {y} {}", button_name(*button)),
        PlayerEvent::MouseLeave => write!(b, "E ml"),
        PlayerEvent::MouseWheel { delta: MouseWheelDelta::Lines(v) } => write!(b, "E mw l {v}"),
        PlayerEvent::MouseWheel { delta: MouseWheelDelta::Pixels(v) } => write!(b, "E mw p {v}"),
        PlayerEvent::KeyDown { key } => write!(b, "E kd {}", encode_key(key)),
        PlayerEvent::KeyUp { key } => write!(b, "E ku {}", encode_key(key)),
        PlayerEvent::TextInput { codepoint } => write!(b, "E ti {}", *codepoint as u32),
        PlayerEvent::TextControl { code } => write!(b, "E tc {code:?}"),
        PlayerEvent::FocusGained => write!(b, "E fg"),
        PlayerEvent::FocusLost => write!(b, "E fl"),
        other => write!(b, "E ? {}", format!("{other:?}").replace('\n', " ")),
    };
}

/// Parses an `E ...` line body (after "E "). Keys are resolved by `key` (the host's table of every key it can
/// produce). None: not an event this player can replay (unknown key, unsupported kind, malformed).
pub fn decode_event(s: &str, key: &dyn Fn(&str) -> Option<KeyDescriptor>) -> Option<PlayerEvent> {
    let (kind, rest) = s.split_once(' ').unwrap_or((s, ""));
    let f: Vec<&str> = rest.split(' ').collect();
    let num = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok());
    Some(match kind {
        "mm" => PlayerEvent::MouseMove { x: num(0)?, y: num(1)? },
        "md" => PlayerEvent::MouseDown {
            x: num(0)?,
            y: num(1)?,
            button: button_from(f.get(2)?)?,
            index: match *f.get(3)? {
                "-" => None,
                v => Some(v.parse().ok()?),
            },
        },
        "mu" => PlayerEvent::MouseUp { x: num(0)?, y: num(1)?, button: button_from(f.get(2)?)? },
        "ml" => PlayerEvent::MouseLeave,
        "mw" => PlayerEvent::MouseWheel {
            delta: match *f.first()? {
                "l" => MouseWheelDelta::Lines(num(1)?),
                "p" => MouseWheelDelta::Pixels(num(1)?),
                _ => return None,
            },
        },
        "kd" => PlayerEvent::KeyDown { key: key(rest)? },
        "ku" => PlayerEvent::KeyUp { key: key(rest)? },
        "ti" => PlayerEvent::TextInput { codepoint: char::from_u32(rest.parse().ok()?)? },
        "tc" => PlayerEvent::TextControl { code: *TEXT_CONTROL_CODES.iter().find(|c| format!("{c:?}") == rest)? },
        "fg" => PlayerEvent::FocusGained,
        "fl" => PlayerEvent::FocusLost,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{KeyLocation, NamedKey, PhysicalKey};

    fn keys() -> Vec<KeyDescriptor> {
        vec![
            KeyDescriptor { physical_key: PhysicalKey::KeyA, logical_key: LogicalKey::Character('a'), key_location: KeyLocation::Standard },
            KeyDescriptor { physical_key: PhysicalKey::ArrowLeft, logical_key: LogicalKey::Named(NamedKey::ArrowLeft), key_location: KeyLocation::Standard },
        ]
    }

    #[test]
    fn m105_event_round_trip() {
        let k = keys();
        let lookup = |s: &str| k.iter().find(|d| encode_key(d) == s).copied();
        let events = vec![
            PlayerEvent::MouseMove { x: 123.456789, y: -0.1 },
            PlayerEvent::MouseDown { x: 1.0, y: 2.5, button: MouseButton::Left, index: Some(1) },
            PlayerEvent::MouseDown { x: 1.0, y: 2.5, button: MouseButton::Right, index: None },
            PlayerEvent::MouseUp { x: 3.0, y: 4.0, button: MouseButton::Left },
            PlayerEvent::MouseLeave,
            PlayerEvent::MouseWheel { delta: MouseWheelDelta::Lines(-3.0) },
            PlayerEvent::MouseWheel { delta: MouseWheelDelta::Pixels(12.5) },
            PlayerEvent::KeyDown { key: k[0] },
            PlayerEvent::KeyUp { key: k[1] },
            PlayerEvent::TextInput { codepoint: 'é' },
            PlayerEvent::TextControl { code: TextControlCode::Backspace },
            PlayerEvent::FocusGained,
            PlayerEvent::FocusLost,
        ];
        for e in events {
            let mut s = String::new();
            encode_event(&e, &mut s);
            let d = decode_event(s.strip_prefix("E ").unwrap(), &lookup).unwrap_or_else(|| panic!("decode {s}"));
            assert_eq!(format!("{e:?}"), format!("{d:?}"), "{s}");
        }
        // every text control code round-trips
        for c in TEXT_CONTROL_CODES {
            let mut s = String::new();
            encode_event(&PlayerEvent::TextControl { code: c }, &mut s);
            assert!(decode_event(&s[2..], &lookup).is_some(), "{s}");
        }
    }

    #[test]
    fn m105_malformed_and_truncated_lines_are_rejected() {
        let lookup = |_: &str| None;
        for s in ["", "mm", "mm 1", "mm x 2", "md 1 2", "md 1 2 Left", "md 1 2 Bogus 0", "mu 1 2", "mw q 1", "mw l",
                  "kd ArrowLeft/nArrowLeft/Standard", "ti", "ti 55296", "tc Nope", "zz 1 2"] {
            assert!(decode_event(s, &lookup).is_none(), "{s:?}");
        }
    }

    #[test]
    fn m105_buffer_is_bounded_and_seed_and_frames_replay() {
        // (single test: the module state is global)
        start("H test");
        for i in 0..200_000u32 {
            tick(33.333, i, 1);
        }
        assert!(OVERFLOW.load(Relaxed), "a full buffer stops the recording");
        assert!(!on());
        let t = take();
        assert!(t.len() <= MAX_PENDING + 64, "{}", t.len());
        assert!(t.starts_with("H test\nT 33.333 0 1\n"));
        assert!(t.ends_with('\n'), "only whole lines");
        tick(1.0, 1, 1); // off: nothing recorded
        assert!(take().is_empty());
        set_replay(Some(77), vec![10, 20]);
        assert_eq!(seed(5), 77);
        assert_eq!(next_preload_cap(), Some(10));
        assert_eq!(next_preload_cap(), Some(20));
        assert_eq!(next_preload_cap(), None);
        clear_replay();
        assert_eq!(seed(5), 5);
        assert_eq!(next_preload_cap(), None);
        set_forced_frames(Some(2));
        assert_eq!(forced_frames(), Some(2));
        set_forced_frames(None);
        assert_eq!(forced_frames(), None);
    }
}
