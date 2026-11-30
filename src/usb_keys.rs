//! Mission 85: the physical USB keyboard keys SWFii's graphical keyboard mapping screen offers. ONE table drives the
//! drawing, the legends, the pointer hit test, the D-pad navigation, the physical-key detection, the profile
//! validation and the names: nothing else lists keys or hitboxes.
//!
//! The stable identifier of a key is its USB HID usage code (the `keycode` libogc's KEYBOARD_GetEvent reports, see
//! keyboard.rs). Labels are display only and are never stored.
//!
//! Geometry is in keyboard units (1 = a letter key) inside each section; browser/usbkbd.rs scales it to the
//! Coordinate Editor's keyboard_keys_region.

/// The three sections (tabs) of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Main = 0,
    Nav = 1,
    Numpad = 2,
}
pub const SECTIONS: [Section; 3] = [Section::Main, Section::Nav, Section::Numpad];
impl Section {
    /// The tab label.
    pub fn label(self) -> &'static str {
        match self {
            Section::Main => "Main Keyboard",
            Section::Nav => "Navigation / F-Keys",
            Section::Numpad => "Number Pad",
        }
    }
    /// Shorter tab label (used only if the long one does not fit its tab).
    pub fn short(self) -> &'static str {
        match self {
            Section::Main => "Main",
            Section::Nav => "Navigation",
            Section::Numpad => "Num Pad",
        }
    }
    pub fn index(self) -> usize {
        self as usize
    }
}

/// What the key does when it is not remapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// Detected, and by default sends its own Flash key (normal keyboard behaviour).
    Full,
    /// Detected and remappable, but Flash has no key code for it, so by default a game receives nothing
    /// (Windows keys, Menu key, Print Screen).
    NoFlashKey,
}

/// An arrow drawn instead of a text legend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    None,
    Up,
    Down,
    Left,
    Right,
}

/// One physical key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UsbKey {
    /// USB HID usage code: the stable identifier (profile `u<code>=` lines, detection).
    pub code: u8,
    /// Key-cap legend, and a shorter one used only when the legend does not fit the key.
    pub legend: &'static str,
    pub short: &'static str,
    /// Small second legend (Number Pad keys: their Num Lock off function).
    pub sub: &'static str,
    pub glyph: Glyph,
    /// Full physical name (assignment region, list title). Distinguishes Left / Right and Numpad / main keys.
    pub name: &'static str,
    pub section: Section,
    /// Position and size in keyboard units inside the section.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub support: Support,
}

const fn k(code: u8, legend: &'static str, name: &'static str, section: Section, x: f32, y: f32, w: f32, h: f32) -> UsbKey {
    UsbKey { code, legend, short: legend, sub: "", glyph: Glyph::None, name, section, x, y, w, h, support: Support::Full }
}
const fn ks(code: u8, legend: &'static str, short: &'static str, name: &'static str, section: Section, x: f32, y: f32, w: f32, h: f32) -> UsbKey {
    UsbKey { code, legend, short, sub: "", glyph: Glyph::None, name, section, x, y, w, h, support: Support::Full }
}
const fn nf(mut key: UsbKey) -> UsbKey {
    key.support = Support::NoFlashKey;
    key
}
const fn arrow(code: u8, glyph: Glyph, name: &'static str, x: f32, y: f32) -> UsbKey {
    UsbKey { code, legend: "", short: "", sub: "", glyph, name, section: Section::Nav, x, y, w: 1.5, h: 1.5, support: Support::Full }
}
const fn pad(code: u8, legend: &'static str, sub: &'static str, name: &'static str, x: f32, y: f32, w: f32, h: f32) -> UsbKey {
    UsbKey { code, legend, short: legend, sub, glyph: Glyph::None, name, section: Section::Numpad, x, y, w, h, support: Support::Full }
}

use Section::{Main as M, Nav as N};

