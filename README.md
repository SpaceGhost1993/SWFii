<img width="1536" height="1024" alt="logo transparent" src="https://github.com/user-attachments/assets/441abdbe-4f6a-417d-bfca-a107cae65bf9" />






# SWFii

**A Flash (SWF) player for the Nintendo Wii, built on the [Ruffle](https://ruffle.rs) Flash engine.**

SWFii runs as a Homebrew Channel app and plays Flash games and animations from an SD card or USB drive with Wii
Remotes, Nunchuks, Classic Controllers, GameCube controllers or a USB keyboard. It plays most ActionScript 1/2 (AVM1)
games and some ActionScript 3 (AVM2) games.

Current version: **beta 1.56** (played on a real Wii by the project owner). This is a beta: some games do not work yet (see
[Known limits](#known-limits)).

## Features

- Plays `.swf` files from `SD:/wiiflash/games/` (or `USB:/wiiflash/games/`): AVM1 games and many AVM2 games, sound
  (MP3, ADPCM, Nellymoser, AAC), filters, cacheAsBitmap, and Stage3D drawn by the Wii's GPU.
- Drawing on the Wii's GPU (GX) with anti-aliasing; 4:3 and 16:9 TVs; 50 and 60 Hz.
- Game list with themes (five colours included, add your own), preview pictures and menu music (your MP3s).
- Controllers: Wii Remote (pointer = mouse, upright or sideways), Wii Remote + Nunchuk, Classic Controller (Pro),
  GameCube controller, USB keyboard (with the Wii Remote as mouse). Every button can be remapped per game on picture
  mapping screens; an optional Player 2.
- Multi-file games: a game folder with levels, music and data files is recognised by itself (`swfii.txt` optional).
- Game saves (Flash SharedObjects) on the SD card; settings per game.
- Optional font for Chinese, Japanese and Korean text.
- Pause menu (HOME): Controller Settings, Add Player 2, Display & Audio, Diagnostics, Restart Game, Return to Game List.
- Developer Settings (game list > Settings > button 2): how SWFii returns to the list, graphics, performance and
  diagnostics options ([docs/DEVELOPER_SETTINGS.md](docs/DEVELOPER_SETTINGS.md)).
- Optional Wii and vWii System Menu channels by [cmyksoda](https://github.com/cmyksoda) that start SWFii directly (see
  [below](#optional-wii-and-vwii-forwarder-channels)).
- Built for the Wii's 88 MB of memory: on-demand loading of large game media from the SD card, a memory pressure
  controller and clean restarts between games.

## Screenshots

*(Screenshots will be added here.)*

## Quick installation

1. Download `SWFii-beta-1.56.zip` from the [Releases](../../releases) page.
2. Unzip it and copy its two folders, `apps` and `wiiflash`, to the root of your SD card (merge them with folders that
   are already there; do not delete anything).
3. Put your games (`.swf` files) in `SD:/wiiflash/games/`. Only use games you are allowed to copy.
4. Start **SWFii** from the Homebrew Channel.

Updating from an older SWFii: replace the files in `SD:/apps/SWFii/`. Your saves and settings in `SD:/wiiflash/` stay.
Copy `SD:/wiiflash/` to your computer first as a backup.

### Optional: Wii and vWii forwarder channels

[cmyksoda](https://github.com/cmyksoda) made two channels that start SWFii straight from the System Menu. They are separate
downloads on the [Releases](../../releases) page and are not needed: SWFii works the same from the Homebrew Channel.

- Install SWFii itself first: the channel only starts `SD:/apps/SWFii/boot.dol` (or `USB:/apps/SWFii/boot.dol`).
- **Wii:** use the `Forwarder - Wii` zip. **Wii U (vWii):** use the `Forwarder - vWii` zip. The two are **not
  interchangeable**; never install one on the other console.
- Install BootMii and/or Priiloader before you install any channel. Read `INSTALL-AND-SOURCE.txt` in the zip.

## Where things go

| What | Where |
|---|---|
| Games (`.swf`, or a folder per multi-file game) | `SD:/wiiflash/games/` |
| Menu music (MP3) | `SD:/wiiflash/music/` |
| Optional CJK font (one `.ttf`/`.otf`/`.ttc`, at most 12 MB, e.g. Noto Sans SC) | `SD:/wiiflash/fonts/` |
| Game saves | `SD:/wiiflash/saves/` (written by SWFii) |
| Controller settings per game | `SD:/wiiflash/config/controls/` |
| Game list, theme and music settings | `SD:/wiiflash/config/browser.txt` |
| Extra themes (PNG pairs) | `SD:/apps/SWFii/themes/` (see [docs/themes.md](docs/themes.md)) |
| Exports you start yourself | `SD:/export <n>.txt`, `SD:/SWFii_Diagnostic_Bundle.txt` |
| Automatic diagnostic files (off by default) | `SD:/wiiflash/diagnostics/`, `restart-log.txt`, `load-log.txt`, `folders-log.txt` |

## Multi-file games and swfii.txt

Copy the whole game folder, exactly as it came, into `SD:/wiiflash/games/`. A folder with one `.swf` at its top is one
game; a folder with several `.swf` files plus other game files is one game and SWFii asks once which file starts it; a
folder that holds only `.swf` files is a category (each one listed). A `swfii.txt` in the folder (`main = game.swf`,
`title = My Game`, `base_url = http://...`) is optional and always wins. Details:
[docs/multi-file-games.md](docs/multi-file-games.md).

## Controls

- **Game list:** point with the Wii Remote or use the D-pad / stick; A = choose, B = back. Settings is on the game list.
- **Starting a game:** choose your controller (Wiimote Vertical, Wiimote Horizontal, Wiimote & Nunchuck, Wii Pro
  Controller, GameCube Controller, USB Keyboard), then play with the default controls or change them first.
- **Pause menu:** HOME (Wii Remote / Classic Controller), Start + Z (GameCube controller).
- **Mouse:** the Wii Remote pointer is the Flash mouse; A is the left button.

Full list and the default mappings: [docs/controls.md](docs/controls.md).

## Known limits

- Some large games run out of the Wii's memory (for example Madness Premeditation, Bloons TD 5); SWFii then shows an
  "out of memory" screen.
- Stage3D (3D) games are drawn by the Wii's GPU and need a lot of memory and time. Run 3 can be played, but it is slow on
  a Wii.
- Super Mario 63 gets choppy in some places.
- Many ActionScript 3 games are incomplete or do not start (Ruffle does not support all of AVM2 yet).
- Flash plays at most 32 sounds at once; SWFii does the same.
- Heavy games can run slower than on a PC.
- Games that load parts from a web site need those files in their folder on the SD card; SWFii never goes online. The
  complete Plants vs Zombies gets to its main menu, but a level runs out of memory when the adventure starts.
- `SD:/wiiflash/cache/` holds large sounds and pictures of your games (at most 512 MB, at least 256 MB always left free;
  `media_cache_mib=<0..512>` in `SD:/wiiflash/config/browser.txt`). It is safe to delete; SWFii rebuilds it.

Almost every behaviour change since beta 1.16 can be switched off with an empty file on the SD card, for comparisons and bug
hunting: [docs/rollback-switches.md](docs/rollback-switches.md).

## Reporting a bug

Please open an issue with the [bug report template](../../issues/new?template=bug_report.md): the game, what you did,
what happened, your SWFii version, and a diagnostic bundle: HOME > Diagnostics > Export Diagnostic Bundle, or in the game
list Settings > button 2 (Developer Settings) > Export Diagnostic Bundle. It copies SWFii's logs and exports into one text
file, `SD:/SWFii_Diagnostic_Bundle.txt`. For a crash you can repeat, first turn on Developer Settings > Diagnostics >
"Automatic diagnostics". A photo of an error screen helps a lot. If the screen stays black, wait 60 seconds before switching
the Wii off.

## Compiling

Short version (Windows; full instructions, versions and expected output in [docs/building.md](docs/building.md)):

1. Install **rustup** and the toolchain
   `rustup toolchain install nightly-2026-11-01-x86_64-pc-windows-gnu --profile minimal --component rust-src`
   (rustc 1.101.0-nightly f9ceb4a4d 2026-10-31);
   **devkitPro** with devkitPPC r50 and **libogc 3.1.0** (group "Wii development", in `C:\devkitPro`);
   **Python 3.12+**; **Java 8+** on PATH; **Git**.
2. In this folder (PowerShell):

   ```powershell
   $env:WIIFLASH_VARIANT = 'public'
   python build.py release --lib -j4
   python link.py
   python package.py
   python tools\thread_guard_m156.py out\public\memory-player.elf --src . --lto
   ```

3. Result: `out\public\boot.dol` and a ready SD layout in `out\sd-public\` (`apps\SWFii\`, `wiiflash\`).
   `link.py` must print `VERSION CHECK PASSED: SWFii beta 1.56 build #<stamp>` and the IRQ checks `PASSED`; the thread guard `PASS`.
   `python tools\make_release_package.py` then makes the release zip in `out\release\`.

The first build downloads the crates in `Cargo.lock` from crates.io and GitHub and takes 30-60 minutes.

## Credits

- [Ruffle](https://github.com/ruffle-rs/ruffle): the Flash engine SWFii is built on (MIT OR Apache-2.0). SWFii uses a
  modified copy of Ruffle 7a5f3a15 ([third_party/ruffle/UPSTREAM.md](third_party/ruffle/UPSTREAM.md)).
- [devkitPro](https://devkitpro.org): devkitPPC, libogc, libfat, wiiuse, libwiikeyboard (linked into `boot.dol`; their
  notices are in `licenses/WII-LIBRARIES-NOTICES.txt`).
- [The Rust project](https://www.rust-lang.org): the compiler and standard library (SWFii adds a Wii port of `std`).
- [Symphonia](https://github.com/pdeljanov/Symphonia) (MP3/AAC decoding), gc-arena, jpeg-decoder, regress, libc and the
  other crates listed in `licenses/THIRD-PARTY-NOTICES.txt`.
- Noto Sans (built-in font, SIL Open Font License) via Ruffle.
- The Homebrew Channel, for running homebrew on the Wii.
- **[cmyksoda](https://github.com/cmyksoda)**: the official Wii and vWii System Menu forwarder channels for SWFii, and
  Exit-to-HBC technical guidance. The channels' source is in [forwarder/](forwarder/) under its own licence (GNU GPL v3 or
  later; see [forwarder/FORWARDER_CREDITS.txt](forwarder/FORWARDER_CREDITS.txt) for everyone whose work it builds on); it
  is not part of `boot.dol`.
- BenoitAdam, for the R key on button 1 of the Wii Remote, and everyone who tests SWFii and reports problems.

## Licence

SWFii's own code is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE)), or
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option, the same as Ruffle. SWFii's artwork (the game-list themes, the button-mapping pictures, the
HBC icon and the logo in `assets/themes`, `assets/mapping`, `assets/branding`) was made for SWFii and is licensed the
same way (MIT OR Apache-2.0). The `forwarder/` folder is the exception: it is a separate project (the System Menu
forwarder channels by cmyksoda) under the GNU General Public License v3 or later, built separately and never linked into
SWFii; the game art and music in it belong to their owners (see its credits).

Third-party code keeps its own licence: Ruffle (MIT OR Apache-2.0) in `third_party/ruffle`, the modified crates in
`third_party/*` (each with its licence file and `SWFII-CHANGES.md`; symphonia-core and symphonia-bundle-mp3 are MPL-2.0
and their complete modified source is in this repository and in every release package), the Noto Sans font (SIL OFL 1.1). The full notices are in
[licenses/](licenses/): `THIRD-PARTY-NOTICES.txt`, `WII-LIBRARIES-NOTICES.txt`, `FONT-LICENSE-NotoSans-OFL.txt`,
`AUDIO-THIRD-PARTY.txt`.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in SWFii by you, as
defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

SWFii is not affiliated with Nintendo or Adobe. Flash is a trademark of Adobe; Wii is a trademark of Nintendo.
