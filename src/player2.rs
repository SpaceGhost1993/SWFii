//! Mission 89: optional Player 2, added from the in-game SWFii menu (never at launch; every game starts with Player 1 only).
//!
//! ```text
//!  host.c slots (gamepad snapshots, fixed ABI):  0 Wii Remote 1 (+Nunchuk)   1-4 GameCube ports 1-4
//!                                                5 Classic on Wii Remote 1   6 USB keyboard
//!                                                7 Wii Remote 2 (+Nunchuk)   8 Classic on Wii Remote 2   (new in M89)
//!  physical units:  Remote(1) = slots 0 + 5, Remote(2) = slots 7 + 8, GameCube(n) = slot n, USB keyboard = slot 6
//!
//!  Player 1: Mapper (EventMux source 0) -- unchanged M88 path, profile files unchanged
//!  USB keyboard: Keyboard (source 1) -- unchanged (always types into the game, for both players)
//!  Player 2: Mapper (source 2), its own Profile, its own snapshot slot  --> EventMux --> the same Flash Player
//! ```
//!
//! * Ownership: EventMux counts every key and mouse button per source (bit mask), so a key held by both players sends
//!   one KeyDown (the first press) and one KeyUp (the last release); one player's release, disconnect or removal never
//!   releases what the other still holds.
//! * One Flash mouse pointer: it belongs to Player 1 (Wii Remote 1's IR and Player 1's pointer stick, as in M88).
//!   Player 2's mouse buttons click at that pointer; Player 2's sticks set to Pointer are not used during play
//!   (`play_profile`), and a Wii Remote owned by Player 2 does not move the pointer.
//! * Profile files: Player 1's names and formats are untouched. Player 2: <game>.<entry key>.p2.txt (same strict
//!   format as every profile) plus <game>.player2.txt naming the last Player 2 controller (entry + slot). Only Save
//!   writes them; nothing activates Player 2 by itself.
//! * Menus: while Player 2 is active its controller is removed from SWFii's menu buttons (host.c menu mask), so it can
//!   neither navigate a menu nor act twice; its system button (HOME / Start+Z) only pauses the game.
use crate::gamepad::{EventMux, Mapper, Profile, Snapshot};
use crate::menu::{self, Choice, Present};
use ruffle_core::events::PlayerEvent;
use std::path::PathBuf;

pub const SLOT_REMOTE2: u8 = 7;
pub const SLOT_CLASSIC2: u8 = 8;
/// Number of host.c snapshot slots (wiiflash_host_controller indices).
pub const SLOTS: u8 = 9;
/// EventMux sources.
pub const SOURCE_P1: u8 = 0;
pub const SOURCE_USB: u8 = 1;
pub const SOURCE_P2: u8 = 2;

/// Mission 89: what is connected on Wii Remote 2 (`Present` keeps its M79-M88 fields for Wii Remote 1).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Present2 {
    pub remote: bool,
    pub nunchuk: bool,
    pub classic: bool,
}

/// The physical controller behind a snapshot slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Remote(u8),
    GameCube(u8),
    UsbKeyboard,
}
pub fn unit(slot: u8) -> Option<Unit> {
    match slot {
        0 | 5 => Some(Unit::Remote(1)),
        SLOT_REMOTE2 | SLOT_CLASSIC2 => Some(Unit::Remote(2)),
        1..=4 => Some(Unit::GameCube(slot)),
        6 => Some(Unit::UsbKeyboard),
        _ => None,
    }
}

/// A concrete Player 2 controller: the controller-list entry (which mapping screen and defaults) and the slot (which
/// physical controller, including its port).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pick {
    pub choice: Choice,
    pub slot: u8,
}
/// The Player 2 controller list, in the order shown. Wii Remote 2 first (the usual second controller), then the GameCube
/// ports, then Wii Remote 1 (useful when Player 1 plays with a GameCube controller). No USB keyboard: it is not a separate
/// device per player (it always types into the game for everyone, as in M88).
pub const PICKS: [Pick; 10] = [
    Pick { choice: Choice::RemoteVertical, slot: SLOT_REMOTE2 },
    Pick { choice: Choice::RemoteHorizontal, slot: SLOT_REMOTE2 },
    Pick { choice: Choice::ProController, slot: SLOT_CLASSIC2 },
    Pick { choice: Choice::GameCube, slot: 1 },
    Pick { choice: Choice::GameCube, slot: 2 },
    Pick { choice: Choice::GameCube, slot: 3 },
    Pick { choice: Choice::GameCube, slot: 4 },
    Pick { choice: Choice::RemoteVertical, slot: 0 },
    Pick { choice: Choice::RemoteHorizontal, slot: 0 },
    Pick { choice: Choice::ProController, slot: 5 },
];

