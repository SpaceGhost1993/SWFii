# Changelog

All notable changes to SWFii, newest first (from `wiiflash/CHANGES.txt` of the release packages).
Rollback switches named here are empty files in `SD:/wiiflash/`; see [docs/rollback-switches.md](docs/rollback-switches.md).

## beta 1.18

- New: game folders without a swfii.txt. A folder in SD:/wiiflash/games/ is now listed by itself:
  - one .swf in it (with or without other files) = one game;
  - several .swf files plus other game files = one game; the first time you start it, SWFii asks which file starts the game and remembers the answer (change it later with "Change start file" in the controller list);
  - only .swf files = a category: each .swf is listed as its own game;
  - a folder that only holds one other folder is looked through.

  A swfii.txt still decides when it is there. An empty SD:/wiiflash/m118-autofolders-off.txt = beta 1.17 rules.
- Package: an empty wiiflash/fonts/ folder for the optional Chinese/Japanese/Korean font (no font is included).
- Memory: large sounds and pictures inside a game file stay on the SD card (SD:/wiiflash/cache/, made at the first start of the game, checked each time) and are read when the game uses them; pictures that a game copies but never changes are no longer kept twice. Switches m118-media-ondemand-off.txt and m118-bitmapdata-off.txt.
- Memory: some games create thousands of unused functions every frame (obfuscated code); SWFii skips those. Switch m118-deadfunc-off.txt.
- New: Stage3D (3D) games are drawn by the Wii's graphics chip instead of the main processor. Switch m118-stage3d-gx-off.txt (the beta 1.17 way). Some effects are approximated (listed in [docs/rollback-switches.md](docs/rollback-switches.md)).
- Fixed (Wii only): regular expressions in ActionScript 3 could report matches up to 3 characters off; 3D models uploaded with uploadFromVector were read in the wrong byte order; long start-up scripts were stopped after 15 seconds (now 120 seconds, because the Wii is much slower than a computer). Switches m118-regex-off.txt, m118-script-time-off.txt.
- Changed (Wii only): the order of an object's properties in "for..in" loops is now the same as Ruffle on a computer. Switch m118-hashorder-off.txt.
- Known: Run 3 starts and its main menu works, but starting a level runs out of memory on the Wii (the level needs about 40 MB more than the menu on a computer). Plants vs Zombies (all its files) still runs out of memory while it loads its music.
- An empty SD:/wiiflash/m118-off.txt turns off every change of this version (for comparisons).

## beta 1.17

- New: multi-file games. A game folder with a swfii.txt (main = the start file) is one entry in the game list, and the game can load its other files (levels, music, pictures, text) from its folder, also when it asks for them with a web address. See "Multi-file games" in README.txt. Folders without swfii.txt and single .swf files work as before.
- Fixed: Cut the Rope (4399 version) stayed on a green screen since beta 1.16 (a game packed inside another .swf could not find its own classes). It now starts.
- New: optional font for Chinese, Japanese and Korean text that a game shows in a computer font: one .ttf/.otf/.ttc in SD:/wiiflash/fonts/ (not included; see README.txt). An empty SD:/wiiflash/m117-font-off.txt turns this off.
- New: with the USB Keyboard, the Wii Remote pointer works as the mouse (A = left button, B = right button, HOME = pause menu). An empty SD:/wiiflash/m117-kbd-pointer-off.txt turns this off. Saved keyboard settings are kept.
- Changed: SWFii starts with a black screen until the game list appears (no start-up text). Error screens (no SD card, out of memory, errors) still show their text. An empty SD:/wiiflash/m117-show-boot-text.txt brings the start-up text back.
- Known: Plants vs Zombies files that are only the small start file stay white: the game's other files are needed (see README.txt, Known limits).
- An empty SD:/wiiflash/m117-off.txt turns off every change of this version (for comparisons).

## beta 1.16.2

- Changed: "Return to Game List" now shows only a black screen until the game list appears (the start-up text no longer flashes on screen). Text is still shown when something goes wrong (out-of-memory or error screens, and the "Graphics did not start" message). An empty file SD:/wiiflash/m1162-show-restart-text.txt brings the text back.
- Fixed: the game-list scrollbar handle sat slightly left of the centre of its track; it is now centred in every theme and in both 4:3 and 16:9.
- Package: README.txt and CHANGES.txt are now in the wiiflash folder; the package holds only "apps" and "wiiflash".

## beta 1.16.1

- Fixed: after "Return to Game List" SWFii could stay on the white start-up text with the menu music playing and no button working (reported on a real Wii after Super Mario 63). SWFii now stops the graphics hardware fully before it restarts itself, resets it when it starts again, and no longer waits forever for the graphics chip or the TV signal.
- New: a safety check after every restart. If the game list does not appear within about 5 seconds, SWFii restarts once more by itself; if that does not help either, it shows "Graphics did not start. Press HOME to return to the Homebrew Channel." instead of hanging.
- New: SWFii writes each step of a restart to SD:/wiiflash/restart-log.txt (useful for bug reports).
- Fixed: the start-up screen showed an old version ("SWFii v1.00 (Mission 100)"); every version text now comes from one place and shows "SWFii beta 1.16.1".
- Package: README.txt (install, controls, where games and music go, how to report a bug), this file, and an empty SD:/wiiflash/music/ folder for menu music.

## beta 1.16

- Switching games ("Return to Game List") restarts SWFii cleanly, so every game starts with the memory of a fresh start; saves are kept.
- Fixed: the Super Mario 63 title demo ran out of memory after a few minutes.
- Less memory use in large ActionScript 3 games.

## Earlier development

SWFii (internally "WiiFlash") was developed in numbered missions before the first public beta (1.16). Their history is
not part of this changelog.
