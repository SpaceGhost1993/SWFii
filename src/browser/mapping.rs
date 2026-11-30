//! Mission 80: the graphical button-mapping screen for the HORIZONTAL Wii Remote (Wiimote held sideways).
//!
//! - Artwork: the static 640 x 480 background "SWFii 4x3 Button mapping BASE.png" (permanent labels, controller
//!   illustrations, arrows and the Back / Reset / Save buttons are part of the picture and are never redrawn).
//!   The controller illustrations are upright for clarity only: the profile edited here is Wiimote (Horizontal), and
//!   each row names a PHYSICAL button (gamepad::BUTTONS index) whatever way the Remote is held.
//! - Positions: the Coordinate Editor export SWFii_4x3_Button_mapping_BASE_layout.json (57 elements), parsed at run
//!   time with the browser's JSON reader. 11 right-hand mapping text fields, 10 callouts on the illustration (HOME has
//!   none), 22 arrow hitboxes, 11 centre selection hitboxes and the three bottom buttons.
//! - Values come from the profile (saved mappings, the game's controls.txt mappings or the built-in defaults); the
//!   JSON placeholders are never used as values. HOME is always "Reserved" (SWFii's menu) and cannot be changed.
//! - Platform independent (GxDevice), like the game browser: the PC SoftDevice renders the same draws for tests.
//!   Menu navigation reads raw controller bits only; the gameplay mappings edited here never change it.
//! - 16:9: the 640 x 480 canvas is centred, unscaled, between black bars (never stretched to 854 x 480).
//!
//! Mission 82: more than one screen. MapKind::Horizontal (above) and MapKind::Vertical (the upright Wii Remote with
//! the Nunchuk: 64 elements = the 57 above + six Nunchuk callouts + the "Nunchuk Mapping" button, which is drawn by
//! SWFii, not part of the artwork). Each kind has a 640 x 480 (4:3) and an 854 x 480 (16:9) design; on a 16:9 Wii the
//! device's logical space is 854 x 480 (GX squeezes it, the TV stretches it back), so the 854 design is drawn 1:1
//! (View scale 1, offset 0) and the 640 design is the M81 pillarboxed fallback. The Nunchuk pop-up (its own 1024 x 690
//! transparent artwork + 25 elements) is placed by one uniform transform (PopupView) used for drawing and hit tests.
use super::{parse_json, push_rect, rect_of, round_fill, round_ring, Font, Glyph, HighlightColor, Json, Rect, View};
use crate::controls::bit;
use crate::gamepad::{Binding, Profile};

use wiiflash_gx::device::{blend, zmode, DrawParams, GxDevice, GxVertex, Verts};
use wiiflash_gx::texels::TexImage;

#[path = "../mapping_font.rs"]
mod font;
/// Mission 84: canonical compact callout labels and the Vertical illustration magnifier.
#[path = "magnifier.rs"]
mod magnifier;
pub use magnifier::*;
/// Mission 85: the graphical USB keyboard mapping screen.
#[path = "usbkbd.rs"]
pub mod usbkbd;

/// The export's file name (shipped in SD:/apps/<app>/mapping/ and built into boot.dol).
pub const LAYOUT_FILE: &str = "SWFii_4x3_Button_mapping_BASE_layout.json";
/// The background artwork (shipped in SD:/apps/<app>/mapping/; not built into boot.dol).
pub const BACKGROUND_FILE: &str = "SWFii 4x3 Button mapping BASE.png";
pub const CANVAS: (u32, u32) = (640, 480);
pub const ELEMENT_COUNT: usize = 57;
/// Row ids as used in the export (mapping_<id>, callout_<id>, arrow_<id>_left/right, select_<id>).
pub const ROW_IDS: [&str; 11] = ["dpad_up", "dpad_down", "dpad_left", "dpad_right", "plus", "minus", "a", "b", "home", "1", "2"];
pub const ROW_LABELS: [&str; 11] = ["D-Pad Up", "D-Pad Down", "D-Pad Left", "D-Pad Right", "Plus Button", "Minus Button", "A Button", "B Button", "Home Button", "1 Button", "2 Button"];
/// Physical D-pad buttons (gamepad::BUTTONS / snapshot bit index) of the UPRIGHT Wii Remote.
pub const UPRIGHT_UP: usize = 10;
pub const UPRIGHT_DOWN: usize = 11;
pub const UPRIGHT_LEFT: usize = 12;
pub const UPRIGHT_RIGHT: usize = 13;
/// Mission 81: the D-pad as seen by a player holding the Remote SIDEWAYS (Wiimote Horizontal: D-pad on the left,
/// 1 and 2 on the right). Turning the upright Remote a quarter turn anticlockwise makes its Right arm point up, its
/// Left arm point down, its Up arm point left and its Down arm point right. [sideways Up, Down, Left, Right] ->
/// physical button. Only the screen uses this: profiles keep physical buttons, so gameplay is unchanged
/// (the default Horizontal profile sends Up Arrow for the arm that points up: physical Right -> HID 82).
pub const SIDEWAYS_DPAD: [usize; 4] = [UPRIGHT_RIGHT, UPRIGHT_LEFT, UPRIGHT_UP, UPRIGHT_DOWN];
/// The physical Wii Remote button of each row (gamepad::BUTTONS index); None = HOME (reserved for SWFii).
/// The four D-Pad rows name the SIDEWAYS directions (SIDEWAYS_DPAD); the artwork shows the Remote held sideways.
pub const ROW_BUTTON: [Option<usize>; 11] = [
    Some(SIDEWAYS_DPAD[0]), Some(SIDEWAYS_DPAD[1]), Some(SIDEWAYS_DPAD[2]), Some(SIDEWAYS_DPAD[3]),
    Some(4), Some(5), Some(0), Some(1), None, Some(14), Some(15),
];
pub const HOME_ROW: usize = 8;
pub const BOTTOM_IDS: [&str; 3] = ["button_back", "button_reset", "button_save"];

/// Mission 82: the graphical mapping screens. Horizontal: the Wii Remote held sideways (M80/M81). Vertical: the upright
/// Wii Remote with the Nunchuk (used by "Wiimote (Vertical)" and by "Wiimote & Nunchuck"; each keeps its own profile).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapKind {
    Horizontal,
    Vertical,
    /// Mission 86: the Classic Controller Pro (or Classic Controller) on Wii Remote 1 (gamepad device 5). The Coordinate
    /// Editor files say "WiiProController" for historical reasons; the Wii U Pro Controller is NOT supported.
    Classic,
    /// Mission 87: the Nintendo GameCube Controller (gamepad devices 1..=4, GameCube ports 1-4). Nine rows, no callouts,
    /// the Analog Mapping pop-up (Left Stick = Control Stick, Right Stick = C-Stick) and the GameCube Shoulder Mapping
    /// pop-up (L, R, Z).
    GameCube,
}
/// Mission 87: the GameCube Controller screen's rows, top to bottom (mapping_<id>, arrow_<id>_left / _right,
/// select_<id>; the artwork has no callouts and no HOME row: Start + Z opens the SWFii menu, a chord, not a button).
pub const GC_ROW_IDS: [&str; 9] = ["dpad_up", "dpad_down", "dpad_left", "dpad_right", "start", "a", "b", "x", "y"];
pub const GC_ROW_LABELS: [&str; 9] = ["D-Pad Up", "D-Pad Down", "D-Pad Left", "D-Pad Right", "Start/Pause", "A Button", "B Button", "X Button", "Y Button"];
/// Mission 87: the physical GameCube button of each row (host.c PAD masks = gamepad::BUTTONS: A 0, B 1, X 2, Y 3,
/// Start 4, L 6, R 7, Z 8, D-pad 10..=13; the same bit numbers as the Classic Controller).
pub const GC_ROW_BUTTON: [Option<usize>; 9] = [
    Some(UPRIGHT_UP), Some(UPRIGHT_DOWN), Some(UPRIGHT_LEFT), Some(UPRIGHT_RIGHT),
    Some(4), Some(0), Some(1), Some(2), Some(3),
];
pub const GC_ELEMENT_COUNT: usize = 41;
pub const GC_POPUPS: [PopKind; 2] = [PopKind::Analog, PopKind::ShoulderGc];
/// Mission 87: where notes appear on the GameCube screen: the empty top of the illustration panel (the controller
/// picture and its labels start at y 160; the pop-up buttons are at y 335).
pub const GC_TOAST_RECT: Rect = Rect { x: 26.0, y: 98.0, w: 312.0, h: 56.0 };
/// Mission 86: the Classic Controller Pro screen's rows, top to bottom (mapping_<id>, callout_<id>, arrow_<id>_left /
/// _right, select_<id>; HOME last and, unlike the Wii Remote screens, with a callout of its own).
pub const CLASSIC_ROW_IDS: [&str; 11] = ["dpad_up", "dpad_down", "dpad_left", "dpad_right", "plus", "minus", "a", "b", "x", "y", "home"];
pub const CLASSIC_ROW_LABELS: [&str; 11] = ["D-Pad Up", "D-Pad Down", "D-Pad Left", "D-Pad Right", "Plus Button", "Minus Button", "A Button", "B Button", "X Button", "Y Button", "Home Button"];
/// Mission 86: the physical Classic Controller button of each row (host.c classic_buttons bits = gamepad::BUTTONS):
/// the D-pad in its natural orientation (no sideways permutation), + 4, - 5, A 0, B 1, X 2, Y 3; HOME reserved.
pub const CLASSIC_ROW_BUTTON: [Option<usize>; 11] = [
    Some(UPRIGHT_UP), Some(UPRIGHT_DOWN), Some(UPRIGHT_LEFT), Some(UPRIGHT_RIGHT),
    Some(4), Some(5), Some(0), Some(1), Some(2), Some(3), None,
];
pub const CLASSIC_ELEMENT_COUNT: usize = 66;
/// Mission 86: the six callouts that are not rows, in MapLayout::nunchuk_callouts order: L, R, ZL, ZR (physical
/// gamepad::BUTTONS 6..=9, edited in the Shoulder Mapping pop-up) and the two stick summaries.
pub const CLASSIC_EXTRA_IDS: [&str; 6] = ["l", "r", "zl", "zr", "analog_left", "analog_right"];
/// Mission 86: the two pop-up buttons (drawn by SWFii in the user's rectangles; not in the artwork) and their pop-ups.
pub const CLASSIC_BUTTON_IDS: [&str; 2] = ["button_analog_mapping", "button_shoulder_mapping"];
pub const CLASSIC_BUTTON_LABELS: [&str; 2] = ["Analog Mapping", "Shoulder Mapping"];
pub const CLASSIC_POPUPS: [PopKind; 2] = [PopKind::Analog, PopKind::Shoulder];
/// Mission 86: where notes appear on the Classic screen (inside the illustration panel, above the pop-up buttons).
pub const CLASSIC_TOAST_RECT: Rect = Rect { x: 26.0, y: 262.0, w: 312.0, h: 56.0 };

/// Mission 86: the mapping pop-ups. Nunchuk (M82, Vertical screen), Analog and Shoulder (Classic Controller Pro screen).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopKind {
    Nunchuk,
    Analog,
    Shoulder,
    /// Mission 87: the GameCube Shoulder Mapping pop-up (L, R, Z; its own 400 x 330 artwork and layout).
    ShoulderGc,
}
/// Mission 86: Analog Mapping rows (mapping_/arrow_/select_<id>): the left stick's four directions, then the right's.
pub const ANALOG_IDS: [&str; 8] = ["analog_left_up", "analog_left_down", "analog_left_left", "analog_left_right", "analog_right_up", "analog_right_down", "analog_right_left", "analog_right_right"];
pub const ANALOG_LABELS: [&str; 8] = ["Left Stick Up", "Left Stick Down", "Left Stick Left", "Left Stick Right", "Right Stick Up", "Right Stick Down", "Right Stick Left", "Right Stick Right"];
/// Slot::Stick(d): d 0..4 = stick 0 (left) Up, Down, Left, Right; 4..8 = stick 1 (right).
pub const ANALOG_SLOTS: [Slot; 8] = [Slot::Stick(0), Slot::Stick(1), Slot::Stick(2), Slot::Stick(3), Slot::Stick(4), Slot::Stick(5), Slot::Stick(6), Slot::Stick(7)];
/// Mission 86: Shoulder Mapping rows. The pop-up ids carry "shoulder_"; the main-screen callouts (callout_l ...) do not.
/// mapping_shoulder_l -> callout_l -> physical L (BUTTONS 6), _r -> R (7), _zl -> ZL (8), _zr -> ZR (9).
pub const SHOULDER_IDS: [&str; 4] = ["shoulder_l", "shoulder_r", "shoulder_zl", "shoulder_zr"];
pub const SHOULDER_LABELS: [&str; 4] = ["L Button", "R Button", "ZL Button", "ZR Button"];
pub const SHOULDER_SLOTS: [Slot; 4] = [Slot::Button(6), Slot::Button(7), Slot::Button(8), Slot::Button(9)];
/// Mission 87: GameCube Shoulder Mapping rows: mapping_shoulder_l -> L trigger (BUTTONS 6: the digital click, or the
/// analog trigger at 160 / 255 or more in host.c), _r -> R trigger (7), _z -> Z (8).
pub const SHOULDER_GC_IDS: [&str; 3] = ["shoulder_l", "shoulder_r", "shoulder_z"];
pub const SHOULDER_GC_LABELS: [&str; 3] = ["L Trigger", "R Trigger", "Z Button"];
pub const SHOULDER_GC_SLOTS: [Slot; 3] = [Slot::Button(6), Slot::Button(7), Slot::Button(8)];
/// Mission 86: the Analog / Shoulder pop-ups are shown at their artwork's own size (scale 1: a texel per design pixel,
/// never resampled). Their visible panels (389 x 248 and 393 x 213) are then about as large as the M83 Nunchuk pop-up's
/// (961 x 608 visible pixels x 0.4297 = 413 x 261), so they sit in proportion over the 640 x 480 screen, and the
/// shoulder pop-up keeps its shorter natural height (the two are never scaled to match).
pub const CLASSIC_POPUP_SCALE: f32 = 1.0;
impl PopKind {
    pub fn ids(self) -> Vec<String> {
        match self {
            PopKind::Nunchuk => NUNCHUK_IDS.iter().map(|i| format!("nunchuk_{i}")).collect(),
            PopKind::Analog => ANALOG_IDS.iter().map(|i| i.to_string()).collect(),
            PopKind::Shoulder => SHOULDER_IDS.iter().map(|i| i.to_string()).collect(),
            PopKind::ShoulderGc => SHOULDER_GC_IDS.iter().map(|i| i.to_string()).collect(),
        }
    }
    pub fn labels(self) -> &'static [&'static str] {
        match self {
            PopKind::Nunchuk => &NUNCHUK_LABELS,
            PopKind::Analog => &ANALOG_LABELS,
            PopKind::Shoulder => &SHOULDER_LABELS,
            PopKind::ShoulderGc => &SHOULDER_GC_LABELS,
        }
    }
    pub fn slots(self) -> &'static [Slot] {
        match self {
            PopKind::Nunchuk => &NUNCHUK_SLOTS,
            PopKind::Analog => &ANALOG_SLOTS,
            PopKind::Shoulder => &SHOULDER_SLOTS,
            PopKind::ShoulderGc => &SHOULDER_GC_SLOTS,
        }
    }
    pub fn done_id(self) -> &'static str {
        match self {
            PopKind::Nunchuk => POPUP_DONE_ID,
            PopKind::Analog => "button_analog_done",
            PopKind::Shoulder | PopKind::ShoulderGc => "button_shoulder_done",
        }
    }
    pub fn element_count(self) -> usize {
        self.ids().len() * 4 + 1
    }
    pub fn title(self) -> &'static str {
        match self {
            PopKind::Nunchuk => NUNCHUK_BUTTON_LABEL,
            PopKind::Analog => CLASSIC_BUTTON_LABELS[0],
            PopKind::Shoulder | PopKind::ShoulderGc => CLASSIC_BUTTON_LABELS[1],
        }
    }
    pub fn layout_file(self) -> &'static str {
        match self {
            PopKind::Nunchuk => POPUP_LAYOUT_FILE,
            PopKind::Analog => "analog_mapping_layout.json",
            PopKind::Shoulder => "shoulder_mapping_layout.json",
            PopKind::ShoulderGc => "Shoulder_Mapping_GC_400x330_layout.json",
        }
    }
    pub fn art_file(self) -> &'static str {
        match self {
            PopKind::Nunchuk => POPUP_FILE,
            PopKind::Analog => "analog mapping.png",
            PopKind::Shoulder => "shoulder mapping.png",
            PopKind::ShoulderGc => "Shoulder_Mapping_GC_400x330.png",
        }
    }
    pub fn embedded_layout(self) -> &'static str {
        match self {
            PopKind::Nunchuk => embedded_popup_layout(),
            PopKind::Analog => include_str!("../../assets/mapping/analog_mapping_layout.json"),
            PopKind::Shoulder => include_str!("../../assets/mapping/shoulder_mapping_layout.json"),
            PopKind::ShoulderGc => include_str!("../../assets/mapping/Shoulder_Mapping_GC_400x330_layout.json"),
        }
    }
    /// The Analog and Shoulder artwork draws its own Done button (SWFii only adds the focus glow); the Nunchuk artwork
    /// has none (SWFii draws a silver capsule, M82/M83).
    pub fn done_in_art(self) -> bool {
        self != PopKind::Nunchuk
    }
    /// The artwork's visible panel in its own coordinates (alpha >= 32 bounding box, measured by
    /// tools/measure_popups_m86.py and checked against the PNGs by the tests; faint edge pixels below alpha 32 and
    /// the transparent padding are ignored). None: the Nunchuk pop-up keeps its M83 whole-picture placement.
    pub fn visible(self) -> Option<Rect> {
        match self {
            PopKind::Nunchuk => None,
            PopKind::Analog => Some(Rect::new(5.0, 40.0, 389.0, 248.0)),
            PopKind::Shoulder => Some(Rect::new(0.0, 37.0, 393.0, 213.0)),
            // Mission 87: measured the same way: the GameCube panel has the same outline (0..392, 37..249).
            PopKind::ShoulderGc => Some(Rect::new(0.0, 37.0, 393.0, 213.0)),
        }
    }
}
/// Mission 82: the upright Remote: every D-pad row is the physical button that points that way (no permutation; the
/// Horizontal SIDEWAYS_DPAD presentation is not used here).
pub const VERTICAL_ROW_BUTTON: [Option<usize>; 11] = [
    Some(UPRIGHT_UP), Some(UPRIGHT_DOWN), Some(UPRIGHT_LEFT), Some(UPRIGHT_RIGHT),
    Some(4), Some(5), Some(0), Some(1), None, Some(14), Some(15),
];
pub const VERTICAL_ELEMENT_COUNT: usize = 64;
/// Nunchuk ids (callout_nunchuk_<id> on the main screen; mapping_/arrow_/select_nunchuk_<id> in the pop-up).
pub const NUNCHUK_IDS: [&str; 6] = ["up", "down", "left", "right", "c", "z"];
pub const NUNCHUK_LABELS: [&str; 6] = ["Analog Up", "Analog Down", "Analog Left", "Analog Right", "C Button", "Z Button"];
pub const NUNCHUK_BUTTON_ID: &str = "button_nunchuk_mapping";
pub const NUNCHUK_BUTTON_LABEL: &str = "Nunchuk Mapping";
impl MapKind {
    /// The physical button of each row (None = HOME).
    /// Mission 87: a slice (the GameCube screen has 9 rows; the others 11, unchanged).
    pub fn row_buttons(self) -> &'static [Option<usize>] {
        match self {
            MapKind::Horizontal => &ROW_BUTTON,
            MapKind::Vertical => &VERTICAL_ROW_BUTTON,
            MapKind::Classic => &CLASSIC_ROW_BUTTON,
            MapKind::GameCube => &GC_ROW_BUTTON,
        }
    }
    pub fn element_count(self) -> usize {
        match self {
            MapKind::Horizontal => ELEMENT_COUNT,
            MapKind::Vertical => VERTICAL_ELEMENT_COUNT,
            MapKind::Classic => CLASSIC_ELEMENT_COUNT,
            MapKind::GameCube => GC_ELEMENT_COUNT,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            MapKind::Horizontal => "Horizontal Wii Remote",
            MapKind::Vertical => "Vertical Wii Remote + Nunchuk",
            MapKind::Classic => "Classic Controller Pro",
            MapKind::GameCube => "GameCube Controller",
        }
    }
    /// Mission 86: the row ids / names of a kind (the Wii Remote screens: ROW_IDS / ROW_LABELS, as before).
    pub fn row_ids(self) -> &'static [&'static str] {
        match self {
            MapKind::Classic => &CLASSIC_ROW_IDS,
            MapKind::GameCube => &GC_ROW_IDS,
            _ => &ROW_IDS,
        }
    }
    pub fn row_labels(self) -> &'static [&'static str] {
        match self {
            MapKind::Classic => &CLASSIC_ROW_LABELS,
            MapKind::GameCube => &GC_ROW_LABELS,
            _ => &ROW_LABELS,
        }
    }
    /// Mission 87: the screens with SWFii-drawn Analog Mapping / Shoulder Mapping buttons (Classic and GameCube).
    pub fn has_popup_buttons(self) -> bool {
        matches!(self, MapKind::Classic | MapKind::GameCube)
    }
    /// Mission 86: the pop-ups this screen opens (Vertical: Nunchuk; Classic: Analog and Shoulder; Horizontal: none).
    pub fn popups(self) -> &'static [PopKind] {
        match self {
            MapKind::Horizontal => &[],
            MapKind::Vertical => &[PopKind::Nunchuk],
            MapKind::Classic => &CLASSIC_POPUPS,
            MapKind::GameCube => &GC_POPUPS,
        }
    }
}

