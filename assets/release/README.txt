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
- A folder with SEVERAL .swf files at its top and other game files (sub-folders, music, text files): one entry. The
  first time you start it, SWFii asks "Which file starts the game?". Your choice is remembered. To change it later,
  choose "Change start file" at the bottom of the controller list that appears when you start that game (this row is
  only there for such folders).
- A folder that holds ONLY .swf files (for example a folder of your favourite games): every .swf is listed as its own
  game.
- A folder that only holds one other folder (as a zip file often unpacks) is looked through once.
- A preview picture can be preview.png (or .jpg) in the folder.

You only need a swfii.txt file in the folder for a nicer title or for games that check which web site they run on
(plain text, one setting per line, lines starting with # are comments):

  main = game.swf
  title = My Game
  base_url = http://www.example.com/games/mygame/

- main = the file SWFii starts (a path inside the folder, for example main = bin/game.swf).
- title = the name shown in the game list (otherwise the folder name).
- base_url = (only for games that check which web site they run on: SWFii then reports this address to the game.
  SWFii never goes on the internet.)
A swfii.txt always wins over the automatic rules; if it is wrong (for example the main file is missing), the automatic
rules are used and the reason is written to SD:/wiiflash/folders-log.txt.

Saves and controller settings work as for any other game (they belong to the file that starts the game). When the game
asks for a file, SWFii looks in the game's folder: a web address (http://...) is mapped to the file of the same name
and path in the folder, and upper/lower case does not matter. SWFii writes what it looked for to
SD:/wiiflash/load-log.txt (one line per file), and how it sorted your folders (and why a folder is not listed) to
SD:/wiiflash/folders-log.txt.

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
  The pause menu has: Resume Game, Controller Settings, Add Player 2, Display & Audio, Diagnostics, Restart Game,
  Return to Game List, Exit to Homebrew Channel.
- Controller Settings: open the pause menu during a game and choose "Controller Settings". There you can change what
  every button does and save it for this game.
- The Wii Remote pointer is the mouse; A is the left mouse button in "vertical" mode.
- USB Keyboard: the keyboard types, and the Wii Remote (if one is connected) is the mouse: pointer = mouse, A = left
  mouse button, B = right mouse button, HOME = pause menu. The other Wii Remote buttons do nothing.

Saves and settings
------------------
- Game saves (Flash SharedObjects): SD:/wiiflash/saves/
- Controller settings per game: SD:/wiiflash/config/controls/
- Game list, theme and music settings: SD:/wiiflash/config/browser.txt
Back up SD:/wiiflash/ to keep your saves.

Known limits
------------
- Some large games run out of the Wii's memory, for example Madness Premeditation and Bloons TD 5. SWFii then shows
  an "out of memory" screen.
- Stage3D (3D) games are drawn by the Wii's graphics chip, but the big ones need more memory than the Wii has: Run 3
  starts and shows its main menu, and starting a level runs out of memory.
- Many ActionScript 3 games are incomplete or do not start (the Ruffle engine does not support all of AVM2 yet).
- Flash plays at most 32 sounds at once; SWFii does the same, so a few sounds can be skipped in busy scenes.
- Heavy games can run slower than on a PC.
- Games that load their parts from a web site need those files on the SD card (see "Multi-file games"). Example: a
  Plants vs Zombies version that is only the small start file (plantsvszombies.swf) stays white, because it waits for
  its other files (properties/externalStrings.txt, resources.swf, music/...). With the complete game in a folder and
  a swfii.txt (or, since beta 1.18, simply in its own folder) it can load them; SWFii cannot make up missing files.
  The complete Plants vs Zombies still runs out of memory while it loads its music.

How to report a bug
-------------------
Please tell us:
1. the game (file name, and where you got it if you can say),
2. what you did (for example: played level 2, then HOME > Return to Game List),
3. what happened (for example: the screen stayed on white text and nothing reacted),
4. a log file, if there is one:
   - SD:/wiiflash/restart-log.txt   (after "Return to Game List" or any restart of SWFii)
   - SD:/export <number>.txt        (saved by Diagnostics > Record Performance or Measure Gameplay)
   If a screen with an error message appears, a photo of the TV helps a lot.
If SWFii stops reacting, wait 10 seconds before you switch the Wii off: SWFii writes the restart log during that time.

Licences
--------
SWFii uses open-source software. The licences and notices are in apps/SWFii/LICENSES/ (THIRD-PARTY-NOTICES.txt lists
every component). The source of the one modified copyleft component is in the same folder.
