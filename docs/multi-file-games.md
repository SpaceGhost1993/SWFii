# Multi-file games and swfii.txt

Some games are more than one `.swf` file: a small main file that loads levels, music, pictures or text files from the
folder it is in (often from a web address on the original site). Copy the whole game folder, with all its files and
sub-folders exactly as they came, into `SD:/wiiflash/games/`:

```text
SD:/wiiflash/games/My Game/
    game.swf
    levels/level1.swf
    music/theme.mp3
```

## How SWFii sorts folders (since beta 1.18)

| Folder contents (top level) | Game list |
|---|---|
| ONE `.swf` (with or without other files) | one entry, named after the folder. Files in sub-folders (`levels/level1.swf`) are never listed separately. |
| SEVERAL `.swf` files and other game files (sub-folders, music, text files) | one entry. The first time you start it, SWFii asks "Which file starts the game?" and remembers the answer in `SD:/wiiflash/config/start-files.txt`. To change it, choose **Change start file** at the bottom of the controller list shown when that game starts. |
| ONLY `.swf` files (for example a folder of favourites) | a category: every `.swf` is its own entry ("Folder/game"). |
| only one other folder (as a zip file often unpacks) | looked through once. |

- A preview picture can be `preview.png` (or `.jpg`) in the folder.
- Limits: at most 512 entries per folder are looked at; one level of wrapper folder.
- An empty `SD:/wiiflash/m118-autofolders-off.txt` restores the beta 1.17 rules (only folders with a `swfii.txt`).

## swfii.txt (optional)

Plain text in the game folder, one setting per line; lines starting with `#` are comments:

```text
main = game.swf
title = My Game
base_url = http://www.example.com/games/mygame/
```

- `main` = the file SWFii starts (a path inside the folder, for example `main = bin/game.swf`).
- `title` = the name shown in the game list (otherwise the folder name).
- `base_url` = only for games that check which web site they run on: SWFii reports this address to the game. SWFii
  never goes on the internet.

A `swfii.txt` always wins over the automatic rules. If it is invalid (no `main`, the main file is missing, not a `.swf`,
or a path with `..`), the automatic rules are used and the reason is written to `SD:/wiiflash/folders-log.txt`.

## Loading files

When the game asks for a file, SWFii looks in the game's folder: a web address (`http://...`) is mapped to the file of
the same name and path in the folder, and upper/lower case does not matter. Nothing is ever fetched from the network,
and nothing outside the game folder can be read. SWFii cannot make up missing files: a game whose parts are not in the
folder waits for them (for example a Plants vs Zombies start file without its `resources.swf`, `music/` and
`properties/` stays white).

Logs (useful for bug reports):

- `SD:/wiiflash/load-log.txt`: one line per file the game asked for (found or not, and where).
- `SD:/wiiflash/folders-log.txt`: how each folder was sorted, and why a folder is not listed.

Saves and controller settings work as for any other game; they belong to the file that starts the game.
