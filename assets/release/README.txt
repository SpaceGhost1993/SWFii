SWFii @SWFII_VERSION@
===============

What SWFii is
-------------
SWFii is a Flash (SWF) player for the Nintendo Wii. It runs as a Homebrew Channel app and plays Flash games and
animations from your SD card (or USB drive) with Wii Remotes, Classic Controllers, GameCube controllers or a USB
keyboard. It is built on the Ruffle Flash engine. It plays most ActionScript 1/2 (AVM1) games and some ActionScript 3
(AVM2) games. This is a beta: some games do not work yet (see "Known limits").

Install
-------
1. Copy the "apps" and "wiiflash" folders from this package to the root of your SD card. Merge them with folders that
   are already there; do not delete anything. If you have an older SWFii, replace the files in SD:/apps/SWFii/.
2. Put the SD card in the Wii and start SWFii from the Homebrew Channel.

SWFii keeps your saves and settings in SD:/wiiflash/ (see below). Updating SWFii does not need any change there.
This README.txt and CHANGES.txt are in the wiiflash folder of the package (SD:/wiiflash/ after copying). SWFii does
not read them, and you may delete them from the SD card.

Where games go
--------------
Put your .swf files in SD:/wiiflash/games/. On a USB drive, use USB:/wiiflash/games/. SWFii lists every .swf file
there in its game list. A game made of several files goes in its own folder (see "Multi-file games"). Only use games
you are allowed to copy.

Multi-file games
----------------
Some games are more than one .swf file: a small main file that loads levels, music, pictures or text files from the
folder it is in. Just copy the whole game folder, with all its files and sub-folders exactly as they came, into
SD:/wiiflash/games/. SWFii recognises it by itself:

  SD:/wiiflash/games/My Game/
      game.swf
      levels/level1.swf
      music/theme.mp3

- A folder with ONE .swf file at its top: one entry in the game list, named after the folder. Files in its
  sub-folders (levels/level1.swf above) are never listed separately.
- A folder with SEVERAL .swf files at its top and other game files (sub-folders, music, text files): one entry. If
  exactly one of the .swf files is not loaded by another one (the others are its parts, for example music.swf or
  level files), SWFii starts that one (new in beta 1.32). Otherwise, the first time you start it, SWFii asks "Which
  file starts the game?". Your choice is remembered. To change the start file later, choose "Change start file" at
  the bottom of the controller list that appears when you start that game (this row is only there for such folders).
- A folder that holds ONLY .swf files (for example a folder of your favourite games): every .swf is listed as its own
  game. Beta 1.32: .swf files that another .swf of the folder loads are parts of a game and are not listed; when
  only one .swf is left, the folder is one game started from it.
- A folder that only holds one other folder (as a zip file often unpacks), perhaps with a readme, web page or
  pictures beside it, is looked through (up to three folders deep since beta 1.32).
- A preview picture can be preview.png (or .jpg) in the folder.