/// Every key the screen offers. Main: a 15 x 5 unit US (ANSI) layout. Navigation: Esc and F1-F12 on top, the
/// Print Screen / Insert / Delete block bottom left, the inverted-T arrows (larger keys) bottom right, 14.5 x 4.5
/// units. Number Pad: the standard 4 x 5 unit pad (tall + and Enter, double-width 0).
pub const USB_KEYS: [UsbKey; 104] = [
    // ---------------------------------------------------------------- Main keyboard
    k(53, "`", "Backquote (`)", M, 0.0, 0.0, 1.0, 1.0),
    k(30, "1", "1 (number row)", M, 1.0, 0.0, 1.0, 1.0),
    k(31, "2", "2 (number row)", M, 2.0, 0.0, 1.0, 1.0),
    k(32, "3", "3 (number row)", M, 3.0, 0.0, 1.0, 1.0),
    k(33, "4", "4 (number row)", M, 4.0, 0.0, 1.0, 1.0),
    k(34, "5", "5 (number row)", M, 5.0, 0.0, 1.0, 1.0),
    k(35, "6", "6 (number row)", M, 6.0, 0.0, 1.0, 1.0),
    k(36, "7", "7 (number row)", M, 7.0, 0.0, 1.0, 1.0),
    k(37, "8", "8 (number row)", M, 8.0, 0.0, 1.0, 1.0),
    k(38, "9", "9 (number row)", M, 9.0, 0.0, 1.0, 1.0),
    k(39, "0", "0 (number row)", M, 10.0, 0.0, 1.0, 1.0),
    k(45, "-", "Minus (-)", M, 11.0, 0.0, 1.0, 1.0),
    k(46, "=", "Equals (=)", M, 12.0, 0.0, 1.0, 1.0),
    ks(42, "Backspace", "Bksp", "Backspace", M, 13.0, 0.0, 2.0, 1.0),
    k(43, "Tab", "Tab", M, 0.0, 1.0, 1.5, 1.0),
    k(20, "Q", "Q", M, 1.5, 1.0, 1.0, 1.0),
    k(26, "W", "W", M, 2.5, 1.0, 1.0, 1.0),
    k(8, "E", "E", M, 3.5, 1.0, 1.0, 1.0),
    k(21, "R", "R", M, 4.5, 1.0, 1.0, 1.0),
    k(23, "T", "T", M, 5.5, 1.0, 1.0, 1.0),
    k(28, "Y", "Y", M, 6.5, 1.0, 1.0, 1.0),
    k(24, "U", "U", M, 7.5, 1.0, 1.0, 1.0),
    k(12, "I", "I", M, 8.5, 1.0, 1.0, 1.0),
    k(18, "O", "O", M, 9.5, 1.0, 1.0, 1.0),
    k(19, "P", "P", M, 10.5, 1.0, 1.0, 1.0),
    k(47, "[", "Left Bracket ([)", M, 11.5, 1.0, 1.0, 1.0),
    k(48, "]", "Right Bracket (])", M, 12.5, 1.0, 1.0, 1.0),
    k(49, "\\", "Backslash (\\)", M, 13.5, 1.0, 1.5, 1.0),
    ks(57, "Caps Lock", "Caps", "Caps Lock", M, 0.0, 2.0, 1.75, 1.0),
    k(4, "A", "A", M, 1.75, 2.0, 1.0, 1.0),
    k(22, "S", "S", M, 2.75, 2.0, 1.0, 1.0),
    k(7, "D", "D", M, 3.75, 2.0, 1.0, 1.0),
    k(9, "F", "F", M, 4.75, 2.0, 1.0, 1.0),
    k(10, "G", "G", M, 5.75, 2.0, 1.0, 1.0),
    k(11, "H", "H", M, 6.75, 2.0, 1.0, 1.0),
    k(13, "J", "J", M, 7.75, 2.0, 1.0, 1.0),
    k(14, "K", "K", M, 8.75, 2.0, 1.0, 1.0),
    k(15, "L", "L", M, 9.75, 2.0, 1.0, 1.0),
    k(51, ";", "Semicolon (;)", M, 10.75, 2.0, 1.0, 1.0),
    k(52, "'", "Apostrophe (')", M, 11.75, 2.0, 1.0, 1.0),
    k(40, "Enter", "Enter (main keyboard)", M, 12.75, 2.0, 2.25, 1.0),
    k(225, "Shift", "Left Shift", M, 0.0, 3.0, 2.25, 1.0),
    k(29, "Z", "Z", M, 2.25, 3.0, 1.0, 1.0),
    k(27, "X", "X", M, 3.25, 3.0, 1.0, 1.0),
    k(6, "C", "C", M, 4.25, 3.0, 1.0, 1.0),
    k(25, "V", "V", M, 5.25, 3.0, 1.0, 1.0),
    k(5, "B", "B", M, 6.25, 3.0, 1.0, 1.0),
    k(17, "N", "N", M, 7.25, 3.0, 1.0, 1.0),
    k(16, "M", "M", M, 8.25, 3.0, 1.0, 1.0),
    k(54, ",", "Comma (,)", M, 9.25, 3.0, 1.0, 1.0),
    k(55, ".", "Period (.)", M, 10.25, 3.0, 1.0, 1.0),
    k(56, "/", "Slash (/)", M, 11.25, 3.0, 1.0, 1.0),
    k(229, "Shift", "Right Shift", M, 12.25, 3.0, 2.75, 1.0),
    k(224, "Ctrl", "Left Ctrl", M, 0.0, 4.0, 1.25, 1.0),
    nf(k(227, "Win", "Left Windows (GUI)", M, 1.25, 4.0, 1.25, 1.0)),
    k(226, "Alt", "Left Alt", M, 2.5, 4.0, 1.25, 1.0),
    k(44, "Space", "Spacebar", M, 3.75, 4.0, 6.25, 1.0),
    k(230, "Alt", "Right Alt", M, 10.0, 4.0, 1.25, 1.0),
    nf(k(231, "Win", "Right Windows (GUI)", M, 11.25, 4.0, 1.25, 1.0)),
    nf(k(101, "Menu", "Menu", M, 12.5, 4.0, 1.25, 1.0)),
    k(228, "Ctrl", "Right Ctrl", M, 13.75, 4.0, 1.25, 1.0),
    // ---------------------------------------------------------------- Navigation / F-keys
    k(41, "Esc", "Escape", N, 0.0, 0.0, 1.0, 1.0),
    k(58, "F1", "F1", N, 1.5, 0.0, 1.0, 1.0),
    k(59, "F2", "F2", N, 2.5, 0.0, 1.0, 1.0),
    k(60, "F3", "F3", N, 3.5, 0.0, 1.0, 1.0),
    k(61, "F4", "F4", N, 4.5, 0.0, 1.0, 1.0),
    k(62, "F5", "F5", N, 6.0, 0.0, 1.0, 1.0),
    k(63, "F6", "F6", N, 7.0, 0.0, 1.0, 1.0),
    k(64, "F7", "F7", N, 8.0, 0.0, 1.0, 1.0),
    k(65, "F8", "F8", N, 9.0, 0.0, 1.0, 1.0),
    k(66, "F9", "F9", N, 10.5, 0.0, 1.0, 1.0),
    k(67, "F10", "F10", N, 11.5, 0.0, 1.0, 1.0),
    k(68, "F11", "F11", N, 12.5, 0.0, 1.0, 1.0),
    k(69, "F12", "F12", N, 13.5, 0.0, 1.0, 1.0),
    nf(ks(70, "Print Scr", "PrtSc", "Print Screen", N, 0.0, 1.5, 1.75, 1.0)),
    ks(71, "Scroll Lock", "ScrLk", "Scroll Lock", N, 1.75, 1.5, 1.75, 1.0),
    k(72, "Pause", "Pause / Break", N, 3.5, 1.5, 1.75, 1.0),
    ks(73, "Insert", "Ins", "Insert", N, 0.0, 2.5, 1.75, 1.0),
    k(74, "Home", "Home", N, 1.75, 2.5, 1.75, 1.0),
    ks(75, "Page Up", "PgUp", "Page Up", N, 3.5, 2.5, 1.75, 1.0),
    ks(76, "Delete", "Del", "Delete", N, 0.0, 3.5, 1.75, 1.0),
    k(77, "End", "End", N, 1.75, 3.5, 1.75, 1.0),
    ks(78, "Page Down", "PgDn", "Page Down", N, 3.5, 3.5, 1.75, 1.0),
    arrow(82, Glyph::Up, "Up Arrow", 11.5, 1.5),
    arrow(80, Glyph::Left, "Left Arrow", 10.0, 3.0),
    arrow(81, Glyph::Down, "Down Arrow", 11.5, 3.0),
    arrow(79, Glyph::Right, "Right Arrow", 13.0, 3.0),
    // ---------------------------------------------------------------- Number pad
    UsbKey { short: "NumLk", ..pad(83, "Num Lock", "", "Num Lock", 0.0, 0.0, 1.0, 1.0) },
    pad(84, "/", "", "Numpad /", 1.0, 0.0, 1.0, 1.0),
    pad(85, "*", "", "Numpad *", 2.0, 0.0, 1.0, 1.0),
    pad(86, "-", "", "Numpad -", 3.0, 0.0, 1.0, 1.0),
    pad(95, "7", "Home", "Numpad 7", 0.0, 1.0, 1.0, 1.0),
    pad(96, "8", "Up", "Numpad 8", 1.0, 1.0, 1.0, 1.0),
    pad(97, "9", "PgUp", "Numpad 9", 2.0, 1.0, 1.0, 1.0),
    pad(87, "+", "", "Numpad +", 3.0, 1.0, 1.0, 2.0),
    pad(92, "4", "Left", "Numpad 4", 0.0, 2.0, 1.0, 1.0),
    pad(93, "5", "", "Numpad 5", 1.0, 2.0, 1.0, 1.0),
    pad(94, "6", "Right", "Numpad 6", 2.0, 2.0, 1.0, 1.0),
    pad(89, "1", "End", "Numpad 1", 0.0, 3.0, 1.0, 1.0),
    pad(90, "2", "Down", "Numpad 2", 1.0, 3.0, 1.0, 1.0),
    pad(91, "3", "PgDn", "Numpad 3", 2.0, 3.0, 1.0, 1.0),
    pad(88, "Enter", "", "Numpad Enter", 3.0, 3.0, 1.0, 2.0),
    pad(98, "0", "Ins", "Numpad 0", 0.0, 4.0, 2.0, 1.0),
    pad(99, ".", "Del", "Numpad .", 2.0, 4.0, 1.0, 1.0),
];

/// Section sizes in keyboard units (width, height).
pub fn section_units(s: Section) -> (f32, f32) {
    match s {
        Section::Main => (15.0, 5.0),
        Section::Nav => (14.5, 4.5),
        Section::Numpad => (4.0, 5.0),
    }
}

/// The key with this HID code (None: not on SWFii's keyboard).
pub fn find(code: u8) -> Option<&'static UsbKey> {
    USB_KEYS.iter().find(|k| k.code == code)
}
/// The keys of one section, in table order.
pub fn section_keys(s: Section) -> impl Iterator<Item = &'static UsbKey> {
    USB_KEYS.iter().filter(move |k| k.section == s)
}
