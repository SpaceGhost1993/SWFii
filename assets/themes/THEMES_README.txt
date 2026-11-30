SWFii game browser themes (Mission 79-80)
======================================

This folder belongs inside the SWFii app folder: SD:/apps/SWFii-avm1-m99/themes/
(or the same path on a USB drive). Each theme is a pair of PNG background images:

  swfii_game_browser_4x3_BASE_<NAME>.png     exactly 640 x 480   used when the Wii is set to 4:3
  swfii_game_browser_16x9_BASE_<NAME>.png    exactly 854 x 480   used when the Wii is set to 16:9

<NAME> is 1-24 letters, digits, "_" or "-" (upper or lower case; shown as e.g. "Red", "Dark Blue").
Examples:
  swfii_game_browser_4x3_BASE_RED.png        swfii_game_browser_16x9_BASE_RED.png     (all five included since M80)
  swfii_game_browser_4x3_BASE_BLUE.png       swfii_game_browser_16x9_BASE_BLUE.png
  swfii_game_browser_4x3_BASE_GREEN.png      swfii_game_browser_16x9_BASE_GREEN.png
  swfii_game_browser_4x3_BASE_PURPLE.png     swfii_game_browser_16x9_BASE_PURPLE.png

How to use:
  - Copy a new pair here; no rebuild is needed. In the game browser press 1 (or point at Settings),
    choose Theme and press LEFT/RIGHT (or A). The new background appears at once and is remembered
    in SD:/wiiflash/config/browser.txt ("theme = BLUE"). With no saved choice, Red is used.
  - "None (black)" is always offered: a plain black background with simple panels and buttons.
  - Each image must match its design's size exactly. It is never stretched or squeezed into the
    other design. A theme with only one of the two images shows a plain black background on the
    other screen setting.
  - Keep the files under 4 MiB each (the Red pair is about 0.6 MiB in total). Only ONE image is
    loaded at a time: the chosen theme's image for the current screen setting.
  - If this folder is missing, empty, or an image is missing, damaged or the wrong size, SWFii shows
    the plain black background and says why on the status line; everything still works.
  - Do not paint the selection highlight, the panel borders, glows or the scrollbar handle into the
    artwork: SWFii draws them in the chosen accent colour, which is independent of the theme.
  - Positions come from the layouts in ../browser/ (and inside boot.dol), the same for every theme.
