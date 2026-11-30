//! Wii Remote -> Flash input mapping.
//!
//! The pointer is always the Flash mouse. HOME (player menu) and ONE
//! (diagnostics) are reserved for the player and never reach the game. Every
//! other button maps to a Flash mouse button, a Flash key, or nothing.
//!
//! Defaults can be overridden by text files (later files win):
//!   sd:/wiiflash/controls.txt            global
//!   <game>.controls.txt next to the SWF  per game (e.g. mygame.controls.txt)
//! Format, one per line, '#' starts a comment:
//!   A = MouseLeft        B = MouseRight      TWO = Space
//!   UP = ArrowUp         PLUS = Enter        MINUS = None
//! Keys: Space Enter Escape Tab Backspace Shift Control ArrowUp ArrowDown
//!       ArrowLeft ArrowRight (or Up Down Left Right), A-Z, 0-9.
use ruffle_core::events::{KeyDescriptor, KeyLocation, LogicalKey, NamedKey, PhysicalKey};

/// Button bits delivered by the C host (`wiiflash_host_input`).
pub mod bit {
    pub const HOME: u32 = 1 << 0;
    pub const A: u32 = 1 << 1;
    pub const B: u32 = 1 << 2;
    pub const PLUS: u32 = 1 << 3;
    pub const MINUS: u32 = 1 << 4;
    pub const ONE: u32 = 1 << 5;
    pub const TWO: u32 = 1 << 6;
    pub const UP: u32 = 1 << 7;
    pub const DOWN: u32 = 1 << 8;
    pub const LEFT: u32 = 1 << 9;
    pub const RIGHT: u32 = 1 << 10;
}

/// Game-mappable buttons (HOME and ONE are reserved for the player).
pub const BUTTONS: [(&str, u32); 9] = [
    ("A", bit::A),
    ("B", bit::B),
    ("PLUS", bit::PLUS),
    ("MINUS", bit::MINUS),
    ("TWO", bit::TWO),
    ("UP", bit::UP),
    ("DOWN", bit::DOWN),
    ("LEFT", bit::LEFT),
    ("RIGHT", bit::RIGHT),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    None,
    MouseLeft,
    MouseRight,
    Key(PhysicalKey, LogicalKey),
}

impl Action {
    pub fn name(&self) -> String {
        match self {
            Action::None => "None".into(),
            Action::MouseLeft => "MouseLeft".into(),
            Action::MouseRight => "MouseRight".into(),
            Action::Key(p, _) => format!("{p:?}"),
        }
    }
}

pub fn key_descriptor(p: PhysicalKey, l: LogicalKey) -> KeyDescriptor {
    KeyDescriptor { physical_key: p, logical_key: l, key_location: KeyLocation::Standard }
}

/// Key name -> (physical, logical) key, as a desktop keyboard would report it.
pub fn key_from_name(name: &str) -> Option<(PhysicalKey, LogicalKey)> {
    use NamedKey as N;
    use PhysicalKey as P;
    let n = name.trim();
    let named = |p, k| Some((p, LogicalKey::Named(k)));
    match n.to_ascii_lowercase().as_str() {
        "space" => return Some((P::Space, LogicalKey::Character(' '))),
        "enter" | "return" => return named(P::Enter, N::Enter),
        "escape" | "esc" => return named(P::Escape, N::Escape),
        "tab" => return named(P::Tab, N::Tab),
        "backspace" => return named(P::Backspace, N::Backspace),
        "delete" | "del" => return named(P::Delete, N::Delete),
        "shift" => return named(P::ShiftLeft, N::Shift),
        "control" | "ctrl" => return named(P::ControlLeft, N::Control),
        "arrowup" | "up" => return named(P::ArrowUp, N::ArrowUp),
        "arrowdown" | "down" => return named(P::ArrowDown, N::ArrowDown),
        "arrowleft" | "left" => return named(P::ArrowLeft, N::ArrowLeft),
        "arrowright" | "right" => return named(P::ArrowRight, N::ArrowRight),
        _ => {}
    }
    let mut chars = n.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
    const LETTERS: [PhysicalKey; 26] = [
        P::KeyA, P::KeyB, P::KeyC, P::KeyD, P::KeyE, P::KeyF, P::KeyG, P::KeyH, P::KeyI, P::KeyJ, P::KeyK, P::KeyL,
        P::KeyM, P::KeyN, P::KeyO, P::KeyP, P::KeyQ, P::KeyR, P::KeyS, P::KeyT, P::KeyU, P::KeyV, P::KeyW, P::KeyX,
        P::KeyY, P::KeyZ,
    ];
    const DIGITS: [PhysicalKey; 10] =
        [P::Digit0, P::Digit1, P::Digit2, P::Digit3, P::Digit4, P::Digit5, P::Digit6, P::Digit7, P::Digit8, P::Digit9];
    if c.is_ascii_alphabetic() {
        let l = c.to_ascii_lowercase();
        return Some((LETTERS[(l as u8 - b'a') as usize], LogicalKey::Character(l)));
    }
    if c.is_ascii_digit() {
        return Some((DIGITS[(c as u8 - b'0') as usize], LogicalKey::Character(c)));
    }
    None
}

