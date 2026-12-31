//! Mission 18: controller picker and pause menu.
//!
//! Plain state machines with no console or hardware access, so navigation can be
//! exercised on the PC. The Wii driver (src/controls_menu.rs) feeds them button
//! transitions, draws `lines()` and acts on the returned `MenuExit`. Menu input is
//! consumed here and never reaches the running SWF.
use crate::controls::bit;
use crate::gamepad::{self, Binding, Profile};
use crate::player2::{self, Pick, Player2, Present2, PICKS};

// ------------------------------------------------------------------ text output
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Title,
    Normal,
    Selected,
    Help,
    Warn,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub style: Style,
}
fn line(text: impl Into<String>, style: Style) -> Line {
    Line { text: text.into(), style }
}

/// UP/DOWN stepping with the same auto-repeat as the game list.
#[derive(Default)]
struct Nav {
    repeat: u32,
}
impl Nav {
    fn step(&mut self, down: u32, held: u32) -> i32 {
        let mask = bit::UP | bit::DOWN;
        let active = if down & mask != 0 {
            self.repeat = 0;
            down & mask
        } else if held & mask != 0 {
            self.repeat += 1;
            if self.repeat > 18 && self.repeat % 4 == 0 { held & mask } else { 0 }
        } else {
            self.repeat = 0;
            0
        };
        if active & bit::UP != 0 { -1 } else if active & bit::DOWN != 0 { 1 } else { 0 }
    }
}
fn wrap(sel: usize, step: i32, n: usize) -> usize {
    (sel as i32 + step).rem_euclid(n.max(1) as i32) as usize
}

// ------------------------------------------------------------------ controllers
/// What is connected right now.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Present {
    pub remote: bool,
    pub nunchuk: bool,
    pub classic: bool,
    pub gamecube: [bool; 4],
    pub usb_keyboard: bool,
}
impl Present {
    pub fn device(&self, device: u8) -> bool {
        match device {
            0 => self.remote,
            1..=4 => self.gamecube[device as usize - 1],
            5 => self.classic,
            6 => self.usb_keyboard,
            _ => false,
        }
    }
    fn first_gamecube(&self) -> Option<u8> {
        self.gamecube.iter().position(|c| *c).map(|i| i as u8 + 1)
    }
}

/// Mission 79: the six controller-list entries, in the order the mission asks for. Each maps onto an existing input
/// backend (gamepad::DEVICES): the Wii Remote (device 0) in two holds and with the Nunchuk, the USB keyboard (6),
/// the Classic Controller Pro / Classic Controller on Wii Remote 1 (5), and GameCube ports 1-4 (1..=4).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Choice {
    RemoteVertical,
    RemoteHorizontal,
    RemoteNunchuk,
    UsbKeyboard,
    ProController,
    GameCube,
}
pub const CHOICES: [Choice; 6] = [Choice::RemoteVertical, Choice::RemoteHorizontal, Choice::RemoteNunchuk, Choice::UsbKeyboard, Choice::ProController, Choice::GameCube];
/// Mission 88: the entries the controller list shows. "Wiimote & Nunchuck" is gone: "Wiimote (Vertical)" works with or without a
/// Nunchuk (the Wii Remote backend, device 0, always reads a connected Nunchuk). `CHOICES` keeps all six so that
/// `Profile::layout` numbers stay the same (3 = a profile saved by M79-M87 for "Wiimote & Nunchuck").
pub const PICKER_CHOICES: [Choice; 5] = [Choice::RemoteVertical, Choice::RemoteHorizontal, Choice::UsbKeyboard, Choice::ProController, Choice::GameCube];

impl Choice {
    pub fn label(self) -> &'static str {
        match self {
            Choice::RemoteVertical => "Wiimote (Vertical)",
            Choice::RemoteHorizontal => "Wiimote (Horizontal)",
            Choice::RemoteNunchuk => "Wiimote & Nunchuck",
            Choice::UsbKeyboard => "USB Keyboard",
            Choice::ProController => "Wii Pro Controller",
            Choice::GameCube => "GameCube Controller",
        }
    }
    /// Stable name used in the per-game, per-controller profile file name (never shown).
    pub fn key(self) -> &'static str {
        match self {
            Choice::RemoteVertical => "wiimote_vertical",
            Choice::RemoteHorizontal => "wiimote_horizontal",
            Choice::RemoteNunchuk => "wiimote_nunchuck",
            Choice::UsbKeyboard => "usb_keyboard",
            Choice::ProController => "pro_controller",
            Choice::GameCube => "gamecube",
        }
    }
    /// Mission 82: the Wii Remote choices that have a graphical mapping screen (Horizontal: the sideways screen;
    /// Vertical and Wiimote & Nunchuck: the upright screen with the Nunchuk pop-up). Each keeps its own profile file.
    pub fn has_mapping_screen(self) -> bool {
        matches!(self, Choice::RemoteHorizontal | Choice::RemoteVertical | Choice::RemoteNunchuk)
    }
    /// Mission 85: a graphical mapping screen exists for this choice with this profile device: the Wii Remote screens
    /// (device 0) or the USB keyboard screen (USB Keyboard, device 6). Mission 86: the Classic Controller Pro screen
    /// (Wii Pro Controller, device 5). Mission 87: the GameCube Controller screen (GameCube Controller, ports 1-4 =
    /// devices 1..=4).
    pub fn graphical_mapping(self, device: u8) -> bool {
        (device == 0 && self.has_mapping_screen())
            || (device == 6 && self == Choice::UsbKeyboard)
            || (device == 5 && self == Choice::ProController)
            || ((1..=4).contains(&device) && self == Choice::GameCube)
    }
    /// `Profile::layout` value (1..=6).
    pub fn layout(self) -> u8 {
        CHOICES.iter().position(|c| *c == self).unwrap_or(0) as u8 + 1
    }
    pub fn help(self) -> &'static str {
        match self {
            Choice::RemoteVertical => "Point at the screen to move the mouse. Press A to click; 1 = R (reload). A Nunchuk is optional: its stick, C and Z work when connected.",
            Choice::RemoteHorizontal => "Hold the Wii Remote sideways, D-pad on the left: D-pad = arrow keys, 2 = Space, 1 = Z. No pointer.",
            Choice::RemoteNunchuk => "Use the Wii Remote pointer and Nunchuk for additional controls.",
            Choice::UsbKeyboard => "Type on the keyboard. A Wii Remote can still point, click and open the menu.",
            Choice::ProController => "Classic Controller Pro (or Classic Controller) on Wii Remote 1. Wii U Pro Controller: not supported.",
            Choice::GameCube => "Use the sticks and buttons. Start + Z opens the SWFii menu.",
        }
    }
    /// The input backend (gamepad::DEVICES index) this entry uses, before a GameCube port is chosen.
    fn device(self) -> u8 {
        match self {
            Choice::RemoteVertical | Choice::RemoteHorizontal | Choice::RemoteNunchuk => 0,
            Choice::UsbKeyboard => 6,
            Choice::ProController => 5,
            Choice::GameCube => 1,
        }
    }
    pub fn connected(self, p: &Present) -> bool {
        match self {
            Choice::RemoteVertical | Choice::RemoteHorizontal => p.remote,
            Choice::RemoteNunchuk => p.remote && p.nunchuk,
            Choice::UsbKeyboard => p.usb_keyboard,
            Choice::ProController => p.classic,
            Choice::GameCube => p.gamecube.iter().any(|c| *c),
        }
    }
}

/// Sensible highlight: the most specific controller that is actually connected.
pub fn detect_default(p: &Present) -> Choice {
    [Choice::ProController, Choice::RemoteVertical, Choice::GameCube, Choice::UsbKeyboard]
        .into_iter()
        .find(|c| c.connected(p))
        .unwrap_or(Choice::RemoteVertical)
}

/// Which list entry a profile corresponds to. M79 profiles say so (`layout`); older ones only name the device.
pub fn choice_of(profile: &Profile, p: &Present) -> Choice {
    // Mission 88: a "Wiimote & Nunchuck" profile (layout 3) belongs to the unified Wiimote (Vertical) entry now.
    let _ = p;
    if (1..=6).contains(&profile.layout) {
        return match CHOICES[profile.layout as usize - 1] {
            Choice::RemoteNunchuk => Choice::RemoteVertical,
            c => c,
        };
    }
    match profile.device {
        0 => Choice::RemoteVertical,
        1..=4 => Choice::GameCube,
        5 => Choice::ProController,
        _ => Choice::UsbKeyboard,
    }
}

/// Can a profile saved before M79 (one per game, `layout` 0) serve this entry? It named only the device, and the
/// M78 "Wii Remote (+Nunchuk)" device covers both the upright Remote and the Remote with Nunchuk. The sideways
/// hold did not exist, so it never inherits an old profile.
pub fn legacy_serves(profile: &Profile, choice: Choice) -> bool {
    match profile.device {
        0 => matches!(choice, Choice::RemoteVertical | Choice::RemoteNunchuk),
        1..=4 => choice == Choice::GameCube,
        5 => choice == Choice::ProController,
        6 => choice == Choice::UsbKeyboard,
        _ => false,
    }
}

/// Standard controls for a list entry.
pub fn choice_defaults(profile: &mut Profile, choice: Choice) {
    profile.set_preset(0);
    match choice {
        // Mission 88: the unified Wiimote (Vertical) entry has the former Wiimote & Nunchuck defaults. They differ only in the
        // Nunchuk's own inputs (b16 C, b17 Z, stick 0), so a Wii Remote alone behaves exactly as before.
        Choice::RemoteNunchuk | Choice::RemoteVertical => {
            // Stick as arrow keys; Z and C are extra buttons (the Remote stays the pointer).
            profile.sticks = [1, 0];
            profile.map[17] = Binding::key(44);
            profile.map[16] = Binding::key(225);
            // Mission 132 (community request, GitHub issue #2 by BenoitAdam): button 1 = R (USB HID 21, Flash keyCode
            // 82), the usual reload key of Flash shooters. Defaults only: saved profiles keep what they hold.
            profile.map[14] = Binding::key(21);
        }
        Choice::RemoteHorizontal => {
            // Held sideways with the D-pad on the left, the Remote's Up button points left, Down right, Left down and
            // Right up. 2 (under the right thumb) is Space, 1 is Z; A and B keep the mouse buttons.
            for (button, key) in [(10, 80), (11, 79), (12, 81), (13, 82)] {
                profile.map[button] = Binding::key(key);
            }
            profile.map[15] = Binding::key(44);
            profile.map[14] = Binding::key(29);
        }
        _ => {}
    }
}

/// Apply a confirmed choice. Mappings are reset to that controller's defaults only
/// when the choice really changes (or nothing was saved yet, `fresh`) and the user
/// has no mapping file to preserve.
pub fn apply_choice(profile: &mut Profile, choice: Choice, p: &Present, keep_mappings: bool, fresh: bool) {
    // Mission 88: the former Wiimote & Nunchuck entry is the Wiimote (Vertical) entry (same profile, layout 1).
    let choice = if choice == Choice::RemoteNunchuk { Choice::RemoteVertical } else { choice };
    let same = !fresh && choice_of(profile, p) == choice;
    profile.device = match choice {
        Choice::GameCube if (1..=4).contains(&profile.device) && p.device(profile.device) => profile.device,
        Choice::GameCube => p.first_gamecube().unwrap_or(1),
        c => c.device(),
    };
    profile.layout = choice.layout();
    if same || keep_mappings {
        return;
    }
    choice_defaults(profile, choice);
}

/// Where the launch profile came from (Mission 79, reported in the controller notes).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ProfileSource {
    /// The saved profile for this game and this controller.
    Saved,
    /// The pre-M79 per-game profile, which was for the same controller (read only; never rewritten).
    Legacy,
    /// No usable saved mappings: the game's defaults (controls.txt or built-in) for this controller.
    Defaults,
}

/// Mission 79: the launch profile for the controller the user has just chosen. `saved` is the game's profile for this
/// controller (sd:/wiiflash/config/controls/<game>.<choice key>.txt), `legacy` the game's pre-M79 profile
/// (<game>.txt), `defaults` the game's default profile (legacy controls.txt mappings or built-in). Nothing is written.
pub fn resolve_launch_profile(choice: Choice, p: &Present, saved: Option<Profile>, legacy: Option<Profile>, defaults: &Profile, keep_mappings: bool) -> (Profile, ProfileSource) {
    // A saved profile is for this controller: its mappings are kept as they are; only the device (the GameCube port
    // actually connected) and the entry are filled in.
    if let Some(mut s) = saved.filter(|s| s.layout == choice.layout() || (s.layout == 0 && legacy_serves(s, choice))) {
        apply_choice(&mut s, choice, p, true, false);
        return (s, ProfileSource::Saved);
    }
    if let Some(mut l) = legacy.filter(|l| l.layout == 0 && legacy_serves(l, choice)) {
        apply_choice(&mut l, choice, p, true, false);
        return (l, ProfileSource::Legacy);
    }
    let mut d = defaults.clone();
    apply_choice(&mut d, choice, p, keep_mappings, true);
    (d, ProfileSource::Defaults)
}

/// Mission 80: the per-game, per-controller profile file: <base>.<entry key>.txt, base =
/// sd:/wiiflash/config/controls/<game sha256>. Only an explicit Save writes it (M79 or M80), so its presence means the
/// user saved controls for this game AND this controller.
/// Mission 88: Wiimote (Vertical) saves to the unified file <base>.wiimote_vertical_nunchuk.txt (Remote buttons and the optional
/// Nunchuk); the files of the former two entries are only read (`legacy_remote_paths`).
pub fn profile_path(base: &str, choice: Choice) -> std::path::PathBuf {
    match choice {
        Choice::RemoteVertical | Choice::RemoteNunchuk => std::path::PathBuf::from(format!("{base}.{UNIFIED_REMOTE_KEY}.txt")),
        _ => std::path::PathBuf::from(format!("{base}.{}.txt", choice.key())),
    }
}
/// Mission 88: the unified Wiimote (Vertical) profile's file key.
pub const UNIFIED_REMOTE_KEY: &str = "wiimote_vertical_nunchuk";
/// Mission 88: the M79-M87 files of "Wiimote (Vertical)" and "Wiimote & Nunchuck" for this game (read only).
pub fn legacy_remote_paths(base: &str) -> [std::path::PathBuf; 2] {
    [
        std::path::PathBuf::from(format!("{base}.{}.txt", Choice::RemoteVertical.key())),
        std::path::PathBuf::from(format!("{base}.{}.txt", Choice::RemoteNunchuk.key())),
    ]
}
/// Mission 88: Nunchuk inputs (gamepad::BUTTONS 16 = C, 17 = Nunchuk Z).
pub const NUNCHUK_BUTTONS: [usize; 2] = [16, 17];
/// Mission 88: one Wiimote (Vertical) profile from the game's M79-M87 Wiimote (Vertical) and Wiimote & Nunchuck profiles.
/// Deterministic and non-destructive (the files are not changed):
/// - only one exists: it is used unchanged;
/// - both exist: the Wii Remote's buttons (every binding except C / Z), stick 1, preset and device come from the Vertical
///   profile; the Nunchuk's C, Z, stick (mode and custom directions), dead zone and stick speed from the Nunchuk profile
///   (each file keeps what only it could configure).
/// The result belongs to the Wiimote (Vertical) entry (layout 1). The text says what was done.
pub fn merge_remote_profiles(vertical: Option<Profile>, nunchuk: Option<Profile>) -> Option<(Profile, &'static str)> {
    let (mut p, text) = match (vertical, nunchuk) {
        (None, None) => return None,
        (Some(v), None) => (v, "Wiimote (Vertical) profile saved by an earlier SWFii"),
        (None, Some(n)) => (n, "Wiimote & Nunchuck profile saved by an earlier SWFii"),
        (Some(v), Some(n)) => {
            let mut m = v.clone();
            for b in NUNCHUK_BUTTONS {
                m.map[b] = n.map[b];
            }
            m.sticks[0] = n.sticks[0];
            m.stick_map = n.stick_map;
            m.deadzone = n.deadzone;
            m.speed = n.speed;
            if m != v && m != n {
                m.preset = 4;
            }
            (m, "earlier Wiimote (Vertical) buttons + Wiimote & Nunchuck Nunchuk settings, merged")
        }
    };
    p.layout = Choice::RemoteVertical.layout();
    Some((p, text))
}
/// Mission 88: the saved profile for this game and controller: the unified file first; for Wiimote (Vertical) without one,
/// the earlier two files (`merge_remote_profiles`). `load` reads one file (gamepad::load_profile on the Wii).
pub fn load_saved_profile(base: &str, choice: Choice, load: impl Fn(&std::path::Path) -> Option<Profile>) -> Option<(Profile, &'static str)> {
    if let Some(p) = load(&profile_path(base, choice)) {
        return Some((p, "saved for this game and controller"));
    }
    if !matches!(choice, Choice::RemoteVertical | Choice::RemoteNunchuk) {
        return None;
    }
    let [v, n] = legacy_remote_paths(base);
    // Only profiles that really belong to their entry (a foreign file is ignored; damaged ones already were by `load`).
    let v = load(&v).filter(|p| p.layout == Choice::RemoteVertical.layout() && p.device == 0);
    let n = load(&n).filter(|p| p.layout == Choice::RemoteNunchuk.layout() && p.device == 0);
    merge_remote_profiles(v, n)
}