/// Mission 82: one design's files in SD:/apps/<app>/mapping/ (the layout is also built into boot.dol).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapAssets {
    pub kind: MapKind,
    pub layout: &'static str,
    pub background: &'static str,
    pub canvas: (u32, u32),
}
/// The 16:9 design canvas (= the Wii's logical 16:9 space).
pub const WIDE: (u32, u32) = (854, 480);
pub fn map_assets(kind: MapKind, wide: bool) -> MapAssets {
    let (layout, background) = match (kind, wide) {
        // The M80/M81 file names, unchanged (the same picture as the user's "SWFii 4x3 Button mapping Horizontal.png").
        (MapKind::Horizontal, false) => (LAYOUT_FILE, BACKGROUND_FILE),
        (MapKind::Horizontal, true) => ("SWFii_16x9_Button_mapping_Horizontal_layout.json", "SWFii 16x9 Button mapping Horizontal.png"),
        (MapKind::Vertical, false) => ("SWFii_4x3_Button_mapping_Vertical_Nunchuk_layout.json", "SWFii 4x3 Button mapping Vertical+Nun_Chuck.png"),
        (MapKind::Vertical, true) => ("SWFii_16x9_Button_mapping_Vertical_Nunchuk_layout.json", "SWFii 16x9 Button mapping Vertical+Nun_Chuck.png"),
        // Mission 86: the owner's 4:3 files (the artwork is named as its layout says), and the generated 16:9 pair.
        (MapKind::Classic, false) => ("SWFii_4x3_Button_mapping_WiiProController_layout.json", "SWFii_4x3_Button_mapping_WiiProController.png"),
        (MapKind::Classic, true) => ("SWFii_16x9_Button_mapping_WiiProController_layout.json", "SWFii_16x9_Button_mapping_WiiProController_layout.png"),
        // Mission 87: one 4:3 design only (the owner's files). On a 16:9 Wii it is shown pillarboxed (the M81/M82
        // fallback presentation), so there is no separate widescreen layout.
        (MapKind::GameCube, _) => return MapAssets { kind, layout: "SWFii_4x3_Button_mapping_GC_Controller_layout.json", background: "SWFii_4x3_Button_mapping_GC_Controller.png", canvas: CANVAS },
    };
    MapAssets { kind, layout, background, canvas: if wide { WIDE } else { CANVAS } }
}
/// The designs to try, best first: on a 16:9 Wii the native 854 x 480 design, then the 4:3 design centred between
/// black bars (the M81 presentation, a safe fallback); on a 4:3 Wii only the 4:3 design (never squeezed).
pub fn asset_candidates(kind: MapKind, wide: bool) -> Vec<MapAssets> {
    // Mission 87: the GameCube screen has only its 4:3 design (pillarboxed on 16:9).
    if wide && kind != MapKind::GameCube {
        vec![map_assets(kind, true), map_assets(kind, false)]
    } else {
        vec![map_assets(kind, false)]
    }
}
/// The copy of a design's layout built into boot.dol (used when the app folder's copy is missing or invalid).
pub fn embedded_layout(a: &MapAssets) -> &'static str {
    match (a.kind, a.canvas == WIDE) {
        (MapKind::Horizontal, false) => embedded_map_layout(),
        (MapKind::Horizontal, true) => include_str!("../../assets/mapping/SWFii_16x9_Button_mapping_Horizontal_layout.json"),
        (MapKind::Vertical, false) => include_str!("../../assets/mapping/SWFii_4x3_Button_mapping_Vertical_Nunchuk_layout.json"),
        (MapKind::Vertical, true) => include_str!("../../assets/mapping/SWFii_16x9_Button_mapping_Vertical_Nunchuk_layout.json"),
        (MapKind::Classic, false) => include_str!("../../assets/mapping/SWFii_4x3_Button_mapping_WiiProController_layout.json"),
        (MapKind::Classic, true) => include_str!("../../assets/mapping/SWFii_16x9_Button_mapping_WiiProController_layout.json"),
        (MapKind::GameCube, _) => include_str!("../../assets/mapping/SWFii_4x3_Button_mapping_GC_Controller_layout.json"),
    }
}
/// Mission 82: the Nunchuk pop-up (one design for 4:3 and 16:9; its own local coordinates).
pub const POPUP_LAYOUT_FILE: &str = "SWFii_Nunchuk_Mapping_Popup_layout.json";
pub const POPUP_FILE: &str = "Nunchuk_Mapping_Transparent.png";
pub const POPUP_ELEMENT_COUNT: usize = 25;
pub const POPUP_DONE_ID: &str = "button_nunchuk_done";
pub const DONE_LABEL: &str = "Done";
pub fn embedded_popup_layout() -> &'static str {
    include_str!("../../assets/mapping/SWFii_Nunchuk_Mapping_Popup_layout.json")
}

/// Mission 82: what a mapping control edits. Button: a physical button (gamepad::BUTTONS index); Home: reserved;
/// Stick: a direction of stick 0 (the Nunchuk stick): 0 Up, 1 Down, 2 Left, 3 Right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Button(usize),
    Home,
    Stick(usize),
}
/// The pop-up's six rows: the Nunchuk stick's four directions, C (BUTTONS 16) and Z (BUTTONS 17).
pub const NUNCHUK_SLOTS: [Slot; 6] = [Slot::Stick(0), Slot::Stick(1), Slot::Stick(2), Slot::Stick(3), Slot::Button(16), Slot::Button(17)];
/// The value of a slot. Pointer: the stick moves the pointer (stick mode "Mouse"), shown until a direction is changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    Reserved,
    Pointer,
    Bind(Binding),
}
pub fn value_names(v: Value) -> (String, String, String) {
    match v {
        Value::Reserved => (RESERVED.to_string(), RESERVED.to_string(), "Res".to_string()),
        Value::Pointer => ("Pointer".to_string(), "Pointer".to_string(), "Ptr".to_string()),
        Value::Bind(b) => binding_names(b),
    }
}

// ------------------------------------------------------------------ layout
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextField {
    pub rect: Rect,
    pub font_size: f32,
    /// 0 left, 1 centre, 2 right.
    pub align: u8,
    pub color: [u8; 3],
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapRow {
    pub field: TextField,
    pub callout: Option<TextField>,
    pub select: Rect,
    pub left: Rect,
    pub right: Rect,
}
#[derive(Clone, Debug, PartialEq)]
pub struct MapLayout {
    pub rows: Vec<MapRow>,
    pub back: Rect,
    pub reset: Rect,
    pub save: Rect,
    pub background_file: String,
    /// Every element id of the export (exactly the 57 expected ones).
    pub ids: Vec<String>,
    /// Mission 82: which screen, its design canvas (640 x 480 or 854 x 480), and (Vertical) the six Nunchuk callouts
    /// (NUNCHUK_IDS order, display only) and the Nunchuk Mapping button.
    pub kind: MapKind,
    pub canvas: (u32, u32),
    /// Mission 86: on the Classic screen the six callouts that are not rows (CLASSIC_EXTRA_IDS: L, R, ZL, ZR, left
    /// stick, right stick), in the same place in the editor, renderer and magnifier code as the Nunchuk callouts.
    pub nunchuk_callouts: Vec<TextField>,
    pub nunchuk_button: Option<Rect>,
    /// Mission 86: the Classic screen's Analog Mapping and Shoulder Mapping buttons (CLASSIC_BUTTON_IDS order).
    pub popup_buttons: Vec<Rect>,
}

/// The 57 ids the export must contain, by kind.
pub fn expected_ids() -> Vec<(String, &'static str)> {
    let mut v = Vec::new();
    for id in ROW_IDS {
        v.push((format!("mapping_{id}"), "text"));
    }
    for id in ROW_IDS.iter().filter(|i| **i != "home") {
        v.push((format!("callout_{id}"), "text"));
    }
    for id in ROW_IDS {
        v.push((format!("arrow_{id}_left"), "rectangle"));
        v.push((format!("arrow_{id}_right"), "rectangle"));
    }
    for id in ROW_IDS {
        v.push((format!("select_{id}"), "rectangle"));
    }
    for id in BOTTOM_IDS {
        v.push((id.to_string(), "rectangle"));
    }
    v
}
/// Mission 82: the ids of a kind (Vertical: the 57 plus the Nunchuk callouts and the Nunchuk Mapping button).
pub fn expected_ids_for(kind: MapKind) -> Vec<(String, &'static str)> {
    if kind == MapKind::GameCube {
        // Mission 87: 9 value fields, 18 arrows, 9 centre areas, Back / Reset / Save and the two pop-up buttons: 41.
        let mut v = Vec::new();
        for id in GC_ROW_IDS {
            v.push((format!("mapping_{id}"), "text"));
            v.push((format!("arrow_{id}_left"), "rectangle"));
            v.push((format!("arrow_{id}_right"), "rectangle"));
            v.push((format!("select_{id}"), "rectangle"));
        }
        for id in BOTTOM_IDS.iter().chain(CLASSIC_BUTTON_IDS.iter()) {
            v.push((id.to_string(), "rectangle"));
        }
        return v;
    }
    if kind == MapKind::Classic {
        // Mission 86: 11 value fields, 11 row callouts (HOME included) + 6 more callouts = 17, 22 arrows, 11 centre
        // areas, Back / Reset / Save and the two pop-up buttons: 66.
        let mut v = Vec::new();
        for id in CLASSIC_ROW_IDS {
            v.push((format!("mapping_{id}"), "text"));
            v.push((format!("callout_{id}"), "text"));
            v.push((format!("arrow_{id}_left"), "rectangle"));
            v.push((format!("arrow_{id}_right"), "rectangle"));
            v.push((format!("select_{id}"), "rectangle"));
        }
        for id in CLASSIC_EXTRA_IDS {
            v.push((format!("callout_{id}"), "text"));
        }
        for id in BOTTOM_IDS.iter().chain(CLASSIC_BUTTON_IDS.iter()) {
            v.push((id.to_string(), "rectangle"));
        }
        return v;
    }
    let mut v = expected_ids();
    if kind == MapKind::Vertical {
        for id in NUNCHUK_IDS {
            v.push((format!("callout_nunchuk_{id}"), "text"));
        }
        v.push((NUNCHUK_BUTTON_ID.to_string(), "rectangle"));
    }
    v
}

fn text_field(e: &Json, id: &str, cw: f32, ch: f32) -> Result<TextField, String> {
    let rect = rect_of(e, id, "text", cw, ch)?;
    let font_size = e.get("font_size").and_then(Json::num).ok_or_else(|| format!("{id}.font_size missing"))? as f32;
    if !(4.0..=40.0).contains(&font_size) {
        return Err(format!("{id}.font_size {font_size} is out of range"));
    }
    let align = match e.get("align").and_then(Json::str) {
        Some("left") => 0,
        Some("center") | None => 1,
        Some("right") => 2,
        Some(a) => return Err(format!("{id}.align '{a}' is not left/center/right")),
    };
    let color = match e.get("color").and_then(Json::str) {
        Some(c) if c.len() == 7 && c.starts_with('#') => {
            let h = |i: usize| u8::from_str_radix(&c[i..i + 2], 16).map_err(|_| format!("{id}.color '{c}' is not #rrggbb"));
            [h(1)?, h(3)?, h(5)?]
        }
        None => [0, 0, 0],
        Some(c) => return Err(format!("{id}.color '{c}' is not #rrggbb")),
    };
    Ok(TextField { rect, font_size, align, color })
}

/// Strict: exactly the 57 expected ids (no duplicates, no extras), right types, inside the 640 x 480 canvas, and the
/// artwork filling the canvas unscaled. (Horizontal 4:3, as in M80/M81.)
pub fn parse_map_layout(text: &str) -> Result<MapLayout, String> {
    let l = parse_layout(text, MapKind::Horizontal)?;
    if l.canvas != CANVAS {
        return Err(format!("the button-mapping canvas must be 640 x 480, found {} x {}", l.canvas.0, l.canvas.1));
    }
    Ok(l)
}

/// Mission 82: the same strict rules for any kind and either design canvas (640 x 480 or 854 x 480): exactly the
/// kind's ids, right types, every element inside the canvas, the artwork filling the canvas unscaled.
pub fn parse_layout(text: &str, kind: MapKind) -> Result<MapLayout, String> {
    let j = parse_json(text)?;
    if j.get("format").and_then(Json::str) != Some("swfii-layout") {
        return Err("not a swfii-layout file".into());
    }
    if j.get("schema_version").and_then(Json::num) != Some(1.0) {
        return Err("unsupported schema_version (expected 1)".into());
    }
    let canvas = j.get("canvas").ok_or("canvas missing")?;
    let (cw, ch) = (canvas.get("width").and_then(Json::num), canvas.get("height").and_then(Json::num));
    let canvas = match (cw, ch) {
        (Some(w), Some(h)) if (w, h) == (CANVAS.0 as f64, CANVAS.1 as f64) => CANVAS,
        (Some(w), Some(h)) if (w, h) == (WIDE.0 as f64, WIDE.1 as f64) => WIDE,
        _ => return Err(format!("the button-mapping canvas must be 640 x 480 or 854 x 480, found {cw:?} x {ch:?}")),
    };
    let (cwf, chf) = (canvas.0 as f32, canvas.1 as f32);
    let bg = j.get("background_image").ok_or("background_image missing")?;
    let background_file = bg.get("file_name").and_then(Json::str).ok_or("background_image.file_name missing")?.to_string();
    for (k, want) in [("x", 0.0), ("y", 0.0), ("width", canvas.0 as f64), ("height", canvas.1 as f64), ("scale", 1.0)] {
        if bg.get(k).and_then(Json::num) != Some(want) {
            return Err(format!("background_image.{k} must be {want} (the artwork fills the canvas unscaled)"));
        }
    }
    let Some(Json::Arr(elements)) = j.get("elements") else { return Err("elements missing".into()) };
    if elements.len() != kind.element_count() {
        return Err(format!("{} elements, expected {} ({})", elements.len(), kind.element_count(), kind.name()));
    }
    let want = expected_ids_for(kind);
    let mut ids = Vec::new();
    for e in elements {
        let id = e.get("id").and_then(Json::str).ok_or("an element has no id")?;
        if ids.iter().any(|x| x == id) {
            return Err(format!("element {id} appears twice"));
        }
        if !want.iter().any(|(w, _)| w == id) {
            return Err(format!("unexpected element {id}"));
        }
        ids.push(id.to_string());
    }
    let get = |id: &str| super::element(elements, id);
    let rect = |id: &str| -> Result<Rect, String> { rect_of(get(id)?, id, "rectangle", cwf, chf) };
    let text = |id: &str| -> Result<TextField, String> { text_field(get(id)?, id, cwf, chf) };
    let mut rows = Vec::new();
    for id in kind.row_ids() {
        let field = text(&format!("mapping_{id}"))?;
        // Mission 86: the Classic artwork has a callout for HOME too (shown as reserved).
        // Mission 87: the GameCube artwork has no callouts at all.
        let callout = if (*id == "home" && kind != MapKind::Classic) || kind == MapKind::GameCube { None } else { Some(text(&format!("callout_{id}"))?) };
        rows.push(MapRow { field, callout, select: rect(&format!("select_{id}"))?, left: rect(&format!("arrow_{id}_left"))?, right: rect(&format!("arrow_{id}_right"))? });
    }
    let (nunchuk_callouts, nunchuk_button) = match kind {
        MapKind::Vertical => (NUNCHUK_IDS.iter().map(|id| text(&format!("callout_nunchuk_{id}"))).collect::<Result<Vec<_>, _>>()?, Some(rect(NUNCHUK_BUTTON_ID)?)),
        MapKind::Classic => (CLASSIC_EXTRA_IDS.iter().map(|id| text(&format!("callout_{id}"))).collect::<Result<Vec<_>, _>>()?, None),
        MapKind::Horizontal | MapKind::GameCube => (Vec::new(), None),
    };
    let popup_buttons = if kind.has_popup_buttons() { CLASSIC_BUTTON_IDS.iter().map(|id| rect(id)).collect::<Result<Vec<_>, _>>()? } else { Vec::new() };
    Ok(MapLayout { rows, back: rect("button_back")?, reset: rect("button_reset")?, save: rect("button_save")?, background_file, ids, kind, canvas, nunchuk_callouts, nunchuk_button, popup_buttons })
}

// ------------------------------------------------------------------ Nunchuk pop-up layout (Mission 82)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupRow {
    pub field: TextField,
    pub select: Rect,
    pub left: Rect,
    pub right: Rect,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PopupLayout {
    pub rows: Vec<PopupRow>,
    pub done: Rect,
    /// Local design size = the pop-up artwork's size (1024 x 690).
    pub size: (u32, u32),
    pub background_file: String,
    pub ids: Vec<String>,
    /// Mission 86: which pop-up (Nunchuk, Analog, Shoulder).
    pub kind: PopKind,
}
/// The pop-up's 25 ids: 6 value fields, 12 arrows, 6 centre selection areas, Done.
pub fn popup_expected_ids() -> Vec<(String, &'static str)> {
    popup_expected_ids_for(PopKind::Nunchuk)
}
/// Mission 86: the ids of any pop-up: per row mapping_<id> (text), arrow_<id>_left / _right and select_<id>, then Done.
/// Analog: 8 rows = 33 ids; Shoulder: 4 rows = 17 ids; Nunchuk: 6 rows = 25 ids.
pub fn popup_expected_ids_for(kind: PopKind) -> Vec<(String, &'static str)> {
    let mut v = Vec::new();
    for id in kind.ids() {
        v.push((format!("mapping_{id}"), "text"));
        v.push((format!("arrow_{id}_left"), "rectangle"));
        v.push((format!("arrow_{id}_right"), "rectangle"));
        v.push((format!("select_{id}"), "rectangle"));
    }
    v.push((kind.done_id().to_string(), "rectangle"));
    v
}
/// Strict like the main layouts: the 25 ids exactly, right types, inside the pop-up's own canvas (at most 1024 x 1024,
/// GX's texture limit), the artwork filling that canvas unscaled. Centre areas may overlap their value fields.
pub fn parse_popup_layout(text: &str) -> Result<PopupLayout, String> {
    parse_popup_layout_for(text, PopKind::Nunchuk)
}
/// Mission 86: the same strict rules for the Analog Mapping and Shoulder Mapping pop-ups (exactly their ids).
pub fn parse_popup_layout_for(text: &str, kind: PopKind) -> Result<PopupLayout, String> {
    let j = parse_json(text)?;
    if j.get("format").and_then(Json::str) != Some("swfii-layout") {
        return Err("not a swfii-layout file".into());
    }
    if j.get("schema_version").and_then(Json::num) != Some(1.0) {
        return Err("unsupported schema_version (expected 1)".into());
    }
    let canvas = j.get("canvas").ok_or("canvas missing")?;
    let dim = |k: &str| canvas.get(k).and_then(Json::num).filter(|v| v.fract() == 0.0 && (64.0..=1024.0).contains(v)).map(|v| v as u32);
    let (Some(w), Some(h)) = (dim("width"), dim("height")) else { return Err("the pop-up canvas must be 64..1024 pixels each way".into()) };
    let bg = j.get("background_image").ok_or("background_image missing")?;
    let background_file = bg.get("file_name").and_then(Json::str).ok_or("background_image.file_name missing")?.to_string();
    for (k, want) in [("x", 0.0), ("y", 0.0), ("width", w as f64), ("height", h as f64), ("scale", 1.0)] {
        if bg.get(k).and_then(Json::num) != Some(want) {
            return Err(format!("background_image.{k} must be {want} (the pop-up artwork fills its canvas unscaled)"));
        }
    }
    let Some(Json::Arr(elements)) = j.get("elements") else { return Err("elements missing".into()) };
    if elements.len() != kind.element_count() {
        return Err(format!("{} pop-up elements, expected {} ({})", elements.len(), kind.element_count(), kind.title()));
    }
    let want = popup_expected_ids_for(kind);
    let mut ids = Vec::new();
    for e in elements {
        let id = e.get("id").and_then(Json::str).ok_or("an element has no id")?;
        if ids.iter().any(|x| x == id) {
            return Err(format!("element {id} appears twice"));
        }
        if !want.iter().any(|(w, _)| w == id) {
            return Err(format!("unexpected pop-up element {id}"));
        }
        ids.push(id.to_string());
    }
    let get = |id: &str| super::element(elements, id);
    let rect = |id: &str| -> Result<Rect, String> { rect_of(get(id)?, id, "rectangle", w as f32, h as f32) };
    let mut rows = Vec::new();
    for id in kind.ids() {
        let fid = format!("mapping_{id}");
        rows.push(PopupRow { field: text_field(get(&fid)?, &fid, w as f32, h as f32)?, select: rect(&format!("select_{id}"))?, left: rect(&format!("arrow_{id}_left"))?, right: rect(&format!("arrow_{id}_right"))? });
    }
    Ok(PopupLayout { rows, done: rect(kind.done_id())?, size: (w, h), background_file, ids, kind })
}

/// Mission 82: where the pop-up sits on the mapping canvas: ONE uniform scale (never stretched), centred, rounded to
/// whole design pixels once. The artwork, values, focus effects, Done button and pointer hitboxes all use `rect`.
/// The design canvas is in square pixels in 4:3 and 16:9 alike, so the pop-up has the same physical size in both.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupView {
    pub ox: f32,
    pub oy: f32,
    pub s: f32,
}
/// Displayed pop-up width on the design canvas (the whole 1024 x 690 picture, including the transparent margin that
/// holds Done) and the most it may take vertically. Mission 83: 440 design pixels (was 600): scale 440 / 1024 =
/// 0.4296875, 440 x 296.5, about 69 % of the 640-wide artwork, so the main screen stays recognisable around it. The
/// design pixels are square in 4:3 and 16:9 alike, so the same number gives the same physical size on both (it is
/// NOT 69 % of the 854 canvas).
pub const POPUP_WIDTH: f32 = 440.0;
pub const POPUP_MAX_HEIGHT: f32 = 440.0;
impl PopupView {
    pub fn new(canvas: (u32, u32), size: (u32, u32)) -> Self {
        let s = (POPUP_WIDTH / size.0 as f32).min(POPUP_MAX_HEIGHT / size.1 as f32);
        PopupView { ox: ((canvas.0 as f32 - size.0 as f32 * s) / 2.0).round(), oy: ((canvas.1 as f32 - size.1 as f32 * s) / 2.0).round(), s }
    }
    /// Mission 86: scale `s`, with the VISIBLE panel `vis` (pop-up coordinates; the transparent padding excluded)
    /// centred on the canvas, rounded to whole design pixels once. The artwork, values, focus, Done and hitboxes all go
    /// through this one transform, so nothing is offset independently of the picture.
    pub fn centered_visible(canvas: (u32, u32), vis: Rect, s: f32) -> Self {
        PopupView { ox: (canvas.0 as f32 / 2.0 - (vis.x + vis.w / 2.0) * s).round(), oy: (canvas.1 as f32 / 2.0 - (vis.y + vis.h / 2.0) * s).round(), s }
    }
    /// Mission 86: the placement of a pop-up: Nunchuk as in M83 (PopupView::new); Analog / Shoulder at
    /// CLASSIC_POPUP_SCALE with their visible panel centred.
    pub fn for_popup(canvas: (u32, u32), p: &PopupLayout) -> Self {
        match p.kind.visible() {
            Some(vis) => Self::centered_visible(canvas, vis, CLASSIC_POPUP_SCALE),
            None => Self::new(canvas, p.size),
        }
    }
    /// A local (pop-up artwork) rectangle on the design canvas.
    pub fn rect(&self, r: Rect) -> Rect {
        Rect::new(self.ox + r.x * self.s, self.oy + r.y * self.s, r.w * self.s, r.h * self.s)
    }
    /// The inverse: a design-canvas point in pop-up local coordinates.
    pub fn to_local(&self, x: f32, y: f32) -> (f32, f32) {
        ((x - self.ox) / self.s, (y - self.oy) / self.s)
    }
    pub fn bounds(&self, size: (u32, u32)) -> Rect {
        self.rect(Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32))
    }
    /// The pre-scaled texture's size (about one texel per design pixel).
    pub fn texture_size(&self, size: (u32, u32)) -> (u32, u32) {
        (((size.0 as f32 * self.s).round() as u32).max(1), ((size.1 as f32 * self.s).round() as u32).max(1))
    }
}