pub fn action_from_name(name: &str) -> Option<Action> {
    match name.trim().to_ascii_lowercase().as_str() {
        "none" | "" => Some(Action::None),
        "mouseleft" | "mouse" | "click" => Some(Action::MouseLeft),
        "mouseright" => Some(Action::MouseRight),
        _ => key_from_name(name).map(|(p, l)| Action::Key(p, l)),
    }
}

#[derive(Clone, Debug)]
pub struct Controls {
    pub map: [Action; 9],
}

impl Default for Controls {
    fn default() -> Self {
        let k = |n: &str| {
            let (p, l) = key_from_name(n).unwrap();
            Action::Key(p, l)
        };
        Self {
            map: [
                Action::MouseLeft,  // A
                Action::MouseRight, // B
                k("Enter"),         // PLUS
                k("Escape"),        // MINUS
                k("Space"),         // TWO
                k("ArrowUp"),
                k("ArrowDown"),
                k("ArrowLeft"),
                k("ArrowRight"),
            ],
        }
    }
}

impl Controls {
    /// Apply an override file. Returns human-readable warnings for bad lines.
    pub fn apply(&mut self, text: &str, source: &str) -> Vec<String> {
        let mut warn = Vec::new();
        for (no, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((b, a)) = line.split_once('=') else {
                warn.push(format!("{source}:{}: expected BUTTON = ACTION", no + 1));
                continue;
            };
            let b = b.trim().to_ascii_uppercase();
            let Some(i) = BUTTONS.iter().position(|(n, _)| *n == b) else {
                warn.push(format!("{source}:{}: unknown or reserved button '{b}'", no + 1));
                continue;
            };
            match action_from_name(a) {
                Some(act) => self.map[i] = act,
                None => warn.push(format!("{source}:{}: unknown action '{}'", no + 1, a.trim())),
            }
        }
        warn
    }

    pub fn summary(&self) -> String {
        BUTTONS.iter().zip(self.map.iter()).map(|((n, _), a)| format!("{n}={}", a.name())).collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_overrides() {
        let mut c = Controls::default();
        assert_eq!(c.map[0], Action::MouseLeft);
        let w = c.apply("# comment\nTWO = z\nUP=None\nHOME = Space\nB = bogus\nnonsense\n", "t");
        assert_eq!(c.map[4], Action::Key(PhysicalKey::KeyZ, LogicalKey::Character('z')));
        assert_eq!(c.map[5], Action::None);
        assert_eq!(w.len(), 3, "{w:?}"); // reserved HOME, bogus action, missing '='
    }
    #[test]
    fn key_names() {
        assert!(key_from_name("ArrowLeft").is_some());
        assert!(key_from_name("7").is_some());
        assert!(key_from_name("F13").is_none());
    }
}
