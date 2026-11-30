# Controls

## Game list and menus

- Point with the Wii Remote, or use the D-pad / analog stick. **A** = choose, **B** = back.
- **Settings** is on the game-list screen (or press **1**): theme, accent colour, music on/off and volume, Music Player
  (play/pause, next/previous track, choose a track, shuffle).
- **2** rescans the games and music folders.
- SWFii's own menus always use these normal buttons, whatever mapping a game uses.

## Starting a game

SWFii asks which controller you are using:

| Choice | Controller |
|---|---|
| Wiimote (Vertical) | Wii Remote held upright; pointer = mouse, A = left mouse button |
| Wiimote (Horizontal) | Wii Remote held sideways (NES style) |
| Wiimote & Nunchuck | Wii Remote + Nunchuk (stick and C/Z mappable) |
| Wii Pro Controller | Classic Controller / Classic Controller Pro |
| GameCube Controller | any of ports 1-4 |
| USB Keyboard | a USB keyboard types; a connected Wii Remote is the mouse (pointer = mouse, A = left button, B = right button, HOME = pause menu) |

Then play with the default controls, or change them first ("Configure Controls"). For a game folder with several start
files, the list also has **Change start file**.

## During a game

- **Pause menu:** HOME on a Wii Remote or Classic Controller; **Start + Z** on a GameCube controller. HOME is always
  reserved for the pause menu and cannot be mapped. The menu has: Resume Game, Controller Settings, Add Player 2,
  Display & Audio, Diagnostics, Restart Game, Return to Game List, Exit to Homebrew Channel.
- **Mouse:** the Wii Remote pointer is the Flash mouse. With a stick set to "Pointer", the stick moves the pointer.
- **Player 2:** pause menu > Add Player 2 adds a second controller with its own mapping (never at launch). Only
  Player 1's pointer is the Flash mouse; Player 2's mouse buttons click at that pointer.

## Changing the controls

Pause menu > **Controller Settings** (or "Configure Controls" before playing). Every button can be set to a keyboard key,
a mouse button or nothing; analog stick directions are digital (a direction is pressed past the dead zone, diagonals
press two). The Wii Remote, Nunchuk, Classic Controller Pro, GameCube controller and USB keyboard have picture screens
(Customize Button Mappings) with pop-ups for the Nunchuk, the analog sticks and the shoulder buttons; other cases use the
text list. **Save** stores the mapping for that game; **Back** asks about unsaved changes.

Saved mappings: `SD:/wiiflash/config/controls/<game sha256>.<controller>.txt` (Player 2: `....p2.txt`).

The pictures and their layouts are described in `assets/mapping/MAPPING_README.txt`; their JSON format in
[layout-json-format.md](layout-json-format.md).

## controls.txt (text file, optional)

An older, simpler way still works: `SD:/wiiflash/controls.txt` (all games) or `<game>.controls.txt` next to a game
(for example `SD:/wiiflash/games/mygame.controls.txt`). Example (`assets/controls.txt.example`):

```text
# Actions: MouseLeft, MouseRight, None, or a key:
#   Space Enter Escape Tab Backspace Shift Control
#   ArrowUp ArrowDown ArrowLeft ArrowRight (or Up Down Left Right), A-Z, 0-9
A = MouseLeft
B = MouseRight
PLUS = Enter
MINUS = Escape
TWO = Space
UP = ArrowUp
DOWN = ArrowDown
LEFT = ArrowLeft
RIGHT = ArrowRight
```

HOME (pause menu) and 1 (diagnostics) are reserved.