/// Area weights for resampling n_src samples to n_dst (n_dst <= n_src): each output covers an equal share.
fn area_weights(n_src: u32, n_dst: u32) -> Vec<Vec<(usize, f32)>> {
    let f = n_src as f32 / n_dst as f32;
    (0..n_dst)
        .map(|i| {
            let (a, b) = (i as f32 * f, (i + 1) as f32 * f);
            let mut v = Vec::new();
            let mut s = a.floor() as usize;
            while (s as f32) < b && s < n_src as usize {
                let w = b.min(s as f32 + 1.0) - a.max(s as f32);
                if w > 1e-6 {
                    v.push((s, w / f));
                }
                s += 1;
            }
            v
        })
        .collect()
}
/// Mission 82: area-average RGBA (premultiplied, so transparent edges stay clean) to tw x th. One row of f32 at a time
/// (no full-size intermediate). Identity when the sizes are equal.
pub fn area_scale(src: &[u8], w: u32, h: u32, tw: u32, th: u32) -> Vec<u8> {
    let (wx, wy) = (area_weights(w, tw.min(w)), area_weights(h, th.min(h)));
    let (tw, th) = (tw.min(w), th.min(h));
    let mut out = vec![0u8; (tw * th * 4) as usize];
    let mut row = vec![0f32; w as usize * 4];
    for (y, ys) in wy.iter().enumerate() {
        row.iter_mut().for_each(|v| *v = 0.0);
        for &(sy, k) in ys {
            let line = &src[sy * w as usize * 4..(sy + 1) * w as usize * 4];
            for (acc, &p) in row.iter_mut().zip(line) {
                *acc += p as f32 * k;
            }
        }
        for (x, xs) in wx.iter().enumerate() {
            let mut c = [0f32; 4];
            for &(sx, k) in xs {
                for (i, ci) in c.iter_mut().enumerate() {
                    *ci += row[sx * 4 + i] * k;
                }
            }
            let o = (y * tw as usize + x) * 4;
            for i in 0..4 {
                out[o + i] = c[i].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}
/// Mission 82: the pop-up artwork as one texture at its displayed size: decoded from the user's transparent PNG (alpha
/// kept, never flattened), area-averaged once. 600 x 404 RGBA is about 0.95 MiB instead of 2.8 MiB at full size.
pub fn popup_texture(png: &[u8], size: (u32, u32), view: &PopupView) -> Result<TexImage, String> {
    let (dw, dh) = ruffle_render::utils::decode_define_bits_jpeg_dimensions(png).map_err(|e| format!("pop-up picture is not a PNG ({e})"))?;
    if (dw as u32, dh as u32) != size {
        return Err(format!("pop-up picture is {dw} x {dh}, expected {} x {}", size.0, size.1));
    }
    let bmp = ruffle_render::utils::decode_define_bits_jpeg(png, None).map_err(|e| format!("pop-up decode failed ({e})"))?;
    let rgba: Vec<u8> = match bmp.format() {
        ruffle_render::bitmap::BitmapFormat::Rgba => bmp.data().to_vec(),
        ruffle_render::bitmap::BitmapFormat::Rgb => bmp.data().chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        f => return Err(format!("unsupported pop-up pixel format {f:?}")),
    };
    drop(bmp);
    let (tw, th) = view.texture_size(size);
    let small = area_scale(&rgba, size.0, size.1, tw, th);
    drop(rgba);
    TexImage::from_rgba(&small, tw.min(size.0), th.min(size.1)).ok_or_else(|| "not enough memory for the pop-up texture".to_string())
}

/// The export built into boot.dol (identical to the app folder copy; used when that copy is missing or invalid).
pub fn embedded_map_layout() -> &'static str {
    include_str!("../../assets/mapping/SWFii_4x3_Button_mapping_BASE_layout.json")
}

/// The artwork: exactly 640 x 480, one GX texture (1,228,800 bytes).
pub fn background(png: &[u8]) -> Result<TexImage, String> {
    super::background_texture(png, CANVAS.0, CANVAS.1)
}
/// Mission 82: a design's artwork, exactly its canvas size (854 x 480: about 1.6 MiB).
pub fn background_for(png: &[u8], canvas: (u32, u32)) -> Result<TexImage, String> {
    super::background_texture(png, canvas.0, canvas.1)
}

// ------------------------------------------------------------------ inputs SWFii can generate
/// Categories of the full input list (in this order).
pub const CATEGORIES: [&str; 7] = ["None / Unassigned", "Movement & Navigation", "Letters", "Numbers", "Action Keys & Punctuation", "Function Keys", "Mouse"];
pub const MOUSE_LEFT: Binding = Binding { keys: [0; 4], mouse: 1 };
pub const MOUSE_RIGHT: Binding = Binding { keys: [0; 4], mouse: 2 };
pub const NONE: Binding = Binding { keys: [0; 4], mouse: 0 };

fn supported(code: u8) -> bool {
    crate::keyboard::descriptor(code, 0, 0).is_some()
}
/// Every keyboard key and mouse button the Flash input backend (keyboard::descriptor, Mapper) can send, by category.
/// Only keys with a descriptor are listed.
pub fn category_items(cat: usize) -> Vec<Binding> {
    let keys = |codes: &[u8]| codes.iter().copied().filter(|c| supported(*c)).map(Binding::key).collect::<Vec<_>>();
    match cat {
        0 => vec![NONE],
        1 => keys(&[82, 81, 80, 79, 75, 78, 74, 77, 73, 76]),
        2 => keys(&(4..=29).collect::<Vec<u8>>()),
        3 => keys(&[39, 30, 31, 32, 33, 34, 35, 36, 37, 38]),
        4 => keys(&[44, 40, 225, 224, 226, 43, 41, 42, 57, 229, 228, 230, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56]),
        5 => keys(&(58..=69).collect::<Vec<u8>>()),
        6 => vec![MOUSE_LEFT, MOUSE_RIGHT],
        _ => Vec::new(),
    }
}
/// The arrows' short cycle: the most common Flash game inputs.
pub fn quick_inputs() -> Vec<Binding> {
    let mut v = vec![NONE];
    v.extend([82u8, 81, 80, 79, 26, 4, 22, 7, 44, 40, 29, 27, 6, 225, 224].into_iter().filter(|c| supported(*c)).map(Binding::key));
    v.extend([MOUSE_LEFT, MOUSE_RIGHT]);
    v
}
/// Category of a single input (None for chords that are not one list entry).
pub fn category_of(b: Binding) -> Option<usize> {
    (0..CATEGORIES.len()).find(|c| category_items(*c).contains(&b))
}
/// Mission 86: the list / arrow entry "Pointer" of a Classic Controller Pro stick direction: choosing it makes that
/// whole stick move the pointer (stick mode 3 "Mouse", the existing assignment; all four directions show Pointer).
/// Only a marker inside the editor: MapEditor::set_slot turns it into the stick mode, so it is never stored (a profile
/// with this mouse value would not even decode).
pub const POINTER_ITEM: Binding = Binding { keys: [0; 4], mouse: 0x80 };
/// Mission 86: a list category's entries; with `pointer` (a Classic stick direction) the first category also offers
/// Pointer. Everything else exactly category_items.
pub fn list_items(cat: usize, pointer: bool) -> Vec<Binding> {
    let mut v = category_items(cat);
    if pointer && cat == 0 {
        v.push(POINTER_ITEM);
    }
    v
}
pub fn list_category_name(cat: usize, pointer: bool) -> &'static str {
    if pointer && cat == 0 { "None / Pointer" } else { CATEGORIES[cat] }
}
/// Mission 86: an entry's name in the full list.
pub fn list_item_name(b: Binding) -> String {
    if b == POINTER_ITEM { "Pointer (stick moves the cursor)".to_string() } else { binding_names(b).0 }
}

/// (full name, short name for small boxes, tiny name for the narrowest callout). Display only: never stored.
pub fn key_names(code: u8) -> (String, String, String) {
    let s = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    match code {
        0 => s("None", "None", "N"),
        4..=29 => {
            let c = ((b'A' + code - 4) as char).to_string();
            (c.clone(), c.clone(), c)
        }
        30..=39 => {
            let c = (b"1234567890"[(code - 30) as usize] as char).to_string();
            (c.clone(), c.clone(), c)
        }
        40 => s("Enter", "Enter", "Ent"),
        41 => s("Escape", "Esc", "Esc"),
        42 => s("Backspace", "Bksp", "Bk"),
        43 => s("Tab", "Tab", "Tab"),
        44 => s("Space", "Space", "Sp"),
        45 => s("Minus (-)", "-", "-"),
        46 => s("Equals (=)", "=", "="),
        47 => s("Left Bracket ([)", "[", "["),
        48 => s("Right Bracket (])", "]", "]"),
        49 => s("Backslash (\\)", "\\", "\\"),
        50 => s("Hash (#)", "#", "#"),
        51 => s("Semicolon (;)", ";", ";"),
        52 => s("Quote (')", "'", "'"),
        53 => s("Backquote (`)", "`", "`"),
        54 => s("Comma (,)", ",", ","),
        55 => s("Period (.)", ".", "."),
        56 => s("Slash (/)", "/", "/"),
        57 => s("Caps Lock", "Caps", "Cap"),
        58..=69 => {
            let f = format!("F{}", code - 57);
            (f.clone(), f.clone(), f)
        }
        73 => s("Insert", "Ins", "Ins"),
        74 => s("Home Key", "Home", "Hm"),
        75 => s("Page Up", "PgUp", "PU"),
        76 => s("Delete", "Del", "Del"),
        77 => s("End", "End", "End"),
        78 => s("Page Down", "PgDn", "PD"),
        // Mission 81: one name per arrow key everywhere (fields, callouts, arrows, full list). The one-letter form is
        // only for the 12 px wide B callout, where no word fits.
        79 => s("Right", "Right", "R"),
        80 => s("Left", "Left", "L"),
        81 => s("Down", "Down", "D"),
        82 => s("Up", "Up", "U"),
        224 => s("Left Ctrl", "Ctrl", "Ct"),
        225 => s("Left Shift", "Shift", "Sh"),
        226 => s("Left Alt", "Alt", "Alt"),
        228 => s("Right Ctrl", "R-Ctrl", "RC"),
        229 => s("Right Shift", "R-Shift", "RS"),
        230 => s("Right Alt", "R-Alt", "RA"),
        c => {
            let n = format!("Key {c}");
            (n.clone(), n.clone(), n)
        }
    }
}
/// Display names of a binding: (full, short, tiny). A chord (e.g. from an older profile) is shown as "Shift+A".
pub fn binding_names(b: Binding) -> (String, String, String) {
    let mut parts: Vec<(String, String, String)> = b.keys.iter().filter(|k| **k != 0).map(|k| key_names(*k)).collect();
    if b.mouse & 1 != 0 {
        parts.push(("Mouse Left Click".into(), "L-Click".into(), "LC".into()));
    }
    if b.mouse & 2 != 0 {
        parts.push(("Mouse Right Click".into(), "R-Click".into(), "RC".into()));
    }
    match parts.len() {
        0 => key_names(0),
        1 => parts.pop().unwrap(),
        _ => {
            let short = parts.iter().map(|p| p.1.clone()).collect::<Vec<_>>().join("+");
            let tiny = parts.iter().map(|p| p.2.clone()).collect::<Vec<_>>().join("+");
            (short.clone(), short, tiny)
        }
    }
}
pub const RESERVED: &str = "Reserved";

// ------------------------------------------------------------------ editor (state machine, PC tested)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Focus {
    /// The row's centre field (keyboard focus and the centre hitbox).
    Field(usize),
    /// An arrow hitbox (pointer only): (row, right).
    Arrow(usize, bool),
    Back,
    Reset,
    Save,
    /// Mission 82: the Nunchuk Mapping button (Vertical screen).
    Nunchuk,
    /// Mission 86: a Classic screen pop-up button (0 Analog Mapping, 1 Shoulder Mapping).
    PopButton(usize),
}
pub const BOTTOM: [Focus; 3] = [Focus::Back, Focus::Reset, Focus::Save];
/// Mission 82: focus inside the Nunchuk pop-up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PopFocus {
    Field(usize),
    Arrow(usize, bool),
    Done,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListModal {
    pub row: usize,
    pub cat: usize,
    /// Selected entry within the category.
    pub item: usize,
    /// First visible entry.
    pub top: usize,
    /// false: the category column has the focus; true: the entries.
    pub in_items: bool,
    /// Mission 82: opened from the Nunchuk pop-up (`row` is then a pop-up row); closing returns to the pop-up.
    pub popup: bool,
    /// Mission 86: a Classic stick direction: the first category also offers Pointer (list_items).
    pub pointer: bool,
}
pub const LIST_ROWS: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub enum Modal {
    None,
    List(ListModal),
    /// Back with unsaved changes: 0 Save, 1 Discard, 2 Continue Editing.
    Unsaved(usize),
    /// Mission 82: the Nunchuk pop-up over the Vertical screen (edits the same working profile). Mission 86: any pop-up
    /// (Nunchuk, Analog Mapping, Shoulder Mapping): the open one is `MapEditor::popup` (`pop_kind`). Only one at a time.
    Nunchuk(PopFocus),
}
pub const UNSAVED_CHOICES: [&str; 3] = ["Save", "Discard", "Continue Editing"];

#[derive(Clone, Debug, PartialEq)]
pub enum MapAction {
    None,
    Redraw,
    /// Persist these mappings for this game and controller (the caller writes, then closes the screen on success).
    Save(Profile),
    /// Leave without saving (nothing was changed, or the user chose Discard). The working edits are dropped.
    Exit,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MapInput {
    pub down: u32,
    pub held: u32,
    /// Pointer in canvas (design) coordinates.
    pub pointer: Option<(f32, f32)>,
}

/// Mission 83: how the user is navigating. The pointer's HOVER target and the D-pad's FOCUS are separate states; only
/// the current modality's target is highlighted and only it can be activated by A.
///
/// Policy:
/// - Pointer: the highlight is the control under a VALID pointer this frame (nothing over empty space or with no IR).
///   A activates exactly that control; with nothing under the pointer (or no IR) A does nothing.
/// - Directional: the highlight is the D-pad focus; A activates it; the pointer is ignored (still drawn).
/// - Directional -> Pointer: the pointer must move more than POINTER_SWITCH_PX from where it was when directional
///   navigation took over (re-anchored on every D-pad press and whenever IR tracking comes back), so jitter or an IR
///   flicker never steals the focus.
/// - Pointer -> Directional: the first D-pad press only switches and reveals the focus (it neither moves it nor changes
///   a value). The focus starts on the control under the pointer if there is one, else where it was.
/// - A or B never switch the modality. After a modal change (pop-up, list, question opened or closed) A is ignored
///   until it has been released, so one press never acts twice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Nav {
    Pointer,
    Directional,
}
/// Design pixels the pointer must travel (from the anchor) before it takes over from directional navigation: more
/// than IR jitter (1-3 px) and slow hand drift while the D-pad is used with the Remote aimed at the TV.
pub const POINTER_SWITCH_PX: f32 = 12.0;

/// Hit target of a canvas point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    None,
    Arrow(usize, bool),
    Select(usize),
    Back,
    Reset,
    Save,
    ModalCategory(usize),
    ModalItem(usize),
    ModalUp,
    ModalDown,
    ModalChoice(usize),
    NunchukButton,
    PopArrow(usize, bool),
    PopSelect(usize),
    PopDone,
    /// Mission 86: a Classic screen pop-up button (0 Analog Mapping, 1 Shoulder Mapping).
    PopButton(usize),
}

