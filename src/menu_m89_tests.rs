//! Mission 89: the pause menu's Player 2 rows (Add Player 2, Player 1 / Player 2 Controller Settings, Remove Player 2),
//! the Player 2 controller list and Player 2's saved mappings (real files), with a host that records what the Wii does.
use super::*;
use crate::gamepad::Binding;
use crate::player2::{self, Pick, Player2, Present2, PICKS};
use std::path::PathBuf;

struct Host {
    present: Present,
    present2: Present2,
    base: String,
    /// Player 1 saves (Save for This Game on Player 1's screen).
    p1_saves: Vec<Profile>,
    /// Every player2_changed call (None = removed).
    changes: Vec<Option<Player2>>,
    /// What the graphical screens were opened with: (player, choice, current profile).
    screens: Vec<(u8, Choice, Profile)>,
    /// What the next graphical screen returns as its Save.
    screen_result: Option<Profile>,
    auto: bool,
}
impl Host {
    fn new(case: &str) -> Self {
        let d = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out/m99-test-player2")).join(format!("{case}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self {
            present: Present { remote: true, gamecube: [true, true, false, false], ..Present::default() },
            present2: Present2 { remote: true, nunchuk: false, classic: false },
            base: d.join("game").to_string_lossy().into_owned(),
            p1_saves: vec![],
            changes: vec![],
            screens: vec![],
            screen_result: None,
            auto: true,
        }
    }
}
impl MenuHost for Host {
    fn present(&self) -> Present { self.present }
    fn audio_on(&self) -> bool { true }
    fn muted(&self) -> bool { false }
    fn toggle_mute(&mut self) {}
    fn right_first(&self) -> bool { false }
    fn toggle_stereo(&mut self) {}
    fn text_smoothing(&self) -> bool { false }
    fn toggle_text_smoothing(&mut self) {}
    fn edge_smoothing(&self) -> bool { false }
    fn toggle_edge_smoothing(&mut self) {}
    fn adaptive_resolution(&self) -> Option<bool> { None }
    fn toggle_adaptive_resolution(&mut self) {}
    fn hardware_aa(&self) -> Option<bool> { None }
    fn toggle_hardware_aa(&mut self) {}
    fn aa_preset(&self) -> Option<&'static str> { None }
    fn step_aa_preset(&mut self, _step: i32) {}
    fn auto_keyboard(&self) -> bool { self.auto }
    fn toggle_auto_keyboard(&mut self) { self.auto = !self.auto }
    fn cpu_compiled(&self) -> bool { false }
    fn cpu_on(&self) -> bool { false }
    fn toggle_cpu(&mut self) {}
    fn diag_lines(&mut self, _page: usize) -> Vec<String> { vec![] }
    fn save_profile(&mut self, p: &Profile) -> Result<(), String> {
        self.p1_saves.push(p.clone());
        gamepad::save_profile(&profile_path(&self.base, choice_of(p, &self.present)), p).map_err(|e| e.to_string())
    }
    fn default_profile(&self, _device: u8) -> Profile { Profile::default() }
    fn mapping_screen(&mut self, choice: Choice, current: &Profile, _defaults: &Profile) -> Result<Option<Profile>, String> {
        self.screens.push((1, choice, current.clone()));
        Ok(self.screen_result.take())
    }
    fn mapping_screen_p2(&mut self, choice: Choice, current: &Profile, _defaults: &Profile) -> Result<Option<Profile>, String> {
        self.screens.push((2, choice, current.clone()));
        Ok(self.screen_result.take())
    }
    fn present2(&self) -> Present2 { self.present2 }
    fn load_player2_profile(&self, choice: Choice) -> Option<Profile> { gamepad::load_profile(&player2::profile_path(&self.base, choice)) }
    fn last_player2(&self) -> Option<Pick> { player2::load_state(&self.base) }
    fn save_player2(&mut self, p2: &Player2) -> Result<(), String> {
        gamepad::save_profile(&player2::profile_path(&self.base, p2.pick.choice), &p2.profile).map_err(|e| e.to_string())?;
        player2::save_state(&self.base, p2.pick).map_err(|e| e.to_string())
    }
    fn player2_changed(&mut self, p2: Option<&Player2>) { self.changes.push(p2.cloned()); }
}

