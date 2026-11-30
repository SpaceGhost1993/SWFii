# Game-list themes

The game list's background artwork is a **theme**: a pair of PNG images in the app's `themes` folder,
`SD:/apps/SWFii/themes/` (or the same path on a USB drive). Five themes are included: Red (the default), Blue, Green,
Purple and Yellow (`assets/themes/` in this repository).

| File | Size | Used when |
|---|---|---|
| `swfii_game_browser_4x3_BASE_<NAME>.png` | exactly 640 x 480 | the Wii is set to 4:3 |
| `swfii_game_browser_16x9_BASE_<NAME>.png` | exactly 854 x 480 | the Wii is set to 16:9 |

`<NAME>` is 1-24 letters, digits, `_` or `-` (upper or lower case; shown as e.g. "Red", "Dark Blue").

## Adding a theme

1. Make both images at the exact sizes above (use an included pair as a template so the panels line up with the
   layout).
2. Copy them to `SD:/apps/SWFii/themes/`. No rebuild is needed.
3. In the game list press 1 (or point at Settings), choose **Theme** and press LEFT/RIGHT (or A). The new background
   appears at once and is remembered in `SD:/wiiflash/config/browser.txt` (`theme = BLUE`). With no saved choice, Red
   is used.

## Rules

- "None (black)" is always offered: a plain black background with simple panels and buttons.
- Each image must match its design's size exactly. It is never stretched or squeezed into the other design. A theme
  with only one of the two images shows a plain black background on the other screen setting.
- Keep the files under 4 MiB each (the Red pair is about 0.6 MiB in total). Only one image is loaded at a time: the
  chosen theme's image for the current screen setting.
- If the folder is missing or empty, or an image is missing, damaged or the wrong size, SWFii shows the plain black
  background and says why on the status line; everything still works.
- Do not paint the selection highlight, panel borders, glows or the scrollbar handle into the artwork: SWFii draws them
  in the chosen accent colour, which is independent of the theme.
- Positions come from the game-list layouts (`assets/browser/*.json`, also built into `boot.dol`), the same for every
  theme. Their format: [layout-json-format.md](layout-json-format.md).

## Button-mapping pictures

The controller pictures of the button-mapping screens are in `SD:/apps/SWFii/mapping/` (sources:
`assets/mapping/art/`; layouts: `assets/mapping/*_layout.json`). They are not themes, but they can be replaced the same
way if a new picture keeps the size and the positions in its layout. Details: `assets/mapping/MAPPING_README.txt`.

The included themes, mapping pictures, icon and logo were made for SWFii and are licensed like SWFii's code
(MIT OR Apache-2.0).