pub struct MapEditor {
    pub layout: MapLayout,
    /// The working copy (what the screen shows). Only `map` is edited here.
    pub edit: Profile,
    /// What is in effect when the screen opened (unsaved = edit differs from it).
    pub baseline: Profile,
    /// The effective defaults for this game and controller (built-in Horizontal defaults or the game's controls.txt).
    pub defaults: Profile,
    pub focus: Focus,
    pub modal: Modal,
    pub note: Option<String>,
    /// Frames until `note` disappears (Mission 81: notes are a short toast, not a permanent status line).
    pub note_ttl: u32,
    pub color: HighlightColor,
    pub title: String,
    pub pointer: Option<(f32, f32)>,
    pub hover: Hit,
    /// Mission 82: what each row edits (from the layout's kind) and the Nunchuk pop-up (Vertical; None = unavailable).
    /// Mission 87: one per row (11, or 9 on the GameCube screen).
    pub slots: Vec<Slot>,
    /// The OPEN (or, while none is open, the last / first attached) pop-up and its placement.
    pub popup: Option<PopupLayout>,
    pub popup_view: Option<PopupView>,
    /// Mission 86: every attached pop-up with its placement (Vertical: Nunchuk; Classic: Analog and Shoulder).
    pub popups: Vec<(PopupLayout, PopupView)>,
    /// Mission 83: the current navigation modality (see Nav), the pointer position directional navigation is anchored
    /// to, and "A must be released first" after a modal change.
    pub nav: Nav,
    anchor: Option<(f32, f32)>,
    a_latch: bool,
    /// Mission 83: where each callout's text goes: the white box of the artwork around the layout's text region
    /// (rows 0..11, then the six Nunchuk callouts); None = the layout region itself (no artwork measured).
    pub callout_boxes: Vec<Option<Rect>>,
    /// Mission 84: the illustration magnifier's settings (MAGNIFIER; tests and previews vary them).
    pub magnifier: MagnifierConfig,
    quick: Vec<Binding>,
    repeat: u32,
    dirty: bool,
}

const REPEAT_DELAY: u32 = 18;
/// How long a note stays (frames, about 3 s at 60 Hz); errors stay longer.
pub const NOTE_FRAMES: u32 = 180;
pub const ERROR_FRAMES: u32 = 480;
const REPEAT_EVERY: u32 = 4;

impl MapEditor {
    pub fn new(layout: MapLayout, current: Profile, defaults: Profile, color: HighlightColor, title: &str) -> Self {
        let slots = layout.kind.row_buttons().iter().map(|b| b.map_or(Slot::Home, Slot::Button)).collect();
        let n = layout.rows.len() + layout.nunchuk_callouts.len();
        Self { layout, baseline: current.clone(), edit: current, defaults, focus: Focus::Field(0), modal: Modal::None, note: None, note_ttl: 0, color, title: title.to_string(), pointer: None, hover: Hit::None, slots, popup: None, popup_view: None, popups: Vec::new(), nav: Nav::Directional, anchor: None, a_latch: false, callout_boxes: vec![None; n], magnifier: MAGNIFIER, quick: quick_inputs(), repeat: 0, dirty: true }
    }
    /// Mission 83: measure every callout's white box in the artwork (see callout_box). Call once with the background
    /// texture before it goes to the renderer; without it the layout's text regions are used.
    pub fn measure_callouts(&mut self, bg: &TexImage) {
        if (bg.w, bg.h) != self.layout.canvas {
            return;
        }
        let px = |x: i32, y: i32| -> Option<[u8; 4]> {
            (x >= 0 && y >= 0 && (x as u32) < bg.w && (y as u32) < bg.h).then(|| wiiflash_gx::texels::tiled_texel(bg.data.as_slice(), bg.w, x as u32, y as u32))
        };
        let regions: Vec<Option<Rect>> = self.layout.rows.iter().map(|r| r.callout.map(|c| c.rect)).chain(self.layout.nunchuk_callouts.iter().map(|c| Some(c.rect))).collect();
        self.callout_boxes = regions.into_iter().map(|r| r.and_then(|r| callout_box(&px, r))).collect();
        self.dirty = true;
    }
    /// The rectangle a callout's text is fitted into (index: row, or 11 + Nunchuk callout).
    pub fn callout_rect(&self, i: usize) -> Option<Rect> {
        let region = if i < self.layout.rows.len() { self.layout.rows[i].callout.map(|c| c.rect) } else { self.layout.nunchuk_callouts.get(i - self.layout.rows.len()).map(|c| c.rect) }?;
        Some(self.callout_boxes.get(i).copied().flatten().unwrap_or(region))
    }
    /// Mission 83: the control highlighted on the main screen: the live pointer target (Pointer) or the D-pad focus.
    pub fn main_highlight(&self) -> Option<Focus> {
        if !matches!(self.modal, Modal::None) {
            return None;
        }
        match self.nav {
            Nav::Directional => Some(self.focus),
            Nav::Pointer => hit_focus(self.hover),
        }
    }
    /// Mission 83: the control highlighted in the pop-up (None: the pop-up is closed or nothing is highlighted).
    pub fn popup_highlight(&self) -> Option<PopFocus> {
        let Modal::Nunchuk(f) = self.modal else { return None };
        match self.nav {
            Nav::Directional => Some(f),
            Nav::Pointer => hit_pop_focus(self.hover),
        }
    }
    /// Mission 82: attach the Nunchuk pop-up (placed on this layout's canvas).
    pub fn with_popup(mut self, p: PopupLayout) -> Self {
        // Mission 86: the placement depends on the pop-up (Nunchuk as in M83; Analog / Shoulder by their visible panel).
        let view = PopupView::for_popup(self.layout.canvas, &p);
        if self.popup.is_none() {
            self.popup_view = Some(view);
            self.popup = Some(p.clone());
        }
        self.popups.retain(|(q, _)| q.kind != p.kind);
        self.popups.push((p, view));
        self
    }
    /// Mission 86: the kind of the open (or current) pop-up.
    pub fn pop_kind(&self) -> PopKind {
        self.popup.as_ref().map_or(PopKind::Nunchuk, |p| p.kind)
    }
    /// Mission 86: what the current pop-up's rows edit.
    pub fn pop_slots(&self) -> &'static [Slot] {
        self.pop_kind().slots()
    }
    /// Mission 86: the value of the current pop-up's row `i` (its value field).
    pub fn pop_value(&self, i: usize) -> Value {
        self.pop_slots().get(i).map_or(Value::Reserved, |s| self.value(*s))
    }
    /// Unsaved = any mapping edited here differs (buttons, and Mission 82: the Nunchuk stick directions; Mission 86:
    /// both sticks' directions).
    pub fn changed(&self) -> bool {
        self.edit.map != self.baseline.map || self.edit.sticks != self.baseline.sticks || self.edit.stick_map != self.baseline.stick_map || self.edit.rstick_map != self.baseline.rstick_map
    }
    /// Mission 82: the value of any slot in the working profile. Mission 86: Stick(4..8) = stick 1 (right stick).
    pub fn value(&self, slot: Slot) -> Value {
        match slot {
            Slot::Home => Value::Reserved,
            Slot::Button(b) => Value::Bind(self.edit.map[b]),
            Slot::Stick(d) => self.edit.stick_bindings_of(d / 4).map_or(Value::Pointer, |s| Value::Bind(s[d % 4])),
        }
    }
    /// Mission 86: may this slot be set to Pointer (Classic stick directions only; the Nunchuk pop-up is unchanged).
    pub fn pointer_ok(&self, slot: Slot) -> bool {
        self.layout.kind.has_popup_buttons() && matches!(slot, Slot::Stick(_))
    }
    /// The value shown for a Nunchuk row (pop-up field and main-screen callout read the same working profile).
    pub fn nunchuk_value(&self, i: usize) -> Value {
        self.value(NUNCHUK_SLOTS[i])
    }
    pub fn nunchuk_text(&self, i: usize) -> String {
        value_names(self.nunchuk_value(i)).0
    }
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
    pub fn set_note(&mut self, n: impl Into<String>) {
        self.note = Some(n.into());
        self.note_ttl = NOTE_FRAMES;
        self.dirty = true;
    }
    /// An error the user must act on (e.g. Save failed): shown longer.
    pub fn set_error(&mut self, n: impl Into<String>) {
        self.set_note(n);
        self.note_ttl = ERROR_FRAMES;
    }
    /// The binding of a row (None for HOME).
    pub fn binding(&self, row: usize) -> Option<Binding> {
        match self.value(self.slots[row]) {
            Value::Bind(b) => Some(b),
            _ => None,
        }
    }
    /// Text of the right-hand field (full name; the renderer shortens it to fit).
    pub fn field_text(&self, row: usize) -> String {
        self.binding(row).map_or_else(|| RESERVED.to_string(), |b| binding_names(b).0)
    }
    /// Text of the callout box (short name; None for HOME, which has no callout).
    pub fn callout_text(&self, row: usize) -> Option<String> {
        self.binding(row).map(|b| binding_names(b).1)
    }

    fn step_repeat(&mut self, down: u32, held: u32, mask: u32) -> u32 {
        if down & mask != 0 {
            self.repeat = 0;
            down & mask
        } else if held & mask != 0 {
            self.repeat += 1;
            if self.repeat > REPEAT_DELAY && self.repeat % REPEAT_EVERY == 0 { held & mask } else { 0 }
        } else {
            self.repeat = 0;
            0
        }
    }

    /// Change a row's input by one step of the arrows' common list (wrapping both ways). HOME: refused.
    pub fn cycle(&mut self, row: usize, step: i32) -> bool {
        self.cycle_slot(self.slots[row], step)
    }
    /// Mission 82: the arrows' step for any slot (main rows and pop-up rows).
    pub fn cycle_slot(&mut self, slot: Slot, step: i32) -> bool {
        let pointer = self.pointer_ok(slot);
        let cur = match self.value(slot) {
            Value::Reserved => {
                self.set_note("The HOME button is reserved for the SWFii menu and cannot be changed.");
                return false;
            }
            Value::Pointer if pointer => Some(POINTER_ITEM),
            Value::Pointer => None,
            Value::Bind(b) => Some(b),
        };
        // Mission 86: a Classic stick direction also cycles through Pointer (first, before None).
        let list: Vec<Binding> = if pointer { std::iter::once(POINTER_ITEM).chain(self.quick.iter().copied()).collect() } else { self.quick.clone() };
        let n = list.len() as i32;
        let next = match cur.and_then(|c| list.iter().position(|q| *q == c)) {
            Some(i) => (i as i32 + step).rem_euclid(n),
            None if step > 0 => 0,
            None => n - 1,
        };
        self.set_slot(slot, list[next as usize]);
        true
    }
    pub fn set_binding(&mut self, row: usize, b: Binding) {
        self.set_slot(self.slots[row], b);
    }
    /// Mission 82: set a pop-up row (0..6: Analog Up, Down, Left, Right, C, Z).
    pub fn set_nunchuk_binding(&mut self, i: usize, b: Binding) {
        self.set_slot(NUNCHUK_SLOTS[i], b);
    }
    /// Mission 82: one working profile for the main screen and the pop-up. A stick direction changes stick 0's four
    /// directions together (Profile::set_stick_bindings keeps a classic mode when it sends the same keys; while the
    /// stick moved the pointer, the other directions start as None).
    pub fn set_slot(&mut self, slot: Slot, b: Binding) {
        // Mission 86: Pointer is only ever a stick mode (never a stored binding); anywhere else it is refused.
        if b == POINTER_ITEM && !self.pointer_ok(slot) {
            return;
        }
        match slot {
            Slot::Home => return,
            Slot::Button(i) => self.edit.map[i] = b,
            Slot::Stick(d) if b == POINTER_ITEM => self.edit.set_stick_pointer(d / 4),
            Slot::Stick(d) => {
                // Mission 86: d / 4 = which stick (the Nunchuk pop-up only uses stick 0, exactly as in M82).
                let mut s = self.edit.stick_bindings_of(d / 4).unwrap_or([NONE; 4]);
                s[d % 4] = b;
                self.edit.set_stick_bindings_of(d / 4, s);
            }
        }
        self.edit.preset = 4; // Custom
        self.note = None;
        self.dirty = true;
    }
    /// Reset: the effective defaults into the working copy only (nothing is saved until Save). Mission 82: on the
    /// Vertical screen this includes the Nunchuk stick and C / Z (the pop-up's mappings); Horizontal as in M81.
    pub fn reset(&mut self) {
        self.edit.map = self.defaults.map;
        self.edit.preset = self.defaults.preset;
        if self.layout.kind == MapKind::Vertical {
            self.edit.sticks[0] = self.defaults.sticks[0];
            self.edit.stick_map = self.defaults.stick_map;
        }
        // Mission 86: the Classic screen restores everything it edits: buttons (above), shoulders (they are buttons)
        // and both sticks' directions.
        // Mission 87: the GameCube screen likewise (Control Stick, C-Stick, L, R, Z).
        if self.layout.kind.has_popup_buttons() {
            self.edit.sticks = self.defaults.sticks;
            self.edit.stick_map = self.defaults.stick_map;
            self.edit.rstick_map = self.defaults.rstick_map;
        }
        self.set_note("Default mappings restored. Choose Save to keep them.");
    }
    pub fn open_list(&mut self, row: usize) {
        self.open_list_in(row, false);
    }
    /// The slot a full list edits.
    pub fn list_slot(&self, m: &ListModal) -> Slot {
        if m.popup { self.pop_slots()[m.row] } else { self.slots[m.row] }
    }
    /// The full list for a main row (`popup` false) or a pop-up row.
    pub fn open_list_in(&mut self, row: usize, popup: bool) {
        let slot = if popup { self.pop_slots()[row] } else { self.slots[row] };
        let pointer = self.pointer_ok(slot);
        let cur = match self.value(slot) {
            Value::Reserved => {
                self.set_note("The HOME button is reserved for the SWFii menu and cannot be changed.");
                return;
            }
            Value::Pointer if pointer => POINTER_ITEM,
            Value::Pointer => NONE,
            Value::Bind(b) => b,
        };
        let (cat, item) = match (cur == POINTER_ITEM, category_of(cur)) {
            (true, _) => (0, list_items(0, true).len() - 1),
            (false, Some(c)) => (c, category_items(c).iter().position(|b| *b == cur).unwrap_or(0)),
            (false, None) => (0, 0),
        };
        let mut m = ListModal { row, cat, item, top: 0, in_items: cat != 0 || cur == POINTER_ITEM, popup, pointer };
        keep_visible(&mut m);
        self.modal = Modal::List(m);
        self.note = None;
        self.dirty = true;
    }
    /// Back: leave when nothing changed; otherwise ask Save / Discard / Continue Editing.
    pub fn back(&mut self) -> MapAction {
        if self.changed() {
            self.modal = Modal::Unsaved(2);
            self.dirty = true;
            MapAction::Redraw
        } else {
            MapAction::Exit
        }
    }
    /// Mission 82: open the Nunchuk pop-up (focus on its first row).
    pub fn open_popup(&mut self) {
        if self.popup.is_none() {
            self.set_error("Nunchuk Mapping is not available (its layout could not be loaded).");
            return;
        }
        self.modal = Modal::Nunchuk(PopFocus::Field(0));
        self.note = None;
        self.dirty = true;
    }
    /// Mission 86: open one of the attached pop-ups (focus on its first row). Only one pop-up is ever open: this
    /// replaces nothing, it is only reachable from the main screen.
    pub fn open_popup_kind(&mut self, kind: PopKind) {
        let Some((p, v)) = self.popups.iter().find(|(p, _)| p.kind == kind).cloned() else {
            self.set_error(format!("{} is not available (its layout could not be loaded).", kind.title()));
            return;
        };
        self.popup = Some(p);
        self.popup_view = Some(v);
        self.open_popup();
    }
    /// Done / B / HOME in the pop-up: back to the main screen with every edit kept in the working profile (nothing is
    /// saved or discarded here: Save and Back on the main screen decide), focus on the Nunchuk Mapping button.
    pub fn close_popup(&mut self) {
        self.modal = Modal::None;
        // Mission 83: the D-pad focus returns to the Nunchuk Mapping button. In pointer mode the highlight is whatever
        // the pointer is on now (recomputed next frame); the closing press cannot reach it (A latch).
        // Mission 86: on the Classic screen to the button of the pop-up just closed.
        // Mission 87: the GameCube screen too (its own pop-up list).
        self.focus = match self.layout.kind.popups().iter().position(|k| *k == self.pop_kind()) {
            Some(i) if self.layout.kind.has_popup_buttons() => Focus::PopButton(i),
            _ => Focus::Nunchuk,
        };
        self.hover = Hit::None;
        self.dirty = true;
    }
    fn activate(&mut self, f: Focus) -> MapAction {
        match f {
            Focus::Nunchuk => self.open_popup(),
            Focus::PopButton(i) => {
                if let Some(&k) = self.layout.kind.popups().get(i) {
                    self.open_popup_kind(k);
                }
            }
            Focus::Field(i) => self.open_list(i),
            Focus::Arrow(i, right) => {
                self.cycle(i, if right { 1 } else { -1 });
            }
            Focus::Back => return self.back(),
            Focus::Reset => self.reset(),
            Focus::Save => return MapAction::Save(self.edit.clone()),
        }
        MapAction::Redraw
    }

    /// Mission 83: the hit test of the current modal at a pointer position (None: no pointer).
    pub fn hit_at(&self, p: Option<(f32, f32)>) -> Hit {
        p.map_or(Hit::None, |(x, y)| self.hit(x, y))
    }
    pub fn hit(&self, x: f32, y: f32) -> Hit {
        // Mission 82: the 640-wide list / question panels are drawn shifted by content_dx on an 854 canvas; hit-test
        // them in the same (unshifted) panel space.
        let px = x - content_dx(&self.layout);
        match &self.modal {
            Modal::List(_) | Modal::Unsaved(_) => self.hit_canvas(px, y),
            _ => self.hit_canvas(x, y),
        }
    }
    fn hit_canvas(&self, x: f32, y: f32) -> Hit {
        match &self.modal {
            Modal::List(m) => {
                for c in 0..CATEGORIES.len() {
                    if list_category_rect(c).contains(x, y) {
                        return Hit::ModalCategory(c);
                    }
                }
                let n = list_items(m.cat, m.pointer).len();
                for k in 0..LIST_ROWS.min(n.saturating_sub(m.top)) {
                    if list_item_rect(k).contains(x, y) {
                        return Hit::ModalItem(m.top + k);
                    }
                }
                if list_up_rect().contains(x, y) {
                    return Hit::ModalUp;
                }
                if list_down_rect().contains(x, y) {
                    return Hit::ModalDown;
                }
                Hit::None
            }
            Modal::Unsaved(_) => (0..3).find(|i| unsaved_rect(*i).contains(x, y)).map_or(Hit::None, Hit::ModalChoice),
            // Mission 82: only the pop-up's controls; the main screen underneath cannot be reached.
            Modal::Nunchuk(_) => self.popup_hit(x, y),
            Modal::None => {
                let l = &self.layout;
                for (i, r) in l.rows.iter().enumerate() {
                    if r.left.inset(-3.0, -3.0).contains(x, y) {
                        return Hit::Arrow(i, false);
                    }
                    if r.right.inset(-3.0, -3.0).contains(x, y) {
                        return Hit::Arrow(i, true);
                    }
                    if r.select.contains(x, y) {
                        return Hit::Select(i);
                    }
                }
                if let Some(i) = l.popup_buttons.iter().position(|r| r.contains(x, y)) {
                    Hit::PopButton(i)
                } else if l.nunchuk_button.is_some_and(|r| r.contains(x, y)) {
                    Hit::NunchukButton
                } else if l.back.contains(x, y) {
                    Hit::Back
                } else if l.reset.contains(x, y) {
                    Hit::Reset
                } else if l.save.contains(x, y) {
                    Hit::Save
                } else {
                    Hit::None
                }
            }
        }
    }

    /// Mission 82: pop-up hit test on the design canvas, through the same PopupView that draws it.
    pub fn popup_hit(&self, x: f32, y: f32) -> Hit {
        let (Some(p), Some(v)) = (&self.popup, &self.popup_view) else { return Hit::None };
        for (i, r) in p.rows.iter().enumerate() {
            if v.rect(r.left).contains(x, y) {
                return Hit::PopArrow(i, false);
            }
            if v.rect(r.right).contains(x, y) {
                return Hit::PopArrow(i, true);
            }
            if v.rect(r.select).contains(x, y) {
                return Hit::PopSelect(i);
            }
        }
        if v.rect(p.done).contains(x, y) {
            return Hit::PopDone;
        }
        Hit::None
    }

    /// One frame of input (raw controller bits: SWFii's own navigation, never the gameplay mappings).
    /// Mission 83: the pointer's hover target and the D-pad focus are separate (see Nav). Only the current modality's
    /// target is highlighted and only it can be activated; empty space, no IR, or a control the pointer has left
    /// activates nothing.
    pub fn update(&mut self, inp: &MapInput) -> MapAction {
        if self.note.is_some() {
            self.note_ttl = self.note_ttl.saturating_sub(1);
            if self.note_ttl == 0 {
                self.note = None;
                self.dirty = true;
            }
        }
        if inp.pointer != self.pointer {
            self.pointer = inp.pointer;
            self.dirty = true;
        }
        let dirs = bit::UP | bit::DOWN | bit::LEFT | bit::RIGHT;
        // Directional -> Pointer only after a deliberate move away from the anchor (jitter and IR flicker never switch).
        if self.nav == Nav::Directional {
            match (inp.pointer, self.anchor) {
                (None, _) => self.anchor = None,
                (Some(p), None) => self.anchor = Some(p),
                (Some(p), Some(a)) => {
                    if (p.0 - a.0).hypot(p.1 - a.1) > POINTER_SWITCH_PX {
                        self.nav = Nav::Pointer;
                        self.anchor = None;
                        self.dirty = true;
                    }
                }
            }
        }
        // The hover target is recomputed every frame from the live pointer: it is never remembered.
        let hit = if self.nav == Nav::Pointer { self.hit_at(inp.pointer) } else { Hit::None };
        if hit != self.hover {
            self.hover = hit;
            self.dirty = true;
        }
        // After a modal change, A is ignored until it has been released (one press never acts twice).
        let mut inp = *inp;
        if self.a_latch {
            if (inp.down | inp.held) & bit::A == 0 {
                self.a_latch = false;
            } else {
                inp.down &= !bit::A;
            }
        }
        if inp.down & dirs != 0 {
            self.anchor = inp.pointer;
            if self.nav == Nav::Pointer {
                // Pointer -> Directional: this press only switches and reveals the focus (no move, no value change).
                self.nav = Nav::Directional;
                self.adopt_hover();
                self.hover = Hit::None;
                self.repeat = 0;
                self.dirty = true;
                return MapAction::Redraw;
            }
        }
        let before = std::mem::discriminant(&self.modal);
        let act = match self.modal.clone() {
            Modal::List(m) => self.update_list(m, &inp, hit),
            Modal::Unsaved(sel) => self.update_unsaved(sel, &inp, hit),
            Modal::Nunchuk(f) => self.update_popup(f, &inp, hit),
            Modal::None => self.update_main(&inp, hit),
        };
        if std::mem::discriminant(&self.modal) != before {
            self.a_latch = true;
            self.hover = Hit::None;
            self.dirty = true;
        }
        act
    }

    /// Mission 83: switching to the D-pad starts from the control under the pointer, if any (a live target, never a
    /// remembered one). Arrows are pointer-only controls: the focus goes to their row.
    fn adopt_hover(&mut self) {
        match self.modal.clone() {
            Modal::None => {
                if let Some(f) = hit_focus(self.hover) {
                    self.focus = if let Focus::Arrow(i, _) = f { Focus::Field(i) } else { f };
                }
            }
            Modal::Nunchuk(_) => {
                if let Some(f) = hit_pop_focus(self.hover) {
                    self.modal = Modal::Nunchuk(if let PopFocus::Arrow(i, _) = f { PopFocus::Field(i) } else { f });
                }
            }
            Modal::List(mut m) => {
                if let Hit::ModalItem(k) = self.hover {
                    m.in_items = true;
                    m.item = k;
                    keep_visible(&mut m);
                    self.modal = Modal::List(m);
                }
            }
            Modal::Unsaved(_) => {
                if let Hit::ModalChoice(i) = self.hover {
                    self.modal = Modal::Unsaved(i);
                }
            }
        }
    }

    /// Mission 82: the pop-up. UP/DOWN: rows then Done; LEFT/RIGHT: change the value; A: arrow step, full list, or
    /// Done; B and HOME act like Done (edits kept). Nothing reaches the main screen or the game.
    /// Mission 83: A acts on the control under the pointer (Pointer) or on the D-pad focus (Directional), nothing else.
    fn update_popup(&mut self, f: PopFocus, inp: &MapInput, hit: Hit) -> MapAction {
        if inp.down & (bit::B | bit::HOME) != 0 {
            self.close_popup();
            return MapAction::Redraw;
        }
        if inp.down & bit::A != 0 {
            let target = match self.nav {
                Nav::Pointer => hit_pop_focus(hit),
                Nav::Directional => Some(f),
            };
            let Some(target) = target else { return MapAction::None };
            match target {
                PopFocus::Field(i) => self.open_list_in(i, true),
                PopFocus::Arrow(i, r) => {
                    self.cycle_slot(self.pop_slots()[i], if r { 1 } else { -1 });
                }
                PopFocus::Done => self.close_popup(),
            }
            self.dirty = true;
            return MapAction::Redraw;
        }
        let mv = self.step_repeat(inp.down, inp.held, bit::UP | bit::DOWN | bit::LEFT | bit::RIGHT);
        if mv == 0 {
            return MapAction::None;
        }
        let n = self.pop_slots().len() as i32;
        let pos = match f {
            PopFocus::Field(i) | PopFocus::Arrow(i, _) => i as i32,
            PopFocus::Done => n,
        };
        let vertical = if mv & bit::UP != 0 { -1 } else if mv & bit::DOWN != 0 { 1 } else { 0 };
        let horizontal = if mv & bit::LEFT != 0 { -1 } else if mv & bit::RIGHT != 0 { 1 } else { 0 };
        if vertical != 0 {
            let r = (pos + vertical).rem_euclid(n + 1);
            self.modal = Modal::Nunchuk(if r == n { PopFocus::Done } else { PopFocus::Field(r as usize) });
            self.dirty = true;
            return MapAction::Redraw;
        }
        match f {
            PopFocus::Field(i) | PopFocus::Arrow(i, _) => {
                self.modal = Modal::Nunchuk(PopFocus::Field(i));
                self.cycle_slot(self.pop_slots()[i], horizontal);
                MapAction::Redraw
            }
            PopFocus::Done => MapAction::None,
        }
    }

    fn update_main(&mut self, inp: &MapInput, hit: Hit) -> MapAction {
        if inp.down & (bit::B | bit::HOME) != 0 {
            return self.back();
        }
        if inp.down & bit::A != 0 {
            // Mission 83: never a remembered target: the pointer's live hit, or the D-pad focus.
            return match self.nav {
                Nav::Pointer => match hit_focus(hit) {
                    Some(f) => self.activate(f),
                    None => MapAction::None,
                },
                Nav::Directional => self.activate(self.focus),
            };
        }
        let mv = self.step_repeat(inp.down, inp.held, bit::UP | bit::DOWN | bit::LEFT | bit::RIGHT);
        if mv == 0 {
            return MapAction::None;
        }
        let vertical = if mv & bit::UP != 0 { -1 } else if mv & bit::DOWN != 0 { 1 } else { 0 };
        let horizontal = if mv & bit::LEFT != 0 { -1 } else if mv & bit::RIGHT != 0 { 1 } else { 0 };
        let n = self.layout.rows.len() as i32; // rows 0..10 (Mission 87: 0..8 on the GameCube screen), (Mission 82: the Nunchuk Mapping button,) then the bottom buttons
        // Mission 86: the Classic screen's Analog Mapping / Shoulder Mapping buttons are one row (LEFT/RIGHT between them).
        let pb = self.layout.popup_buttons.len();
        let nb = (self.layout.nunchuk_button.is_some() || pb > 0) as i32;
        let row = match self.focus {
            Focus::Field(i) | Focus::Arrow(i, _) => i as i32,
            Focus::Nunchuk | Focus::PopButton(_) => n,
            _ => n + nb,
        };
        if vertical != 0 {
            let r = (row + vertical).rem_euclid(n + nb + 1);
            self.focus = if r < n {
                Focus::Field(r as usize)
            } else if r == n && nb == 1 && pb > 0 {
                Focus::PopButton(0)
            } else if r == n && nb == 1 {
                Focus::Nunchuk
            } else {
                Focus::Save
            };
            self.note = None;
            self.dirty = true;
            return MapAction::Redraw;
        }
        match self.focus {
            Focus::Field(i) | Focus::Arrow(i, _) => {
                self.focus = Focus::Field(i);
                self.cycle(i, horizontal);
            }
            Focus::Nunchuk => return MapAction::None,
            Focus::PopButton(k) => {
                self.focus = Focus::PopButton((k as i32 + horizontal).rem_euclid(pb.max(1) as i32) as usize);
                self.dirty = true;
            }
            f => {
                let k = BOTTOM.iter().position(|b| *b == f).unwrap_or(2) as i32;
                self.focus = BOTTOM[(k + horizontal).rem_euclid(3) as usize];
                self.dirty = true;
            }
        }
        MapAction::Redraw
    }

    fn update_list(&mut self, mut m: ListModal, inp: &MapInput, hit: Hit) -> MapAction {
        // Mission 82: a list opened from the pop-up returns to the pop-up (same row focused).
        let close = |s: &mut Self| {
            s.modal = if m.popup { Modal::Nunchuk(PopFocus::Field(m.row)) } else { Modal::None };
            s.dirty = true;
        };
        let slot = self.list_slot(&m);
        if inp.down & (bit::B | bit::HOME) != 0 {
            // Cancel: back to the mapping screen, every earlier edit kept.
            close(self);
            return MapAction::Redraw;
        }
        let items = list_items(m.cat, m.pointer);
        if inp.down & bit::A != 0 {
            match (self.nav, hit) {
                (Nav::Pointer, Hit::ModalCategory(c)) => {
                    m.cat = c;
                    m.item = 0;
                    m.top = 0;
                    m.in_items = true;
                }
                (Nav::Pointer, Hit::ModalItem(k)) => {
                    let b = items[k.min(items.len() - 1)];
                    close(self);
                    self.set_slot(slot, b);
                    return MapAction::Redraw;
                }
                (Nav::Pointer, Hit::ModalUp) => m.top = m.top.saturating_sub(LIST_ROWS),
                (Nav::Pointer, Hit::ModalDown) => m.top = (m.top + LIST_ROWS).min(items.len().saturating_sub(LIST_ROWS)),
                // Mission 83: A over empty space (or with no IR) does nothing; it never picks the remembered entry.
                (Nav::Pointer, _) => return MapAction::None,
                (Nav::Directional, _) if m.in_items => {
                    let b = items[m.item.min(items.len() - 1)];
                    close(self);
                    self.set_slot(slot, b);
                    return MapAction::Redraw;
                }
                (Nav::Directional, _) => {
                    m.in_items = true;
                    m.item = 0;
                    m.top = 0;
                }
            }
            if !matches!(hit, Hit::ModalUp | Hit::ModalDown) || self.nav == Nav::Directional {
                keep_visible(&mut m);
            }
            self.modal = Modal::List(m);
            self.dirty = true;
            return MapAction::Redraw;
        }
        let mv = self.step_repeat(inp.down, inp.held, bit::UP | bit::DOWN | bit::LEFT | bit::RIGHT);
        if mv == 0 {
            return MapAction::None;
        }
        if mv & bit::RIGHT != 0 && !m.in_items {
            m.in_items = true;
        } else if mv & bit::LEFT != 0 && m.in_items {
            m.in_items = false;
        } else if mv & (bit::UP | bit::DOWN) != 0 {
            let d = if mv & bit::UP != 0 { -1 } else { 1 };
            if m.in_items {
                m.item = (m.item as i32 + d).rem_euclid(items.len().max(1) as i32) as usize;
            } else {
                m.cat = (m.cat as i32 + d).rem_euclid(CATEGORIES.len() as i32) as usize;
                m.item = 0;
                m.top = 0;
            }
        }
        keep_visible(&mut m);
        self.modal = Modal::List(m);
        self.dirty = true;
        MapAction::Redraw
    }

    fn update_unsaved(&mut self, mut sel: usize, inp: &MapInput, hit: Hit) -> MapAction {
        if inp.down & (bit::B | bit::HOME) != 0 {
            self.modal = Modal::None; // Continue Editing
            self.dirty = true;
            return MapAction::Redraw;
        }
        if inp.down & bit::A != 0 {
            let choice = match (self.nav, hit) {
                (Nav::Pointer, Hit::ModalChoice(i)) => i,
                (Nav::Pointer, _) => return MapAction::None,
                (Nav::Directional, _) => sel,
            };
            self.modal = Modal::None;
            self.dirty = true;
            return match choice {
                0 => MapAction::Save(self.edit.clone()),
                1 => {
                    self.edit = self.baseline.clone();
                    MapAction::Exit
                }
                _ => MapAction::Redraw,
            };
        }
        let mv = self.step_repeat(inp.down, inp.held, bit::LEFT | bit::RIGHT | bit::UP | bit::DOWN);
        if mv == 0 {
            return MapAction::None;
        }
        let d = if mv & (bit::LEFT | bit::UP) != 0 { -1 } else { 1 };
        sel = (sel as i32 + d).rem_euclid(3) as usize;
        self.modal = Modal::Unsaved(sel);
        self.dirty = true;
        MapAction::Redraw
    }
}