fn p1_gamecube() -> Profile {
    let mut p = Profile::default();
    apply_choice(&mut p, Choice::GameCube, &Present { gamecube: [true, true, false, false], ..Present::default() }, false, true);
    assert_eq!(p.device, 1, "Player 1 on GameCube port 1");
    p
}
fn pause(p1: Profile) -> PauseFlow {
    PauseFlow::new("Game", p1, false, None, None).with_player2(None)
}
fn press(f: &mut PauseFlow, h: &mut Host, b: u32) -> Handled {
    let r = f.handle(b, b, h);
    f.handle(0, 0, h);
    r
}
fn rows(f: &PauseFlow, h: &Host) -> Vec<String> {
    f.rows(h).into_iter().map(|r| r.1).collect()
}
fn select(f: &mut PauseFlow, h: &mut Host, starts: &str) {
    for _ in 0..40 {
        let sel = f.top().sel.min(f.rows(h).len().saturating_sub(1));
        if f.rows(h)[sel].1.starts_with(starts) {
            return;
        }
        press(f, h, bit::DOWN);
    }
    panic!("no row {starts}: {:?}", rows(f, h));
}
fn text(f: &PauseFlow, h: &Host) -> String {
    f.lines(h).iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("\n")
}
fn add_player2(f: &mut PauseFlow, h: &mut Host) {
    select(f, h, "Add Player 2");
    press(f, h, bit::A);
}

#[test]
fn m89_single_player_menu_is_unchanged_and_launch_has_no_player2() {
    let h = Host::new("single");
    // The launch / setup flows and the M88 pause menu construction: exactly the M88 rows.
    let m88 = PauseFlow::new("Game", p1_gamecube(), false, None, None);
    assert_eq!(rows(&m88, &h), ["Resume Game", "Controller Settings", "Display & Audio", "Diagnostics", "Restart Game", "Return to Game List", "Exit to Homebrew Channel"]);
    assert!(m88.player2.is_none());
    let setup = PauseFlow::setup("Game", p1_gamecube(), false);
    assert!(setup.player2.is_none());
    // The in-game pause menu: one extra row, Add Player 2, right after Controller Settings; Player 2 starts inactive.
    let f = pause(p1_gamecube());
    assert!(f.player2.is_none());
    assert_eq!(rows(&f, &h), ["Resume Game", "Controller Settings", "Add Player 2", "Display & Audio", "Diagnostics", "Restart Game", "Return to Game List", "Exit to Homebrew Channel"]);
}

#[test]
fn m89_add_player_2_choose_port_2_map_save_and_resume_without_touching_player_1() {
    let mut h = Host::new("add");
    let p1 = p1_gamecube();
    let mut f = pause(p1.clone());
    add_player2(&mut f, &mut h);
    // The Player 2 list: every physical controller; Player 1's port marked; first choosable highlighted (Wii Remote 2).
    let t = text(&f, &h);
    assert!(t.starts_with("Add Player 2: choose a controller"), "{t}");
    assert!(t.contains("GameCube Controller (port 1)  (Player 1)"), "{t}");
    assert!(t.contains("GameCube Controller (port 2)\n") || t.contains("GameCube Controller (port 2)"), "{t}");
    assert!(t.contains("GameCube Controller (port 3)  (not connected)"), "{t}");
    assert!(t.contains("Wii Remote 2: Wii Pro Controller  (not connected)"), "{t}");
    // Player 1's own port cannot be chosen.
    while PICKS[match &f.top().screen { Screen::P2Picker(k) => k.sel, _ => unreachable!() }] != (Pick { choice: Choice::GameCube, slot: 1 }) {
        press(&mut f, &mut h, bit::DOWN);
    }
    press(&mut f, &mut h, bit::A);
    assert!(f.player2.is_none() && text(&f, &h).contains("is Player 1's controller"));
    // GameCube port 2.
    press(&mut f, &mut h, bit::DOWN);
    press(&mut f, &mut h, bit::A);
    let p2 = f.player2.clone().expect("Player 2 active");
    assert_eq!(p2.pick, Pick { choice: Choice::GameCube, slot: 2 });
    assert_eq!(p2.profile.device, 2);
    assert_eq!(h.changes.last().unwrap().as_ref().map(|q| q.pick.slot), Some(2), "the Wii hears about it at once (menu buttons)");
    let t = text(&f, &h);
    assert!(t.starts_with("Player 2 Controller Settings\nGameCube Controller (port 2)"), "{t}");
    assert!(t.contains("Player 2 added: GameCube Controller (port 2). Default mappings"), "{t}");
    assert!(!t.contains("On-Screen Keyboard"), "shared keyboard rows only on Player 1's screen: {t}");
    // Customize: the existing GameCube graphical screen, opened on Player 2's profile; its Save is Player 2's.
    let mut wasd = p2.profile.clone();
    for (i, k) in [26u8, 22, 4, 7].into_iter().enumerate() {
        wasd.map[10 + i] = Binding::key(k);
    }
    h.screen_result = Some(wasd.clone());
    select(&mut f, &mut h, "Customize Button Mappings");
    press(&mut f, &mut h, bit::A);
    let (who, choice, opened) = h.screens.last().cloned().unwrap();
    assert_eq!((who, choice, opened.device), (2, Choice::GameCube, 2));
    assert_eq!(f.player2.as_ref().unwrap().profile.map[10..14], wasd.map[10..14], "applied to Player 2");
    assert!(text(&f, &h).contains("Saved for this game (Player 2)."));
    assert!(h.p1_saves.is_empty(), "nothing written for Player 1");
    assert!(!std::path::Path::new(&profile_path(&h.base, Choice::GameCube)).exists(), "no Player 1 file created");
    assert_eq!(f.profile, p1, "Player 1's controls in effect unchanged");
    assert_eq!(player2::load_state(&h.base), Some(Pick { choice: Choice::GameCube, slot: 2 }));
    // Back to the main menu: two players' rows; Resume exits with Player 2 still active.
    press(&mut f, &mut h, bit::B);
    assert_eq!(rows(&f, &h), ["Resume Game", "Player 1 Controller Settings", "Player 2 Controller Settings", "Remove Player 2", "Display & Audio", "Diagnostics", "Restart Game", "Return to Game List", "Exit to Homebrew Channel"]);
    select(&mut f, &mut h, "Resume Game");
    assert!(matches!(press(&mut f, &mut h, bit::A), Handled::Exit(MenuExit::Resume)));
    assert!(f.player2.is_some());
}

