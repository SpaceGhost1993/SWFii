SWFii game browser files (Mission 79)
=====================================

This folder belongs inside the SWFii app folder (SD:/apps/SWFii-avm1-m99/browser/).
SWFii picks the design that matches the Wii's own screen setting (Wii Settings > Screen >
Widescreen) and reads its layout here:

  4:3 TV setting                               swfii_game_browser_4x3_layout.json
  16:9 (widescreen) TV setting                 swfii_game_browser_16x9_BASE_layout.json
  JSON_FORMAT_GUIDE.txt                        Description of the layout files.

The same two layouts are also built into boot.dol, so the game browser still works if this folder
is missing or a file is invalid. Each layout keeps its own canvas (640 x 480 or 854 x 480) and the
element IDs GAME_LIST (list, linked to GAME_SCROLLBAR), GAME_SCROLLBAR, SCROLL_UP_BUTTON,
SCROLL_DOWN_BUTTON, SETTINGS_BUTTON, EXIT_BUTTON, GAME_PREVIEW, GAME_LIST_BORDER and
GAME_PREVIEW_BORDER, all inside the canvas.

Mission 79: the background artwork is now a THEME in the themes folder next to this one
(SD:/apps/SWFii-avm1-m99/themes/). See THEMES_README.txt there.

Your settings are NOT stored here. SD:/wiiflash/config/browser.txt keeps:
  highlight_color = red | blue | green | purple | gold   (anything else means red)
      The accent colour: game selection, both panel borders, button glows, scrollbar handle.
  theme = RED                                           (or "none" for the plain black background)
      The theme NAME. The accent colour and the theme are independent of each other.
Both are changed in the game browser: 1 (or the Settings button) > Settings.

Preview images (optional, never needed to play):
  Put a PNG, JPEG or GIF with the same name as the game next to the SWF, or in a "previews" folder:
    SD:/wiiflash/games/Line Rider.swf
    SD:/wiiflash/games/Line Rider.png              or
    SD:/wiiflash/games/previews/Line Rider.jpg
  At most 2 MiB and 2048 x 2048 pixels. Shown centred with its shape kept; never stretched.