impl Pick {
    pub fn label(self) -> String {
        match (self.choice, unit(self.slot)) {
            (Choice::GameCube, Some(Unit::GameCube(n))) => format!("GameCube Controller (port {n})"),
            (c, Some(Unit::Remote(n))) => format!("Wii Remote {n}: {}", c.label()),
            (c, _) => c.label().to_string(),
        }
    }
    /// The profile's device (gamepad::DEVICES index the mapping screens and menus understand): Wii Remote 2 is a Wii
    /// Remote (0), its Classic Controller a Classic Controller (5), a GameCube port its port.
    pub fn device(self) -> u8 {
        match self.slot {
            SLOT_REMOTE2 => 0,
            SLOT_CLASSIC2 => 5,
            s => s,
        }
    }
    pub fn connected(self, p: &Present, p2: &Present2) -> bool {
        match unit(self.slot) {
            // Player 2 needs this very port (Choice::connected accepts any port: Player 1's controller follows the first).
            Some(Unit::GameCube(n)) => p.gamecube[n as usize - 1],
            _ => self.choice.connected(&present_for(p, p2, self.slot)),
        }
    }
}

/// `Present` as seen through a slot: for Wii Remote 2's slots, its Remote / Nunchuk / Classic replace Wii Remote 1's
/// (so the menus show the Nunchuk stick of the controller Player 2 really holds).
pub fn present_for(p: &Present, p2: &Present2, slot: u8) -> Present {
    match unit(slot) {
        Some(Unit::Remote(2)) => Present { remote: p2.remote, nunchuk: p2.nunchuk, classic: p2.classic, ..*p },
        _ => *p,
    }
}

/// Why a Player 2 controller cannot be chosen now (None: it can).
pub fn blocked(pick: Pick, p1_device: u8, p: &Present, p2: &Present2) -> Option<String> {
    if unit(pick.slot) == unit(p1_device) {
        return Some(format!("{} is Player 1's controller. Choose another one.", unit_name(pick.slot)));
    }
    if p1_device == 6 && unit(pick.slot) == Some(Unit::Remote(1)) {
        return Some("Wii Remote 1 is Player 1's pointer and menu remote while Player 1 uses the USB keyboard.".into());
    }
    if !pick.connected(p, p2) {
        return Some(format!("{} is not connected. Connect it, then press A.", pick.label()));
    }
    None
}
fn unit_name(slot: u8) -> String {
    match unit(slot) {
        Some(Unit::Remote(n)) => format!("Wii Remote {n}"),
        Some(Unit::GameCube(n)) => format!("GameCube port {n}"),
        Some(Unit::UsbKeyboard) => "The USB keyboard".into(),
        None => "This controller".into(),
    }
}

/// host.c menu exclusion mask for Player 2's controller (bit = slot): Wii Remote 1 with its Classic Controller (bit 0 also
/// hides Wii Remote 1's IR pointer from menus and from Player 1), or the GameCube port. Wii Remote 2 never drives menus.
pub fn menu_exclude_mask(slot: u8) -> u32 {
    match unit(slot) {
        Some(Unit::Remote(1)) => 1 | (1 << 5),
        Some(Unit::Remote(_)) => (1 << SLOT_REMOTE2) | (1 << SLOT_CLASSIC2),
        Some(Unit::GameCube(n)) => 1 << n,
        _ => 0,
    }
}

/// The profile Player 2 plays with: sticks set to Pointer (mode 3) send nothing (one Flash pointer: Player 1's).
pub fn play_profile(p: &Profile) -> Profile {
    let mut q = p.clone();
    for s in q.sticks.iter_mut() {
        if *s == 3 {
            *s = 0;
        }
    }
    q
}