#[test]
fn m89_player_1_settings_edit_player_1_and_player_2_settings_edit_player_2() {
    let mut h = Host::new("both");
    let mut f = pause(p1_gamecube());
    add_player2(&mut f, &mut h);
    press(&mut f, &mut h, bit::A); // first choosable: Wii Remote 2 (Vertical)
    assert_eq!(f.player2.as_ref().unwrap().pick, PICKS[0]);
    press(&mut f, &mut h, bit::B);
    select(&mut f, &mut h, "Player 1 Controller Settings");
    press(&mut f, &mut h, bit::A);
    assert!(text(&f, &h).starts_with("Player 1 Controller Settings"));
    h.screen_result = None;
    select(&mut f, &mut h, "Customize Button Mappings");
    press(&mut f, &mut h, bit::A);
    assert_eq!(h.screens.last().map(|s| (s.0, s.1, s.2.device)), Some((1, Choice::GameCube, 1)), "Player 1's screen and profile");
    press(&mut f, &mut h, bit::B);
    select(&mut f, &mut h, "Player 2 Controller Settings");
    press(&mut f, &mut h, bit::A);
    select(&mut f, &mut h, "Customize Button Mappings");
    press(&mut f, &mut h, bit::A);
    assert_eq!(h.screens.last().map(|s| (s.0, s.1, s.2.device)), Some((2, Choice::RemoteVertical, 0)), "Player 2's Wii Remote screen and profile");
    // Player 2's Nunchuk row follows Wii Remote 2 (no Nunchuk on it here: no stick rows), not Wii Remote 1.
    assert!(!rows(&f, &h).iter().any(|r| r.starts_with("Nunchuk stick")));
    h.present2.nunchuk = true;
    let r = rows(&f, &h);
    assert!(r.iter().any(|r| r.starts_with("Nunchuk stick")), "{r:?}");
    // Player 2's stick never becomes the pointer from this list (Disabled / Arrow keys / WASD only).
    select(&mut f, &mut h, "Nunchuk stick");
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..6 {
        press(&mut f, &mut h, bit::RIGHT);
        seen.insert(f.edit.sticks[0]);
    }
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), vec![0, 1, 2]);
}