/// Mission 80: only mappings the user saved for this game and controller launch straight away. Defaults, the game's
/// controls.txt mappings and pre-M79 per-game profiles (M78 wrote those automatically at the first launch) are not proof
/// of customised controls: the "configure before playing?" question is asked.
pub fn needs_setup_prompt(source: ProfileSource) -> bool {
    source != ProfileSource::Saved
}

/// Mission 80: the effective default mapping for the controller in use (Reset / Restore Default Mappings): the game's
/// controls.txt mappings when it has them (`keep_mappings`), otherwise that controller's built-in defaults (Horizontal
/// gets the sideways defaults, never the upright ones). The controller (device, GameCube port, list entry) is kept.
pub fn reset_profile(defaults: &Profile, current: &Profile, p: &Present, keep_mappings: bool) -> Profile {
    let choice = choice_of(current, p);
    let mut d = defaults.clone();
    if !keep_mappings {
        choice_defaults(&mut d, choice);
    }
    d.device = current.device;
    d.layout = current.layout;
    d
}

// ------------------------------------------------------------------ Mission 80: configure before playing?
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SetupChoice {
    None,
    Redraw,
    Configure,
    PlayDefaults,
    Cancel,
}
pub const SETUP_ROWS: [&str; 2] = ["Configure Controls", "Play with Defaults"];

/// Shown after the controller list when no controls were saved for this game and controller.
pub struct SetupPrompt {
    pub sel: usize,
    nav: Nav,
    choice: Choice,
    legacy: bool,
}
impl SetupPrompt {
    /// `legacy`: an earlier SWFii's per-game profile will be used by Play with Defaults.
    pub fn new(choice: Choice, legacy: bool) -> Self {
        Self { sel: 0, nav: Nav::default(), choice, legacy }
    }
    pub fn handle(&mut self, down: u32, held: u32) -> SetupChoice {
        let step = self.nav.step(down, held);
        if step != 0 {
            self.sel = wrap(self.sel, step, SETUP_ROWS.len());
            return SetupChoice::Redraw;
        }
        if down & (bit::B | bit::HOME) != 0 {
            return SetupChoice::Cancel;
        }
        if down & bit::A != 0 {
            return if self.sel == 0 { SetupChoice::Configure } else { SetupChoice::PlayDefaults };
        }
        SetupChoice::None
    }
    pub fn lines(&self, game: &str) -> Vec<Line> {
        let mut l = vec![line("Would you like to configure your controls before playing?", Style::Title)];
        if !game.is_empty() {
            l.push(line(game, Style::Help));
        }
        l.push(line(format!("Controller: {}", self.choice.label()), Style::Help));
        l.push(line("No controls have been saved for this game with this controller.", Style::Normal));
        l.push(line("", Style::Normal));
        for (i, r) in SETUP_ROWS.iter().enumerate() {
            l.push(line(*r, if i == self.sel { Style::Selected } else { Style::Normal }));
        }
        l.push(line("", Style::Normal));
        let help = match (self.sel, self.legacy) {
            (0, _) => "Choose what each button does, then save and play.",
            (_, true) => "Plays with the controls from an earlier SWFii version for this game. Nothing is saved.",
            (_, false) => "Plays with the standard controls for this game and controller. Nothing is saved.",
        };
        l.push(line(help, Style::Help));
        l.push(line("", Style::Normal));
        l.push(line("UP/DOWN: Move   A: Select   B: Back to game list", Style::Help));
        l
    }
}

// ------------------------------------------------------------------ picker
pub enum PickerResult {
    None,
    Redraw,
    Confirm(Choice),
    Cancel,
    /// Mission 118: the extra row (a game folder with several .swf files: "Change start file")
    Extra,
}

pub struct Picker {
    pub sel: usize,
    nav: Nav,
    note: Option<String>,
    cancel_label: &'static str,
    /// Mission 118: one more row below the controllers (only for game folders with several .swf files)
    extra: Option<String>,
}

impl Picker {
    /// `current`: the saved profile's choice when opened on purpose; otherwise auto-detect.
    pub fn new(p: &Present, current: Option<Choice>, cancel_label: &'static str) -> Self {
        let wanted = current.filter(|c| c.connected(p)).unwrap_or_else(|| detect_default(p));
        let sel = PICKER_CHOICES.iter().position(|c| *c == wanted).unwrap_or(0);
        Self { sel, nav: Nav::default(), note: None, cancel_label, extra: None }
    }
    /// Mission 118: adds the extra row (its text).
    pub fn with_extra(mut self, label: String) -> Self {
        self.extra = Some(label);
        self
    }
    fn rows(&self) -> usize {
        PICKER_CHOICES.len() + usize::from(self.extra.is_some())
    }
    pub fn set_note(&mut self, note: String) {
        self.note = Some(note);
    }
    pub fn handle(&mut self, down: u32, held: u32, p: &Present) -> PickerResult {
        let step = self.nav.step(down, held);
        if step != 0 {
            self.sel = wrap(self.sel, step, self.rows());
            self.note = None;
            return PickerResult::Redraw;
        }
        if down & (bit::B | bit::HOME) != 0 {
            return PickerResult::Cancel;
        }
        if down & bit::A != 0 {
            if self.sel >= PICKER_CHOICES.len() {
                return PickerResult::Extra;
            }
            let c = PICKER_CHOICES[self.sel];
            if !c.connected(p) {
                self.note = Some(format!("{} is not connected. Connect it, then press A.", c.label()));
                return PickerResult::Redraw;
            }
            return PickerResult::Confirm(c);
        }
        PickerResult::None
    }
    pub fn lines(&self, title: &str, p: &Present) -> Vec<Line> {
        let mut l = vec![line("Choose your controller", Style::Title)];
        if !title.is_empty() {
            l.push(line(title, Style::Help));
        }
        l.push(line("", Style::Normal));
        for (i, c) in PICKER_CHOICES.iter().enumerate() {
            let suffix = if c.connected(p) {
                ""
            } else {
                "  (not connected)"
            };
            let text = format!("{}. {}{}", i + 1, c.label(), suffix);
            l.push(line(text, if i == self.sel { Style::Selected } else { Style::Normal }));
        }
        if let Some(x) = &self.extra {
            // Mission 118: game folders with several .swf files only
            let i = PICKER_CHOICES.len();
            l.push(line("", Style::Normal));
            l.push(line(format!("{}. {x}", i + 1), if self.sel == i { Style::Selected } else { Style::Normal }));
        }
        l.push(line("", Style::Normal));
        l.push(line(
            if self.sel >= PICKER_CHOICES.len() { "Choose another .swf file of this game folder to start the game." } else { PICKER_CHOICES[self.sel].help() },
            Style::Help,
        ));
        l.push(line("", Style::Normal));
        if let Some(n) = &self.note {
            l.push(line(n.clone(), Style::Warn));
            l.push(line("", Style::Normal));
        }
        l.push(line(format!("UP/DOWN: Move   A: Confirm   B: {}", self.cancel_label), Style::Help));
        l
    }
}

// ------------------------------------------------------------------ Mission 118: start file of a game folder
/// "Which file starts the game?": the top-level .swf files of a game folder with several of them.
pub struct StartPicker {
    pub sel: usize,
    nav: Nav,
    choices: Vec<String>,
}

pub enum StartPick {
    None,
    Redraw,
    Cancel,
    Confirm(String),
}

impl StartPicker {
    /// `current`: highlighted first (the remembered start file when it is changed later).
    pub fn new(choices: Vec<String>, current: Option<&str>) -> Self {
        let sel = current.and_then(|c| choices.iter().position(|x| x == c)).unwrap_or(0);
        Self { sel, nav: Nav::default(), choices }
    }
    pub fn handle(&mut self, down: u32, held: u32) -> StartPick {
        let step = self.nav.step(down, held);
        if step != 0 && !self.choices.is_empty() {
            self.sel = wrap(self.sel, step, self.choices.len());
            return StartPick::Redraw;
        }
        if down & (bit::B | bit::HOME) != 0 {
            return StartPick::Cancel;
        }
        if down & bit::A != 0 {
            return self.choices.get(self.sel).map_or(StartPick::Cancel, |c| StartPick::Confirm(c.clone()));
        }
        StartPick::None
    }
    pub fn lines(&self, folder: &str) -> Vec<Line> {
        let mut l = vec![line("Which file starts the game?", Style::Title)];
        if !folder.is_empty() {
            l.push(line(folder, Style::Help));
        }
        l.push(line("", Style::Normal));
        // at most 18 rows on screen: a window around the selection
        let first = self.sel.saturating_sub(17);
        for (i, c) in self.choices.iter().enumerate().skip(first).take(18) {
            l.push(line(format!("{}. {c}", i + 1), if i == self.sel { Style::Selected } else { Style::Normal }));
        }
        l.push(line("", Style::Normal));
        l.push(line("This game folder holds several .swf files. SWFii remembers your choice; to change it later, choose \"Change start file\" in the controller list.", Style::Help));
        l.push(line("", Style::Normal));
        l.push(line("UP/DOWN: Move   A: Start this file   B: Back to game list", Style::Help));
        l
    }
}

// ------------------------------------------------------------------ pause flow
pub const DIAG_PAGES: [&str; 8] = ["Overview", "Input Log", "Memory", "Performance", "AVM1 / GC", "Audio & Keyboard", "Controller", "GPU / GX"];

/// What the Wii (or a test) provides to the menus.
pub trait MenuHost {
    fn present(&self) -> Present;
    fn audio_on(&self) -> bool;
    fn muted(&self) -> bool;
    fn toggle_mute(&mut self);
    fn right_first(&self) -> bool;
    fn toggle_stereo(&mut self);
    fn text_smoothing(&self) -> bool;
    fn toggle_text_smoothing(&mut self);
    fn edge_smoothing(&self) -> bool;
    fn toggle_edge_smoothing(&mut self);
    /// Mission 23: None when the display cannot use it (4:3 output).
    fn adaptive_resolution(&self) -> Option<bool>;
    fn toggle_adaptive_resolution(&mut self);
    /// Mission 25: None when the Wii's video mode cannot use it.
    fn hardware_aa(&self) -> Option<bool>;
    fn toggle_hardware_aa(&mut self);
    /// Mission 30: the AA image quality preset's name, or None while hardware AA is off or unavailable, when it does nothing.
    fn aa_preset(&self) -> Option<&'static str>;
    fn step_aa_preset(&mut self, step: i32);
    fn auto_keyboard(&self) -> bool;
    fn toggle_auto_keyboard(&mut self);
    fn cpu_compiled(&self) -> bool;
    fn cpu_on(&self) -> bool;
    fn toggle_cpu(&mut self);
    fn diag_lines(&mut self, page: usize) -> Vec<String>;
    fn save_profile(&mut self, p: &Profile) -> Result<(), String>;
    /// The defaults for this game (legacy mapping files win over built-in presets).
    fn default_profile(&self, device: u8) -> Profile;
    /// Mission 34: runs the optional SD read-speed test and describes the result in one line.
    fn sd_read_test(&mut self) -> String {
        "SD read test: not available here".into()
    }
    /// Mission 155.1 (H1): writes the diagnostic bundle (src/bundle.rs) and says where, or why not.
    fn export_bundle(&mut self) -> String {
        "Diagnostic bundle: not available here".into()
    }
    /// Mission 80: the graphical button-mapping screen (horizontal Wii Remote, 4:3 artwork). Ok(Some(p)): the user chose
    /// Save with these mappings (the menu then saves them for this game and applies them); Ok(None): left without
    /// saving; Err: the screen cannot open here (missing artwork, memory): the text list is used instead.
    /// Mission 82: `choice` selects the screen (Horizontal, or the upright Remote + Nunchuk screen).
    fn mapping_screen(&mut self, _choice: Choice, _current: &Profile, _defaults: &Profile) -> Result<Option<Profile>, String> {
        Err("not available here".into())
    }
    /// Mission 89: Wii Remote 2's controllers (only Player 2 can use them).
    fn present2(&self) -> Present2 {
        Present2::default()
    }
    /// Mission 89: this game's saved Player 2 mappings for a controller entry (None: nothing saved).
    fn load_player2_profile(&self, _choice: Choice) -> Option<Profile> {
        None
    }
    /// Mission 89: this game's last saved Player 2 controller (pre-selected in the Player 2 controller list).
    fn last_player2(&self) -> Option<Pick> {
        None
    }
    /// Mission 89: Save for This Game for Player 2 (its own mapping file and its controller; Player 1's files untouched).
    fn save_player2(&mut self, _p2: &Player2) -> Result<(), String> {
        Err("not available here".into())
    }
    /// Mission 89: Player 2 was added, changed or removed (the Wii takes its controller out of the menu buttons at once).
    fn player2_changed(&mut self, _p2: Option<&Player2>) {}
    /// Mission 89: the graphical mapping screen for Player 2 (the same screens and artwork as Player 1's).
    fn mapping_screen_p2(&mut self, choice: Choice, current: &Profile, defaults: &Profile) -> Result<Option<Profile>, String> {
        self.mapping_screen(choice, current, defaults)
    }
}