/// Mission 83: the main-screen control of a pointer hit (None: not a main-screen control).
pub fn hit_focus(h: Hit) -> Option<Focus> {
    match h {
        Hit::Select(i) => Some(Focus::Field(i)),
        Hit::Arrow(i, r) => Some(Focus::Arrow(i, r)),
        Hit::Back => Some(Focus::Back),
        Hit::Reset => Some(Focus::Reset),
        Hit::Save => Some(Focus::Save),
        Hit::NunchukButton => Some(Focus::Nunchuk),
        Hit::PopButton(i) => Some(Focus::PopButton(i)),
        _ => None,
    }
}
/// Mission 83: the pop-up control of a pointer hit.
pub fn hit_pop_focus(h: Hit) -> Option<PopFocus> {
    match h {
        Hit::PopSelect(i) => Some(PopFocus::Field(i)),
        Hit::PopArrow(i, r) => Some(PopFocus::Arrow(i, r)),
        Hit::PopDone => Some(PopFocus::Done),
        _ => None,
    }
}

fn keep_visible(m: &mut ListModal) {
    let n = list_items(m.cat, m.pointer).len();
    m.item = m.item.min(n.saturating_sub(1));
    if m.item < m.top {
        m.top = m.item;
    }
    if m.item >= m.top + LIST_ROWS {
        m.top = m.item + 1 - LIST_ROWS;
    }
    m.top = m.top.min(n.saturating_sub(LIST_ROWS));
}

// ------------------------------------------------------------------ modal geometry (canvas coordinates)
pub const LIST_PANEL: Rect = Rect::new(36.0, 34.0, 568.0, 412.0);
pub fn list_category_rect(i: usize) -> Rect {
    Rect::new(LIST_PANEL.x + 14.0, LIST_PANEL.y + 74.0 + i as f32 * 36.0, 200.0, 32.0)
}
pub fn list_item_rect(k: usize) -> Rect {
    Rect::new(LIST_PANEL.x + 230.0, LIST_PANEL.y + 74.0 + k as f32 * 23.0, LIST_PANEL.w - 244.0, 22.0)
}
pub fn list_up_rect() -> Rect {
    Rect::new(LIST_PANEL.x + 230.0, LIST_PANEL.y + 50.0, LIST_PANEL.w - 244.0, 20.0)
}
pub fn list_down_rect() -> Rect {
    Rect::new(LIST_PANEL.x + 230.0, LIST_PANEL.y + 74.0 + LIST_ROWS as f32 * 23.0 + 2.0, LIST_PANEL.w - 244.0, 20.0)
}
pub const UNSAVED_PANEL: Rect = Rect::new(110.0, 150.0, 420.0, 170.0);
pub fn unsaved_rect(i: usize) -> Rect {
    Rect::new(UNSAVED_PANEL.x + 18.0 + i as f32 * 130.0, UNSAVED_PANEL.y + 110.0, 124.0, 40.0)
}

// ------------------------------------------------------------------ text
pub fn map_font() -> &'static Font {
    &font::MAP
}
pub fn callout_font() -> &'static Font {
    &font::CALLOUT
}
/// Mission 82: 7 px, for the Vertical screen's small callout boxes (under 10 px tall).
pub fn tiny_font() -> &'static Font {
    &font::TINY
}
/// Font index: 0 field (11 px), 1 callout (8 px), 2 browser small (15 px), 3 browser large (19 px), 4 tiny (7 px);
/// Mission 83: 5 micro (5 px pixel font), 6 / 7 / 8 bold 12 / 14 / 16 px (button labels).
pub fn font_of(i: u8) -> &'static Font {
    match i {
        0 => map_font(),
        1 => callout_font(),
        2 => super::small_font(),
        4 => tiny_font(),
        5 => &font::MICRO,
        6 => &font::BOLD12,
        7 => &font::BOLD14,
        8 => &font::BOLD16,
        _ => super::large_font(),
    }
}
/// Mission 82: the callout font of a layout's text box: Horizontal always the 8 px font (M81); Vertical boxes under
/// 10 px tall use the 7 px font so the value stays inside the small white box.
pub fn callout_font_index(kind: MapKind, f: &TextField) -> u8 {
    if kind == MapKind::Vertical && f.rect.h < 10.0 { 4 } else { 1 }
}
/// Mission 82: the toast's place: inside the artwork's lower-left panel (Vertical: above the Nunchuk Mapping button),
/// shifted with the 640-wide artwork inside an 854 x 480 canvas.
pub const VERTICAL_TOAST_RECT: Rect = Rect { x: 26.0, y: 262.0, w: 312.0, h: 56.0 };
pub fn content_dx(l: &MapLayout) -> f32 {
    (l.canvas.0 as f32 - CANVAS.0 as f32) / 2.0
}
pub fn toast_rect(l: &MapLayout) -> Rect {
    let r = match l.kind {
        MapKind::Vertical => VERTICAL_TOAST_RECT,
        MapKind::Classic => CLASSIC_TOAST_RECT,
        MapKind::GameCube => GC_TOAST_RECT,
        MapKind::Horizontal => TOAST_RECT,
    };
    Rect::new(r.x + content_dx(l), r.y, r.w, r.h)
}
/// The longest of `names` (full, short, tiny) that fits `max_w` with font `f`; finally a plain cut (no "...").
/// Mission 81: where notes appear: inside the lower-left (B side) panel of the artwork (its light area is y 258-392),
/// above the Back / Reset / Save buttons (y >= 407) and away from the border.
pub const TOAST_RECT: Rect = Rect { x: 26.0, y: 330.0, w: 312.0, h: 56.0 };
/// A note as at most two lines that fit the toast (word wrap; the second line is shortened if needed).
pub fn toast_lines(note: &str) -> Vec<String> {
    let f = super::small_font();
    let max = TOAST_RECT.w as u32 - 20;
    let text = super::ascii(note);
    let mut lines: Vec<String> = vec![String::new()];
    for word in text.split_whitespace() {
        let cur = lines.last().unwrap();
        let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if f.width(&cand) <= max || cur.is_empty() {
            *lines.last_mut().unwrap() = cand;
        } else if lines.len() < 2 {
            lines.push(word.to_string());
        } else {
            *lines.last_mut().unwrap() = format!("{cur} {word}");
        }
    }
    lines.into_iter().map(|l| f.fit(&l, max)).collect()
}
/// Focus outline of a row's centre field: its select hitbox, grown by a hair, never touching the arrows.
pub fn field_focus_rect(l: &MapLayout, i: usize) -> Rect {
    let s = l.rows[i].select;
    let gap = |a: f32, b: f32| ((b - a) / 2.0).clamp(0.0, 2.0);
    let left = gap(l.rows[i].left.right(), s.x);
    let right = gap(s.right(), l.rows[i].right.x);
    Rect::new(s.x - left, s.y - 2.0, s.w + left + right, s.h + 4.0)
}
/// Focus outline of one arrow: its own hitbox, grown by a hair, never reaching the centre field.
pub fn arrow_focus_rect(l: &MapLayout, i: usize, right: bool) -> Rect {
    let a = if right { l.rows[i].right } else { l.rows[i].left };
    let s = l.rows[i].select;
    let room = if right { a.x - s.right() } else { s.x - a.right() };
    let g = (room / 2.0).clamp(0.0, 2.0);
    Rect::new(a.x - g, a.y - 2.0, a.w + 2.0 * g, a.h + 4.0)
}
pub fn fit_names(f: &Font, names: &(String, String, String), max_w: u32) -> String {
    for n in [&names.0, &names.1, &names.2] {
        if f.width(n) <= max_w {
            return n.clone();
        }
    }
    let mut t = names.2.clone();
    while !t.is_empty() && f.width(&t) > max_w {
        t.pop();
    }
    t
}
/// The text drawn in a row's field (display only).
pub fn field_display(ed: &MapEditor, row: usize) -> String {
    let w = ed.layout.rows[row].field.rect.w as u32;
    match ed.binding(row) {
        None => RESERVED.to_string(),
        Some(b) => fit_names(map_font(), &binding_names(b), w),
    }
}