#[test]
fn m89_remove_player_2_keeps_saved_mappings_and_re_adding_restores_them() {
    let mut h = Host::new("remove");
    let mut f = pause(p1_gamecube());
    add_player2(&mut f, &mut h);
    for _ in 0..4 {
        press(&mut f, &mut h, bit::DOWN); // Wii Remote 2 (V) -> (H) -> Pro (n/c) -> GC1 (P1) -> GC2
    }
    press(&mut f, &mut h, bit::A);
    assert_eq!(f.player2.as_ref().unwrap().pick.slot, 2);
    let mut custom = f.player2.as_ref().unwrap().profile.clone();
    custom.map[0] = Binding::key(29); // A = Z
    h.screen_result = Some(custom);
    select(&mut f, &mut h, "Customize Button Mappings");
    press(&mut f, &mut h, bit::A);
    press(&mut f, &mut h, bit::B);
    select(&mut f, &mut h, "Remove Player 2");
    assert!(matches!(press(&mut f, &mut h, bit::A), Handled::Redraw));
    assert!(f.player2.is_none());
    assert_eq!(h.changes.last(), Some(&None), "the Wii releases Player 2's inputs and menu mask");
    assert_eq!(rows(&f, &h)[1..3], ["Controller Settings".to_string(), "Add Player 2".to_string()], "single-player presentation");
    assert!(text(&f, &h).contains("Player 2 removed"));
    assert!(player2::profile_path(&h.base, Choice::GameCube).exists() && player2::state_path(&h.base).exists(), "saved files kept");
    // Add again: the saved controller is highlighted and its saved mappings are used.
    press(&mut f, &mut h, bit::A);
    match &f.top().screen {
        Screen::P2Picker(k) => assert_eq!(PICKS[k.sel], Pick { choice: Choice::GameCube, slot: 2 }),
        _ => panic!("picker expected"),
    }
    press(&mut f, &mut h, bit::A);
    assert_eq!(f.player2.as_ref().unwrap().profile.map[0], Binding::key(29));
    assert!(text(&f, &h).contains("Player 2's saved mappings for this game are in use."));
    // B on the list adds nobody.
    let mut g = pause(p1_gamecube());
    add_player2(&mut g, &mut h);
    press(&mut g, &mut h, bit::B);
    assert!(g.player2.is_none());
}

#[test]
fn m89_player_2_change_controller_and_restore_defaults_keep_its_own_slot() {
    let mut h = Host::new("change");
    h.present.gamecube = [true, true, true, false];
    let mut f = pause(p1_gamecube());
    add_player2(&mut f, &mut h);
    for _ in 0..4 {
        press(&mut f, &mut h, bit::DOWN);
    }
    press(&mut f, &mut h, bit::A);
    assert_eq!(f.player2.as_ref().unwrap().pick.slot, 2);
    select(&mut f, &mut h, "Change Controller: GameCube Controller (port 2)");
    press(&mut f, &mut h, bit::A);
    assert!(text(&f, &h).starts_with("Player 2: choose another controller"));
    press(&mut f, &mut h, bit::DOWN); // port 3
    press(&mut f, &mut h, bit::A);
    let p2 = f.player2.clone().unwrap();
    assert_eq!((p2.pick.slot, p2.profile.device), (3, 3));
    assert!(text(&f, &h).contains("Player 2 now uses GameCube Controller (port 3)."));
    select(&mut f, &mut h, "Restore Default Mappings");
    press(&mut f, &mut h, bit::A);
    assert_eq!(f.edit.device, 3, "defaults keep Player 2 on port 3");
    select(&mut f, &mut h, "Save for This Game");
    press(&mut f, &mut h, bit::A);
    assert_eq!(f.player2.as_ref().unwrap().profile.device, 3);
    assert_eq!(player2::load_state(&h.base), Some(Pick { choice: Choice::GameCube, slot: 3 }));
    assert!(h.p1_saves.is_empty());
}

#[test]
fn m89_player_1_on_the_usb_keyboard_keeps_wii_remote_1() {
    let mut h = Host::new("usb");
    h.present.usb_keyboard = true;
    let mut p1 = Profile::default();
    apply_choice(&mut p1, Choice::UsbKeyboard, &h.present, false, true);
    let mut f = pause(p1);
    add_player2(&mut f, &mut h);
    let t = text(&f, &h);
    assert!(t.contains("Wii Remote 1: Wiimote (Vertical)"), "{t}");
    while PICKS[match &f.top().screen { Screen::P2Picker(k) => k.sel, _ => unreachable!() }].slot != 0 {
        press(&mut f, &mut h, bit::DOWN);
    }
    press(&mut f, &mut h, bit::A);
    assert!(f.player2.is_none());
    assert!(text(&f, &h).contains("pointer and menu remote"));
}