// ------------------------------------------------------------------ Mission 89: Player 2 controller list
pub enum P2PickerResult {
    None,
    Redraw,
    Confirm(Pick),
    Cancel,
}
/// The Player 2 controller list: every physical controller with its Wii Remote number or GameCube port. Player 1's
/// controller and controllers that are not connected are shown but cannot be chosen.
pub struct P2Picker {
    pub sel: usize,
    nav: Nav,
    note: Option<String>,
    p1_device: u8,
    adding: bool,
}
impl P2Picker {
    /// `last`: the game's saved Player 2 controller, highlighted when it can be chosen; otherwise the first that can.
    pub fn new(p1_device: u8, last: Option<Pick>, p: &Present, p2: &Present2, adding: bool) -> Self {
        let ok = |i: usize| player2::blocked(PICKS[i], p1_device, p, p2).is_none();
        let last_i = last.and_then(|l| PICKS.iter().position(|k| *k == l));
        let sel = last_i.filter(|i| ok(*i)).or_else(|| (0..PICKS.len()).find(|i| ok(*i))).or(last_i).unwrap_or(0);
        Self { sel, nav: Nav::default(), note: None, p1_device, adding }
    }
    pub fn handle(&mut self, down: u32, held: u32, p: &Present, p2: &Present2) -> P2PickerResult {
        let step = self.nav.step(down, held);
        if step != 0 {
            self.sel = wrap(self.sel, step, PICKS.len());
            self.note = None;
            return P2PickerResult::Redraw;
        }
        if down & (bit::B | bit::HOME) != 0 {
            return P2PickerResult::Cancel;
        }
        if down & bit::A != 0 {
            let k = PICKS[self.sel];
            if let Some(why) = player2::blocked(k, self.p1_device, p, p2) {
                self.note = Some(why);
                return P2PickerResult::Redraw;
            }
            return P2PickerResult::Confirm(k);
        }
        P2PickerResult::None
    }
    pub fn lines(&self, game: &str, p: &Present, p2: &Present2) -> Vec<Line> {
        let mut l = vec![line(if self.adding { "Add Player 2: choose a controller" } else { "Player 2: choose another controller" }, Style::Title)];
        if !game.is_empty() {
            l.push(line(game, Style::Help));
        }
        l.push(line("", Style::Normal));
        for (i, k) in PICKS.iter().enumerate() {
            let suffix = if player2::unit(k.slot) == player2::unit(self.p1_device) {
                "  (Player 1)"
            } else if !k.connected(p, p2) {
                "  (not connected)"
            } else {
                ""
            };
            l.push(line(format!("{:>2}. {}{}", i + 1, k.label(), suffix), if i == self.sel { Style::Selected } else { Style::Normal }));
        }
        l.push(line("", Style::Normal));
        l.push(line("Player 2 needs their own controller. The game keeps running; both players' buttons send keys to it. Flash has one mouse pointer: Player 1's.", Style::Help));
        l.push(line("", Style::Normal));
        if let Some(n) = &self.note {
            l.push(line(n.clone(), Style::Warn));
            l.push(line("", Style::Normal));
        }
        l.push(line("UP/DOWN: Move   A: Confirm   B: Back", Style::Help));
        l
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MenuExit {
    Resume,
    Record,
    /// Mission 72: lightweight 10-second speed measurement (no profiler).
    Measure,
    RecordHotspots,
    CaptureFrame,
    Keyboard,
    LiveDiagnostics(usize),
    /// Mission 59: close this game exactly like GameList, then load the same SWF again from the start.
    RestartGame,
    GameList,
    HomebrewChannel,
}

pub enum Handled {
    None,
    Redraw,
    Exit(MenuExit),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    // Main
    Resume,
    Controller,
    DisplayAudio,
    Record,
    Measure,
    RecordHotspots,
    CaptureFrame,
    Diagnostics,
    RestartGame,
    GameList,
    HomebrewChannel,
    // Mission 89: Player 2
    AddPlayer2,
    Player2Controller,
    RemovePlayer2,
    // Controller settings
    ChangeController,
    Mappings,
    Stick(usize),
    DeadZone,
    MouseSpeed,
    AutoKeyboard,
    OpenKeyboard,
    Defaults,
    Save,
    // Mapping
    Map(usize),
    Slot(usize),
    // Display & Audio
    TextSmoothing,
    EdgeSmoothing,
    AdaptiveResolution,
    HardwareAa,
    AaPreset,
    Mute,
    Stereo,
    // Diagnostics
    Page(usize),
    CpuProfile,
    SdSpeed,
    /// Mission 155.1 (H1)
    Bundle,
    Back,
}

enum Screen {
    Main,
    Controller,
    Picker(Picker),
    /// Mission 89: the Player 2 controller list.
    P2Picker(P2Picker),
    Mappings,
    Binding(usize),
    DisplayAudio,
    Diagnostics,
    DiagPage { page: usize, lines: Vec<String>, top: usize },
}

struct Level {
    screen: Screen,
    sel: usize,
}

/// One row: what it does, its text, and a short explanation of technical settings.
type RowText = (Row, String, &'static str);

pub struct PauseFlow {
    game: String,
    warning: Option<String>,
    status: Option<String>,
    stack: Vec<Level>,
    nav: Nav,
    /// The profile in effect; replaced when settings are saved or a controller is confirmed.
    pub profile: Profile,
    edit: Profile,
    edited: bool,
    discard_armed: bool,
    note: Option<String>,
    keep_mappings: bool,
    pub choices: Vec<Binding>,
    /// Mission 80: opened before a game starts (Controller Settings only): Save plays, Back returns to the question.
    setup: bool,
    /// Mission 89: the active Player 2 (None: single player, the M88 menu). Read back by the Wii after the menu.
    pub player2: Option<Player2>,
    /// Mission 89: the pause menu offers Add Player 2 (set by `with_player2`; not before a game starts).
    player2_allowed: bool,
    /// Mission 89: the Controller Settings screen on top edits Player 2 (else Player 1).
    p2_edit: bool,
}

const PAGE_ROWS: usize = 21;

impl PauseFlow {
    pub fn new(game: &str, profile: Profile, keep_mappings: bool, warning: Option<String>, status: Option<String>) -> Self {
        Self {
            game: game.into(),
            warning,
            status,
            stack: vec![Level { screen: Screen::Main, sel: 0 }],
            nav: Nav::default(),
            edit: profile.clone(),
            profile,
            edited: false,
            discard_armed: false,
            note: None,
            keep_mappings,
            choices: gamepad::key_choices(),
            setup: false,
            player2: None,
            player2_allowed: false,
            p2_edit: false,
        }
    }

    /// Mission 89: the in-game pause menu with the Player 2 rows (Add Player 2, or Player 1 / Player 2 Controller
    /// Settings and Remove Player 2 while `p2` is active).
    pub fn with_player2(mut self, p2: Option<Player2>) -> Self {
        self.player2 = p2;
        self.player2_allowed = true;
        self
    }

    /// Mission 89: what the controller screens see: Player 2's controller through its slot (Wii Remote 2's Nunchuk, ...).
    fn tpresent(&self, host: &dyn MenuHost) -> Present {
        match (&self.player2, self.p2_edit) {
            (Some(p2), true) => player2::present_for(&host.present(), &host.present2(), p2.pick.slot),
            _ => host.present(),
        }
    }

    /// Mission 80: Controller Settings before the game starts ("Configure Controls"). Exits with MenuExit::Resume after
    /// Save (play with the saved controls) or MenuExit::GameList for Back (back to the question; nothing saved).
    pub fn setup(game: &str, profile: Profile, keep_mappings: bool) -> Self {
        let mut f = Self::new(game, profile, keep_mappings, None, None);
        f.setup = true;
        f.stack = vec![Level { screen: Screen::Controller, sel: 0 }];
        f
    }

    fn top(&self) -> &Level {
        self.stack.last().expect("menu stack is never empty")
    }

    fn rows(&self, host: &dyn MenuHost) -> Vec<RowText> {
        let onoff = |b: bool| if b { "On" } else { "Off" };
        match &self.top().screen {
            Screen::Main => {
                let mut v: Vec<RowText> = vec![(Row::Resume, "Resume Game".into(), "")];
                // Mission 89: Player 2 rows (only in the in-game pause menu).
                match (&self.player2, self.player2_allowed) {
                    (Some(_), _) => {
                        v.push((Row::Controller, "Player 1 Controller Settings".into(), ""));
                        v.push((Row::Player2Controller, "Player 2 Controller Settings".into(), ""));
                        v.push((Row::RemovePlayer2, "Remove Player 2".into(), "Player 2 stops playing; the game keeps running. Player 2's saved mappings are kept for next time."));
                    }
                    (None, true) => {
                        v.push((Row::Controller, "Controller Settings".into(), ""));
                        v.push((Row::AddPlayer2, "Add Player 2".into(), "A second player joins this game with their own controller and button mappings. The game keeps running."));
                    }
                    (None, false) => v.push((Row::Controller, "Controller Settings".into(), "")),
                }
                v.extend([
                    (Row::DisplayAudio, "Display & Audio".into(), ""),
                    (Row::Diagnostics, "Diagnostics".into(), "Record Performance, Measure Gameplay, Capture Screenshot and technical details."),
                    (Row::RestartGame, "Restart Game".into(), "Closes this game (saves are written first) and loads it again from the start. Frees its memory."),
                    (Row::GameList, "Return to Game List".into(), "Closes this game. Saves are written first."),
                    (Row::HomebrewChannel, "Exit to Homebrew Channel".into(), ""),
                ]);
                v
            }
            Screen::Controller => self.controller_rows(host),
            Screen::Mappings => mapping_buttons(&self.edit, &self.tpresent(host))
                .into_iter()
                .map(|i| (Row::Map(i), format!("{} = {}", button_name(&self.edit, &self.tpresent(host), i), self.edit.map[i].label()), "Press A to change this button."))
                .chain(std::iter::once((Row::Back, "Back".to_string(), "")))
                .collect(),
            Screen::Binding(i) => {
                let b = &self.edit.map[*i];
                let main = Binding { keys: [b.keys[0], 0, 0, 0], mouse: b.mouse };
                let mut v: Vec<RowText> = vec![(Row::Slot(0), format!("Main action: {}", main.label()), "A key, a mouse button, or nothing. LEFT/RIGHT changes it.")];
                for s in 1..4 {
                    v.push((Row::Slot(s), format!("Also hold {}: {}", s, gamepad::key_name(b.keys[s])), "Extra key held together with the main action, such as Shift. LEFT/RIGHT changes it."));
                }
                v.push((Row::Back, "Done".into(), ""));
                v
            }
            Screen::DisplayAudio => {
                let mut v: Vec<RowText> = vec![(Row::TextSmoothing, format!("Text smoothing: {}", onoff(host.text_smoothing())), "Softens text edges. Useful on 16:9 TVs, where thin strokes can disappear.")];
                v.push((Row::EdgeSmoothing, format!("Edge smoothing: {}", onoff(host.edge_smoothing())), "Softens jagged outlines and keeps thin lines unbroken. Draws more, so a busy game may slow down."));
                if let Some(on) = host.adaptive_resolution() {
                    v.push((Row::AdaptiveResolution, format!("Adaptive resolution: {}", onoff(on)), "Experimental. About 10% more detail across 4:3 and narrower games. Applies when this menu closes."));
                }
                match host.hardware_aa() {
                    Some(on) => v.push((Row::HardwareAa, format!("Hardware anti-aliasing: {}", onoff(on)), "Experimental. Smoother edges, may slow games: each frame is drawn twice in 16-bit colour. Applies when this menu closes. Not saved.")),
                    None => v.push((Row::HardwareAa, "Hardware anti-aliasing: Not available".to_string(), "This setting needs a 480-line video mode. Your Wii's current mode does not have one.")),
                }
                if let Some(name) = host.aa_preset() {
                    v.push((Row::AaPreset, format!("AA image quality: {name}"), "Experimental. Sharper: crisper horizontal edges, more visible dither. Smooth: softer, less dither. Applies when this menu closes. Not saved."));
                }
                if host.audio_on() {
                    v.push((Row::Mute, format!("Sound: {}", if host.muted() { "Muted" } else { "On" }), ""));
                    v.push((Row::Stereo, format!("Stereo order: {}", if host.right_first() { "Right, Left" } else { "Left, Right" }), "Change this if left and right sound swapped."));
                } else {
                    v.push((Row::Back, "Sound is not available".into(), ""));
                }
                v.push((Row::Back, "Back".into(), ""));
                v
            }
            Screen::Diagnostics => {
                // Mission 79: the three recording actions moved here from the main menu (same actions and results).
                let mut v: Vec<RowText> = vec![
                    (Row::Record, "Record Performance (10 Seconds)".into(), "Play normally for 10 seconds. A report is saved to the SD card."),
                    (Row::Measure, "Measure Gameplay (10 Seconds)".into(), "Measures game speed for 10 seconds without the recording profiler. A short summary is shown and saved to the SD card."),
                    (Row::CaptureFrame, "Capture Screenshot".into(), "Resumes the game and saves its next frame to the SD card. Sends it if the bridge is on."),
                ];
                v.push((Row::Bundle, "Export Diagnostic Bundle".into(), "Copies all SWFii logs, crash reports and saved exports into one text file on the SD card. Nothing is changed or deleted."));
                v.extend(DIAG_PAGES.iter().enumerate().map(|(i, n)| (Row::Page(i), (*n).to_string(), "")));
                let label = if !host.cpu_compiled() { "Not compiled".to_string() } else { onoff(host.cpu_on()).to_string() };
                v.push((Row::CpuProfile, format!("Detailed CPU profiling: {label}"), "Measures AVM, GC and renderer times; slightly slows the game while on."));
                v.push((Row::RecordHotspots, "Record AVM1 Hotspots (10 Seconds)".into(), "Standard report plus action counts. Slower than a normal recording."));
                v.push((Row::SdSpeed, "Test SD Card Read Speed".into(), "Reads up to 16 MiB of the largest game file in 64 KiB pieces and shows MiB/s. Takes a few seconds. Nothing is written."));
                v.push((Row::Back, "Back".into(), ""));
                v
            }
            Screen::Picker(_) | Screen::P2Picker(_) | Screen::DiagPage { .. } => Vec::new(),
        }
    }

    fn controller_rows(&self, host: &dyn MenuHost) -> Vec<RowText> {
        let p = self.tpresent(host);
        let e = &self.edit;
        let p2 = self.p2_edit && self.player2.is_some();
        let choice = choice_of(e, &p);
        // Mission 80: direct button mapping first; the old preset selector is no longer shown (presets stay internal).
        let mut v: Vec<RowText> = Vec::new();
        if e.device == 6 && choice == Choice::UsbKeyboard {
            // Mission 85: the graphical USB keyboard screen (each physical key can send another key or a mouse button).
            v.push((Row::Mappings, "Customize Button Mappings".into(), "Choose what each USB keyboard key does in the game. Keys you do not change work normally."));
        } else if e.device != 6 {
            v.push((Row::Mappings, "Customize Button Mappings".into(), if choice == Choice::RemoteHorizontal {
                "Choose what each button does in the game (sideways Wii Remote screen). SWFii's menus are not affected."
            } else if choice.has_mapping_screen() && e.device == 0 {
                "Choose what each button does in the game (Wii Remote + Nunchuk screen). SWFii's menus are not affected."
            } else if choice == Choice::ProController && e.device == 5 {
                "Choose what each Classic Controller Pro button, shoulder and stick does in the game. HOME stays SWFii's menu."
            } else if choice == Choice::GameCube && (1..=4).contains(&e.device) {
                // Mission 87: the graphical GameCube Controller screen.
                "Choose what each GameCube button, trigger and stick does in the game. Start + Z stays SWFii's menu."
            } else {
                "Choose what each button does in the game: keys or mouse buttons. SWFii's menus are not affected."
            }));
        }
        v.push((Row::Defaults, "Restore Default Mappings".into(), "Back to the standard controls for this game and controller. Save to keep them."));
        if !p2 {
            // Mission 89: the on-screen keyboard is shared (not per player): only on Player 1's screen.
            v.push((Row::AutoKeyboard, format!("On-Screen Keyboard: Open Automatically: {}", if host.auto_keyboard() { "On" } else { "Off" }), "Opens when a Flash text box is selected and no USB keyboard is connected."));
            if !self.setup {
                v.push((Row::OpenKeyboard, "On-Screen Keyboard: Open Now".into(), "Select a Flash text box first."));
            }
        }
        v.push((Row::Save, if self.setup { "Save for This Game and Play" } else { "Save for This Game" }.into(),
            if p2 { "Keeps Player 2's controls for this game with this controller. Player 1's controls are not changed." } else { "Keeps these controls for this game with this controller." }));
        if e.device != 6 {
            let sticks = stick_count(e.device, &p);
            for s in 0..sticks {
                let name = match (e.device, s) {
                    (0, _) => "Nunchuk stick",
                    (_, 0) => "Left stick",
                    _ => "Right stick",
                };
                v.push((Row::Stick(s), format!("{}: {}", name, gamepad::MODES[e.sticks[s] as usize]), "What this stick controls. LEFT/RIGHT changes it."));
            }
            if sticks > 0 {
                v.push((Row::DeadZone, format!("Analog dead zone: {}%", e.deadzone), "How far a stick must move before it counts. Raise it if the game drifts."));
                if (0..sticks).any(|s| e.sticks[s] == 3) {
                    v.push((Row::MouseSpeed, format!("Mouse sensitivity: {} pixels/second", e.speed), "How fast a stick moves the mouse."));
                }
            }
        }
        if p2 {
            let label = self.player2.as_ref().map(|q| q.pick.label()).unwrap_or_default();
            v.push((Row::ChangeController, format!("Change Controller: {label}"), "Player 2 uses another controller now. Choose Save for This Game to keep it."));
        } else if !self.setup {
            v.push((Row::ChangeController, format!("Change Controller: {}", choice.label()), "Uses another controller now. Choose Save for This Game to keep it."));
        }
        v.push((Row::Back, "Back".into(), ""));
        v
    }

    pub fn handle(&mut self, down: u32, held: u32, host: &mut dyn MenuHost) -> Handled {
        if let Some(Level { screen: Screen::Picker(_), .. }) = self.stack.last() {
            return self.handle_picker(down, held, host);
        }
        if let Some(Level { screen: Screen::P2Picker(_), .. }) = self.stack.last() {
            return self.handle_p2_picker(down, held, host);
        }
        if let Some(Level { screen: Screen::DiagPage { .. }, .. }) = self.stack.last() {
            return self.handle_diag_page(down, held, host);
        }
        let rows = self.rows(host);
        let step = self.nav.step(down, held);
        if step != 0 {
            let lv = self.stack.last_mut().unwrap();
            lv.sel = wrap(lv.sel, step, rows.len());
            self.note = None;
            self.discard_armed = false;
            return Handled::Redraw;
        }
        if down & (bit::B | bit::HOME) != 0 {
            return self.back();
        }
        let sel = self.top().sel.min(rows.len().saturating_sub(1));
        let Some(&(row, ..)) = rows.get(sel) else { return Handled::None };
        let adjust = if down & bit::LEFT != 0 { -1 } else if down & bit::RIGHT != 0 { 1 } else { 0 };
        if adjust != 0 {
            return if self.adjust(row, adjust, host) { Handled::Redraw } else { Handled::None };
        }
        if down & bit::A != 0 {
            return self.activate(row, host);
        }
        Handled::None
    }

    fn back(&mut self) -> Handled {
        if self.setup && self.stack.len() == 1 {
            if self.edited && !self.discard_armed {
                self.discard_armed = true;
                self.note = Some("Changes are not saved. Press B again to discard them.".into());
                return Handled::Redraw;
            }
            self.edit = self.profile.clone();
            self.edited = false;
            return Handled::Exit(MenuExit::GameList);
        }
        match self.top().screen {
            Screen::Main => return Handled::Exit(MenuExit::Resume),
            Screen::Controller if self.edited && !self.discard_armed => {
                self.discard_armed = true;
                self.note = Some("Changes are not saved. Press B again to discard them.".into());
                return Handled::Redraw;
            }
            Screen::Controller => {
                self.edit = self.profile.clone();
                self.edited = false;
                self.discard_armed = false;
                self.p2_edit = false;
            }
            _ => {}
        }
        self.note = None;
        self.stack.pop();
        Handled::Redraw
    }

    fn push(&mut self, screen: Screen) -> Handled {
        self.note = None;
        self.stack.push(Level { screen, sel: 0 });
        Handled::Redraw
    }

    fn activate(&mut self, row: Row, host: &mut dyn MenuHost) -> Handled {
        match row {
            Row::Resume => return Handled::Exit(MenuExit::Resume),
            Row::Record => return Handled::Exit(MenuExit::Record),
            Row::Measure => return Handled::Exit(MenuExit::Measure),
            Row::RecordHotspots => return Handled::Exit(MenuExit::RecordHotspots),
            Row::CaptureFrame => return Handled::Exit(MenuExit::CaptureFrame),
            Row::RestartGame => return Handled::Exit(MenuExit::RestartGame),
            Row::GameList => return Handled::Exit(MenuExit::GameList),
            Row::HomebrewChannel => return Handled::Exit(MenuExit::HomebrewChannel),
            Row::OpenKeyboard => return Handled::Exit(MenuExit::Keyboard),
            Row::Controller => {
                self.edit = self.profile.clone();
                self.edited = false;
                self.p2_edit = false;
                return self.push(Screen::Controller);
            }
            // Mission 89: Player 2.
            Row::AddPlayer2 => {
                let picker = P2Picker::new(self.profile.device, host.last_player2(), &host.present(), &host.present2(), true);
                return self.push(Screen::P2Picker(picker));
            }
            Row::Player2Controller => {
                let Some(p2) = &self.player2 else { return Handled::None };
                self.edit = p2.profile.clone();
                self.edited = false;
                self.p2_edit = true;
                return self.push(Screen::Controller);
            }
            Row::RemovePlayer2 => {
                self.player2 = None;
                host.player2_changed(None);
                self.note = Some("Player 2 removed. The game keeps running; Player 2's saved mappings are kept.".into());
                let rows = self.rows(&*host);
                if let (Some(i), Some(top)) = (rows.iter().position(|r| r.0 == Row::AddPlayer2), self.stack.last_mut()) {
                    top.sel = i;
                }
                return Handled::Redraw;
            }
            Row::DisplayAudio => return self.push(Screen::DisplayAudio),
            Row::Diagnostics => return self.push(Screen::Diagnostics),
            Row::Mappings => {
                let p = self.tpresent(host);
                let choice = choice_of(&self.edit, &p);
                if choice.graphical_mapping(self.edit.device) {
                    let mut defaults = reset_profile(&host.default_profile(self.edit.device), &self.edit, &p, self.keep_mappings);
                    if self.p2_edit {
                        defaults.device = self.edit.device;
                    }
                    // Mission 89: Player 2 uses the same screens and artwork, on Player 2's profile.
                    let shown = if self.p2_edit { host.mapping_screen_p2(choice, &self.edit, &defaults) } else { host.mapping_screen(choice, &self.edit, &defaults) };
                    match shown {
                        Ok(Some(saved)) => {
                            // Save on the graphical screen: saved for this game and controller, applied at once.
                            self.commit(saved, host);
                            if self.setup {
                                return Handled::Exit(MenuExit::Resume);
                            }
                            return Handled::Redraw;
                        }
                        Ok(None) => return Handled::Redraw,
                        Err(e) if self.edit.device == 6 => {
                            // Mission 85: the Wii Remote button list does not apply to a USB keyboard.
                            self.note = Some(format!("Keyboard mapping screen not available ({e})."));
                            return Handled::Redraw;
                        }
                        Err(e) => {
                            let h = self.push(Screen::Mappings);
                            self.note = Some(format!("Graphical screen not available ({e}); list shown instead."));
                            return h;
                        }
                    }
                }
                return self.push(Screen::Mappings);
            }
            Row::Map(i) => return self.push(Screen::Binding(i)),
            Row::ChangeController if self.p2_edit => {
                let picker = P2Picker::new(self.profile.device, self.player2.as_ref().map(|q| q.pick), &host.present(), &host.present2(), false);
                return self.push(Screen::P2Picker(picker));
            }
            Row::ChangeController => {
                let p = host.present();
                let picker = Picker::new(&p, Some(choice_of(&self.edit, &p)), "Back");
                return self.push(Screen::Picker(picker));
            }
            Row::Page(page) => {
                let lines = host.diag_lines(page);
                return self.push(Screen::DiagPage { page, lines, top: 0 });
            }
            Row::Back => return self.back(),
            Row::SdSpeed => self.note = Some(host.sd_read_test()),
            Row::Bundle => self.note = Some(host.export_bundle()),
            Row::Save => {
                let edit = self.edit.clone();
                self.commit(edit, host);
                if self.setup {
                    // Saved (or, if the card refused, used for this session): play.
                    return Handled::Exit(MenuExit::Resume);
                }
                if self.note.as_deref().is_some_and(|n| n.starts_with("Saved")) {
                    let note = self.note.take();
                    self.stack.pop();
                    self.note = note;
                }
            }
            Row::Defaults => {
                // Mission 80: keeps the controller entry (M79 lost a Horizontal profile's entry here).
                let p = self.tpresent(host);
                let device = self.edit.device;
                self.edit = reset_profile(&host.default_profile(self.edit.device), &self.edit, &p, self.keep_mappings);
                if self.p2_edit {
                    self.edit.device = device; // Mission 89: Player 2 keeps its own controller slot
                }
                self.edited = true;
                self.note = Some("Default mappings restored. Choose Save for This Game to keep them.".into());
            }
            Row::TextSmoothing => host.toggle_text_smoothing(),
            Row::EdgeSmoothing => host.toggle_edge_smoothing(),
            Row::AdaptiveResolution => host.toggle_adaptive_resolution(),
            Row::HardwareAa => host.toggle_hardware_aa(),
            Row::AaPreset => host.step_aa_preset(1),
            Row::Mute => host.toggle_mute(),
            Row::Stereo => host.toggle_stereo(),
            Row::AutoKeyboard => host.toggle_auto_keyboard(),
            Row::CpuProfile => host.toggle_cpu(),
            _ => {
                self.adjust(row, 1, host);
            }
        }
        Handled::Redraw
    }

    /// Apply to the session and write the per-game file; a failed write stays in effect
    /// for this session and is reported.
    fn commit(&mut self, new: Profile, host: &mut dyn MenuHost) {
        if self.p2_edit {
            if let Some(p2) = self.player2.as_mut() {
                // Mission 89: Player 2's controls: applied at once, saved to Player 2's own files.
                let mut new = new;
                new.device = p2.pick.device();
                p2.profile = new.clone();
                self.edit = new;
                self.edited = false;
                self.discard_armed = false;
                let p2 = p2.clone();
                host.player2_changed(Some(&p2));
                self.note = Some(match host.save_player2(&p2) {
                    Ok(()) => "Saved for this game (Player 2).".into(),
                    Err(e) => format!("Could not save ({e}). Used until this game closes."),
                });
                return;
            }
        }
        self.edit = new.clone();
        self.profile = new;
        self.edited = false;
        self.discard_armed = false;
        self.note = Some(match host.save_profile(&self.profile) {
            Ok(()) => "Saved for this game.".into(),
            Err(e) => format!("Could not save ({e}). Used until this game closes."),
        });
    }

    fn adjust(&mut self, row: Row, step: i32, host: &mut dyn MenuHost) -> bool {
        match row {
            Row::Stick(s) => {
                // Mission 89: Player 2's sticks cannot be the pointer (one Flash pointer: Player 1's).
                let modes = if self.p2_edit { 3 } else { 4 };
                self.edit.sticks[s] = (self.edit.sticks[s] as i32 + step).rem_euclid(modes) as u8;
                self.edit.preset = 4;
            }
            Row::DeadZone => self.edit.deadzone = (self.edit.deadzone as i32 + step * 5).clamp(10, 70) as u8,
            Row::MouseSpeed => self.edit.speed = (self.edit.speed as i32 + step * 100).clamp(100, 2000) as u16,
            Row::Slot(slot) => {
                let Screen::Binding(i) = self.top().screen else { return false };
                let b = &mut self.edit.map[i];
                let current = if slot == 0 { Binding { keys: [b.keys[0], 0, 0, 0], mouse: b.mouse } } else { Binding::key(b.keys[slot]) };
                let mut n = self.choices.iter().position(|x| *x == current).unwrap_or(0) as i32;
                loop {
                    n = (n + step).rem_euclid(self.choices.len() as i32);
                    if slot == 0 || self.choices[n as usize].mouse == 0 {
                        break;
                    }
                }
                let v = self.choices[n as usize];
                b.keys[slot] = v.keys[0];
                if slot == 0 {
                    b.mouse = v.mouse;
                }
                self.edit.preset = 4;
            }
            Row::TextSmoothing => host.toggle_text_smoothing(),
            Row::EdgeSmoothing => host.toggle_edge_smoothing(),
            Row::AdaptiveResolution => host.toggle_adaptive_resolution(),
            Row::HardwareAa => host.toggle_hardware_aa(),
            Row::AaPreset => host.step_aa_preset(step),
            Row::Mute => host.toggle_mute(),
            Row::Stereo => host.toggle_stereo(),
            Row::AutoKeyboard => host.toggle_auto_keyboard(),
            Row::CpuProfile => host.toggle_cpu(),
            _ => return false,
        }
        if matches!(row, Row::Stick(_) | Row::DeadZone | Row::MouseSpeed | Row::Slot(_)) {
            self.edited = true;
            self.discard_armed = false;
        }
        true
    }

    fn handle_picker(&mut self, down: u32, held: u32, host: &mut dyn MenuHost) -> Handled {
        let p = host.present();
        let Some(Level { screen: Screen::Picker(picker), .. }) = self.stack.last_mut() else { return Handled::None };
        match picker.handle(down, held, &p) {
            PickerResult::None | PickerResult::Extra => Handled::None,
            PickerResult::Redraw => Handled::Redraw,
            PickerResult::Cancel => {
                self.stack.pop();
                Handled::Redraw
            }
            PickerResult::Confirm(c) => {
                // Mission 80: applied to the game at once, but written only by Save for This Game (one save path; the
                // presence of a profile file always means the user saved it).
                let mut new = self.edit.clone();
                apply_choice(&mut new, c, &p, self.keep_mappings, false);
                self.stack.pop();
                self.profile = new.clone();
                self.edit = new;
                self.edited = false;
                self.discard_armed = false;
                self.note = Some(format!("Now using {}. Choose Save for This Game to keep it.", c.label()));
                // The new controller can add or remove rows (sticks): keep the selection on Change Controller.
                if let Some(i) = self.rows(&*host).iter().position(|r| r.0 == Row::ChangeController) {
                    if let Some(top) = self.stack.last_mut() {
                        top.sel = i;
                    }
                }
                Handled::Redraw
            }
        }
    }

    /// Mission 89: Player 2's controller confirmed (Add Player 2, or Change Controller on Player 2's screen). Player 2 plays
    /// at once with the game's saved Player 2 mappings for that controller, or the controller's defaults; nothing is
    /// written until Save for This Game.
    fn handle_p2_picker(&mut self, down: u32, held: u32, host: &mut dyn MenuHost) -> Handled {
        let (p, p2p) = (host.present(), host.present2());
        let Some(Level { screen: Screen::P2Picker(picker), .. }) = self.stack.last_mut() else { return Handled::None };
        let adding = picker.adding;
        match picker.handle(down, held, &p, &p2p) {
            P2PickerResult::None => Handled::None,
            P2PickerResult::Redraw => Handled::Redraw,
            P2PickerResult::Cancel => {
                self.stack.pop();
                Handled::Redraw
            }
            P2PickerResult::Confirm(pick) => {
                let saved = host.load_player2_profile(pick.choice);
                let (profile, was_saved) = player2::resolve(pick, saved, &host.default_profile(pick.device()), &p, &p2p, self.keep_mappings);
                self.player2 = Some(Player2 { pick, profile: profile.clone() });
                host.player2_changed(self.player2.as_ref());
                self.stack.pop();
                self.edit = profile;
                self.edited = false;
                self.discard_armed = false;
                self.p2_edit = true;
                let mappings = if was_saved {
                    "Player 2's saved mappings for this game are in use."
                } else {
                    "Default mappings: choose Customize Button Mappings, then Save for This Game."
                };
                if adding {
                    let h = self.push(Screen::Controller);
                    self.note = Some(format!("Player 2 added: {}. {mappings}", pick.label()));
                    return h;
                }
                self.note = Some(format!("Player 2 now uses {}. {mappings}", pick.label()));
                if let Some(i) = self.rows(&*host).iter().position(|r| r.0 == Row::ChangeController) {
                    if let Some(top) = self.stack.last_mut() {
                        top.sel = i;
                    }
                }
                Handled::Redraw
            }
        }
    }

    fn handle_diag_page(&mut self, down: u32, held: u32, host: &mut dyn MenuHost) -> Handled {
        let step = self.nav.step(down, held);
        let Some(Level { screen: Screen::DiagPage { page, lines, top }, .. }) = self.stack.last_mut() else { return Handled::None };
        if step != 0 {
            let max = lines.len().saturating_sub(PAGE_ROWS);
            let new = (*top as i32 + step).clamp(0, max as i32) as usize;
            let changed = new != *top;
            *top = new;
            return if changed { Handled::Redraw } else { Handled::None };
        }
        if down & (bit::LEFT | bit::RIGHT) != 0 {
            let n = DIAG_PAGES.len();
            *page = (*page + if down & bit::RIGHT != 0 { 1 } else { n - 1 }) % n;
            *lines = host.diag_lines(*page);
            *top = 0;
            return Handled::Redraw;
        }
        if down & bit::A != 0 {
            return Handled::Exit(MenuExit::LiveDiagnostics(*page));
        }
        if down & (bit::B | bit::HOME) != 0 {
            self.stack.pop();
            return Handled::Redraw;
        }
        Handled::None
    }

    pub fn lines(&self, host: &dyn MenuHost) -> Vec<Line> {
        let p = host.present();
        let lv = self.top();
        match &lv.screen {
            Screen::Picker(picker) => return picker.lines(&self.game, &p),
            Screen::P2Picker(picker) => return picker.lines(&self.game, &p, &host.present2()),
            Screen::DiagPage { page, lines, top } => {
                let mut out = vec![line(format!("{} ({} of {})", DIAG_PAGES[*page], page + 1, DIAG_PAGES.len()), Style::Title)];
                out.push(line("Game is paused. Values were measured before the pause.", Style::Help));
                out.extend(lines.iter().skip(*top).take(PAGE_ROWS).map(|l| line(l.clone(), Style::Normal)));
                out.push(line("LEFT/RIGHT: Page  UP/DOWN: Scroll  A: Live in game (1+2+Down+B hides)  B: Back", Style::Help));
                return out;
            }
            _ => {}
        }
        let (title, subtitle) = match lv.screen {
            Screen::Main => ("Paused".to_string(), self.game.clone()),
            Screen::Controller if self.setup => ("Controller Settings".to_string(), format!("Before playing: {}", self.game)),
            Screen::Controller if self.p2_edit => ("Player 2 Controller Settings".to_string(), self.player2.as_ref().map(|q| q.pick.label()).unwrap_or_default()),
            Screen::Controller if self.player2.is_some() => ("Player 1 Controller Settings".to_string(), String::new()),
            Screen::Controller => ("Controller Settings".to_string(), String::new()),
            Screen::Mappings if self.p2_edit => ("Player 2 Button Mappings".to_string(), format!("{} (game controls only; SWFii menus are not affected)", choice_of(&self.edit, &self.tpresent(host)).label())),
            Screen::Mappings => ("Button Mappings".to_string(), format!("{} (game controls only; SWFii menus are not affected)", choice_of(&self.edit, &p).label())),
            Screen::Binding(i) => (format!("{}Button: {}", if self.p2_edit { "Player 2 " } else { "" }, button_name(&self.edit, &self.tpresent(host), i)), String::new()),
            Screen::DisplayAudio => ("Display & Audio".to_string(), String::new()),
            Screen::Diagnostics => ("Diagnostics".to_string(), "Recordings, measurements and technical details about the running game.".to_string()),
            _ => unreachable!(),
        };
        let rows = self.rows(host);
        let mut out = vec![line(title, Style::Title)];
        if !subtitle.is_empty() {
            out.push(line(subtitle, Style::Help));
        }
        if matches!(lv.screen, Screen::Main) {
            if let Some(w) = &self.warning {
                out.push(line(w.clone(), Style::Warn));
            }
        }
        out.push(line("", Style::Normal));
        let sel = lv.sel.min(rows.len().saturating_sub(1));
        const VISIBLE: usize = 16;
        let first = sel.saturating_sub(VISIBLE - 1).min(rows.len().saturating_sub(VISIBLE));
        for (i, (_, text, _)) in rows.iter().enumerate().skip(first).take(VISIBLE) {
            out.push(line(text.clone(), if i == sel { Style::Selected } else { Style::Normal }));
        }
        out.push(line("", Style::Normal));
        let help = rows.get(sel).map_or("", |r| r.2);
        out.push(line(help, Style::Help));
        if let Some(n) = &self.note {
            out.push(line(n.clone(), Style::Warn));
        } else if matches!(lv.screen, Screen::Main) {
            if let Some(s) = &self.status {
                out.push(line(s.clone(), Style::Warn));
            }
        }
        out.push(line("", Style::Normal));
        out.push(line(self.footer(rows.get(sel).map(|r| r.0)), Style::Help));
        out
    }

    fn footer(&self, row: Option<Row>) -> &'static str {
        match (&self.top().screen, row) {
            (Screen::Main, _) => "UP/DOWN: Move   A: Select   B: Resume",
            (Screen::Controller, _) if self.setup => "UP/DOWN: Move   A: Select   B: Back (nothing is saved)",
            (_, Some(Row::Stick(_) | Row::DeadZone | Row::MouseSpeed | Row::Slot(_))) => "UP/DOWN: Move   LEFT/RIGHT: Change   B: Back",
            _ => "UP/DOWN: Move   A: Select   B: Back",
        }
    }
}

/// Number of sticks this device really has right now.
fn stick_count(device: u8, p: &Present) -> usize {
    match device {
        0 => usize::from(p.nunchuk),
        1..=5 => 2,
        _ => 0,
    }
}

/// Indices into gamepad::BUTTONS that exist on this device.
/// Mission 81: name of a physical button for the player. On the Horizontal Wii Remote (held sideways, D-pad on the
/// left) the D-pad buttons are named by the direction they point while held that way (upright Right = Up,
/// Left = Down, Up = Left, Down = Right), as on the graphical mapping screen.
pub fn button_name(profile: &Profile, p: &Present, i: usize) -> &'static str {
    if choice_of(profile, p) == Choice::RemoteHorizontal {
        match i {
            13 => return "D-pad Up",
            12 => return "D-pad Down",
            10 => return "D-pad Left",
            11 => return "D-pad Right",
            _ => {}
        }
    }
    gamepad::BUTTONS[i]
}

fn mapping_buttons(profile: &Profile, p: &Present) -> Vec<usize> {
    if profile.device == 0 && choice_of(profile, p) == Choice::RemoteHorizontal {
        // Sideways order: Up, Down, Left, Right as the player sees them (physical 13, 12, 10, 11).
        return vec![0, 1, 4, 5, 13, 12, 10, 11, 14, 15];
    }
    let list: &[usize] = match profile.device {
        0 if p.nunchuk => &[0, 1, 4, 5, 10, 11, 12, 13, 14, 15, 16, 17],
        0 => &[0, 1, 4, 5, 10, 11, 12, 13, 14, 15],
        1..=4 => &[0, 1, 2, 3, 4, 6, 7, 8, 10, 11, 12, 13],
        5 => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13],
        _ => &[],
    };
    list.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        present: Present,
        audio: bool,
        muted: bool,
        right: bool,
        smooth: bool,
        edge: bool,
        adaptive: bool,
        aa: Option<bool>,
        aa_preset: usize,
        auto: bool,
        cpu: bool,
        saves: Vec<Profile>,
        save_fails: bool,
        /// Mission 80: what the graphical mapping screen returns (None = not available) and what it was opened with.
        screen: Option<Option<Profile>>,
        screen_calls: Vec<(Profile, Profile)>,
        screen_choices: Vec<Choice>,
    }
    impl Default for Fake {
        fn default() -> Self {
            Self { present: Present { remote: true, ..Present::default() }, audio: true, muted: false, right: false, smooth: false, edge: false, adaptive: false, aa: Some(false), aa_preset: 0, auto: true, cpu: false, saves: vec![], save_fails: false, screen: None, screen_calls: vec![], screen_choices: vec![] }
        }
    }
    impl MenuHost for Fake {
        fn present(&self) -> Present { self.present }
        fn audio_on(&self) -> bool { self.audio }
        fn muted(&self) -> bool { self.muted }
        fn toggle_mute(&mut self) { self.muted = !self.muted }
        fn right_first(&self) -> bool { self.right }
        fn toggle_stereo(&mut self) { self.right = !self.right }
        fn text_smoothing(&self) -> bool { self.smooth }
        fn toggle_text_smoothing(&mut self) { self.smooth = !self.smooth }
        fn edge_smoothing(&self) -> bool { self.edge }
        fn toggle_edge_smoothing(&mut self) { self.edge = !self.edge }
        fn adaptive_resolution(&self) -> Option<bool> { Some(self.adaptive) }
        fn toggle_adaptive_resolution(&mut self) { self.adaptive = !self.adaptive }
        fn hardware_aa(&self) -> Option<bool> { self.aa }
        fn toggle_hardware_aa(&mut self) { self.aa = self.aa.map(|on| !on); self.aa_preset = 0 }
        fn aa_preset(&self) -> Option<&'static str> { (self.aa == Some(true)).then(|| ["Balanced", "Sharper", "Smooth"][self.aa_preset]) }
        fn step_aa_preset(&mut self, step: i32) { self.aa_preset = (self.aa_preset as i32 + step).rem_euclid(3) as usize }
        fn auto_keyboard(&self) -> bool { self.auto }
        fn toggle_auto_keyboard(&mut self) { self.auto = !self.auto }
        fn cpu_compiled(&self) -> bool { true }
        fn cpu_on(&self) -> bool { self.cpu }
        fn toggle_cpu(&mut self) { self.cpu = !self.cpu }
        fn diag_lines(&mut self, page: usize) -> Vec<String> { (0..30).map(|i| format!("{} line {i}", DIAG_PAGES[page])).collect() }
        fn save_profile(&mut self, p: &Profile) -> Result<(), String> {
            if self.save_fails { return Err("read-only".into()); }
            self.saves.push(p.clone());
            Ok(())
        }
        fn default_profile(&self, _device: u8) -> Profile { Profile::default() }
        fn mapping_screen(&mut self, choice: Choice, current: &Profile, defaults: &Profile) -> Result<Option<Profile>, String> {
            self.screen_choices.push(choice);
            self.screen_calls.push((current.clone(), defaults.clone()));
            self.screen.clone().ok_or_else(|| "no artwork".to_string())
        }
    }

    fn flow() -> PauseFlow {
        PauseFlow::new("game.swf", Profile::default(), false, None, None)
    }
    fn press(f: &mut PauseFlow, h: &mut Fake, b: u32) -> Handled {
        f.handle(b, b, h)
    }
    fn text(f: &PauseFlow, h: &Fake) -> String {
        f.lines(h).iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("\n")
    }
    fn selected(f: &PauseFlow, h: &Fake) -> String {
        f.lines(h).into_iter().find(|l| l.style == Style::Selected).map(|l| l.text).unwrap_or_default()
    }
    fn select(f: &mut PauseFlow, h: &mut Fake, starts: &str) {
        for _ in 0..40 {
            if selected(f, h).starts_with(starts) { return; }
            press(f, h, bit::DOWN);
            let _ = f.handle(0, 0, h);
        }
        panic!("no row {starts}: {}", text(f, h));
    }
    /// Controller Settings > Customize > first button: change its main action, back to Controller Settings.
    fn change_first_button(f: &mut PauseFlow, h: &mut Fake) {
        select(f, h, "Customize");
        press(f, h, bit::A);
        press(f, h, bit::A);
        press(f, h, bit::RIGHT);
        f.handle(0, 0, h);
        press(f, h, bit::B);
        f.handle(0, 0, h);
        press(f, h, bit::B);
        f.handle(0, 0, h);
        assert_eq!(f.top().sel, 0, "{}", text(f, h));
        assert!(matches!(f.top().screen, Screen::Controller));
    }
    fn exit_of(r: Handled) -> Option<MenuExit> {
        if let Handled::Exit(e) = r { Some(e) } else { None }
    }

    #[test]
    fn hotspot_recording_is_under_diagnostics_not_the_main_menu() {
        let (mut f, mut h) = (flow(), Fake::default());
        let main: Vec<String> = f.rows(&h).into_iter().map(|r| r.1).collect();
        assert!(!main.iter().any(|r| r.contains("Hotspots")), "{main:?}");
        assert_eq!(main.len(), 7); // Mission 79: Record / Measure / Capture moved into Diagnostics
        select(&mut f, &mut h, "Diagnostics");
        press(&mut f, &mut h, bit::A);
        select(&mut f, &mut h, "Record AVM1 Hotspots");
        assert_eq!(exit_of(press(&mut f, &mut h, bit::A)), Some(MenuExit::RecordHotspots));
    }

    #[test]
    fn recordings_are_in_diagnostics_and_leave_the_menu_with_their_actions() {
        // Mission 79: Record Performance, Measure Gameplay and Capture Screenshot are the first three Diagnostics rows
        // and return exactly the MenuExit values the main menu returned before (same recording/measurement code).
        for (row, expected) in [("Record Performance", MenuExit::Record), ("Measure Gameplay", MenuExit::Measure), ("Capture Screenshot", MenuExit::CaptureFrame)] {
            let (mut f, mut h) = (flow(), Fake::default());
            select(&mut f, &mut h, "Diagnostics");
            press(&mut f, &mut h, bit::A);
            let _ = f.handle(0, 0, &mut h);
            select(&mut f, &mut h, row);
            assert_eq!(exit_of(press(&mut f, &mut h, bit::A)), Some(expected), "{row}");
        }
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Diagnostics");
        press(&mut f, &mut h, bit::A);
        let rows: Vec<String> = f.rows(&h).into_iter().map(|r| r.1).collect();
        assert_eq!(&rows[..3], ["Record Performance (10 Seconds)", "Measure Gameplay (10 Seconds)", "Capture Screenshot"]);
        for kept in ["Overview", "Input Log", "Memory", "Performance", "AVM1 / GC", "Audio & Keyboard", "Controller", "GPU / GX", "Detailed CPU profiling", "Record AVM1 Hotspots", "Test SD Card Read Speed", "Back"] {
            assert!(rows.iter().any(|r| r.starts_with(kept)), "{kept} missing: {rows:?}");
        }
        // B goes back to the main menu, B again resumes.
        let _ = f.handle(0, 0, &mut h);
        assert!(matches!(press(&mut f, &mut h, bit::B), Handled::Redraw));
        let _ = f.handle(0, 0, &mut h);
        assert_eq!(selected(&f, &h), "Diagnostics");
        assert_eq!(exit_of(press(&mut f, &mut h, bit::B)), Some(MenuExit::Resume));
    }

    #[test]
    fn main_menu_has_exactly_the_requested_rows_and_no_statistics() {
        let (f, h) = (flow(), Fake::default());
        let rows: Vec<String> = f.rows(&h).into_iter().map(|r| r.1).collect();
        assert_eq!(rows, ["Resume Game", "Controller Settings", "Display & Audio", "Diagnostics", "Restart Game", "Return to Game List", "Exit to Homebrew Channel"]);
        let t = text(&f, &h);
        for forbidden in ["KiB", "heap", "queue", "us/loop", "underrun"] {
            assert!(!t.to_lowercase().contains(&forbidden.to_lowercase()), "{t}");
        }
    }

    #[test]
    fn navigation_wraps_and_b_resumes() {
        let (mut f, mut h) = (flow(), Fake::default());
        press(&mut f, &mut h, bit::UP);
        assert_eq!(selected(&f, &h), "Exit to Homebrew Channel");
        f.handle(0, 0, &mut h);
        press(&mut f, &mut h, bit::DOWN);
        assert_eq!(selected(&f, &h), "Resume Game");
        assert_eq!(exit_of(press(&mut f, &mut h, bit::A)), Some(MenuExit::Resume));
        assert_eq!(exit_of(press(&mut f, &mut h, bit::B)), Some(MenuExit::Resume));
        assert_eq!(exit_of(press(&mut f, &mut h, bit::HOME)), Some(MenuExit::Resume));
    }

    #[test]
    fn each_action_row_exits_with_its_action() {
        for (row, expected) in [("Resume", MenuExit::Resume), ("Restart", MenuExit::RestartGame), ("Return", MenuExit::GameList), ("Exit", MenuExit::HomebrewChannel)] {
            let (mut f, mut h) = (flow(), Fake::default());
            select(&mut f, &mut h, row);
            assert_eq!(exit_of(press(&mut f, &mut h, bit::A)), Some(expected));
        }
    }

    #[test]
    fn held_direction_repeats_like_the_game_list() {
        let (mut f, mut h) = (flow(), Fake::default());
        f.handle(bit::DOWN, bit::DOWN, &mut h);
        assert_eq!(f.top().sel, 1);
        for _ in 0..18 { f.handle(0, bit::DOWN, &mut h); }
        assert_eq!(f.top().sel, 1, "no repeat before 18 frames");
        for _ in 0..4 { f.handle(0, bit::DOWN, &mut h); }
        assert_eq!(f.top().sel, 2);
    }

    #[test]
    fn standalone_remote_hides_analog_settings() {
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        let t = text(&f, &h);
        assert!(!t.contains("dead zone") && !t.contains("stick") && !t.contains("sensitivity"), "{t}");
        // Mission 80: direct mapping first, no preset selector; on-screen keyboard settings kept.
        assert!(!t.contains("preset"), "{t}");
        for row in ["Customize Button Mappings", "Restore Default Mappings", "On-Screen Keyboard: Open Automatically: On", "On-Screen Keyboard: Open Now", "Save for This Game", "Back"] {
            assert!(t.contains(row), "{row}: {t}");
        }
        let rows: Vec<String> = f.rows(&h).into_iter().map(|r| r.1).collect();
        assert!(rows[0].starts_with("Customize") && rows[1].starts_with("Restore") && rows.last().unwrap() == "Back", "{rows:?}");
    }

    #[test]
    fn nunchuk_and_gamepads_show_only_their_analog_settings() {
        let mut h = Fake { present: Present { remote: true, nunchuk: true, gamecube: [true, false, false, false], classic: false, usb_keyboard: false }, ..Fake::default() };
        let mut f = flow();
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        let t = text(&f, &h);
        assert!(t.contains("Nunchuk stick") && t.contains("dead zone") && !t.contains("Right stick"), "{t}");
        let mut gc = Profile::default();
        gc.device = 1;
        let mut f = PauseFlow::new("g", gc, false, None, None);
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        let t = text(&f, &h);
        assert!(t.contains("Left stick") && t.contains("Right stick") && t.contains("dead zone"), "{t}");
        let mut usb = Profile::default();
        usb.device = 6;
        h.present.usb_keyboard = true;
        let mut f = PauseFlow::new("g", usb, false, None, None);
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        let t = text(&f, &h);
        // Mission 85 (requirement change): the USB Keyboard now HAS "Customize Button Mappings" (the graphical keyboard
        // screen); still no presets and no stick settings.
        assert!(!t.contains("preset") && !t.contains("stick"), "{t}");
        assert!(t.contains("Customize Button Mappings") && t.contains("Choose what each USB keyboard key does"), "{t}");
    }

    #[test]
    fn mouse_speed_only_when_a_stick_moves_the_mouse() {
        let mut h = Fake { present: Present { gamecube: [true; 4], ..Present::default() }, ..Fake::default() };
        let mut p = Profile::default();
        p.device = 1;
        p.sticks = [1, 0];
        let mut f = PauseFlow::new("g", p.clone(), false, None, None);
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        assert!(!text(&f, &h).contains("Mouse sensitivity"));
        p.sticks = [3, 0];
        let mut f = PauseFlow::new("g", p, false, None, None);
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        assert!(text(&f, &h).contains("Mouse sensitivity"));
    }

    #[test]
    fn save_applies_and_discard_needs_a_second_b() {
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        change_first_button(&mut f, &mut h);
        assert_ne!(f.edit.map[0], f.profile.map[0]);
        assert_eq!(f.profile.map[0], Profile::default().map[0], "not applied before saving");
        press(&mut f, &mut h, bit::B);
        assert!(text(&f, &h).contains("Press B again"));
        press(&mut f, &mut h, bit::B);
        assert_eq!(selected(&f, &h), "Controller Settings");
        assert_eq!(f.edit.map[0], Profile::default().map[0]);
        press(&mut f, &mut h, bit::A);
        change_first_button(&mut f, &mut h);
        select(&mut f, &mut h, "Save");
        press(&mut f, &mut h, bit::A);
        assert_ne!(f.profile.map[0], Profile::default().map[0]);
        assert_eq!(h.saves.len(), 1);
        assert_eq!(selected(&f, &h), "Controller Settings");
        assert!(text(&f, &h).contains("Saved for this game."));
    }

    #[test]
    fn failed_save_stays_in_effect_and_is_reported() {
        let mut h = Fake { save_fails: true, ..Fake::default() };
        let mut f = flow();
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        change_first_button(&mut f, &mut h);
        select(&mut f, &mut h, "Save");
        press(&mut f, &mut h, bit::A);
        assert_ne!(f.profile.map[0], Profile::default().map[0]);
        assert!(text(&f, &h).contains("Could not save"));
    }

    #[test]
    fn mapping_editor_keeps_chords_and_mouse_and_marks_custom() {
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        select(&mut f, &mut h, "Customize");
        press(&mut f, &mut h, bit::A);
        assert!(text(&f, &h).contains("A = MouseLeft"), "{}", text(&f, &h));
        assert!(!text(&f, &h).contains("Stick L"), "absent buttons are hidden");
        press(&mut f, &mut h, bit::A);
        assert_eq!(selected(&f, &h), "Main action: MouseLeft");
        press(&mut f, &mut h, bit::RIGHT);
        assert_eq!(f.edit.map[0].mouse, 2);
        press(&mut f, &mut h, bit::RIGHT);
        assert_eq!(f.edit.map[0].mouse, 0);
        assert_ne!(f.edit.map[0].keys[0], 0);
        f.handle(0, 0, &mut h);
        press(&mut f, &mut h, bit::DOWN);
        press(&mut f, &mut h, bit::RIGHT);
        assert_ne!(f.edit.map[0].keys[1], 0, "second held key");
        assert_eq!(f.edit.preset, 4);
        assert_eq!(gamepad::Profile::decode(&f.edit.encode()).as_ref(), Some(&f.edit));
    }

    #[test]
    fn restore_defaults_keeps_the_controller() {
        let mut h = Fake { present: Present { gamecube: [false, true, false, false], ..Present::default() }, ..Fake::default() };
        let mut p = Profile::default();
        p.device = 2;
        p.deadzone = 60;
        let mut f = PauseFlow::new("g", p, false, None, None);
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        select(&mut f, &mut h, "Restore");
        press(&mut f, &mut h, bit::A);
        assert_eq!(f.edit.device, 2);
        assert_eq!(f.edit.deadzone, 25);
        assert_eq!(f.profile.deadzone, 60, "needs Save");
    }

    #[test]
    fn display_audio_rows_toggle_with_a() {
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Display");
        press(&mut f, &mut h, bit::A);
        assert_eq!(selected(&f, &h), "Text smoothing: Off");
        press(&mut f, &mut h, bit::A);
        assert!(h.smooth);
        select(&mut f, &mut h, "Sound");
        press(&mut f, &mut h, bit::A);
        assert!(h.muted);
        assert_eq!(selected(&f, &h), "Sound: Muted");
        select(&mut f, &mut h, "Stereo");
        press(&mut f, &mut h, bit::A);
        assert!(h.right);
        assert_eq!(selected(&f, &h), "Stereo order: Right, Left");
    }

    #[test]
    fn aa_image_quality_appears_only_with_aa_and_starts_balanced() {
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Display");
        press(&mut f, &mut h, bit::A);
        let text = |f: &PauseFlow, h: &Fake| f.lines(h).iter().map(|l| l.text.clone()).collect::<Vec<_>>().join(" | ");
        assert!(!text(&f, &h).contains("AA image quality"), "hidden while AA is off");
        select(&mut f, &mut h, "Hardware");
        press(&mut f, &mut h, bit::A);
        assert_eq!(selected(&f, &h), "Hardware anti-aliasing: On", "turning it on leaves the cursor where it was");
        assert!(text(&f, &h).contains("AA image quality: Balanced"), "shown, and Balanced first");
        select(&mut f, &mut h, "AA image");
        let mut seen = vec![selected(&f, &h)];
        for _ in 0..3 {
            press(&mut f, &mut h, bit::A);
            seen.push(selected(&f, &h));
        }
        assert_eq!(seen[0], "AA image quality: Balanced");
        assert_eq!(seen[1], "AA image quality: Sharper");
        assert_eq!(seen[3], seen[0], "A cycles round");
        let help = text(&f, &h);
        assert!(help.contains("Applies when this menu closes") && help.contains("Not saved"), "{help}");
        // Off hides the row, with the cursor still on a real row, and on again is Balanced.
        press(&mut f, &mut h, bit::A);
        select(&mut f, &mut h, "Hardware");
        press(&mut f, &mut h, bit::A);
        assert_eq!(selected(&f, &h), "Hardware anti-aliasing: Off");
        assert!(!text(&f, &h).contains("AA image quality"));
        press(&mut f, &mut h, bit::A);
        assert!(text(&f, &h).contains("AA image quality: Balanced"), "Balanced whenever AA is switched on");
        // No AA available: no row at all.
        h.aa = None;
        assert!(!text(&f, &h).contains("AA image quality"));
    }

    #[test]
    fn hardware_aa_says_what_it_does_and_when_it_cannot() {
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Display");
        press(&mut f, &mut h, bit::A);
        select(&mut f, &mut h, "Hardware");
        assert_eq!(selected(&f, &h), "Hardware anti-aliasing: Off", "off by default");
        press(&mut f, &mut h, bit::A);
        assert_eq!(h.aa, Some(true));
        assert_eq!(selected(&f, &h), "Hardware anti-aliasing: On");
        let help = f.lines(&h).iter().map(|l| l.text.clone()).collect::<Vec<_>>().join(" ");
        assert!(help.contains("Applies when this menu closes") && help.contains("Not saved"), "{help}");
        // A video mode that cannot do it: the row says so, and A changes nothing.
        h.aa = None;
        assert_eq!(selected(&f, &h), "Hardware anti-aliasing: Not available");
        press(&mut f, &mut h, bit::A);
        assert_eq!(h.aa, None);
    }

    #[test]
    fn display_audio_without_sound_cannot_toggle_it() {
        let mut h = Fake { audio: false, ..Fake::default() };
        let mut f = flow();
        select(&mut f, &mut h, "Display");
        press(&mut f, &mut h, bit::A);
        let t = text(&f, &h);
        assert!(t.contains("Sound is not available") && !t.contains("Stereo"), "{t}");
    }

    #[test]
    fn diagnostics_pages_navigate_scroll_and_go_live() {
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Diagnostics");
        press(&mut f, &mut h, bit::A);
        let rows: Vec<String> = f.rows(&h).into_iter().map(|r| r.1).collect();
        for n in ["Performance", "Memory", "AVM1 / GC", "Audio & Keyboard", "Controller", "GPU / GX"] {
            assert!(rows.iter().any(|r| r == n), "{rows:?}");
        }
        select(&mut f, &mut h, "Performance");
        press(&mut f, &mut h, bit::A);
        assert!(text(&f, &h).starts_with("Performance (4 of 8)"));
        press(&mut f, &mut h, bit::RIGHT);
        assert!(text(&f, &h).starts_with("AVM1 / GC (5 of 8)"));
        press(&mut f, &mut h, bit::LEFT);
        assert!(text(&f, &h).contains("Performance line 0"));
        press(&mut f, &mut h, bit::DOWN);
        assert!(!text(&f, &h).contains("Performance line 0\n"));
        assert_eq!(exit_of(press(&mut f, &mut h, bit::A)), Some(MenuExit::LiveDiagnostics(3)));
        press(&mut f, &mut h, bit::B);
        assert_eq!(selected(&f, &h), "Performance");
    }

    #[test]
    fn cpu_profile_toggle_lives_in_diagnostics() {
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Diagnostics");
        press(&mut f, &mut h, bit::A);
        select(&mut f, &mut h, "Detailed CPU");
        press(&mut f, &mut h, bit::A);
        assert!(h.cpu);
    }

    #[test]
    fn long_lists_keep_the_selection_visible() {
        let mut h = Fake { present: Present { classic: true, remote: true, ..Present::default() }, ..Fake::default() };
        let mut p = Profile::default();
        p.device = 5;
        let mut f = PauseFlow::new("g", p, false, None, None);
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        select(&mut f, &mut h, "Customize");
        press(&mut f, &mut h, bit::A);
        for _ in 0..14 {
            press(&mut f, &mut h, bit::DOWN);
            f.handle(0, 0, &mut h);
            assert!(!selected(&f, &h).is_empty());
        }
        assert_eq!(selected(&f, &h), "Back");
    }

    #[test]
    fn picker_lists_the_six_requested_controllers_in_order() {
        // Mission 88 (requirement): five entries; Wiimote (Vertical) includes the optional Nunchuk.
        let p = Present { remote: true, nunchuk: true, classic: true, gamecube: [true, false, false, false], usb_keyboard: true };
        let k = Picker::new(&p, Some(Choice::RemoteVertical), "Back");
        assert_eq!(PICKER_CHOICES[k.sel], Choice::RemoteVertical);
        m118_extra_row_and_start_picker();
        let t: Vec<String> = k.lines("", &p).into_iter().map(|l| l.text).collect();
        let rows: Vec<&String> = t.iter().filter(|l| l.as_bytes().first().is_some_and(|c| c.is_ascii_digit())).collect();
        assert_eq!(rows, ["1. Wiimote (Vertical)", "2. Wiimote (Horizontal)", "3. USB Keyboard", "4. Wii Pro Controller", "5. GameCube Controller"], "{t:?}");
        // Every entry can be confirmed when its controller is connected (no placeholder entries).
        for (i, c) in PICKER_CHOICES.iter().enumerate() {
            let mut k = Picker::new(&p, None, "Back");
            k.sel = i;
            assert!(matches!(k.handle(bit::A, bit::A, &p), PickerResult::Confirm(x) if x == *c), "{c:?}");
        }
        let keys: std::collections::HashSet<&str> = CHOICES.iter().map(|c| c.key()).collect();
        assert_eq!(keys.len(), 6, "distinct profile file names");
        assert!(Choice::ProController.help().contains("Wii U Pro Controller: not supported"));
    }

    #[test]
    fn horizontal_wiimote_turns_the_d_pad_and_uses_1_and_2() {
        let p = Present { remote: true, ..Present::default() };
        let (pr, src) = resolve_launch_profile(Choice::RemoteHorizontal, &p, None, None, &Profile::default(), false);
        assert_eq!(src, ProfileSource::Defaults);
        assert_eq!((pr.device, pr.layout), (0, 2));
        // Up, Down, Left, Right buttons -> Left, Right, Down, Up arrow keys (HID 80, 79, 81, 82).
        assert_eq!([pr.map[10], pr.map[11], pr.map[12], pr.map[13]], [Binding::key(80), Binding::key(79), Binding::key(81), Binding::key(82)]);
        assert_eq!((pr.map[15], pr.map[14]), (Binding::key(44), Binding::key(29)));
        let (v, _) = resolve_launch_profile(Choice::RemoteVertical, &p, None, None, &Profile::default(), false);
        assert_eq!(v.map[10], Binding::key(82), "upright Remote: Up is Up");
        assert_eq!(Profile::decode(&pr.encode()), Some(pr.clone()), "layout survives saving");
        assert_eq!(choice_of(&pr, &p), Choice::RemoteHorizontal);
    }

    #[test]
    fn m81_text_mapping_list_names_the_sideways_d_pad_and_edits_the_same_buttons() {
        let mut h = Fake::default();
        let p = Present { remote: true, ..Present::default() };
        let (pr, _) = resolve_launch_profile(Choice::RemoteHorizontal, &p, None, None, &Profile::default(), false);
        let mut f = PauseFlow::new("g", pr.clone(), false, None, None);
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        select(&mut f, &mut h, "Customize");
        press(&mut f, &mut h, bit::A);
        assert!(matches!(f.top().screen, Screen::Mappings), "no artwork in Fake: text list");
        let rows: Vec<String> = f.rows(&h).into_iter().map(|r| r.1).collect();
        let dpad: Vec<&String> = rows.iter().filter(|r| r.starts_with("D-pad")).collect();
        assert_eq!(dpad, vec!["D-pad Up = ArrowUp", "D-pad Down = ArrowDown", "D-pad Left = ArrowLeft", "D-pad Right = ArrowRight"]);
        // Rows still edit the physical buttons the game reads (upright Right = sideways Up).
        let kinds: Vec<Row> = f.rows(&h).into_iter().map(|r| r.0).collect();
        assert!(kinds.contains(&Row::Map(13)) && kinds.iter().position(|k| *k == Row::Map(13)) < kinds.iter().position(|k| *k == Row::Map(10)));
        // The upright Remote keeps its own names.
        let v = Profile::default();
        assert_eq!(button_name(&v, &p, 10), "Up");
        assert_eq!(button_name(&pr, &p, 10), "D-pad Left");
        assert_eq!(button_name(&pr, &p, 13), "D-pad Up");
        assert_eq!(button_name(&pr, &p, 14), "1");
    }

    #[test]
    fn launch_profile_lookup_per_game_and_controller() {
        let p = Present { remote: true, nunchuk: true, classic: true, gamecube: [false, true, false, false], usb_keyboard: true };
        let defaults = Profile::default();
        // A saved profile for this game and controller is used with its mappings unchanged.
        let mut saved = Profile::default();
        apply_choice(&mut saved, Choice::ProController, &p, false, true);
        saved.map[0] = Binding::key(4);
        let (pr, src) = resolve_launch_profile(Choice::ProController, &p, Some(saved.clone()), None, &defaults, false);
        assert_eq!((src, pr.map[0], pr.device, pr.layout), (ProfileSource::Saved, Binding::key(4), 5, 5));
        // A file whose entry is another controller is not used for this one.
        let (_, src) = resolve_launch_profile(Choice::UsbKeyboard, &p, Some(saved.clone()), None, &defaults, false);
        assert_eq!(src, ProfileSource::Defaults);
        // Pre-M79 per-game profile (layout 0): serves the controller it was made for, mappings kept, never others.
        let mut legacy = Profile::default();
        legacy.device = 0;
        legacy.map[1] = Binding::key(7);
        for c in [Choice::RemoteVertical, Choice::RemoteNunchuk] {
            let (pr, src) = resolve_launch_profile(c, &p, None, Some(legacy.clone()), &defaults, false);
            // Mission 88: both resolve to the unified Wiimote (Vertical) entry (layout 1).
            assert_eq!((src, pr.map[1], pr.layout), (ProfileSource::Legacy, Binding::key(7), Choice::RemoteVertical.layout()), "{c:?}");
        }
        for c in [Choice::RemoteHorizontal, Choice::UsbKeyboard, Choice::ProController, Choice::GameCube] {
            let (pr, src) = resolve_launch_profile(c, &p, None, Some(legacy.clone()), &defaults, false);
            assert_eq!(src, ProfileSource::Defaults, "{c:?}");
            assert_eq!(pr.layout, c.layout());
        }
        let mut gc = Profile::default();
        gc.device = 3; // port 3 is not connected now: the connected port 2 is used, mappings kept
        gc.map[2] = Binding::key(9);
        let (pr, src) = resolve_launch_profile(Choice::GameCube, &p, None, Some(gc), &defaults, false);
        assert_eq!((src, pr.device, pr.map[2]), (ProfileSource::Legacy, 2, Binding::key(9)));
        // Defaults: the game's controls.txt mappings win when present (keep_mappings).
        let mut file_defaults = Profile::default();
        file_defaults.map[0] = Binding::key(30);
        let (pr, _) = resolve_launch_profile(Choice::RemoteNunchuk, &p, None, None, &file_defaults, true);
        assert_eq!(pr.map[0], Binding::key(30));
        let (pr, _) = resolve_launch_profile(Choice::RemoteNunchuk, &p, None, None, &file_defaults, false);
        assert_eq!((pr.sticks, pr.map[17]), ([1, 0], Binding::key(44)), "built-in Nunchuk defaults");
        // A profile saved by M78 or earlier decodes exactly as before (no layout line, layout 0).
        let old = legacy.encode();
        assert!(!old.contains("layout"));
        assert_eq!(Profile::decode(&old).map(|x| x.layout), Some(0));
    }

    #[test]
    fn picker_detects_a_sensible_default() {
        let remote = Present { remote: true, ..Present::default() };
        assert_eq!(detect_default(&remote), Choice::RemoteVertical);
        // Mission 88: a connected Nunchuk is part of Wiimote (Vertical).
        assert_eq!(detect_default(&Present { nunchuk: true, ..remote }), Choice::RemoteVertical);
        assert_eq!(detect_default(&Present { classic: true, ..remote }), Choice::ProController);
        assert_eq!(detect_default(&Present { gamecube: [false, false, true, false], ..Present::default() }), Choice::GameCube);
        assert_eq!(detect_default(&Present { usb_keyboard: true, ..Present::default() }), Choice::UsbKeyboard);
        assert_eq!(detect_default(&Present::default()), Choice::RemoteVertical);
    }

    #[test]
    fn picker_blocks_disconnected_controllers_and_shows_help() {
        // Mission 88: the Nunchuk entry is gone; the disconnected-controller check uses the Wii Pro Controller (entry 4).
        let p = Present { remote: true, ..Present::default() };
        let mut k = Picker::new(&p, None, "Cancel");
        for _ in 0..3 {
            k.handle(bit::DOWN, bit::DOWN, &p);
            k.handle(0, 0, &p);
        }
        assert_eq!(PICKER_CHOICES[k.sel], Choice::ProController);
        assert!(k.lines("", &p).iter().any(|l| l.text == Choice::ProController.help()));
        assert!(matches!(k.handle(bit::A, bit::A, &p), PickerResult::Redraw));
        assert!(k.lines("", &p).iter().any(|l| l.text.contains("not connected. Connect it")));
        let p = Present { classic: true, ..p };
        assert!(matches!(k.handle(bit::A, bit::A, &p), PickerResult::Confirm(Choice::ProController)));
        assert!(matches!(k.handle(bit::B, bit::B, &p), PickerResult::Cancel));
    }

    #[test]
    fn apply_choice_preserves_mappings_when_it_should() {
        let p = Present { remote: true, gamecube: [false, false, true, false], ..Present::default() };
        let mut a = Profile::default();
        a.map[0] = Binding::key(4);
        let mut b = a.clone();
        apply_choice(&mut b, Choice::RemoteVertical, &p, false, false);
        assert_eq!((b.map, b.sticks, b.device), (a.map, a.sticks, a.device), "same controller keeps a custom profile");
        assert_eq!(b.layout, Choice::RemoteVertical.layout());
        apply_choice(&mut b, Choice::GameCube, &p, true, false);
        assert_eq!(b.device, 3, "first connected port");
        assert_eq!(b.map[0], a.map[0], "legacy mapping file wins");
        apply_choice(&mut b, Choice::GameCube, &Present { remote: false, gamecube: [true, false, true, false], ..p }, false, false);
        assert_eq!(b.device, 3, "already on a connected port");
        let mut c = a.clone();
        apply_choice(&mut c, Choice::ProController, &Present { classic: true, ..p }, false, false);
        assert_eq!(c.device, 5);
        assert_eq!(c.map[0].mouse, 1, "defaults for a new controller");
        let mut n = Profile::default();
        apply_choice(&mut n, Choice::RemoteNunchuk, &Present { nunchuk: true, ..p }, false, false);
        assert_eq!(n.device, 0);
        assert_eq!(n.sticks, [3, 0], "an existing profile on this choice is left alone");
        let mut n = Profile::default();
        apply_choice(&mut n, Choice::RemoteNunchuk, &Present { nunchuk: true, ..p }, false, true);
        assert_eq!(n.sticks, [1, 0], "first launch gets this controller's defaults");
        // Mission 88: the former Nunchuk entry is Wiimote (Vertical): an upright-Remote profile is the same controller
        // (kept as it is, now layout 1); a different controller's profile gets the unified defaults.
        let mut n = Profile::default();
        apply_choice(&mut n, Choice::RemoteNunchuk, &p, false, false);
        assert_eq!((n.sticks, n.layout), ([3, 0], 1));
        let mut n = Profile { device: 5, layout: 5, ..Profile::default() };
        apply_choice(&mut n, Choice::RemoteNunchuk, &p, false, false);
        assert_eq!((n.sticks, n.layout, n.device), ([1, 0], 1, 0));
        assert_eq!(n.map[17], Binding::key(44));
        assert_eq!(Profile::decode(&n.encode()), Some(n), "saved format unchanged");
    }

    /// With WIIFLASH_MENU_DUMP=<file>, writes every screen as the console would show it.
    #[test]
    fn screens_fit_the_console_and_can_be_dumped() {
        let mut out = String::new();
        let mut dump = |title: &str, lines: Vec<Line>| {
            out += &format!("\n===== {title} =====\n");
            for l in lines {
                assert!(l.style != Style::Selected || l.text.len() <= 71, "selected row too long: {}", l.text);
                let mark = if l.style == Style::Selected { ">" } else { " " };
                out += &format!("{mark} {}\n", l.text);
            }
        };
        for (name, p) in [
            ("Wii Remote only", Present { remote: true, ..Present::default() }),
            ("Remote + Nunchuk", Present { remote: true, nunchuk: true, ..Present::default() }),
            ("Classic", Present { remote: true, classic: true, ..Present::default() }),
            ("GameCube", Present { gamecube: [true, false, false, false], ..Present::default() }),
        ] {
            dump(&format!("Controller list, {name}"), Picker::new(&p, None, "Cancel").lines("game.swf", &p));
        }
        for (device, present) in [
            (0u8, Present { remote: true, ..Present::default() }),
            (0, Present { remote: true, nunchuk: true, ..Present::default() }),
            (1, Present { gamecube: [true, false, false, false], ..Present::default() }),
            (5, Present { remote: true, classic: true, ..Present::default() }),
            (6, Present { remote: true, usb_keyboard: true, ..Present::default() }),
        ] {
            let mut h = Fake { present, ..Fake::default() };
            let mut p = Profile::default();
            p.device = device;
            if device == 1 {
                p.sticks = [3, 1];
            }
            let mut f = PauseFlow::new("SD:game.swf", p, false, None, Some("Saved: export 3.txt".into()));
            if device == 0 && !present.nunchuk {
                dump("Pause menu", f.lines(&h));
            }
            select(&mut f, &mut h, "Controller");
            press(&mut f, &mut h, bit::A);
            dump(&format!("Controller Settings, device {device}, nunchuk {}", present.nunchuk), f.lines(&h));
            let rows = f.rows(&h);
            assert!(rows.iter().all(|r| r.1.len() <= 71), "{:?}", rows.iter().map(|r| r.1.len()).max());
            if device == 5 {
                select(&mut f, &mut h, "Customize");
                press(&mut f, &mut h, bit::A);
                dump("Button Mappings, Classic", f.lines(&h));
                press(&mut f, &mut h, bit::A);
                dump("One button", f.lines(&h));
            }
        }
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Display");
        press(&mut f, &mut h, bit::A);
        dump("Display & Audio", f.lines(&h));
        let (mut f, mut h) = (flow(), Fake::default());
        select(&mut f, &mut h, "Diagnostics");
        press(&mut f, &mut h, bit::A);
        dump("Diagnostics", f.lines(&h));
        press(&mut f, &mut h, bit::A);
        assert!(f.lines(&h).len() <= 27);
        if let Ok(path) = std::env::var("WIIFLASH_MENU_DUMP") {
            std::fs::write(path, out).unwrap();
        }
    }

    #[test]
    fn controller_change_from_settings_applies_and_only_save_writes() {
        let mut h = Fake { present: Present { remote: true, classic: true, ..Present::default() }, ..Fake::default() };
        let mut f = flow();
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        select(&mut f, &mut h, "Change Controller");
        assert_eq!(selected(&f, &h), "Change Controller: Wiimote (Vertical)");
        press(&mut f, &mut h, bit::A);
        assert_eq!(selected(&f, &h), "1. Wiimote (Vertical)");
        // Mission 79: Wii Pro Controller is entry 5. Mission 88: entry 4 (the Nunchuk entry is gone).
        for _ in 0..3 {
            press(&mut f, &mut h, bit::DOWN);
            f.handle(0, 0, &mut h);
        }
        assert_eq!(selected(&f, &h), "4. Wii Pro Controller");
        press(&mut f, &mut h, bit::A);
        assert_eq!((f.profile.device, f.profile.layout), (5, 5), "applied to the running game at once");
        assert_eq!(h.saves.len(), 0, "Mission 80: only Save for This Game writes a profile");
        assert!(selected(&f, &h).starts_with("Change Controller: Wii Pro Controller"));
        assert!(text(&f, &h).contains("Choose Save for This Game to keep it"));
        select(&mut f, &mut h, "Save for This Game");
        press(&mut f, &mut h, bit::A);
        assert_eq!(h.saves.len(), 1);
        assert_eq!(h.saves[0].layout, 5);
    }

    fn horizontal() -> Profile {
        let mut p = Profile::default();
        apply_choice(&mut p, Choice::RemoteHorizontal, &Present { remote: true, ..Present::default() }, false, true);
        p
    }

    #[test]
    fn configure_prompt_offers_configure_or_defaults_and_back_never_plays() {
        let mut s = SetupPrompt::new(Choice::RemoteHorizontal, false);
        let t: Vec<String> = s.lines("Alien Hominid").into_iter().map(|l| l.text).collect();
        assert_eq!(t[0], "Would you like to configure your controls before playing?");
        assert!(t.iter().any(|l| l == "Controller: Wiimote (Horizontal)"));
        assert_eq!(s.lines("g").iter().filter(|l| l.style == Style::Selected).map(|l| l.text.clone()).collect::<Vec<_>>(), vec!["Configure Controls"]);
        assert_eq!(s.handle(bit::A, bit::A), SetupChoice::Configure);
        assert_eq!(s.handle(bit::DOWN, bit::DOWN), SetupChoice::Redraw);
        assert_eq!(s.handle(bit::A, bit::A), SetupChoice::PlayDefaults);
        assert_eq!(s.handle(bit::B, bit::B), SetupChoice::Cancel);
        assert_eq!(s.handle(bit::HOME, bit::HOME), SetupChoice::Cancel);
        assert_eq!(s.handle(0, 0), SetupChoice::None);
        // Only explicitly saved controls skip the question.
        assert!(!needs_setup_prompt(ProfileSource::Saved));
        assert!(needs_setup_prompt(ProfileSource::Defaults));
        assert!(needs_setup_prompt(ProfileSource::Legacy));
        assert!(SetupPrompt::new(Choice::RemoteVertical, true).lines("g").iter().any(|l| l.text.contains("earlier SWFii")) || {
            let mut s = SetupPrompt::new(Choice::RemoteVertical, true);
            s.handle(bit::DOWN, bit::DOWN);
            s.lines("g").iter().any(|l| l.text.contains("earlier SWFii"))
        });
    }

    #[test]
    fn setup_mode_saves_and_plays_or_goes_back_without_writing() {
        let mut h = Fake::default();
        let mut f = PauseFlow::setup("game.swf", Profile::default(), false);
        let t = text(&f, &h);
        assert!(t.contains("Before playing: game.swf") && t.contains("Save for This Game and Play"), "{t}");
        assert!(!t.contains("Open Now") && !t.contains("Change Controller") && !t.contains("Resume"), "{t}");
        // Back with nothing changed: back to the question, nothing written.
        assert_eq!(exit_of(press(&mut f, &mut h, bit::B)), Some(MenuExit::GameList));
        assert!(h.saves.is_empty());
        // Edit, Back twice (discard), nothing written.
        let mut f = PauseFlow::setup("game.swf", Profile::default(), false);
        change_first_button(&mut f, &mut h);
        assert_eq!(exit_of(press(&mut f, &mut h, bit::B)), None);
        assert!(text(&f, &h).contains("Press B again"));
        assert_eq!(exit_of(press(&mut f, &mut h, bit::B)), Some(MenuExit::GameList));
        assert!(h.saves.is_empty());
        // Edit and Save: written once, then play.
        let mut f = PauseFlow::setup("game.swf", Profile::default(), false);
        change_first_button(&mut f, &mut h);
        select(&mut f, &mut h, "Save for This Game and Play");
        assert_eq!(exit_of(press(&mut f, &mut h, bit::A)), Some(MenuExit::Resume));
        assert_eq!(h.saves.len(), 1);
        assert_eq!(f.profile, h.saves[0]);
    }

    #[test]
    fn horizontal_customize_opens_the_graphical_screen_and_its_save_applies() {
        let mut h = Fake::default();
        let mut f = PauseFlow::new("g", horizontal(), false, None, None);
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        // Screen left without saving: nothing changes.
        h.screen = Some(None);
        select(&mut f, &mut h, "Customize");
        press(&mut f, &mut h, bit::A);
        assert_eq!(h.screen_calls.len(), 1);
        let (cur, defaults) = h.screen_calls[0].clone();
        assert_eq!(cur, horizontal(), "opened with the actual current mappings");
        assert_eq!(defaults.map[10], Binding::key(80), "Reset target: the sideways defaults (physical Up = Left Arrow)");
        assert_eq!(defaults.layout, Choice::RemoteHorizontal.layout());
        assert!(h.saves.is_empty() && matches!(f.top().screen, Screen::Controller));
        // Save on the screen: saved for this game and applied to the running game.
        let mut new = horizontal();
        new.map[15] = Binding::key(29);
        h.screen = Some(Some(new.clone()));
        press(&mut f, &mut h, bit::A);
        assert_eq!(h.saves, vec![new.clone()]);
        assert_eq!(f.profile, new);
        assert!(text(&f, &h).contains("Saved for this game."));
        // Not available (no artwork): the text list opens instead.
        h.screen = None;
        press(&mut f, &mut h, bit::A);
        assert!(matches!(f.top().screen, Screen::Mappings));
        assert!(text(&f, &h).contains("Graphical screen not available"), "{}", text(&f, &h));
        assert!(h.screen_choices.iter().all(|c| *c == Choice::RemoteHorizontal));
        // Mission 82: the upright Wii Remote (Vertical, and Wiimote & Nunchuck) opens its own graphical screen.
        for (c, nunchuk) in [(Choice::RemoteVertical, false), (Choice::RemoteNunchuk, true)] {
            let mut p = Profile::default();
            apply_choice(&mut p, c, &Present { remote: true, nunchuk, ..Present::default() }, false, true);
            let mut f = PauseFlow::new("game.swf", p.clone(), false, None, None);
            h.screen = Some(None);
            select(&mut f, &mut h, "Controller");
            press(&mut f, &mut h, bit::A);
            select(&mut f, &mut h, "Customize");
            press(&mut f, &mut h, bit::A);
            // Mission 88: a former Wiimote & Nunchuck profile opens as Wiimote (Vertical) (same screen and pop-up).
            assert_eq!(h.screen_choices.last(), Some(&Choice::RemoteVertical), "{c:?}");
            assert_eq!(h.screen_calls.last().unwrap().0, p);
            assert!(matches!(f.top().screen, Screen::Controller), "left without saving: back to Controller Settings");
        }
        // Mission 86 (requirement change): the Wii Pro Controller (Classic Controller Pro) now opens its own graphical
        // screen with its own profile and defaults.
        {
            let mut p = Profile::default();
            apply_choice(&mut p, Choice::ProController, &Present { remote: true, classic: true, ..Present::default() }, false, true);
            let mut f = PauseFlow::new("game.swf", p.clone(), false, None, None);
            h.screen = Some(None);
            select(&mut f, &mut h, "Controller");
            press(&mut f, &mut h, bit::A);
            select(&mut f, &mut h, "Customize");
            press(&mut f, &mut h, bit::A);
            assert_eq!(h.screen_choices.last(), Some(&Choice::ProController));
            assert_eq!(h.screen_calls.last().unwrap().0, p);
            assert_eq!((h.screen_calls.last().unwrap().1.device, h.screen_calls.last().unwrap().1.layout), (5, Choice::ProController.layout()));
            assert!(matches!(f.top().screen, Screen::Controller));
        }
        // Mission 87 (requirement change; was "Other controllers keep the text list" with GameCube as the last such
        // controller): the GameCube Controller now opens its own graphical screen with its own profile (its port as the
        // device, layout 6) and defaults, on whichever port it is connected.
        for port in 1u8..=4 {
            let mut gc = [false; 4];
            gc[port as usize - 1] = true;
            let mut p = Profile::default();
            apply_choice(&mut p, Choice::GameCube, &Present { remote: true, gamecube: gc, ..Present::default() }, false, true);
            assert_eq!(p.device, port);
            let mut f = PauseFlow::new("game.swf", p.clone(), false, None, None);
            h.screen = Some(None);
            select(&mut f, &mut h, "Controller");
            press(&mut f, &mut h, bit::A);
            select(&mut f, &mut h, "Customize");
            press(&mut f, &mut h, bit::A);
            assert_eq!(h.screen_choices.last(), Some(&Choice::GameCube), "port {port}");
            assert_eq!(h.screen_calls.last().unwrap().0, p);
            assert_eq!((h.screen_calls.last().unwrap().1.device, h.screen_calls.last().unwrap().1.layout), (port, Choice::GameCube.layout()));
            assert!(matches!(f.top().screen, Screen::Controller));
        }
        assert!(Choice::GameCube.graphical_mapping(1) && Choice::GameCube.graphical_mapping(4) && !Choice::GameCube.graphical_mapping(0) && !Choice::GameCube.graphical_mapping(5));
        assert!(Choice::RemoteVertical.has_mapping_screen() && Choice::RemoteNunchuk.has_mapping_screen() && !Choice::GameCube.has_mapping_screen());
    }

    #[test]
    fn m85_usb_keyboard_customize_opens_the_keyboard_screen_and_its_save_applies() {
        let mut h = Fake::default();
        h.present.usb_keyboard = true;
        let mut p = Profile::default();
        apply_choice(&mut p, Choice::UsbKeyboard, &h.present.clone(), false, true);
        assert_eq!(p.device, 6);
        assert!(Choice::UsbKeyboard.graphical_mapping(6) && !Choice::UsbKeyboard.graphical_mapping(0) && !Choice::GameCube.graphical_mapping(6));
        let mut f = PauseFlow::new("g", p.clone(), false, None, None);
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        h.screen = Some(None);
        select(&mut f, &mut h, "Customize");
        press(&mut f, &mut h, bit::A);
        assert_eq!(h.screen_choices, vec![Choice::UsbKeyboard]);
        assert_eq!(h.screen_calls[0].0, p);
        assert!(h.saves.is_empty() && matches!(f.top().screen, Screen::Controller));
        // Save: the overrides are saved for this game and applied
        let mut new = p.clone();
        new.set_usb_override(26, Some(Binding::key(82)));
        h.screen = Some(Some(new.clone()));
        press(&mut f, &mut h, bit::A);
        assert_eq!(h.saves, vec![new.clone()]);
        assert_eq!(f.profile.usb_map, vec![(26, Binding::key(82))]);
        // Not available: a note, and never the Wii Remote button list
        h.screen = None;
        press(&mut f, &mut h, bit::A);
        assert!(matches!(f.top().screen, Screen::Controller));
        assert!(text(&f, &h).contains("Keyboard mapping screen not available"), "{}", text(&f, &h));
    }

    #[test]
    fn restore_defaults_on_the_horizontal_remote_keeps_it_horizontal() {
        let mut h = Fake::default();
        let mut p = horizontal();
        p.map[10] = Binding::key(44);
        let mut f = PauseFlow::new("g", p, false, None, None);
        select(&mut f, &mut h, "Controller");
        press(&mut f, &mut h, bit::A);
        select(&mut f, &mut h, "Restore");
        press(&mut f, &mut h, bit::A);
        assert_eq!(f.edit.layout, Choice::RemoteHorizontal.layout());
        assert_eq!(f.edit.map[10], Binding::key(80));
        assert_eq!(f.edit, horizontal());
        assert!(h.saves.is_empty(), "Reset is not saved until Save");
        // controls.txt mappings (keep_mappings) are the game's defaults and win, entry kept.
        let mut game = Profile::default();
        game.map[15] = Binding::key(27);
        let r = reset_profile(&game, &horizontal(), &Present { remote: true, ..Present::default() }, true);
        assert_eq!((r.map[15], r.layout), (Binding::key(27), Choice::RemoteHorizontal.layout()));
    }

    #[test]
    fn saved_controls_are_per_game_and_per_controller_and_survive_relaunch() {
        let p = Present { remote: true, nunchuk: true, ..Present::default() };
        let dir = std::env::temp_dir().join(format!("swfii-m80-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let base = |game: &str| dir.join(game).to_string_lossy().into_owned();
        let (alien, buddy) = (base("alienhominid"), base("interactivebuddy"));
        // Distinct files for (game, controller).
        let paths = [profile_path(&alien, Choice::RemoteHorizontal), profile_path(&buddy, Choice::RemoteHorizontal), profile_path(&alien, Choice::RemoteVertical)];
        assert!(paths[0] != paths[1] && paths[0] != paths[2] && paths[1] != paths[2]);
        let defaults = Profile::default();
        // Nothing saved: defaults, the question is asked, and resolving writes nothing (Play with Defaults).
        let (d, src) = resolve_launch_profile(Choice::RemoteHorizontal, &p, gamepad::load_profile(&paths[0]), None, &defaults, false);
        assert!(needs_setup_prompt(src));
        assert_eq!(d, horizontal());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "Play with Defaults creates no profile");
        // Save Alien Hominid + Horizontal (2 = Z).
        let mut mine = horizontal();
        mine.map[15] = Binding::key(29);
        gamepad::save_profile(&paths[0], &mine).unwrap();
        // "Relaunch": read back from the card; it launches directly with exactly those mappings.
        let (got, src) = resolve_launch_profile(Choice::RemoteHorizontal, &p, gamepad::load_profile(&paths[0]), None, &defaults, false);
        assert!(!needs_setup_prompt(src));
        assert_eq!(got, mine);
        // Other game, same controller; same game, other controller: untouched, still asked.
        for (path, choice) in [(&paths[1], Choice::RemoteHorizontal), (&paths[2], Choice::RemoteVertical)] {
            let (o, src) = resolve_launch_profile(choice, &p, gamepad::load_profile(path), None, &defaults, false);
            assert!(needs_setup_prompt(src));
            assert_ne!(o.map[15], Binding::key(29));
        }
        // A pre-M79 per-game profile (auto-written by M78) is used, but is not proof of customised controls.
        let mut old = Profile::default();
        old.map[0] = Binding::key(4);
        let (o, src) = resolve_launch_profile(Choice::RemoteVertical, &p, None, Some(old.clone()), &defaults, false);
        assert_eq!((o.map[0], src), (Binding::key(4), ProfileSource::Legacy));
        assert!(needs_setup_prompt(src));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn gameplay_mappings_never_change_swfii_menu_navigation() {
        // A profile that swaps the D-pad completely (physical Up sends Down Arrow, etc.) and maps A/B/HOME-adjacent buttons.
        let mut weird = horizontal();
        for (b, k) in [(10, 81), (11, 82), (12, 79), (13, 80), (0, 44), (1, 40)] {
            weird.map[b] = Binding::key(k);
        }
        let mut h = Fake::default();
        let mut f = PauseFlow::new("g", weird.clone(), false, None, None);
        press(&mut f, &mut h, bit::DOWN);
        assert_eq!(f.top().sel, 1, "physical DOWN moves down in the HOME menu");
        f.handle(0, 0, &mut h);
        press(&mut f, &mut h, bit::UP);
        assert_eq!(f.top().sel, 0);
        assert!(matches!(exit_of(press(&mut f, &mut h, bit::A)), Some(MenuExit::Resume)), "A selects");
        let pr = Present { remote: true, ..Present::default() };
        let mut pk = Picker::new(&pr, Some(Choice::RemoteVertical), "Back");
        pk.handle(bit::DOWN, bit::DOWN, &pr);
        assert_eq!(pk.sel, 1);
        let mut s = SetupPrompt::new(Choice::RemoteHorizontal, false);
        s.handle(bit::DOWN, bit::DOWN);
        assert_eq!(s.sel, 1);
        // The same profile in gameplay: physical Up sends Down Arrow to Flash.
        let mut m = gamepad::Mapper::default();
        let mut keys = Vec::new();
        m.update(&weird, gamepad::Snapshot { connected: true, held: 1 << 10, axes: [0.0; 4] }, None, 0.016, 0.0, (640.0, 480.0), |e| {
            if let ruffle_core::events::PlayerEvent::KeyDown { key } = e {
                keys.push(key.physical_key);
            }
        });
        assert_eq!(keys, vec![ruffle_core::events::PhysicalKey::ArrowDown]);
    }
}

#[cfg(test)]
#[path = "menu_m88_tests.rs"]
mod m88_tests;

#[cfg(test)]
#[path = "menu_m89_tests.rs"]
mod m89_tests;

#[cfg(test)]
#[path = "menu_m132_tests.rs"]
mod m132_tests;

/// Mission 118: the controller list's extra row and the start-file list.
#[cfg(test)]
fn m118_extra_row_and_start_picker() {
    let p = Present { remote: true, nunchuk: false, gamecube: [false; 4], classic: false, usb_keyboard: false };
    let mut k = Picker::new(&p, Some(Choice::RemoteVertical), "Back").with_extra("Change start file (now: a.swf)".into());
    assert!(k.lines("g", &p).iter().any(|l| l.text.contains("6. Change start file")));
    k.sel = PICKER_CHOICES.len();
    assert!(matches!(k.handle(bit::A, bit::A, &p), PickerResult::Extra));
    let plain = Picker::new(&p, None, "Back");
    assert!(!plain.lines("g", &p).iter().any(|l| l.text.contains("Change start file")), "single games: unchanged list");
    let mut s = StartPicker::new(vec!["a.swf".into(), "b.swf".into()], Some("b.swf"));
    assert_eq!(s.sel, 1);
    assert!(matches!(s.handle(bit::A, bit::A), StartPick::Confirm(ref c) if c == "b.swf"));
    assert!(matches!(s.handle(bit::B, bit::B), StartPick::Cancel));
    assert!(s.lines("PvZ").iter().any(|l| l.text.contains("Which file starts the game?")));
}