// ------------------------------------------------------------------ Mission 83: controller callouts
/// Ink (non-zero coverage) bounds of `s` in the image `Font::rasterize` makes: (x0, y0, x1, y1), inclusive.
/// Measured from the glyph bitmaps themselves (bearings, baseline offsets and real glyph widths), not from a
/// character count. None for an empty or all-blank string.
pub fn ink_bounds(f: &Font, s: &str) -> Option<(i32, i32, i32, i32)> {
    let mut b: Option<(i32, i32, i32, i32)> = None;
    let mut pen16 = 16u32;
    for c in s.chars() {
        let i = if (' '..='~').contains(&c) { c as usize - 0x20 } else { '?' as usize - 0x20 };
        let g = &f.glyphs[i];
        let gx = (pen16 as i32 + 8) / 16 + g.x as i32;
        for yy in 0..g.h as i32 {
            for xx in 0..g.w as i32 {
                if f.data[g.off as usize + (yy * g.w as i32 + xx) as usize] > 24 {
                    let (px, py) = (gx + xx, g.y as i32 + yy);
                    b = Some(match b {
                        None => (px, py, px, py),
                        Some((a, bb, c2, d)) => (a.min(px), bb.min(py), c2.max(px), d.max(py)),
                    });
                }
            }
        }
        pen16 += g.adv16 as u32;
    }
    b
}
/// The 5 px pixel font (Mission 83, original design) for callout boxes whose white interior is 5-6 px tall.
pub fn micro_font() -> &'static Font {
    &font::MICRO
}
/// Callout fonts, largest first: the 8 px Noto (M81 Horizontal look), then the 5 px pixel font.
pub const CALLOUT_FONTS: [u8; 2] = [1, 5];
/// Horizontal padding (each side) a font needs inside a white box: smooth glyphs need 1 px; the pixel font is crisp.
fn callout_pad(font: u8) -> i32 {
    if font == 5 { 0 } else { 1 }
}
/// Mission 83: callout names, longest first (display only: the stored and sent mapping is never changed). The last
/// entries are the compact forms of the abbreviation table; every supported input keeps a name that no other input
/// shows in the same box (tested).
pub fn key_callout_names(code: u8) -> Vec<String> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match code {
        0 => v(&["None", "--"]),
        4..=39 | 45..=56 | 58..=69 => vec![key_names(code).1],
        40 => v(&["Enter", "Ent"]),
        41 => v(&["Escape", "Esc"]),
        42 => v(&["Backspace", "Bksp", "Bsp"]),
        43 => v(&["Tab"]),
        44 => v(&["Space", "Spc"]),
        57 => v(&["Caps Lock", "Caps", "Cap"]),
        73 => v(&["Insert", "Ins"]),
        74 => v(&["Home", "Hm"]),
        75 => v(&["Page Up", "PgUp", "PgU"]),
        76 => v(&["Delete", "Del"]),
        77 => v(&["End"]),
        78 => v(&["Page Down", "PgDn", "PgD"]),
        79 => v(&["Right", "Rt"]),
        80 => v(&["Left", "Lt"]),
        81 => v(&["Down", "Dn"]),
        82 => v(&["Up"]),
        224 => v(&["Ctrl", "Ctl"]),
        225 => v(&["Shift", "Shf"]),
        226 => v(&["Alt"]),
        228 => v(&["R-Ctrl", "RCtl", "RCt"]),
        229 => v(&["R-Shift", "RShf", "RSh"]),
        230 => v(&["R-Alt", "RAlt", "RAl"]),
        c => vec![format!("Key {c}"), format!("K{c}")],
    }
}
pub fn binding_callout_names(b: Binding) -> Vec<String> {
    let mut parts: Vec<Vec<String>> = b.keys.iter().filter(|k| **k != 0).map(|k| key_callout_names(*k)).collect();
    if b.mouse & 1 != 0 {
        parts.push(vec!["L-Click".into(), "LMB".into()]);
    }
    if b.mouse & 2 != 0 {
        parts.push(vec!["R-Click".into(), "RMB".into()]);
    }
    match parts.len() {
        0 => key_callout_names(0),
        1 => parts.pop().unwrap(),
        _ => {
            // A chord (older profiles): every part at its longest, then every part at its shortest.
            let first = parts.iter().map(|p| p[0].clone()).collect::<Vec<_>>().join("+");
            let last = parts.iter().map(|p| p.last().unwrap().clone()).collect::<Vec<_>>().join("+");
            if first == last { vec![first] } else { vec![first, last] }
        }
    }
}
/// Callout names of any value: Pointer (stick moves the pointer) or a binding; HOME (Reserved) has no callout text.
pub fn callout_names(v: Value) -> Vec<String> {
    match v {
        Value::Reserved => Vec::new(),
        Value::Pointer => vec!["Pointer".into(), "Ptr".into()],
        Value::Bind(b) => binding_callout_names(b),
    }
}
/// Where a callout's text is drawn: the label, its font and the top-left of its texture (whole design pixels).
#[derive(Clone, Debug, PartialEq)]
pub struct CalloutText {
    pub text: String,
    pub font: u8,
    pub x: f32,
    pub y: f32,
    /// The ink's rectangle on the canvas (inside `bx` by construction; tests check it).
    pub ink: Rect,
    /// true only if no name fitted even in the pixel font and the text had to be cut (last resort).
    pub clipped: bool,
}
/// Mission 83: fit a callout into its box using the REAL rendered ink size: the first font (largest first) whose
/// capitals fit the box height and in which one of the names fits (with any descenders), and in that font the longest
/// name that fits; centred on its ink both ways, on whole pixels. The font depends on the box, not on the name, so
/// one box never changes font between inputs. Last resort: the shortest name cut in the pixel font (`clipped`).
pub fn fit_callout(names: &[String], bx: Rect) -> Option<CalloutText> {
    let place = |s: &str, font: u8, pad: i32| -> Option<CalloutText> {
        let (x0, y0, x1, y1) = ink_bounds(font_of(font), s)?;
        let (iw, ih) = (x1 - x0 + 1, y1 - y0 + 1);
        if iw as f32 > bx.w - 2.0 * pad as f32 || ih as f32 > bx.h {
            return None;
        }
        let x = (bx.x + (bx.w - iw as f32) / 2.0).floor() - x0 as f32;
        let y = (bx.y + (bx.h - ih as f32) / 2.0).floor() - y0 as f32;
        Some(CalloutText { text: s.to_string(), font, x, y, ink: Rect::new(x + x0 as f32, y + y0 as f32, iw as f32, ih as f32), clipped: false })
    };
    for font in CALLOUT_FONTS {
        let (_, c0, _, c1) = ink_bounds(font_of(font), "H")?;
        if (c1 - c0 + 1) as f32 > bx.h {
            continue;
        }
        // The names as they are, then in capitals (no descenders: "Up" -> "UP" where a box has room for capitals but
        // not for the 'p'), so a box keeps its font.
        let upper: Vec<String> = names.iter().map(|n| n.to_uppercase()).filter(|u| !names.contains(u)).collect();
        for n in names.iter().chain(upper.iter()) {
            if let Some(t) = place(n, font, callout_pad(font)) {
                return Some(t);
            }
        }
    }
    let mut t = names.last()?.clone();
    while !t.is_empty() {
        if let Some(mut c) = place(&t, 5, 0) {
            c.clipped = true;
            return Some(c);
        }
        t.pop();
    }
    None
}
/// Light threshold of a callout box's white interior (all of R, G and B at least this).
pub const CALLOUT_LIGHT: u8 = 236;
/// Mission 83: the white box of the artwork that holds a callout: the light pixels connected to the centre of the
/// layout's text region (flood fill, bounded to the region grown by 8 px). The layout stays the authority on WHERE
/// the callout is; the artwork says how much white room its box really has (on the Vertical artwork the boxes are
/// smaller than the editor regions; on the Horizontal artwork larger). None (use the region) if the centre is not
/// light, the light area is tiny, or it is not closed within the bound.
pub fn callout_box(px: &dyn Fn(i32, i32) -> Option<[u8; 4]>, r: Rect) -> Option<Rect> {
    let light = |x: i32, y: i32| px(x, y).is_some_and(|p| p[0].min(p[1]).min(p[2]) >= CALLOUT_LIGHT);
    let (cx, cy) = ((r.x + r.w / 2.0).floor() as i32, (r.y + r.h / 2.0).floor() as i32);
    let (lx0, ly0, lx1, ly1) = (r.x.floor() as i32 - 8, r.y.floor() as i32 - 8, r.right().ceil() as i32 + 8, r.bottom().ceil() as i32 + 8);
    if !light(cx, cy) {
        return None;
    }
    let (w, h) = ((lx1 - lx0) as usize, (ly1 - ly0) as usize);
    let mut seen = vec![false; w * h];
    let mut stack = vec![(cx, cy)];
    let (mut x0, mut y0, mut x1, mut y1, mut n) = (cx, cy, cx, cy, 0usize);
    while let Some((x, y)) = stack.pop() {
        if x < lx0 || y < ly0 || x >= lx1 || y >= ly1 {
            return None; // open: not a closed box
        }
        let k = (y - ly0) as usize * w + (x - lx0) as usize;
        if seen[k] || !light(x, y) {
            continue;
        }
        seen[k] = true;
        n += 1;
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        stack.extend([(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]);
    }
    (n >= 12).then(|| Rect::new(x0 as f32, y0 as f32, (x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32))
}
/// Mission 83: the callout of row `row` (None for HOME, which has no callout and stays empty on purpose).
/// Mission 84: on the Vertical screen every callout shows the value's ONE canonical label (canonical_label) in the
/// 5 px pixel font, whatever the box; Horizontal keeps the M83 fitting.
pub fn callout_text(ed: &MapEditor, row: usize) -> Option<CalloutText> {
    ed.layout.rows[row].callout?;
    let v = ed.value(ed.slots[row]);
    if ed.layout.kind == MapKind::Classic {
        return classic_callout(&classic_label(v), ed.callout_rect(row)?);
    }
    if ed.layout.kind == MapKind::Vertical {
        return canonical_callout(v, ed.callout_rect(row)?);
    }
    fit_callout(&callout_names(v), ed.callout_rect(row)?)
}
/// Mission 83: a Nunchuk callout (the pop-up's values: same working profile). Mission 84: canonical label.
pub fn nunchuk_callout_text(ed: &MapEditor, i: usize) -> Option<CalloutText> {
    ed.layout.nunchuk_callouts.get(i)?;
    if ed.layout.kind == MapKind::Classic {
        return classic_callout(&classic_extra_label(ed, i), ed.callout_rect(ed.layout.rows.len() + i)?);
    }
    canonical_callout(ed.nunchuk_value(i), ed.callout_rect(ed.layout.rows.len() + i)?)
}
/// Mission 84: a canonical label in the pixel font, ink centred in the box on whole pixels (fit_callout with that one
/// name: same placement as M83; `clipped` only if a box were ever narrower than every label allows).
pub fn canonical_callout(v: Value, bx: Rect) -> Option<CalloutText> {
    let name = canonical_label(v)?;
    let (x0, y0, x1, y1) = ink_bounds(micro_font(), &name)?;
    let (iw, ih) = (x1 - x0 + 1, y1 - y0 + 1);
    if iw as f32 <= bx.w && ih as f32 <= bx.h {
        let x = (bx.x + (bx.w - iw as f32) / 2.0).floor() - x0 as f32;
        let y = (bx.y + (bx.h - ih as f32) / 2.0).floor() - y0 as f32;
        return Some(CalloutText { text: name, font: 5, x, y, ink: Rect::new(x + x0 as f32, y + y0 as f32, iw as f32, ih as f32), clipped: false });
    }
    fit_callout(&[name], bx)
}
pub fn callout_display(ed: &MapEditor, row: usize) -> Option<String> {
    callout_text(ed, row).map(|t| t.text)
}
/// Mission 82: the main screen's Nunchuk callouts show the pop-up's values (same working profile).
pub fn nunchuk_callout_display(ed: &MapEditor, i: usize) -> Option<String> {
    nunchuk_callout_text(ed, i).map(|t| t.text)
}
/// Mission 83: the pop-up value font: the browser's 15 px font (the artwork's 36 px text scaled by 0.43 is 15.5 px),
/// or 19 px if a field is ever shown large enough.
pub fn popup_value_font(r: Rect) -> u8 {
    if super::large_font().height() as f32 <= r.h - 2.0 { 3 } else { 2 }
}
/// Mission 82: a pop-up value as drawn (in the scaled field).
pub fn popup_field_display(ed: &MapEditor, i: usize) -> Option<String> {
    let (p, v) = (ed.popup.as_ref()?, ed.popup_view?);
    let r = v.rect(p.rows.get(i)?.field.rect);
    Some(fit_names(font_of(popup_value_font_for(p.kind, r)), &value_names(ed.pop_value(i)), (r.w as u32).saturating_sub(8)))
}
/// Mission 86: the value font of a pop-up field: Nunchuk as in M83 (popup_value_font); the Analog / Shoulder fields
/// (13 and 16 px tall, shown 1:1) use the 11 px font of the main screen's value fields, whose ink (capitals and
/// descenders) fits inside them.
pub fn popup_value_font_for(kind: PopKind, r: Rect) -> u8 {
    if kind == PopKind::Nunchuk { popup_value_font(r) } else { 0 }
}

// ------------------------------------------------------------------ Mission 86: Classic Controller Pro callouts
/// Mission 86: the Classic screen's callout label of a value: the M84 canonical compact label (UP, DN, LT, RT, ENT, ESC,
/// SPC, LMB, RMB, PTR, ...), except that an unassigned input reads NONE (the mission's wording; the Vertical screen
/// keeps "--") and HOME, which has a callout box here, reads RSV (reserved, drawn grey like its "Reserved" field).
pub fn classic_label(v: Value) -> String {
    match v {
        Value::Reserved => "RSV".to_string(),
        Value::Bind(b) if b == NONE => "NONE".to_string(),
        v => canonical_label(v).unwrap_or_default(),
    }
}
/// Mission 86: one stick's summary for its single callout box (the four directions are in the Analog Mapping pop-up):
/// PTR = the stick moves the pointer; DIR = Up / Down / Left / Right send the arrow keys; WASD = W / S / A / D; NONE =
/// all four unassigned; MIX = any other combination. Each holds only when it describes the four mappings exactly.
pub fn stick_summary(p: &Profile, stick: usize) -> &'static str {
    match p.stick_bindings_of(stick) {
        None => "PTR",
        Some(b) if b == [NONE; 4] => "NONE",
        Some(b) if b == crate::gamepad::STICK_ARROWS.map(Binding::key) => "DIR",
        Some(b) if b == crate::gamepad::STICK_WASD.map(Binding::key) => "WASD",
        Some(_) => "MIX",
    }
}
/// Mission 86: the label of extra callout `i` (CLASSIC_EXTRA_IDS): L, R, ZL, ZR show their (Shoulder Mapping) values,
/// the two stick callouts their summaries. Same working profile as the pop-ups.
pub fn classic_extra_label(ed: &MapEditor, i: usize) -> String {
    match i {
        0..=3 => classic_label(ed.value(SHOULDER_SLOTS[i])),
        _ => stick_summary(&ed.edit, i - 4).to_string(),
    }
}
/// Mission 86: a Classic callout: the label fitted by its real ink into the callout box (the layout region: the
/// Classic artwork's boxes are light grey, so callout_box finds no white box and the region, which matches the box
/// interior, is used). fit_callout tries the 8 px font first (every label fits a Classic box in it: tested), then the
/// 5 px pixel font.
pub fn classic_callout(name: &str, bx: Rect) -> Option<CalloutText> {
    fit_callout(&[name.to_string()], bx)
}
/// Mission 83: the label font of a dynamic button: the largest bold size (16, 14, 12 px) whose real ink fits inside
/// the capsule (clear of the round ends: 0.3 x height each side) with a capital height of at most 42 % of the
/// height (the artwork's Back / Reset / Save: 13 px capitals on 48 px); the 11 px font as the last resort.
pub fn button_label_font(text: &str, r: Rect) -> u8 {
    for i in [8u8, 7, 6] {
        let f = font_of(i);
        let (Some((x0, _, x1, _)), Some((_, c0, _, c1))) = (ink_bounds(f, text), ink_bounds(f, "H")) else { continue };
        if (x1 - x0 + 1) as f32 <= r.w - 0.6 * r.h && (c1 - c0 + 1) as f32 <= 0.42 * r.h {
            return i;
        }
    }
    0
}
/// Mission 86: the one label font of the Classic screen's Analog Mapping and Shoulder Mapping buttons: the largest
/// bold size that fits BOTH labels in their buttons (button_label_font of each; font indices 8 > 7 > 6 are 16, 14,
/// 12 px), so the two buttons always match.
pub fn classic_button_font(l: &MapLayout) -> u8 {
    l.popup_buttons.iter().zip(CLASSIC_BUTTON_LABELS).map(|(r, t)| button_label_font(t, *r)).min().unwrap_or(8)
}
/// Mission 83: where a button label goes: ink centred horizontally, CAPITALS centred vertically (optical centre of
/// a label like the artwork's; descenders hang below), on whole pixels. Returns the texture's top-left.
pub fn button_label_pos(text: &str, font: u8, r: Rect) -> (f32, f32) {
    let f = font_of(font);
    let (x0, _, x1, _) = ink_bounds(f, text).unwrap_or((0, 0, 0, 0));
    let (_, c0, _, c1) = ink_bounds(f, "H").unwrap_or((0, 0, 0, 0));
    let x = (r.x + (r.w - (x1 - x0 + 1) as f32) / 2.0).round() - x0 as f32;
    let y = (r.y + (r.h - (c1 - c0 + 1) as f32) / 2.0).round() - c0 as f32;
    (x, y)
}

// ------------------------------------------------------------------ Mission 83: the silver capsule button texture
/// A decoded button master (premultiplied RGBA): a capsule whose round ends are half its height wide.
#[derive(Clone)]
pub struct ButtonSkin {
    pub rgba: Vec<u8>,
    pub w: u32,
    pub h: u32,
}
/// The two masters (file names in the app's mapping folder; also built into boot.dol).
pub const BUTTON_FILES: [&str; 2] = ["SWFii Silver Capsule Button 48px.png", "SWFii Silver Capsule Button 28px.png"];
pub fn embedded_button_png(i: usize) -> &'static [u8] {
    match i {
        0 => include_bytes!("../../assets/mapping/SWFii Silver Capsule Button 48px.png"),
        _ => include_bytes!("../../assets/mapping/SWFii Silver Capsule Button 28px.png"),
    }
}
impl ButtonSkin {
    pub fn decode(png: &[u8]) -> Result<Self, String> {
        let bmp = ruffle_render::utils::decode_define_bits_jpeg(png, None).map_err(|e| format!("button picture: {e}"))?;
        let (w, h) = (bmp.width(), bmp.height());
        if w < h + 2 || h < 8 || h > 256 || w > 1024 {
            return Err(format!("button picture is {w} x {h} (needs a capsule wider than tall)"));
        }
        let rgba = match bmp.format() {
            ruffle_render::bitmap::BitmapFormat::Rgba => bmp.data().to_vec(),
            ruffle_render::bitmap::BitmapFormat::Rgb => bmp.data().chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
            f => return Err(format!("button picture format {f:?}")),
        };
        Ok(Self { rgba, w, h })
    }
    pub fn embedded() -> Vec<Self> {
        (0..BUTTON_FILES.len()).filter_map(|i| Self::decode(embedded_button_png(i)).ok()).collect()
    }
    fn crop(&self, x: u32, w: u32) -> Vec<u8> {
        (0..self.h).flat_map(|y| self.rgba[((y * self.w + x) * 4) as usize..((y * self.w + x + w) * 4) as usize].to_vec()).collect()
    }
}
/// Resampling weights along one axis: area averaging when shrinking, linear interpolation when growing.
fn axis_weights(n_src: u32, n_dst: u32) -> Vec<Vec<(usize, f32)>> {
    if n_dst <= n_src {
        return area_weights(n_src, n_dst);
    }
    (0..n_dst)
        .map(|i| {
            let c = ((i as f32 + 0.5) * n_src as f32 / n_dst as f32 - 0.5).clamp(0.0, (n_src - 1) as f32);
            let (a, t) = (c.floor() as usize, c.fract());
            let b = (a + 1).min(n_src as usize - 1);
            if t < 1e-6 || a == b { vec![(a, 1.0)] } else { vec![(a, 1.0 - t), (b, t)] }
        })
        .collect()
}
/// Separable resample of premultiplied RGBA (any sizes).
pub fn resample(src: &[u8], w: u32, h: u32, tw: u32, th: u32) -> Vec<u8> {
    let (wx, wy) = (axis_weights(w, tw), axis_weights(h, th));
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for (y, ys) in wy.iter().enumerate() {
        for (x, xs) in wx.iter().enumerate() {
            let mut c = [0f32; 4];
            for &(sy, ky) in ys {
                for &(sx, kx) in xs {
                    let o = (sy * w as usize + sx) * 4;
                    for i in 0..4 {
                        c[i] += src[o + i] as f32 * kx * ky;
                    }
                }
            }
            let o = (y * tw as usize + x) * 4;
            for i in 0..4 {
                out[o + i] = c[i].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}
/// Mission 83: the button picture at exactly tw x th: the master closest in height (the smallest at least as tall,
/// else the tallest) cut into left cap | middle column | right cap; the caps are scaled uniformly-ish to th/2 wide
/// (never stretched along the button), the middle column is repeated. Premultiplied RGBA.
pub fn button_image(skins: &[ButtonSkin], tw: u32, th: u32) -> Option<Vec<u8>> {
    let s = skins.iter().filter(|s| s.h >= th).min_by_key(|s| s.h).or_else(|| skins.iter().max_by_key(|s| s.h))?;
    if tw < 4 || th < 4 {
        return None;
    }
    let cs = s.h / 2;
    let ct = ((th as f32 / 2.0).round() as u32).min(tw / 2);
    let left = resample(&s.crop(0, cs), cs, s.h, ct, th);
    let right = resample(&s.crop(s.w - cs, cs), cs, s.h, ct, th);
    let mid = resample(&s.crop(s.w / 2, 1), 1, s.h, 1, th);
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for y in 0..th as usize {
        for x in 0..tw as usize {
            let p = if x < ct as usize {
                &left[(y * ct as usize + x) * 4..][..4]
            } else if x >= (tw - ct) as usize {
                &right[(y * ct as usize + x - (tw - ct) as usize) * 4..][..4]
            } else {
                &mid[y * 4..][..4]
            };
            out[(y * tw as usize + x) * 4..][..4].copy_from_slice(p);
        }
    }
    Some(out)
}
/// The pixel rectangle a button texture is drawn into (the layout rectangle on whole pixels; the hitbox is the
/// layout rectangle itself, at most half a pixel from this).
pub fn button_pixel_rect(r: Rect) -> Rect {
    let (x0, y0) = (r.x.round(), r.y.round());
    Rect::new(x0, y0, (r.right().round() - x0).max(4.0), (r.bottom().round() - y0).max(4.0))
}

// ------------------------------------------------------------------ renderer
struct Label {
    text: String,
    font: u8,
    /// Mission 84: resampled to EFB columns (16:9 Wii; see squeeze_hinted), starting `phase` design px into the texture.
    squeeze: bool,
    phase: f32,
    tex: TexImage,
    last_used: u64,
}
pub struct MapRenderer {
    bg: Option<TexImage>,
    labels: Vec<Label>,
    frame: u64,
    verts: Vec<GxVertex>,
    exact: bool,
    view: View,
    pub frames_drawn: u64,
    /// Mission 82: the design canvas (640 x 480 or 854 x 480), the pre-scaled pop-up artwork, and a horizontal shift
    /// for the 640-wide list / question panels on an 854 canvas.
    canvas: (u32, u32),
    /// Mission 86: one pre-scaled artwork texture per pop-up (Nunchuk; Analog and Shoulder).
    popups: Vec<(PopKind, TexImage)>,
    shift: f32,
    /// Mission 83: the silver capsule masters and the button textures made from them (one per button size).
    skins: Vec<ButtonSkin>,
    buttons: Vec<((u32, u32), TexImage)>,
    /// Mission 84: the device's EFB x scale (640 / 854 on a 16:9 Wii, else 1), the lens circle (made once), the
    /// lens text font per zoom (worked out once), and "draws go through the lens mask" while the lens is drawn.
    psx: f32,
    unit: Vec<(f32, f32)>,
    lens_font: Option<(u32, u8)>,
    zclip: bool,
    /// Mission 84: the lens mask's vertices (reused every frame: no per-frame allocation).
    lens_mask: Vec<GxVertex>,
    /// Mission 84: the 16:9 EFB-aligned callout text (on; previews switch it off to show the M83 path).
    pub efb_text_enabled: bool,
    /// Mission 85: the USB keyboard screen's current key sheet (one section at a time).
    kb: Option<Box<usbkbd::KbCache>>,
}
const MAX_LABELS: usize = 96;
const LIGHT: [u8; 3] = [236, 238, 242];
const GREY: [u8; 3] = [170, 172, 180];
/// Mission 82: dark lettering of the dynamic silver buttons. Mission 83: near-black like Back / Reset / Save.
pub const BUTTON_TEXT: [u8; 3] = [18, 18, 22];

/// Mission 82: a Wii-style silver button in `r` (SWFii draws it; the artwork has none): soft shadow, light-to-silver
/// gradient, grey outline, glossy upper half. Fully inside `r` except the 2 px shadow.
pub fn silver_button(v: &mut Vec<GxVertex>, r: Rect) {
    let rad = (r.h * 0.42).max(4.0);
    round_ring(v, r, rad, 0.0, 2.0, [0, 0, 0, 60], [0, 0, 0, 0]);
    round_fill(v, r, rad, [252, 252, 254, 255], [190, 195, 205, 255]);
    round_ring(v, r, rad, 1.5, 0.0, [118, 124, 136, 255], [118, 124, 136, 255]);
    let gloss = Rect::new(r.x + 3.0, r.y + 2.5, r.w - 6.0, r.h * 0.42);
    round_fill(v, gloss, (rad - 2.5).max(2.0), [255, 255, 255, 170], [255, 255, 255, 30]);
}
/// Mission 82: the accent focus / hover glow of a dynamic button (same style as Back / Reset / Save).
/// Mission 83: follows the capsule (radius = half the height) of the textured button.
pub fn button_focus(v: &mut Vec<GxVertex>, r: Rect, col: [u8; 3]) {
    let rad = (r.h / 2.0).max(4.0);
    round_ring(v, r, rad, 0.0, 6.0, [col[0], col[1], col[2], 190], [col[0], col[1], col[2], 0]);
    round_ring(v, r, rad, 2.5, 0.0, [col[0], col[1], col[2], 255], [col[0], col[1], col[2], 255]);
}

impl MapRenderer {
    /// `bg`: the 640 x 480 artwork (None draws a dark stand-in; the Wii driver does not open the screen without it).
    pub fn new<D: GxDevice>(dev: &mut D, bg: Option<TexImage>) -> Self {
        Self::with_canvas(dev, bg, CANVAS)
    }
    /// Mission 82: for a design canvas: 640 x 480 is centred (pillarboxed on 16:9), 854 x 480 fills a 16:9 screen 1:1
    /// (scale 1, no offset: the +107 px is in the layout, never added again).
    pub fn with_canvas<D: GxDevice>(dev: &mut D, bg: Option<TexImage>, canvas: (u32, u32)) -> Self {
        let (lw, lh) = dev.dims();
        let view = View::fit(lw as f32, lh as f32, canvas.0 as f32, canvas.1 as f32);
        let exact = view.s == 1.0 && (dev.pixel_scale_x() - 1.0).abs() < 1e-6;
        let bg = bg.filter(|t| (t.w, t.h) == canvas);
        if let Some(t) = &bg {
            dev.flush(&t.data);
        }
        Self { bg, labels: Vec::new(), frame: 0, verts: Vec::with_capacity(1024), exact, view, frames_drawn: 0, canvas, popups: Vec::new(), shift: 0.0, skins: ButtonSkin::embedded(), buttons: Vec::new(), psx: dev.pixel_scale_x(), unit: unit_circle(), lens_font: None, zclip: false, lens_mask: Vec::with_capacity(LENS_SEGMENTS * 3), efb_text_enabled: true, kb: None }
    }
    /// Mission 83: button masters from the app folder (replacing the built-in copies; empty = keep them).
    pub fn set_button_skins(&mut self, skins: Vec<ButtonSkin>) {
        if !skins.is_empty() {
            self.skins = skins;
            self.buttons.clear();
        }
    }
    pub fn has_button_skins(&self) -> bool {
        !self.skins.is_empty()
    }
    /// Mission 83: a dynamic button: the silver capsule texture at its exact pixel size (made once per size), or the
    /// M82 vector button if no master could be decoded.
    fn draw_button<D: GxDevice>(&mut self, dev: &mut D, r: Rect) {
        let pr = button_pixel_rect(r);
        let key = (pr.w as u32, pr.h as u32);
        if !self.buttons.iter().any(|(k, _)| *k == key) {
            if let Some(t) = button_image(&self.skins, key.0, key.1).and_then(|img| TexImage::from_rgba(&img, key.0, key.1)) {
                dev.flush(&t.data);
                self.buttons.push((key, t));
            }
        }
        match self.buttons.iter().position(|(k, _)| *k == key) {
            Some(i) => {
                let t = &self.buttons[i].1;
                self.textured(dev, t, pr.x, pr.y, [255; 3]);
            }
            None => {
                silver_button(&mut self.verts, r);
                self.flush_verts(dev);
            }
        }
    }
    /// Mission 83: a dynamic button's label (bold, capitals centred) in the button's own rectangle.
    fn button_label<D: GxDevice>(&mut self, dev: &mut D, text: &str, r: Rect) {
        let font = button_label_font(text, r);
        let (x, y) = button_label_pos(text, font, r);
        self.text_at(dev, text, font, x, y, BUTTON_TEXT);
    }
    /// Mission 83: a label texture with its top-left at (x, y) (design pixels).
    fn text_at<D: GxDevice>(&mut self, dev: &mut D, s: &str, font: u8, x: f32, y: f32, color: [u8; 3]) {
        if s.is_empty() {
            return;
        }
        let Some(i) = self.label(dev, s, font) else { return };
        let tex = &self.labels[i].tex;
        self.textured(dev, tex, x, y, color);
    }
    /// Mission 82: the pop-up artwork (None: a plain panel with the row names is drawn instead).
    pub fn set_popup<D: GxDevice>(&mut self, dev: &mut D, tex: Option<TexImage>) {
        self.set_popup_for(dev, PopKind::Nunchuk, tex);
    }
    /// Mission 86: the artwork of one pop-up (None: that pop-up is drawn as a plain panel).
    pub fn set_popup_for<D: GxDevice>(&mut self, dev: &mut D, kind: PopKind, tex: Option<TexImage>) {
        self.popups.retain(|(k, _)| *k != kind);
        if let Some(t) = tex {
            dev.flush(&t.data);
            self.popups.push((kind, t));
        }
    }
    pub fn has_popup_art(&self) -> bool {
        !self.popups.is_empty()
    }
    /// Mission 86: does this pop-up have its artwork?
    pub fn has_popup_art_for(&self, kind: PopKind) -> bool {
        self.popups.iter().any(|(k, _)| *k == kind)
    }
    pub fn canvas(&self) -> (u32, u32) {
        self.canvas
    }
    pub fn view(&self) -> View {
        self.view
    }
    pub fn has_background(&self) -> bool {
        self.bg.is_some()
    }
    pub fn bytes(&self) -> usize {
        self.bg.as_ref().map_or(0, |b| b.data.len())
            + self.popups.iter().map(|(_, t)| t.data.len()).sum::<usize>()
            + self.labels.iter().map(|l| l.tex.data.len()).sum::<usize>()
            + self.buttons.iter().map(|(_, t)| t.data.len()).sum::<usize>()
            + self.skins.iter().map(|s| s.rgba.len()).sum::<usize>()
    }
    fn label<D: GxDevice>(&mut self, dev: &mut D, text: &str, font: u8) -> Option<usize> {
        self.label_sq(dev, text, font, false)
    }
    fn label_sq<D: GxDevice>(&mut self, dev: &mut D, text: &str, font: u8, squeeze: bool) -> Option<usize> {
        if let Some(i) = self.labels.iter().position(|l| l.font == font && l.squeeze == squeeze && l.text == text) {
            self.labels[i].last_used = self.frame;
            return Some(i);
        }
        if self.labels.len() >= MAX_LABELS {
            let (i, _) = self.labels.iter().enumerate().min_by_key(|(_, l)| l.last_used)?;
            if self.labels[i].last_used == self.frame {
                return None;
            }
            self.labels.swap_remove(i);
        }
        let (img, w, h) = font_of(font).rasterize(text);
        let (tex, phase) = if squeeze {
            let (sq, sw, phase) = squeeze_hinted(&img, w, h, self.psx);
            (TexImage::from_rgba(&sq, sw, h)?, phase)
        } else {
            (TexImage::from_rgba(&img, w, h)?, 0.0)
        };
        dev.flush(&tex.data);
        self.labels.push(Label { text: text.to_string(), font, squeeze, phase, tex, last_used: self.frame });
        Some(self.labels.len() - 1)
    }
    fn params(&self) -> DrawParams {
        let mut m = self.view.matrix();
        m[4] += self.shift * self.view.s;
        let mut p = DrawParams::new(m);
        p.blend = blend::NORMAL;
        if self.zclip {
            // Mission 84: only inside the lens circle (depth level 1, written by the lens mask).
            p.zmode = zmode::TEST_EQUAL;
            p.zlevel = 1;
        }
        p
    }
    fn textured<D: GxDevice>(&self, dev: &mut D, tex: &TexImage, x: f32, y: f32, tint: [u8; 3]) {
        let (w, h) = (tex.w as f32, tex.h as f32);
        let mut p = self.params();
        p.blend = blend::PREMULTIPLIED;
        p.tex = tex.data.as_ptr();
        p.tex_w = tex.w as u16;
        p.tex_h = tex.h as u16;
        p.linear = (!self.exact) as u8;
        p.mul = [tint[0] as i16, tint[1] as i16, tint[2] as i16, 255];
        p.tm = [1.0 / w, 0.0, -x / w, 0.0, 1.0 / h, -y / h];
        let c = [255; 4];
        let v = |x, y| GxVertex { x, y, rgba: c };
        let q = [v(x, y), v(x + w, y), v(x + w, y + h), v(x, y), v(x + w, y + h), v(x, y + h)];
        dev.draw(&p, Verts::Direct(&q));
    }
    /// Mission 82: a texture stretched exactly over `r` (design coordinates; filtered).
    fn textured_rect<D: GxDevice>(&self, dev: &mut D, tex: &TexImage, r: Rect) {
        let mut p = self.params();
        p.blend = blend::PREMULTIPLIED;
        p.tex = tex.data.as_ptr();
        p.tex_w = tex.w as u16;
        p.tex_h = tex.h as u16;
        p.linear = 1;
        p.mul = [255, 255, 255, 255];
        p.tm = [1.0 / r.w, 0.0, -r.x / r.w, 0.0, 1.0 / r.h, -r.y / r.h];
        let c = [255; 4];
        let v = |x, y| GxVertex { x, y, rgba: c };
        let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
        let q = [v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y0), v(x1, y1), v(x0, y1)];
        dev.draw(&p, Verts::Direct(&q));
    }
    /// Text centred vertically in `r`, aligned 0 left / 1 centre / 2 right.
    fn text_in<D: GxDevice>(&mut self, dev: &mut D, s: &str, font: u8, r: Rect, align: u8, color: [u8; 3]) {
        if s.is_empty() {
            return;
        }
        let Some(i) = self.label(dev, s, font) else { return };
        let f = font_of(font);
        let tw = f.width(s) as f32;
        let x = match align {
            0 => r.x,
            2 => r.right() - tw,
            _ => r.x + (r.w - tw) / 2.0,
        }
        .round()
            - 1.0;
        let y = (r.y + (r.h - f.height() as f32) / 2.0).round();
        let tex = &self.labels[i].tex;
        self.textured(dev, tex, x, y, color);
    }
    fn flush_verts<D: GxDevice>(&mut self, dev: &mut D) {
        if !self.verts.is_empty() {
            let p = self.params();
            dev.draw(&p, Verts::Direct(&self.verts));
            self.verts.clear();
        }
    }

    pub fn draw<D: GxDevice>(&mut self, dev: &mut D, ed: &MapEditor) {
        self.frame += 1;
        let clear = [0, 0, 0, 255];
        let passes = dev.frame_passes().max(1);
        dev.begin_frame(clear);
        for pass in 0..passes {
            if pass > 0 {
                dev.next_pass(clear);
            }
            self.draw_all(dev, ed);
        }
        dev.end_frame();
        self.frames_drawn += 1;
        if self.labels.len() > 64 {
            let f = self.frame;
            self.labels.retain(|l| l.last_used == f);
        }
    }

    fn draw_all<D: GxDevice>(&mut self, dev: &mut D, ed: &MapEditor) {
        let col = ed.color.rgb();
        let l = &ed.layout;
        // 1. the artwork, unchanged
        match &self.bg {
            Some(bg) => self.textured(dev, bg, 0.0, 0.0, [255; 3]),
            None => push_rect(&mut self.verts, Rect::new(0.0, 0.0, self.canvas.0 as f32, self.canvas.1 as f32), [40, 40, 44, 255]),
        }
        // 1b. Mission 82: the Nunchuk Mapping button, drawn by SWFii in the user's rectangle (not in the artwork).
        // Mission 83: the silver capsule texture (same family as Back / Reset / Save).
        if let Some(r) = l.nunchuk_button {
            self.flush_verts(dev);
            self.draw_button(dev, r);
        }
        // 1c. Mission 86: the Classic screen's Analog Mapping and Shoulder Mapping buttons (same capsule as Nunchuk Mapping).
        for &r in &l.popup_buttons {
            self.flush_verts(dev);
            self.draw_button(dev, r);
        }
        // 2. focus / hover in the accent colour (the saved Selection Highlight Color)
        let accent = |a: u8| [col[0], col[1], col[2], a];
        let ring = |v: &mut Vec<GxVertex>, r: Rect, rad: f32| {
            round_ring(v, r, rad, 0.0, 4.0, accent(170), accent(0));
            round_ring(v, r, rad, 2.0, 0.0, accent(255), accent(255));
        };
        // Mission 83: the live pointer target (pointer mode) or the D-pad focus (directional mode), never a control
        // the pointer has left.
        if let Some(focus) = ed.main_highlight() {
            match focus {
                // Mission 81: exactly one indicator, inside the focused control's own hitbox: the centre field (keyboard
                // focus or pointer on the centre) OR the arrow under the pointer OR a bottom button.
                Focus::Field(i) => {
                    let r = field_focus_rect(l, i);
                    round_fill(&mut self.verts, r, 5.0, accent(40), accent(60));
                    ring(&mut self.verts, r, 5.0);
                }
                Focus::Arrow(i, right) => {
                    ring(&mut self.verts, arrow_focus_rect(l, i, right), 7.0);
                }
                Focus::Nunchuk => {
                    if let Some(r) = l.nunchuk_button {
                        button_focus(&mut self.verts, r, col);
                    }
                }
                Focus::PopButton(i) => {
                    if let Some(&r) = l.popup_buttons.get(i) {
                        button_focus(&mut self.verts, r, col);
                    }
                }
                f => {
                    let r = match f {
                        Focus::Back => l.back,
                        Focus::Reset => l.reset,
                        _ => l.save,
                    };
                    let rad = r.h / 2.0 - 2.0;
                    round_ring(&mut self.verts, r.inset(2.0, 2.0), rad, 0.0, 7.0, accent(190), accent(0));
                    round_ring(&mut self.verts, r.inset(2.0, 2.0), rad, 3.0, 0.0, accent(255), accent(255));
                }
            }
        }
        self.flush_verts(dev);
        // 3. the values: right-hand fields and the synchronised callouts (same binding; Mission 83: compact callout
        // names fitted by their real ink size into the artwork's white box)
        for i in 0..l.rows.len() {
            let row = l.rows[i];
            let s = field_display(ed, i);
            let c = if ed.slots[i] == Slot::Home { [110, 114, 124] } else { row.field.color };
            self.text_in(dev, &s, 0, row.field.rect, row.field.align, c);
            if let (Some(cf), Some(t)) = (row.callout, callout_text(ed, i)) {
                // Mission 86: the Classic HOME callout (RSV) is grey like its "Reserved" field.
                let cc = if ed.slots[i] == Slot::Home { [110, 114, 124] } else { cf.color };
                self.callout_at(dev, l.kind, &t.text, t.font, t.x, t.y, cc);
            }
        }
        // 3b. Mission 82: the Nunchuk callouts (the pop-up's values) and the Nunchuk Mapping button's label
        for (i, cf) in l.nunchuk_callouts.iter().enumerate() {
            if let Some(t) = nunchuk_callout_text(ed, i) {
                self.callout_at(dev, l.kind, &t.text, t.font, t.x, t.y, cf.color);
            }
        }
        if let Some(r) = l.nunchuk_button {
            self.button_label(dev, NUNCHUK_BUTTON_LABEL, r);
        }
        // Mission 86: both buttons in ONE font (the largest that fits both labels), so they match.
        let font = classic_button_font(l);
        for (i, &r) in l.popup_buttons.iter().enumerate() {
            let text = CLASSIC_BUTTON_LABELS[i.min(1)];
            let (x, y) = button_label_pos(text, font, r);
            self.text_at(dev, text, font, x, y, BUTTON_TEXT);
        }
        // 3c. Mission 84: the illustration magnifier (Vertical, pointer over the panel only; never over a control).
        let lens = ed.lens();
        if let Some(lens) = lens {
            self.draw_lens(dev, ed, &lens);
        }
        // 4. Mission 81: no permanent help line (it fell below the artwork's border) and no title (it covered the
        // SWFii logo). A note (HOME reserved, defaults restored, save failed) is a short toast inside the artwork,
        // clear of the border and of Back / Reset / Save.
        if let (Some(n), Modal::None) = (&ed.note, &ed.modal) {
            self.draw_toast(dev, n, toast_rect(l), col);
        }
        // 5. modal panels drawn on top (opaque, readable; never under the artwork). Mission 82: the Nunchuk pop-up over a
        // dimmed main screen (also under a full list opened from it). The 640-wide panels are centred on an 854 canvas.
        match &ed.modal {
            Modal::Nunchuk(_) => self.draw_popup(dev, ed, ed.popup_highlight(), col),
            Modal::List(m) if m.popup => self.draw_popup(dev, ed, None, col),
            _ => {}
        }
        self.shift = content_dx(l);
        match &ed.modal {
            Modal::List(m) => self.draw_list(dev, ed, m, col),
            Modal::Unsaved(sel) => self.draw_unsaved(dev, *sel, col, ed),
            Modal::None | Modal::Nunchuk(_) => {}
        }
        self.shift = 0.0;
        // 6. pointer (same arrow as the browser), logical pixels
        if let (Some((x, y)), None) = (ed.pointer, lens) {
            let (lx, ly) = self.view.to_logical(x, y);
            let v = |dx: f32, dy: f32, c: [u8; 4]| GxVertex { x: dx, y: dy, rgba: c };
            let (k, w) = ([0, 0, 0, 255], [255, 255, 255, 255]);
            let verts = [v(-1., -2., k), v(15., 13., k), v(-1., 20., k), v(1., 2., w), v(11., 12., w), v(1., 16., w)];
            let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, lx, ly]);
            p.blend = blend::NORMAL;
            dev.draw(&p, Verts::Direct(&verts));
        }
    }

    /// Mission 84: true when design pixels are squeezed into the EFB (16:9 Wii: 854 logical -> 640 EFB columns) at
    /// scale 1; then Vertical callout text is resampled to EFB columns and placed on whole EFB pixels.
    pub fn efb_text(&self) -> bool {
        self.efb_text_enabled && (self.psx - 1.0).abs() > 1e-4 && self.view.s == 1.0
    }
    /// Mission 84: a callout label: Vertical callouts on a squeezed EFB go through the EFB-aligned path; everything
    /// else exactly as in M83.
    fn callout_at<D: GxDevice>(&mut self, dev: &mut D, kind: MapKind, s: &str, font: u8, x: f32, y: f32, color: [u8; 3]) {
        if matches!(kind, MapKind::Vertical | MapKind::Classic) && self.efb_text() {
            self.text_efb(dev, s, font, x, y, color);
        } else {
            self.text_at(dev, s, font, x, y, color);
        }
    }
    /// Mission 84: a label resampled to EFB columns, drawn 1:1 on whole EFB pixels (nearest sampling: texel k is EFB
    /// pixel k exactly). `x` is the design x of the unsqueezed texture's left edge.
    fn text_efb<D: GxDevice>(&mut self, dev: &mut D, s: &str, font: u8, x: f32, y: f32, color: [u8; 3]) {
        if s.is_empty() {
            return;
        }
        let Some(i) = self.label_sq(dev, s, font, true) else { return };
        let (tex, phase) = (&self.labels[i].tex, self.labels[i].phase);
        let psx = self.psx;
        // the label's first source pixel sits `phase` into the texture; the texture starts on the EFB column boundary
        // nearest to where that puts it (the label moves by at most half an EFB pixel)
        let lx = self.view.ox + x - phase + self.shift;
        let x0 = (lx * psx).round() / psx - self.view.ox - self.shift; // design x of an EFB column boundary
        let (w, h) = (tex.w as f32 / psx, tex.h as f32);
        let mut p = self.params();
        p.blend = blend::PREMULTIPLIED;
        p.tex = tex.data.as_ptr();
        p.tex_w = tex.w as u16;
        p.tex_h = tex.h as u16;
        p.linear = 0;
        p.mul = [color[0] as i16, color[1] as i16, color[2] as i16, 255];
        p.tm = [1.0 / w, 0.0, -x0 / w, 0.0, 1.0 / h, -y / h];
        let c = [255; 4];
        let v = |x, y| GxVertex { x, y, rgba: c };
        let q = [v(x0, y), v(x0 + w, y), v(x0 + w, y + h), v(x0, y), v(x0 + w, y + h), v(x0, y + h)];
        dev.draw(&p, Verts::Direct(&q));
    }
    /// Mission 84: the lens text font at this zoom (worked out once per zoom over every callout box and label).
    fn lens_font_for(&mut self, ed: &MapEditor, zoom: f32) -> u8 {
        if let Some((z, f)) = self.lens_font {
            if z == zoom.to_bits() {
                return f;
            }
        }
        let n = ed.layout.rows.len() + ed.layout.nunchuk_callouts.len();
        let boxes: Vec<Rect> = (0..n).filter(|&i| i >= ed.layout.rows.len() || ed.layout.rows[i].callout.is_some()).filter_map(|i| ed.callout_rect(i)).collect();
        let f = lens_font(&boxes, zoom);
        self.lens_font = Some((zoom.to_bits(), f));
        f
    }
    /// Mission 84: the magnifier. 1. a circle written into the depth "stencil" (level 1, no colour); 2. the ORIGINAL
    /// artwork texture sampled directly at the zoom with bilinear filtering, only where the stencil is 1 (a GPU texture
    /// read: no framebuffer copy, no new texture, no CPU resampling); 3. every callout whose magnified box reaches the
    /// glass, redrawn at the larger size in a smooth font (the same canonical label; the normal small text is covered by
    /// the opaque magnified artwork, so nothing is drawn twice), also only inside the stencil; 4. the stencil reset to
    /// level 0 (the frame's cleared state); 5. the rim. Every draw sets its full GX state (z mode, filter, blend,
    /// texture), so nothing carries over to later menu draws or to gameplay.
    fn draw_lens<D: GxDevice>(&mut self, dev: &mut D, ed: &MapEditor, lens: &Lens) {
        self.flush_verts(dev);
        let c = lens.center;
        // 1. mask
        let mut mask = std::mem::take(&mut self.lens_mask);
        mask.clear();
        circle_fan(&mut mask, &self.unit, c, lens.glass + 0.5);
        let mut p = self.params();
        p.zmode = zmode::WRITE;
        p.zlevel = 1;
        p.color_write = 0;
        dev.draw(&p, Verts::Direct(&mask));
        // 2. magnified artwork: design point s = source + (q - center) / zoom, texture coordinate s / size
        self.zclip = true;
        let g = lens.glass + 1.0;
        let quad = Rect::new(c.0 - g, c.1 - g, 2.0 * g, 2.0 * g);
        match &self.bg {
            Some(bg) => {
                let (tw, th, z) = (bg.w as f32, bg.h as f32, lens.zoom);
                let mut p = self.params();
                p.blend = blend::PREMULTIPLIED;
                p.tex = bg.data.as_ptr();
                p.tex_w = bg.w as u16;
                p.tex_h = bg.h as u16;
                p.linear = 1;
                p.tm = [1.0 / (z * tw), 0.0, (lens.source.0 - c.0 / z) / tw, 0.0, 1.0 / (z * th), (lens.source.1 - c.1 / z) / th];
                let col = [255; 4];
                let v = |x, y| GxVertex { x, y, rgba: col };
                let (x0, y0, x1, y1) = (quad.x, quad.y, quad.right(), quad.bottom());
                dev.draw(&p, Verts::Direct(&[v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y0), v(x1, y1), v(x0, y1)]));
            }
            None => {
                push_rect(&mut self.verts, quad, [236, 238, 242, 255]);
                self.flush_verts(dev);
            }
        }
        // 3. the callouts in the glass, redrawn large (same canonical labels, live values)
        let font = self.lens_font_for(ed, lens.zoom);
        let l = &ed.layout;
        let n = l.rows.len() + l.nunchuk_callouts.len();
        for i in 0..n {
            // only callouts whose magnified box reaches the glass (no work for the rest)
            let Some(bx) = ed.callout_rect(i) else { continue };
            let mb = lens.rect_to_lens(bx);
            if mb.right() < quad.x || mb.x > quad.right() || mb.bottom() < quad.y || mb.y > quad.bottom() {
                continue;
            }
            let (t, color) = if i < l.rows.len() {
                match (l.rows[i].callout, callout_text(ed, i)) {
                    (Some(cf), Some(t)) => (t, cf.color),
                    _ => continue,
                }
            } else {
                match nunchuk_callout_text(ed, i - l.rows.len()) {
                    Some(t) => (t, l.nunchuk_callouts[i - l.rows.len()].color),
                    None => continue,
                }
            };
            let Some((x, y)) = lens_text_pos(&t.text, font, mb) else { continue };
            if self.efb_text() {
                self.text_efb(dev, &t.text, font, x, y, color);
            } else {
                self.text_at(dev, &t.text, font, x, y, color);
            }
        }
        self.zclip = false;
        // 4. stencil back to level 0
        let mut p = self.params();
        p.zmode = zmode::WRITE;
        p.zlevel = 0;
        p.color_write = 0;
        dev.draw(&p, Verts::Direct(&mask));
        self.lens_mask = mask;
        // 5. rim
        lens_rim(&mut self.verts, &self.unit, c, lens.radius);
        self.flush_verts(dev);
    }

    fn draw_toast<D: GxDevice>(&mut self, dev: &mut D, note: &str, t: Rect, col: [u8; 3]) {
        round_fill(&mut self.verts, t, 10.0, [26, 26, 30, 240], [12, 12, 14, 240]);
        // Outline drawn inward: nothing outside the toast rectangle.
        round_ring(&mut self.verts, t, 10.0, 2.0, 0.0, [col[0], col[1], col[2], 255], [col[0], col[1], col[2], 255]);
        self.flush_verts(dev);
        let lines = toast_lines(note);
        let h = 20.0;
        let top = t.y + (t.h - h * lines.len() as f32) / 2.0;
        for (k, line) in lines.iter().enumerate() {
            let r = Rect::new(t.x + 8.0, top + h * k as f32, t.w - 16.0, h);
            self.text_in(dev, line, 2, r, 1, [255, 214, 120]);
        }
    }

    /// Mission 82: the Nunchuk pop-up: dark translucent backdrop over the whole main screen, the user's transparent
    /// artwork scaled uniformly (PopupView), one focus indicator, the Done button, the six values. Every position goes
    /// through the same PopupView as the hit test.
    fn draw_popup<D: GxDevice>(&mut self, dev: &mut D, ed: &MapEditor, focus: Option<PopFocus>, col: [u8; 3]) {
        let (Some(p), Some(v)) = (ed.popup.as_ref(), ed.popup_view) else { return };
        let (cw, ch) = (self.canvas.0 as f32, self.canvas.1 as f32);
        push_rect(&mut self.verts, Rect::new(-cw, -ch, 3.0 * cw, 3.0 * ch), [0, 0, 0, 150]);
        let bounds = v.bounds(p.size);
        let art = self.popups.iter().position(|(k, _)| *k == p.kind);
        if art.is_none() {
            // No artwork (missing or no memory): a plain panel with the row names, same geometry.
            round_fill(&mut self.verts, bounds.inset(4.0, 4.0), 14.0, [236, 238, 242, 255], [206, 210, 218, 255]);
        }
        self.flush_verts(dev);
        if let Some(i) = art {
            self.textured_rect(dev, &self.popups[i].1, bounds);
        } else {
            for (i, r) in p.rows.iter().enumerate() {
                let lr = v.rect(Rect::new(40.0, r.field.rect.y, r.left.x - 50.0, r.field.rect.h));
                self.text_in(dev, p.kind.labels()[i], 2, lr, 0, BUTTON_TEXT);
            }
        }
        let accent = |a: u8| [col[0], col[1], col[2], a];
        match focus {
            Some(PopFocus::Field(i)) => {
                let r = v.rect(p.rows[i].select).inset(-2.0, -2.0);
                let rad = (r.h / 2.0).min(14.0);
                round_fill(&mut self.verts, r, rad, accent(40), accent(60));
                round_ring(&mut self.verts, r, rad, 0.0, 4.0, accent(170), accent(0));
                round_ring(&mut self.verts, r, rad, 2.0, 0.0, accent(255), accent(255));
            }
            Some(PopFocus::Arrow(i, right)) => {
                let a = if right { p.rows[i].right } else { p.rows[i].left };
                let r = v.rect(a).inset(-2.0, -2.0);
                let rad = r.h.min(r.w) / 2.0;
                round_ring(&mut self.verts, r, rad, 0.0, 4.0, accent(170), accent(0));
                round_ring(&mut self.verts, r, rad, 2.0, 0.0, accent(255), accent(255));
            }
            _ => {}
        }
        let done = v.rect(p.done);
        self.flush_verts(dev);
        // Mission 86: the Analog / Shoulder artwork has its own Done button: only the focus glow is added (never a
        // second button over it). Without the artwork (or for the Nunchuk pop-up) SWFii draws the silver capsule.
        let own_done = !(p.kind.done_in_art() && art.is_some());
        if own_done {
            self.draw_button(dev, done);
        }
        if focus == Some(PopFocus::Done) {
            button_focus(&mut self.verts, done, col);
        }
        self.flush_verts(dev);
        for (i, r) in p.rows.iter().enumerate() {
            if let Some(t) = popup_field_display(ed, i) {
                let fr = v.rect(r.field.rect);
                self.text_in(dev, &t, popup_value_font_for(p.kind, fr), fr, r.field.align, r.field.color);
            }
        }
        if own_done {
            self.button_label(dev, DONE_LABEL, done);
        }
    }

    fn panel(&mut self, r: Rect, col: [u8; 3]) {
        push_rect(&mut self.verts, Rect::new(-200.0, -200.0, 1040.0, 880.0), [0, 0, 0, 160]);
        round_fill(&mut self.verts, r, 14.0, [26, 26, 30, 252], [12, 12, 14, 252]);
        round_ring(&mut self.verts, r, 14.0, 0.0, 2.0, [col[0], col[1], col[2], 255], [col[0], col[1], col[2], 255]);
    }

    fn draw_list<D: GxDevice>(&mut self, dev: &mut D, ed: &MapEditor, m: &ListModal, col: [u8; 3]) {
        let sel_fill = |v: &mut Vec<GxVertex>, r: Rect, strong: bool| {
            let a = if strong { 255 } else { 120 };
            round_fill(v, r, 6.0, [col[0], col[1], col[2], if strong { 70 } else { 30 }], [col[0], col[1], col[2], if strong { 90 } else { 40 }]);
            round_ring(v, r, 6.0, 2.0, 0.0, [col[0], col[1], col[2], a], [col[0], col[1], col[2], a]);
        };
        self.panel(LIST_PANEL, col);
        // Mission 83: directional: the open category and the focused entry (strong in the focused column). Pointer: the
        // open category stays marked (weak), and only the entry / category under the pointer is highlighted.
        let pointer = ed.nav == Nav::Pointer;
        for c in 0..CATEGORIES.len() {
            let r = list_category_rect(c);
            if pointer && ed.hover == Hit::ModalCategory(c) {
                sel_fill(&mut self.verts, r, true);
            } else if c == m.cat {
                sel_fill(&mut self.verts, r, !pointer && !m.in_items);
            }
        }
        let items = list_items(m.cat, m.pointer);
        for k in 0..LIST_ROWS.min(items.len().saturating_sub(m.top)) {
            let r = list_item_rect(k);
            if pointer {
                if ed.hover == Hit::ModalItem(m.top + k) {
                    sel_fill(&mut self.verts, r, true);
                }
            } else if m.top + k == m.item {
                sel_fill(&mut self.verts, r, m.in_items);
            }
        }
        self.flush_verts(dev);
        let cur = value_names(ed.value(ed.list_slot(m))).0;
        let label = if m.popup { ed.pop_kind().labels()[m.row] } else { ed.layout.kind.row_labels()[m.row] };
        self.text_in(dev, &format!("Choose the input for {label}"), 3, Rect::new(LIST_PANEL.x, LIST_PANEL.y + 8.0, LIST_PANEL.w, 24.0), 1, LIGHT);
        self.text_in(dev, &super::ascii(&format!("Now: {cur}")), 2, Rect::new(LIST_PANEL.x, LIST_PANEL.y + 30.0, LIST_PANEL.w, 20.0), 1, GREY);
        for c in 0..CATEGORIES.len() {
            let r = list_category_rect(c);
            self.text_in(dev, list_category_name(c, m.pointer), 2, Rect::new(r.x + 10.0, r.y, r.w - 14.0, r.h), 0, LIGHT);
        }
        for k in 0..LIST_ROWS.min(items.len().saturating_sub(m.top)) {
            let r = list_item_rect(k);
            let name = super::ascii(&list_item_name(items[m.top + k]));
            self.text_in(dev, &name, 2, Rect::new(r.x + 10.0, r.y, r.w - 14.0, r.h), 0, LIGHT);
        }
        if m.top > 0 {
            self.text_in(dev, "^ more ^", 2, list_up_rect(), 1, GREY);
        }
        if m.top + LIST_ROWS < items.len() {
            self.text_in(dev, "v more v", 2, list_down_rect(), 1, GREY);
        }
        let help = "UP/DOWN: Move   LEFT/RIGHT: Column   A: Choose   B: Cancel";
        self.text_in(dev, help, 2, Rect::new(LIST_PANEL.x, LIST_PANEL.bottom() - 26.0, LIST_PANEL.w, 20.0), 1, GREY);
    }

    fn draw_unsaved<D: GxDevice>(&mut self, dev: &mut D, sel: usize, col: [u8; 3], ed: &MapEditor) {
        self.panel(UNSAVED_PANEL, col);
        for i in 0..3 {
            let r = unsaved_rect(i);
            // Mission 83: one highlight: the choice under the pointer (pointer mode) or the D-pad selection.
            let lit = match ed.nav {
                Nav::Pointer => ed.hover == Hit::ModalChoice(i),
                Nav::Directional => i == sel,
            };
            round_fill(&mut self.verts, r, 10.0, [60, 60, 66, 255], [30, 30, 34, 255]);
            if lit {
                round_ring(&mut self.verts, r, 10.0, 0.0, 5.0, [col[0], col[1], col[2], 180], [col[0], col[1], col[2], 0]);
                round_ring(&mut self.verts, r, 10.0, 3.0, 0.0, [col[0], col[1], col[2], 255], [col[0], col[1], col[2], 255]);
            }
        }
        self.flush_verts(dev);
        let p = UNSAVED_PANEL;
        self.text_in(dev, "Unsaved changes", 3, Rect::new(p.x, p.y + 16.0, p.w, 26.0), 1, LIGHT);
        self.text_in(dev, "Save your new button mappings for this game?", 2, Rect::new(p.x, p.y + 52.0, p.w, 20.0), 1, GREY);
        for (i, s) in UNSAVED_CHOICES.iter().enumerate() {
            self.text_in(dev, s, 2, unsaved_rect(i), 1, LIGHT);
        }
    }
}

#[cfg(test)]
#[path = "mapping_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "mapping_m82_tests.rs"]
mod m82_tests;
#[cfg(test)]
#[path = "mapping_m83_tests.rs"]
mod m83_tests;
#[cfg(test)]
#[path = "mapping_m84_tests.rs"]
mod m84_tests;

#[cfg(test)]
#[path = "mapping_m86_tests.rs"]
mod m86_tests;
#[cfg(test)]
#[path = "mapping_m87_tests.rs"]
mod m87_tests;