/// Player 2's per-game mappings for one controller entry: <base>.<entry key>.p2.txt (Wiimote Vertical: the unified
/// key, as Player 1's M88 file). Never one of Player 1's names.
pub fn profile_path(base: &str, choice: Choice) -> PathBuf {
    let key = match choice {
        Choice::RemoteVertical | Choice::RemoteNunchuk => menu::UNIFIED_REMOTE_KEY,
        c => c.key(),
    };
    PathBuf::from(format!("{base}.{key}.p2.txt"))
}
/// The game's last saved Player 2 controller (entry + slot): <base>.player2.txt.
pub fn state_path(base: &str) -> PathBuf {
    PathBuf::from(format!("{base}.player2.txt"))
}
pub fn encode_state(pick: Pick) -> String {
    format!("SWFiiPlayer2 1\nlayout={}\nslot={}\n", pick.choice.layout(), pick.slot)
}
/// Strict: exactly the three lines, and a controller from `PICKS`.
pub fn decode_state(s: &str) -> Option<Pick> {
    if s.len() > 256 {
        return None;
    }
    let mut lines = s.lines();
    if lines.next()? != "SWFiiPlayer2 1" {
        return None;
    }
    let (mut layout, mut slot) = (None, None);
    for l in lines {
        let (k, v) = l.split_once('=')?;
        let n: u8 = v.trim().parse().ok()?;
        match k {
            "layout" if layout.is_none() => layout = Some(n),
            "slot" if slot.is_none() => slot = Some(n),
            _ => return None,
        }
    }
    let (layout, slot) = (layout?, slot?);
    PICKS.into_iter().find(|p| p.choice.layout() == layout && p.slot == slot)
}
pub fn load_state(base: &str) -> Option<Pick> {
    use std::io::Read;
    let mut s = String::new();
    std::fs::File::open(state_path(base)).ok()?.take(257).read_to_string(&mut s).ok()?;
    decode_state(&s)
}
/// Written beside the mapping file (temporary file, then renamed; the previous copy is replaced).
pub fn save_state(base: &str, pick: Pick) -> std::io::Result<()> {
    use std::io::Write;
    let path = state_path(base);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(encode_state(pick).as_bytes())?;
        f.flush()?;
        let _ = f.sync_all();
    }
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    std::fs::rename(&tmp, &path)
}

/// The active Player 2: controller and mappings in effect.
#[derive(Clone, Debug, PartialEq)]
pub struct Player2 {
    pub pick: Pick,
    pub profile: Profile,
}

/// Player 2's mappings when its controller is chosen: the saved Player 2 profile of this game for this entry if there is
/// one, else the game's defaults for that entry (exactly what Player 1 would get). The device is always the chosen
/// slot's. Returns (profile, saved?).
pub fn resolve(pick: Pick, saved: Option<Profile>, defaults: &Profile, p: &Present, p2: &Present2, keep_mappings: bool) -> (Profile, bool) {
    let pres = present_for(p, p2, pick.slot);
    let (mut prof, source) = menu::resolve_launch_profile(pick.choice, &pres, saved, None, defaults, keep_mappings);
    prof.device = pick.device();
    (prof, source == menu::ProfileSource::Saved)
}

/// Rising edge of a held system button (Player 2's pause): fires once per press.
#[derive(Default, Debug)]
pub struct Edge {
    held: bool,
}
impl Edge {
    pub fn update(&mut self, held: bool) -> bool {
        let fire = held && !self.held;
        self.held = held;
        fire
    }
}

/// Player 2's gameplay input: its own Mapper and play profile, routed through the shared EventMux as source 2.
pub struct P2Input {
    pub mapper: Mapper,
    play: Profile,
    pub slot: u8,
    pub connected: bool,
}
impl P2Input {
    /// Starts quarantined: buttons held while the menu closes must be released before they reach the game.
    pub fn new(p2: &Player2, s: Snapshot) -> Self {
        let mut mapper = Mapper::default();
        mapper.quarantine(s);
        Self { mapper, play: play_profile(&p2.profile), slot: p2.pick.slot, connected: s.connected }
    }
    /// After a menu: the same mapper (it holds nothing: everything was released when the menu opened) with the new
    /// mappings, quarantined again.
    pub fn reconfigure(&mut self, p2: &Player2, s: Snapshot) {
        self.play = play_profile(&p2.profile);
        self.slot = p2.pick.slot;
        self.connected = s.connected;
        self.mapper.quarantine(s);
    }
    /// One input step, after Player 1's (whose pointer it follows). A disconnect releases Player 2's keys and buttons; a
    /// reconnect is quarantined like Player 1's.
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, p1: &Mapper, s: Snapshot, dt: f64, clock: f64, bounds: (f64, f64), mux: &mut EventMux, mut emit: impl FnMut(PlayerEvent)) {
        if s.connected && !self.connected {
            self.mapper.quarantine(s);
        }
        self.connected = s.connected;
        self.mapper.follow(p1);
        self.mapper.virtual_pointer = false;
        self.mapper.external_mods = mux.modifiers_except(SOURCE_P2);
        let play = &self.play;
        self.mapper.update(play, s, None, dt, clock, bounds, |e| {
            if !matches!(e, PlayerEvent::MouseMove { .. }) {
                mux.event(SOURCE_P2, e, &mut emit);
            }
        });
    }
    /// Release everything Player 2 holds (menu, removal, game end). Player 1's keys stay held.
    pub fn release(&mut self, mux: &mut EventMux, mut emit: impl FnMut(PlayerEvent)) {
        self.mapper.release(|e| {
            if !matches!(e, PlayerEvent::MouseMove { .. }) {
                mux.event(SOURCE_P2, e, &mut emit);
            }
        });
    }
}

#[cfg(test)]
#[path = "player2_m89_tests.rs"]
mod m89_tests;