You only need a swfii.txt file in the folder for a nicer title or for games that check which web site they run on
(plain text, one setting per line, lines starting with # are comments):

  main = game.swf
  title = My Game
  base_url = http://www.example.com/games/mygame/

- main = the file SWFii starts (a path inside the folder, for example main = bin/game.swf).
- title = the name shown in the game list (otherwise the folder name).
- base_url = (only for games that check which web site they run on: SWFii then reports this address to the game.
  SWFii never goes on the internet.) Some downloaded games refuse to run from a memory card (they show "this site
  does not have the rights to host this game", or stay on their loading screen): such a game is site-locked, and
  base_url may let it start. Put the game in its own folder with a swfii.txt like the example above.
A swfii.txt always wins over the automatic rules; if it is wrong (for example the main file is missing), the automatic
rules are used (the reason is in SD:/wiiflash/folders-log.txt when automatic diagnostics are on).

Saves and controller settings work as for any other game (they belong to the file that starts the game). When the game
asks for a file, SWFii looks in the game's folder: a web address (http://...) is mapped to the file of the same name
and path in the folder, and upper/lower case does not matter. When "Automatic diagnostics" is on (Developer Settings >
Diagnostics; off by default), SWFii writes what it looked for to SD:/wiiflash/load-log.txt (one line per file), and how it
sorted your folders (and why a folder is not listed) to SD:/wiiflash/folders-log.txt.

Fonts for Chinese, Japanese and Korean text (optional)
------------------------------------------------------
Some games show text in a font of the computer instead of their own (for example the Chinese buttons of a Cut the
Rope version). SWFii's built-in font only has Latin letters, so that text is missing. To show it, put ONE font file
(.ttf, .otf or .ttc, at most 12 MB) in SD:/wiiflash/fonts/. SWFii reads it only when a game shows text that its
built-in font cannot draw. It uses memory while that game runs (about the size of the file), so pick a small font.
A free font you may copy: Noto Sans SC (Simplified Chinese; also covers most Japanese kanji), Noto Sans TC, Noto
Sans JP or Noto Sans KR from https://fonts.google.com/noto (SIL Open Font License). SWFii does not include such a font.
The empty folder SD:/wiiflash/fonts/ is in this package: Chinese/Japanese/Korean games with blank text: put one font
file such as Noto Sans SC (free, fonts.google.com/noto) in this folder.

Menu music
----------
Put MP3 files in SD:/wiiflash/music/ (the empty folder is in this package). They play in SWFii's menus, never during
a game. Game list > Settings > Music Player: play/pause, next/previous track, choose a track, shuffle. Music on/off and
volume are in Settings as well.

Controls
--------
- Game list: point with the Wii Remote or use the D-pad / stick, A = choose, B = back. Settings is on the game list
  screen.
- Starting a game: SWFii asks which controller you are using: Wiimote (Vertical), Wiimote (Horizontal),
  Wiimote & Nunchuck, Wii Pro Controller (Classic Controller), GameCube Controller or USB Keyboard. Then you can
  play with the default controls or change them first.
- Pause menu (during a game): HOME on a Wii Remote or Classic Controller. On a GameCube controller: Start + Z.
  In a moment where a game is very slow (for example while Run 3 prepares a level), hold the button about a second:
  a very short press can be missed.
  The pause menu has: Resume Game, Controller Settings, Add Player 2, Display & Audio, Diagnostics, Restart Game,
  Return to Game List, Exit to Homebrew Channel. (Since beta 1.22, Exit to Homebrew Channel also returns to the
  Homebrew Channel when SWFii was started from a Wii Menu forwarder channel; tested in an emulator only.)
- Live diagnostics overlay: Diagnostics > Live in game shows it during play. Hold 1 + 2 + D-pad Down + B on the Wii
  Remote (all four together) to hide or show it (since beta 1.34; before: 1 + 2 + Down).
- STILL LOADING: some games work for a long time before their next picture; SWFii then shows "STILL LOADING".
  Holding HOME (Wii Remote / Classic Controller) or START (GameCube controller) for 2 seconds on that screen returns
  to the game list (since beta 1.21). Saves already on the card are kept; the game's unsaved progress is lost.
- Controller Settings: open the pause menu during a game and choose "Controller Settings". There you can change what
  every button does and save it for this game.
- The Wii Remote pointer is the mouse; A is the left mouse button in "vertical" mode.
- Wiimote (Vertical): button 1 is the keyboard R key by default (R = reload in many Flash shooters; since beta 1.32,
  requested by BenoitAdam). Controller settings you already saved for a game are kept as they are: open Controller
  Settings and choose Reset (Restore Default Mappings) to get the new default there.
- USB Keyboard: the keyboard types, and the Wii Remote (if one is connected) is the mouse: pointer = mouse, A = left
  mouse button, B = right mouse button, HOME = pause menu. The other Wii Remote buttons do nothing.

Saves and settings
------------------
- Game saves (Flash SharedObjects): SD:/wiiflash/saves/
- Controller settings per game: SD:/wiiflash/config/controls/
- Game list, theme and music settings: SD:/wiiflash/config/browser.txt
Back up SD:/wiiflash/ to keep your saves, for example before you update SWFii.

SD card cache
-------------
SD:/wiiflash/cache/ - safe to delete; SWFii rebuilds it.
SWFii keeps large sounds and pictures of your games there so that they do not fill the Wii's memory (the first start
of a big game takes a little longer while SWFii writes them). The cache uses at most 512 MB and always leaves at least
256 MB free on the card; when it is full, the files of the games you played least recently are removed first. To use
less, add or change the line media_cache_mib=<0 to 512> in SD:/wiiflash/config/browser.txt (0 = no cache; big games
may then run out of memory sooner). Deleting the folder never deletes saves or settings.

Known limits
------------
- Some large games run out of the Wii's memory, for example Madness Premeditation and Bloons TD 5. SWFii then shows
  an "out of memory" screen.
- Stage3D (3D) games are drawn by the Wii's graphics chip and need a lot of memory and time. Run 3 can be played, but it
  is slow on a Wii. The first moments of a level can take a while (the game draws textures that SWFii computes on the CPU).
- Super Mario 63 gets choppy in some places.
- "Return to Game List" goes straight back to the list (since beta 1.41). When you then start a game and less memory
  came back than SWFii had after starting (for example after a big game such as Run 3), SWFii restarts by itself and
  starts that game at once, so it still gets a fresh memory. If such a restart froze, SWFii notices it the next time it is
  started and then makes no automatic restart in that session (since beta 1.42). Settings (button 1) > button 2 opens Developer Settings,
  where this can be set to always go straight back or to restart after every game (the beta 1.24-1.40 way). Those
  settings also hold the older test switches (empty "m1xx-...txt" files on the card still work and are listed there).
- Rollback (since beta 1.44): Developer Settings > Performance > "Mission 144 changes" = Off makes SWFii behave like
  beta 1.43 (after a restart), and "Mission 143 changes" = Off like beta 1.42. Diagnostics > Crash checkpoints = Off
  stops the status files above. Every diagnostics export lists all settings and which ones were changed.
- Beta 1.45: its speed changes produce exactly the same pictures and game behaviour, so they have no switch. The two
  new experiments (m145-native-on.txt, m145-lookup-big-on.txt) are off unless their empty file is on the card.
- Beta 1.46: its speed changes produce exactly the same pictures and game behaviour as 1.45; each one has a
  Developer Settings > Performance entry, and "Mission 146 changes" = Off (after a restart) makes SWFii behave like
  beta 1.45.
- Beta 1.47 to 1.50: Developer Settings > Performance > "Mission 147 changes" ... "Mission 150 changes" = Off (after a
  restart) each make SWFii behave like the beta before (1.46, 1.47, 1.48, 1.49). Beta 1.50 also has single switches
  (empty files in SD:/wiiflash/): m150-drawsync-off.txt (BitmapData.draw copies), m150-flat-off.txt (one-colour shape
  drawing in large bitmaps) and m150-warm-off.txt (sound tables made at a game's first sound, as in 1.49).
- Beta 1.51: "Mission 151 changes" = Off (after a restart) behaves like beta 1.50; the single switch
  m151-gc-off.txt keeps the 30-frame wait before collecting unused objects after a refused BitmapData picture.
- Beta 1.52 and 1.53: "Mission 152 changes" = Off behaves like 1.51.1; "Mission 153 changes" = Off brings back the
  memory limit of 1.52 (the corrected crash points stay corrected).
- Beta 1.54: "Mission 154 changes" = Off draws large level pictures the way beta 1.53 did (same pictures, slower).
- Beta 1.55: "Mission 155 changes" = Off runs ActionScript 3 and 3D games the way beta 1.54 did. "ActionScript 3 loop
  code" and "Stage3D shader code" can also be switched off one by one. Each of the two is checked on your console before use.
- Beta 1.55.1 to 1.56: "Mission 155.1 changes", "Mission 155.2 changes" and "Mission 156 changes" = Off each go back to
  the version before (corrected crashes stay corrected).
- Diagnostic files: SWFii writes no automatic diagnostic files (session log, crash reports, checkpoints, restart log)
  unless you turn them on: Developer Settings > Diagnostics > "Automatic diagnostics" = On, then restart SWFii. They
  are limited to 8 crash reports, 4 interrupted-session copies and about 1 MB in total. Crash protection is always on.
  Exports you start yourself always work, and saves and settings are never removed.
- Many ActionScript 3 games are incomplete or do not start (the Ruffle engine does not support all of AVM2 yet).
- Flash plays at most 32 sounds at once; SWFii does the same, so a few sounds can be skipped in busy scenes.
- Heavy games can run slower than on a PC.
- Faster ActionScript 3: since beta 1.55 long loops and 3D shaders run as Wii machine code by default. The older, wider
  experiment (since beta 1.28, off by default) is still there: an empty file SD:/wiiflash/m128-jit-on.txt lets SWFii
  translate all busy game functions. It can make some games slower. Delete the file to turn it off again.
- Games that load their parts from a web site need those files on the SD card (see "Multi-file games"). Example: a
  Plants vs Zombies version that is only the small start file (plantsvszombies.swf) stays white, because it waits for
  its other files (properties/externalStrings.txt, resources.swf, music/...). With the complete game in a folder and
  a swfii.txt (or, since beta 1.18, simply in its own folder) it can load them; SWFii cannot make up missing files.
- Plants vs Zombies (the complete game in its own folder): since beta 1.20 it gets past "click to start" to its main
  menu. A level does not work yet: it runs out of memory when the adventure starts (beta 1.23 keeps its large
  pictures in small pieces, but the game still needs more memory in total than the Wii has free).

How to report a bug
-------------------
Please tell us:
1. the game (file name, and where you got it if you can say),
2. what you did (for example: played level 2, then HOME > Return to Game List),
3. what happened (for example: the screen stayed on white text and nothing reacted),
4. the logs. Easiest (since beta 1.55.1): HOME > Diagnostics > Export Diagnostic Bundle, or in the game list Settings,
   button 2 (Developer Settings), Export Diagnostic Bundle. It copies everything below into one text file,
   SD:/SWFii_Diagnostic_Bundle.txt (a new number each time), which you can send as it is. Single files:
   - SD:/wiiflash/restart-log.txt   (after "Return to Game List" or any restart of SWFii)
   - SD:/wiiflash/diagnostics/       (session-log.txt, and crash-<number>.txt after a FATAL screen)
     since beta 1.44 also checkpoint-a.txt / checkpoint-b.txt (saved every minute of play) and, after a session
     that did not end normally (crash, freeze, power off), interrupted-<number>.txt
     (only while "Automatic diagnostics" is on; turn it on before you try to repeat a crash)
   - SD:/export <number>.txt        (saved by Diagnostics > Record Performance or Measure Gameplay)
   If a screen with an error message appears, a photo of the TV helps a lot.
If the screen stays black after choosing a game, wait 60 seconds before you switch the Wii off: SWFii shows which step is
stuck and goes back to the Homebrew Channel by itself where it can (since beta 1.55.1).

Licences
--------
SWFii uses open-source software. The licences and notices are in apps/SWFii/LICENSES/ (THIRD-PARTY-NOTICES.txt lists
every component). The sources of the modified third-party components (the *-source.zip files) are in the same folder.
