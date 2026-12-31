# SWFii Developer Settings (since beta 1.41)

Game list > button 1 (Settings) > button 2 (Developer Settings). UP/DOWN choose a row, LEFT/RIGHT (or A) change its
value (a changed value is shown in yellow), then **Save**. **Restore Defaults** sets every row back (then Save).
B / 1 / 2 go back without saving.

## File

`SD:/wiiflash/config/developer-settings.txt`, plain text, written by SWFii:

```
# SWFii developer settings
format = 1
return_mode = auto
...
# end
```

* `format` is the file version (1). Unknown keys are kept and written back unchanged (newer files stay readable).
* Saving is atomic: `developer-settings.tmp` is written and read back, the old file becomes `developer-settings.bak`,
  then the new file replaces it. A file without the `# end` line (cut by a power loss) is not used: SWFii reads the
  `.tmp` or the `.bak` copy instead, else the defaults. An invalid value keeps the default and is reported.
* Exports (Record Performance / Measure Gameplay) show the effective settings in the line `Developer (M141)`.

## Precedence

1. A setting's value stands for the old empty switch files ("markers") it replaces, e.g. `return_mode = direct` =
   `m116-relaunch-off.txt`.
2. With `legacy_files = honor` (default) every `m<digits>...txt` switch file on the card ALSO counts. A legacy file can
   only switch something on; the row then shows "legacy file ... is in force". Delete the file to undo it.
3. With `legacy_files = ignore` only the settings count (all switch files are ignored and listed as ignored).
4. Content files that are not switches (plans, caches, logs) are never affected.

## Settings

| Key | Values (default first) | Stands for | Applies |
|---|---|---|---|
| return_mode | auto, direct, restart | -, m116-relaunch-off.txt, m141-return-restart.txt | at once |
| restart_trace | off, on | -, m138-restart-trace.txt | at once |
| sd_media_cache | on, off | -, m118-media-ondemand-off.txt (since 1.48: large sounds and pictures of big games wait on the SD card, or stay in memory) | after restarting SWFii |
| oversized_bitmaps | auto, full, scaled | -, m140-tiles-on.txt, m141-tiles-auto-off.txt | next game |
| tile_size | 512 (shown as "Automatic" since 1.44: 256 within the tile memory budget, else 512), 256, 512f (fixed 512), 1024 | -, m140-tile-256.txt, m140-tile-512.txt, m140-tile-1024.txt | next game |
| avm1_fast_set | on, off | -, m140-avm1-off.txt | after restarting SWFii |
| banded_scaled_draw | on, off | -, m141-bands-off.txt | after restarting SWFii |
| m142_changes | on, off | -, m142-off.txt | after restarting SWFii |
| m143_changes | on, off | -, m143-off.txt | after restarting SWFii |
| m144_changes | on, off | -, m144-off.txt | after restarting SWFii |
| reuse_aware_eviction | off, on | -, m136-residency-on.txt | after restarting SWFii |
| m146_changes | on, off | -, m146-off.txt | after restarting SWFii |
| m147_changes | on, off | -, m147-off.txt | after restarting SWFii |
| m148_changes | on, off | -, m148-off.txt (Off = beta 1.47) | after restarting SWFii |
| m149_changes | on, off | -, m149-off.txt (Off = beta 1.48) | after restarting SWFii |
| m150_changes | on, off | -, m150-off.txt (Off = beta 1.49) | after restarting SWFii |
| m151_changes | on, off | -, m151-off.txt (Off = beta 1.50) | after restarting SWFii |
| m152_changes | on, off | -, m152-off.txt (Off = beta 1.51.1) | after restarting SWFii |
| m153_changes | on, off | -, m153-off.txt (Off = the memory limits of beta 1.52) | after restarting SWFii |
| m154_changes | on, off | -, m154-off.txt (Off = beta 1.53) | after restarting SWFii |
| m155_changes | on, off | -, m155-off.txt (Off = beta 1.54) | after restarting SWFii |
| m155_shader_code | on, off | -, m155-shader-off.txt | after restarting SWFii |
| m155_loop_code | on, off | -, m155-loops-off.txt | after restarting SWFii |
| m1551_changes | on, off | -, m1551-off.txt (Off = beta 1.55) | after restarting SWFii |
| m1552_changes | on, off | -, m1552-off.txt (Off = beta 1.55.1) | after restarting SWFii |
| m156_changes | on, off | -, m156-off.txt (Off = beta 1.55.2) | after restarting SWFii |
| m146_localized_lookups | on, off | -, m146-loc-off.txt | after restarting SWFii |
| m146_site_hints | on, off | -, m146-site-off.txt | after restarting SWFii |
| m146_display_lists | on, off | -, m146-dl-off.txt | after restarting SWFii |
| m146_texture_codes_across_loads | on, off | -, m146-keyed-off.txt | after restarting SWFii |
| m146_glow_tables | on, off | -, m146-glowlut-off.txt | after restarting SWFii |
| m146_tile_own_region | on, off | -, m146-tileown-off.txt | after restarting SWFii |
| m146_tile_rows | on, off | -, m146-tilerows-off.txt | after restarting SWFii |
| m146_button_cache | on, off | -, m146-button-off.txt | after restarting SWFii |
| native_avm1 | off, on | -, m145-native-on.txt | after restarting SWFii |
| lookup_cache_big | off, on | -, m145-lookup-big-on.txt | after restarting SWFii |
| auto_diagnostics | default (tester build: on, public build: off), on, off | -, m145-diag-on.txt, m145-diag-off.txt | after restarting SWFii |
| session_log | on, off | -, m141-sessionlog-off.txt | at once |
| crash_checkpoints | on, off | -, m144-checkpoints-off.txt | after restarting SWFii |
| crash_reports | on, off | -, m141-crashlog-off.txt | at once |
| legacy_files | honor, ignore | - | after restarting SWFii |

`return_mode = auto`: every game returns directly to the list. Before the next launch SWFii measures the largest
obtainable memory block; if it is below 85 % of the value at this process's first game list, or below the game's lower
bound (uncompressed SWF + 10 MiB) while the fresh value was not, SWFii restarts and launches the chosen game at once.
The reason goes to `SD:/wiiflash/restart-log.txt` and the export line `M141 return`.

Fault injection and development input are never part of these settings (development builds only).

## Mission 141 rollback switches (empty files in SD:/wiiflash/)

| File | Effect |
|---|---|
| m141-off.txt | every Mission 141 runtime change off (restart after every game, no banded draws, no automatic tiles) |
| m141-bands-off.txt | oversized BitmapData.draw as one whole-texture render (beta 1.39/1.40) |
| m141-tiles-auto-off.txt | no automatic full-resolution tiles |
| m141-return-restart.txt | restart after every game |
| m141-sessionlog-off.txt / m141-crashlog-off.txt | no session log / no crash reports |
