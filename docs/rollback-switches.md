# Rollback switches

Almost every change to SWFii's behaviour since its development missions can be turned off by an **empty file** in
`SD:/wiiflash/`. SWFii checks for these files when it starts. They exist for comparisons and bug hunting: a normal
player never needs them. Delete the file to turn the change back on.

`mNN` is the development mission that made the change; `mNN-off.txt` turns off every change of that mission at once.
Missions 116 and later shipped as public betas (m116 = beta 1.16, m1161 = 1.16.1, m1162 = 1.16.2, m117 = 1.17,
m118 = 1.18, m119 = 1.19, m120 = 1.20, m121 = 1.21, m122 = 1.22, m123 = 1.23, m124 = 1.24, m125 = 1.25, m126 = 1.26, m127 = 1.27, m128 = 1.28, m129 = 1.29, m130/m131 = 1.31, m132 = 1.32, m133 = 1.33, m134 = 1.34, m138 = 1.38, m139 = 1.39, m140 = 1.40, m141 = 1.41, m142 = 1.42, m143 = 1.43, m144 = 1.44, m145 = 1.45, m146 = 1.46, m147 = 1.47 tester, m148 = 1.48 tester, m149 = 1.49 tester, m150 = 1.50, m151 = 1.51, m152 = 1.52, m153 = 1.53, m154 = 1.54, m155 = 1.55, m1551 = 1.55.1, m1552 = 1.55.2, m156 = 1.56). Earlier missions (before the first public release) have no file per beta.

## beta 1.56 (Mission 156)

`m156-off.txt` (Developer Settings "Mission 156 changes" = Off; restart SWFii) turns the changes below off at once. The
result is then beta 1.55.2 behaviour, except the corrected crashes.

| File | Effect |
|---|---|
| `m156-off.txt` | every change below off at once |
| `m156-short-off.txt` | ActionScript 3 loops that turn only a few times per call stay in the interpreter |
| `m156-calls-off.txt` | compiled loops call methods through the interpreter again |
| `m156-setslot-off.txt` | compiled code writes every object variable through the helper function |
| `m156-gradient-off.txt` | gradient textures are made as in 1.55.2 (same bytes) |
| `m156-gradtrim-off.txt` | gradient textures are not limited when memory gets short |
| `m156-vectors-off.txt` | number vectors keep 16 bytes per element |
| `m156-lend-off.txt` | the pages of a game's small memory blocks do not lend larger blocks |
| `m156-abcpack-off.txt` | the ActionScript 3 program of a game stays uncompressed in memory |
| `m156-bindata-off.txt` | embedded data of a SWF stays uncompressed in memory |
| `m156-rtpack-off.txt` | Stage3D pictures that are not shown for a while stay unpacked |

`m156-lean-on.txt` (opt-in) also compiles small, often called ActionScript 3 methods. It is off by default: Super Mario
Crossover ran about 5 % slower with it in the Dolphin emulator.

The compact storage of ActionScript 3 object variables (9 instead of 16 bytes) is chosen at build time
(`build.py --no-split-slots` = the old layout) and has no file.

## beta 1.55.2 (Mission 155.2)

| File | Effect |
|---|---|
| `m1552-off.txt` | every change of 1.55.2 that has a switch off (= beta 1.55.1). A refused list copy still ends in Flash's own error instead of a crash |

## beta 1.55.1 (Mission 155.1)

| File | Effect |
|---|---|
| `m1551-off.txt` | every change below off at once (= beta 1.55) |
| `m1551-iosclose-off.txt` | the restart leaves two connections to the console's system software open again |
| `m1551-pages-off.txt` | a game's small memory blocks and SWFii's own share pages again |
| `m1551-gcadapt-off.txt` | the early memory cleaning always starts at half of the allowed growth |
| `m1551-orphans-off.txt` | every jump to a frame looks at all objects without a parent again |
| `m1551-fields-off.txt` | functions that only return a variable are called like other functions |
| `m1551-fuse-off.txt` | without the combined ActionScript 3 steps of 1.55.1 |
| `m1551-labels-off.txt` | every object keeps its own copy of the frame names |

## beta 1.55 (Mission 155)

| File | Effect |
|---|---|
| `m155-off.txt` | every change below off at once (= beta 1.54) |
| `m155-loops-off.txt` | no compiled ActionScript 3 loops (default: on, after a self-test on your console) |
| `m155-shader-off.txt` | Stage3D programs run in the interpreter instead of as machine code |
| `m155-walk-off.txt` | every frame step visits the whole stage again |
| `m155-events-off.txt` | frame events that nothing listens to are created again |
| `m155-native-off.txt` | small built-in functions are called with a full preparation again |
| `m155-small-off.txt` | small ActionScript 3 functions are called with a full preparation again |
| `m155-fold-off.txt` | branches on constants stay in the ActionScript 3 code |
| `m155-types-off.txt` | every ActionScript 3 type check walks the class chain |
| `m155-flat-off.txt`, `m155-vary-off.txt` | Stage3D vertices are worked out and stored in full again |
| `m155-gcahead-off.txt`, `m155-gcyield-off.txt`, `m155-gcearly-off.txt` | memory cleaning as in 1.54 |
| `m155-restartcheck-off.txt` | Restart Game loads again without the memory check |

## beta 1.54 (Mission 154)

| File | Effect |
|---|---|
| `m154-off.txt` | every change below off at once (= beta 1.53; same pictures, slower) |
| `m154-boxes-off.txt` | the list of shapes per picture piece has its old size limit again |
| `m154-tri-off.txt`, `m154-tex-off.txt` | one-colour, and gradient or bitmap triangles as in 1.52 |
| `m154-sqrt-off.txt` | square roots from the C library again (same results) |
| `m154-draws-off.txt` | the slowest drawings are not listed in the diagnostics |

## beta 1.53 (Mission 153)

| File | Effect |
|---|---|
| `m153-off.txt` | every change below off at once (the corrected crash points stay corrected) |
| `m153-share-off.txt` | small requests can use only 2 MB of the graphics memory area's gaps again |
| `m153-poolpages-off.txt` | pages for small objects come from the normal memory only |
| `m153-memo-off.txt` | the normal memory is asked first for every request, however often it refused |
| `m153-scratch-off.txt` | the work lists for shapes are ordinary memory blocks |

## beta 1.52 (Mission 152)

One file turns the Mission 152 changes off: `m152-off.txt` (Developer Settings "Mission 152 changes" = Off; restart
SWFii). The result is then beta 1.51.1 behaviour. The pictures are the same with the drawing switches on or off (the thin
triangle switch only removes rounding noise in colours); they change the time and the memory a drawing needs.

| File | Effect |
|---|---|
| `m152-off.txt` | every change below off at once (= beta 1.51.1) |
| `m152-span-off.txt` | one-colour shapes of BitmapData.draw are filled pixel by pixel again |
| `m152-tex-off.txt` | gradient and bitmap fills of BitmapData.draw are done pixel by pixel again |
| `m152-thin-off.txt` | very thin one-colour shapes calculate their colour per pixel again |
| `m152-cull-off.txt` | every piece of a large picture goes through all shapes of the drawing again |
| `m152-cells-off.txt` | pieces a drawing did not touch are compressed again anyway |
| `m152-shapes-off.txt` | a drawing into a picture no longer rebuilds a shape that was left incomplete for want of memory (parts of the level can stay missing) |
| `m152-bands-off.txt` | a drawing into a picture needs whole-picture memory blocks again (dark level after a bonus area) |
| `m152-handoff-off.txt` | the steps of a clean restart run without time limits again |
| `m152-episodes-off.txt` | no loading lines in the session log |

Two memory changes have no switch: small permanent values have a fixed place, and the working blocks for long outlines are 4
to 7 KiB instead of 32 to 56 KiB (same triangles, same pictures).

## beta 1.51 and 1.51.1 (Mission 151)

One file turns the Mission 151 change off: `m151-off.txt` (Developer Settings "Mission 151 changes" = Off; restart
SWFii). The result is then beta 1.50 behaviour.

| File | Effect |
|---|---|
| `m151-off.txt` | every change below off at once (= beta 1.50) |
| `m151-gc-off.txt` | after a refused BitmapData texture the memory step's pressure GC waits its normal 30 loops again (as 1.50) |
| `m151r-nd-off.txt` | (beta 1.51.1) a big empty BitmapData gets its single downscaled 1.9 MB picture again instead of full-resolution cells only (= beta 1.51) |
| `m151r-tilemem-off.txt` | (beta 1.51.1) full-resolution pieces of large pictures may again take memory without counting what they took since the last memory check, and keep retrying after a refusal (= beta 1.51.1 rt2) |
| `m151r-smallcells-off.txt` | (beta 1.51.1) a BitmapData up to 1024 pixels a side whose picture memory was refused stays without a picture again instead of being kept as full-resolution pieces |

## beta 1.50 (Mission 150)

Mission 150 makes BitmapData.draw faster where its result is provably the same, draws one-colour shapes into large
bitmaps faster (byte-identical result, checked by a unit test against the general path), builds the Nellymoser sound
decoder's tables at start-up (they used to stay pinned high in memory after the first game with such sounds, so less
memory came back between games), and bounds the length of warning texts. One file turns all of them off:
`m150-off.txt` (Developer Settings "Mission 150 changes" = Off; restart SWFii). The result is then beta 1.49 behaviour.

| File | Effect |
|---|---|
| `m150-off.txt` | every change below off at once (= beta 1.49) |
| `m150-drawsync-off.txt` | a whole-pixel BitmapData.draw onto/from a bitmap with a pending GPU result goes through the CPU raster path again (as 1.49) |
| `m150-flat-off.txt` | one-colour triangles take the general per-pixel path of the CPU rasteriser (as 1.49) |
| `m150-warm-off.txt` | the Nellymoser decoder tables are made at a game's first Nellymoser sound (as 1.49) |

## beta 1.49 tester (Mission 149)

Mission 149 splits a game's decompressed SWF into many small memory blocks and removes more large or unchecked memory
requests. Pictures and behaviour are the same as 1.48 (checked on PC with byte-identical snapshots). One file turns all
of them off: `m149-off.txt` (Developer Settings "Mission 149 changes" = Off; restart SWFii). The result is then beta
1.48 behaviour.

| File | Effect |
|---|---|
| `m149-off.txt` | every change below off at once (= beta 1.48) |
| `m149-seg-off.txt` | the SWF in one block again (as 1.48) |
| `m149-fill-off.txt` | floodFill as 1.48 |
| `m149-abc-off.txt` | ActionScript 3 table refusals as 1.48 |
| `m149-jpegalpha-off.txt` | large JPEG images with transparency decoded as 1.48 |
| `m149-imgsrc-off.txt` | large loaded PNG/GIF images decoded at load, as 1.48 |
| `m149-s3dstage-off.txt` | Stage3D picture uploads as 1.48 |
| `m149-outline-off.txt` | text outline edges built as in 1.48 |
| `m149-library-off.txt` | the character table and font tables grow step by step, as 1.48 |
| `m149-zlib-off.txt` | ByteArray.compress/uncompress as 1.48 |
| `m149-protect-on.txt` | (opt-in) Mission 148's shape "reuse protection" back on (off by default in 1.49, see below) |
| `m149-cmdkeep-on.txt` | (opt-in) large per-frame drawing lists kept between frames (off by default: no measured benefit) |

Changes covered by `m149-off.txt`:
- the decompressed SWF of a game is kept in blocks of at most 128 KiB, plus one block per very large picture, sound or
  data item, instead of one block of the whole SWF (25 MB for some games). The game sees the same bytes
  (LoaderInfo.bytes, bytesLoaded/bytesTotal and every tag are unchanged). With the SD media cache on, the space of
  cached items is given back. Not for LZMA-compressed (ZWS) SWFs, which stay in one block.
- floodFill no longer fails halfway when memory runs out: it is either done completely or not at all.
- when an ActionScript 3 table cannot get its memory block, SWFii shows "Not enough memory to run the ActionScript of
  ..." instead of stopping with a memory error.
- large JPEG images with transparency are decoded straight into small row blocks when they are used; large PNG/GIF
  images loaded by a game stay compressed until they are first used (PNG then row by row; interlaced PNG and GIF in
  one decode, as before).
- Stage3D uploads of large BitmapData images use a temporary buffer that is given back after the upload.
- text outline edges are built in one exact block; the character table of a movie and the code point table of a font
  are reserved once instead of growing step by step.
- ByteArray.compress: when memory runs out, the game gets a MemoryError and its data stays as it was (1.48 emptied the
  ByteArray).
- Mission 148's shape "reuse protection" is off by default (no benefit was measured); `m149-off.txt` turns it back on.
  The rest of the 1.48 geometry policy (cost order, freeing idle geometry when memory runs out) is unchanged.
- faster large-BitmapData pixel access (same pixels; not switchable).

On a PC harness these are environment variables: `WIIFLASH_M149_OFF` (everything off), `WIIFLASH_M149_SEG_OFF`,
`WIIFLASH_M149_FILL_OFF`, `WIIFLASH_M149_ABC_OFF`, `WIIFLASH_M149_JPEGALPHA_OFF`, `WIIFLASH_M149_IMGSRC_OFF`,
`WIIFLASH_M149_S3DSTAGE_OFF`, `WIIFLASH_M149_OUTLINE_OFF`, `WIIFLASH_M149_LIBRARY_OFF`, `WIIFLASH_M149_ZLIB_OFF`,
`WIIFLASH_M149_PROTECT=0/1`, `WIIFLASH_M149_CMDKEEP_ON`; for measurements only `WIIFLASH_M149_SEG_T`,
`WIIFLASH_M149_SEG_POOL`, `WIIFLASH_M149_SEG_MIN`.

## beta 1.48 tester (Mission 148)

Mission 148 removes large single memory blocks and makes memory recovery safer. Pictures and behaviour are the same as
1.47 (checked on PC with byte-identical snapshots). One file turns all of them off: `m148-off.txt` (Developer Settings
"Mission 148 changes" = Off; restart SWFii). The result is then beta 1.47 behaviour.

| File | Effect |
|---|---|
| `m148-off.txt` | every change below off at once (= beta 1.47) |

Changes covered by `m148-off.txt`:
- large BitmapData images (at least 256 KiB) stay in small row blocks for writes, copies, compares, fills and
  read-backs. Before, the first write needed one block of the whole image (16.49 MiB for 2880 x 1501). AVM1 loadBitmap
  images and large loaded JPEGs stay compressed until used and are decoded straight into row blocks.
- a SWF loaded by a game from the card (loadMovie / Loader) is decompressed straight from its file, without a copy of
  the whole file first.
- shape memory: shapes that keep coming back are kept a little longer (bounded), and when memory runs out, idle shape
  memory is freed before the game's own allocations fail.
- large shapes are registered from their tag header when the game loads. Before, a refused block made the shape
  disappear for the whole game.
- ActionScript 3 tables are read into exact-size blocks.
- SD media cache: only files that are positively SWFii's are removed, sound files count against the size limit, and
  games on a USB drive that is not plugged in keep their cache.

On a PC harness these are environment variables:
- `WIIFLASH_M148_OFF` (everything off);
- `WIIFLASH_M148_BANDS_OFF`;
- `WIIFLASH_M148_CHILDFILE_OFF`;
- `WIIFLASH_M148_SHAPES_OFF`;
- `WIIFLASH_M148_SHAPEHEAD_OFF`;
- `WIIFLASH_M148_ABC_OFF`;
- `WIIFLASH_M148_CACHE_OFF`.

The SD media cache itself can be turned off in Developer Settings > "SD media cache" = Off (this writes the existing
switch `m118-media-ondemand-off.txt`; media then stays in memory; applies after a restart).

## beta 1.47 tester (Mission 147)

Mission 147 changes memory handling during play. Shapes are drawn the same as before (checked on 21,981 shapes of 11
games). One file turns all of them off: `m147-off.txt` (Developer Settings "Mission 147 changes" = Off; restart
SWFii). The result is then beta 1.46 behaviour.

| File | Effect |
|---|---|
| `m147-off.txt` | every change below off at once (= beta 1.46) |

Changes covered by `m147-off.txt`:
- shapes are built from the SWF tag in small pieces (no single big shape block, and the parsed shape records are not
  kept for drawing). When memory is refused, the shape is retried only after memory has been freed.
- a game's child movie (loadMovie / Loader) that cannot get its memory block first frees optional caches and idle
  textures, then tries again a bounded number of times. If it still cannot load, the game gets its load error and
  SWFii shows a message, instead of waiting forever.
- predecoded ActionScript blocks are admitted at a paced rate (no rebuild/drop thrashing when the cache is full).

On a PC harness these are environment variables:
- `WIIFLASH_M147_OFF` (everything off);
- `WIIFLASH_M147_SHAPE_OFF`;
- `WIIFLASH_M147_RETRYGATE_OFF`;
- `WIIFLASH_M147_LOAD_OFF`;
- `WIIFLASH_M147_PACE_OFF`.

## beta 1.46 (Mission 146)

Every beta 1.46 change is exact (same pictures and behaviour as 1.45) and can be switched off; each has a Developer
Settings entry (Performance). `m146-off.txt` (Developer Settings "Mission 146 changes" = Off) turns all of them off.

| File | Effect |
|---|---|
| `m146-off.txt` | every change below off at once (= beta 1.45) |
| `m146-loc-off.txt` | ActionScript lookup cache: localized invalidation off (any display-list change invalidates every cached lookup, as 1.45) ("Localized lookup invalidation") |
| `m146-site-off.txt` | per-site property hints off ("Member lookup site hints") |
| `m146-button-off.txt` | button-handler cache in mouse picking off ("Button handler cache") |
| `m146-dl-off.txt` | shapes sent as prepared GX display lists off ("Shape display lists") |
| `m146-keyed-off.txt` | pictures of an SWF loaded again in the same session are decoded again instead of reused ("Keep pictures across loads") |
| `m146-glowlut-off.txt` | glow/drop-shadow colour tables off ("Glow colour tables") |
| `m146-tileown-off.txt` | a draw into a bitmap larger than 1024 pixels re-renders the whole earlier-drawn area again, as 1.45 ("Large bitmap draws: own region") |
| `m146-tilerows-off.txt` | CPU read-back of such bitmaps texel by texel, as 1.45 ("Large bitmap read-backs") |
| `m146-clock-off.txt` | libogc's clock conversion (64-bit divisions) instead of the multiply-only one (no Developer Settings entry) |

## beta 1.45 (Mission 145)

Beta 1.45's speed changes are exact (same pictures and behaviour) and have no switch. New files:

| File | Effect |
|---|---|
| `m145-native-on.txt` | OPT-IN experiment: hot ActionScript 1/2 blocks run as PowerPC machine code (Developer Settings "Native ActionScript 1/2 code") |
| `m145-lookup-big-on.txt` | OPT-IN experiment: 4,096-slot (224 KiB) ActionScript lookup cache instead of 1,024 (56 KiB) (Developer Settings "Large ActionScript lookup cache") |
| `m145-diag-on.txt` / `m145-diag-off.txt` | Developer Settings "Automatic diagnostics" On / Off (all automatic diagnostic files; the build's default otherwise: tester On, public Off) |

## beta 1.41 (Mission 141)

Since beta 1.41 most switches can also be set in SWFii: game list > 1 (Settings) > 2 (Developer Settings), saved in
`SD:/wiiflash/config/developer-settings.txt` (format: `docs/DEVELOPER_SETTINGS.md`). The files below keep working; the
Developer Settings screen lists the ones it finds, and "Legacy marker files: Ignore" turns all of them off at once.

| File | Effect |
|---|---|
| `m144-off.txt` | every switchable change of beta 1.44 (beta 1.43 behaviour); Developer Settings "Mission 144 changes: Off" |
| `m144-sessionreserve-off.txt` | the emergency memory reserve stays held across the end of a game (beta 1.43) |
| `m144-settle-off.txt` | no final memory trim/reading after a game ends |
| `m144-restartwatch-off.txt` | the beta 1.43 restart watchdog rule for games started right after an automatic restart |
| `m144-menureveal-off.txt` | a text question (e.g. "no saved controls") stays behind the black restart screen (beta 1.43) |
| `m144-tilestream-off.txt` | drawing into a large picture makes every touched piece a full texture first (beta 1.43) |
| `m144-tilebudget-off.txt` | no budget for full-size pieces of large pictures; 512-pixel pieces |
| `m144-rowtiles-off.txt` | row-by-row changes to a large picture leave its full-size pieces stale |
| `m144-cpufilter-off.txt` | applyFilter on a picture larger than a texture does nothing (beta 1.43) |
| `m144-filtersync-off.txt` | filtered pixels read back by the game use the beta 1.43 placement |
| `m144-scrollbounds-off.txt` | filtered clips showing a window (scrollRect) of a large picture can lose their filters (beta 1.43) |
| `m144-difference-off.txt` | blend mode Difference is drawn as Normal (beta 1.43) |
| `m144-vbcompact-off.txt` | one-colour shapes keep full-size vertices |
| `m144-texbudget-off.txt` | fixed 4 MB memory for compact copies of dropped pictures (beta 1.43) |
| `m144-avm1hold-off.txt` | ActionScript 1/2 compact code stays off after memory was short, also in the next game (beta 1.43) |
| `m144-eqfast-off.txt` | no fast path for ActionScript 1/2 number comparisons |
| `m144-alphastream-off.txt` | a JPEG picture's transparency is unpacked in one piece (beta 1.43) |
| `m144-swfzlib-off.txt` | compressed SWF files use the beta 1.43 decompressor state |
| `m144-loadretry-off.txt` | a game file load refused for memory fails at once instead of being retried (beta 1.43) |
| `m144-checkpoints-off.txt` | no crash checkpoints in SD:/wiiflash/diagnostics/ (Developer Settings "Crash checkpoints: Off") |
| `m143-off.txt` | every switchable change of beta 1.43 (beta 1.42 behaviour); Developer Settings "Mission 143 changes: Off" |
| `m143-pcode-off.txt` | ActionScript 1/2 blocks are always run by the byte interpreter again (beta 1.42), no predecoded form |
| `m143-fuse-off.txt` | predecoded ActionScript 1/2 blocks run each action separately (no combined action pairs) |
| `m143-texcode-off.txt` | a picture dropped from memory is not kept in an exact compact form; its rebuild decodes the source again (beta 1.42) |
| `m143-seams-off.txt` | smooth pictures drawn in pieces clamp at piece edges again (beta 1.42 seams) |
| `m143-invert-off.txt` | blend mode Invert is drawn as Normal again (beta 1.42) |
| `m143-region-off.txt` | a picture the game changes is sent again whole instead of only the changed area (beta 1.42) |
| `m142-off.txt` | every switchable change of beta 1.42 (beta 1.41 behaviour); Developer Settings "Mission 142 changes: Off" |
| `m142-prewarm-off.txt` | locks the program keeps for its whole run are made at their first use again (beta 1.41), not at start-up |
| `m142-pool-order-off.txt` | small-object pool pages are filled last-freed first again (beta 1.41) instead of lowest address first |
| `m142-tess-off.txt` | shapes are tessellated without fallible reservations again (beta 1.41; can stop SWFii when memory is short) |
| `m142-png-rows-off.txt` | a large PNG picture is decoded whole before it is split into bands again (beta 1.41) |
| `m142-band-z-off.txt` | a banded picture draw makes its depth plane mid-draw, infallibly, again (beta 1.41) |
| `m142-tilecode-off.txt` | idle full-resolution pieces of pictures larger than 1024 pixels are dropped to the reduced size again (beta 1.41) instead of being kept in an exact compact form |
| `m142-jpegstream-off.txt` | a JPEG texture rebuild decodes the whole picture first again (beta 1.41) instead of row by row |
| `m142-boxcrop-off.txt` | a rebuilt picture's visible part is cropped only when it is at most 60 % of the picture again (beta 1.41) |
| `m142-restartveto-off.txt` | Automatic return may restart again even after the previous automatic restart froze (beta 1.41) |
| `m141-off.txt` | every switchable change of beta 1.41 (beta 1.40 behaviour, including the restart on Return to Game List) |
| `m141-return-restart.txt` | Return to Game List always restarts SWFii (beta 1.40 way); default: direct return, restart only when memory did not come back |
| `m116-relaunch-off.txt` | Return to Game List always goes straight back, never restarts (= "Always direct"); no longer needed since 1.41 |
| `m141-bands-off.txt` | drawing into a picture larger than 1024 pixels renders the whole reduced picture at once again (beta 1.40; can stop SWFii when memory is short) |
| `m141-tiles-auto-off.txt` | pictures larger than 1024 pixels always use the reduced size (= "Memory saving"); default "Automatic": full-resolution tiles while enough memory is free |
| `m140-tiles-on.txt` | since 1.41 = "Full resolution": tiles even when memory is short (no longer needed for full resolution) |
| `m141-sessionlog-off.txt` | no `SD:/wiiflash/diagnostics/session-log.txt` |
| `m141-crashlog-off.txt` | no `crash-<number>.txt` copy of a FATAL screen in `SD:/wiiflash/diagnostics/` |

## beta 1.40 and 1.39 (Missions 140 and 139)

| File | Effect |
|---|---|
| `m140-off.txt` | every switchable change of beta 1.40 (beta 1.39 behaviour) |
| `m140-spare-off.txt` | empty small-object pool pages are kept between games again (1.39 behaviour) |
| `m140-warm-off.txt` | the XML entity tables are built at first use inside a game again (1.39 behaviour) |
| `m140-avm1-off.txt` | setting an existing variable of a plain ActionScript 2 object takes the general four-lookup path again |
| `m140-tiles-on.txt` | EXPERIMENTAL (off by default): pictures larger than 1024 pixels drawn and shown at full resolution in tiles (`m140-tile-256.txt` / `m140-tile-1024.txt`: tile size, default 512; at most 16 MB of tiles) |
| `m139-off.txt` | every switchable change of beta 1.39 (beta 1.38 behaviour) |
| `m139-recovery-off.txt` | BitmapData operations that cannot get memory are skipped as in 1.38; a sound refused for memory never completes (no silent stand-in) |
| `m139-prepare-off.txt` | no fallible preparation of BitmapData / morph shape / tessellation memory before changes (1.38 behaviour) |
| `m139-scaleddraw-off.txt` | BitmapData.draw into a picture larger than 1024 pixels is refused again (picture stays empty, as in 1.38) |
| `m139-fusedtile-off.txt` | JPEG pictures go through the RGBA row band again before the GX texture (same pixels) |

## beta 1.38 (Mission 138)

| File | Effect |
|---|---|
| `m138-off.txt` | every switchable change of beta 1.38 (beta 1.37 behaviour) |
| `m138-optional-off.txt` | optional copies (replayed sound samples, MP3 start check, ByteArray Error #1000) stop SWFii again when memory is refused |
| `m138-bmpretry-off.txt` | a BitmapData without texture memory stops SWFii again (no free-and-retry, no deferred draw) |
| `m138-cpubuf-off.txt` | the GPU's CPU drawing buffers are reserved the 1.37 way (infallible) |
| `m138-cmdreuse-off.txt` | each frame's drawing list is rebuilt as in 1.37 |
| `m138-pathfit-off.txt` | shape conversion reserves 20 KB per shape as in 1.37 |
| `m138-jpegreuse-off.txt` | JPEG unpacking allocates per row/block as in 1.37 |
| `m138-window-off.txt` | texture memory is freed by age only (no neighbouring-block window) as in 1.37 |
| `m138-restart-trace.txt` | (opt-in, not a rollback) Return to Game List shows each restart step on the screen |

## beta 1.37 (Mission 137)

| File | Effect |
|---|---|
| `m137-off.txt` | every switchable change of beta 1.37 |
| `m137-charback-off.txt` | big pictures of the game file keep the whole decode + CPU copy again (1.36; the SM63 1,760,000 B FATAL) |
| `m137-deferdecode-off.txt` | a still-refused picture decode takes the must-succeed path again (FATAL on refusal) |
| `m137-gxthread-off.txt` | the GX FIFO high watermark suspends the start-up (main) thread again instead of the GX-writing thread |
| `m137-gxresume-off.txt` | no resume of a thread suspended by the FIFO watermark after a GPU abort |
| `m137-gxwatch-off.txt` | no flip-thread watch for a GPU that stops mid-frame while the GX thread is suspended |
| `m137-pretex-off.txt` | a rebuilt texture is reserved only after its row source (JPEG decode) was built |
| `m137-exittrail-off.txt` | no "[M137 exit]" game-exit trail in restart-log.txt |

## beta 1.36 (Mission 136; tester build)

| File | Effect |
|---|---|
| `m136-off.txt` | every switchable change of beta 1.36 |
| `m136-gradient-off.txt` | radial gradients baked through the 64 KB temporary picture again |
| `m136-gpu-off.txt` | cache invalidations written while a frame is in flight; no full GX state re-issue after a GP recovery |
| `m136-residency-on.txt` | opt-in experiment: reuse-aware eviction order (off by default) |

## beta 1.34 (Mission 134)

| File | Effect |
|---|---|
| `m134-off.txt` | every switchable change of beta 1.34 |
| `m134-inframe-off.txt` | a texture rebuild refused for memory leaves the picture out of that frame again (1.33; Jurassic Fight Club dinosaurs blink) |
| `m134-bbox-off.txt` | textures rebuilt after a release hold the whole sampled area again, transparent margins included (1.33) |
| `m134-shaperetry-off.txt` | a shape prepared while memory ran out keeps its missing parts for good (1.33) |
| `m134-pieces-off.txt` | no 96 KB emergency reserve pieces when the whole 384 KB reserve cannot be taken back (1.33) |
| `m134-holdfb-off.txt` | a frame whose GPU wait timed out is put on the TV again (1.33) instead of keeping the last good picture |

## beta 1.33 (Mission 133)

| file | effect |
|---|---|
| `m133-off.txt` | every switchable change of beta 1.33 |
| `m133-pageref-off.txt` | a "?..." / "#..." / empty address is loaded relative to the game file again (Samurai Jack curtain returns) |
| `m133-jpegrows-off.txt` | JPEG textures are built from the whole decoded picture again (1.32) |
| `m133-decodeguard-off.txt` | no memory check / release of idle pictures before a whole-picture decode (1.32) |
| `m133-morphlazy-off.txt` | morph shapes keep their decoded outlines all game (1.32) |
| `m133-morph-off.txt` | a drawn morph-shape step keeps its decoded outline (1.32) |
| `m133-shapeest-off.txt` | the shape cache counts its memory as in 1.32 |

The build stamp on error screens and in the pause menu has no switch.

## beta 1.32 (Mission 132; also the Mission 131 engine changes that were not in the 1.31 package)

| file | effect |
|---|---|
| `m131-reserve-off.txt` | no 384 KB emergency memory reserve (as 1.31) |
| `m131-call-off.txt` | ActionScript 3 translator calls take the 1.31 path |
| `m131-numinline-off.txt`, `m131-vecinline-off.txt` | the translator's inline number / Vector steps off (1.31) |

The beta 1.32 controller default (Wii Remote (Vertical) button 1 = R), the game-folder rules and the lazy font outlines
have no switch: Reset in the controls screen chooses the defaults; a swfii.txt `main =` line fixes a folder's start file.

## beta 1.31 (Missions 130 and 131)

| file | effect |
|---|---|
| `m130-off.txt` | Stage3D frame storage is allocated anew every frame, as in 1.29 |
| `m130-recycle-off.txt` | the same (the only switchable change of Mission 130) |
| `m131-cow-off.txt` | copied bitmaps get their own pixel rows at once (no shared rows), as in 1.29 |
| `m128-jit-on.txt` contents (1.31) | `budget=` default 524288 (512 KB; 1.29: 196608) |

Compact objects are a build setting (build.py `--no-compact-objects` = the 1.29 object layout); packed 8-byte object
slots and Vector elements are opt-in build settings (`--compact-slots`, `--compact-vectors`), not in the release.

## beta 1.29 (Mission 129)

| File | Effect |
|---|---|
| `m129-off.txt` | every switchable change of beta 1.29 (the optional translators stay off too) |
| `m129-frameinit-off.txt` | a new ActionScript 3 function frame clears its whole frame, as in 1.28 |
| `m129-trivreject-off.txt` | triangles wholly outside the screen go through the full clipper, as in 1.28 |
| `m129-notekey-off.txt` | Stage3D state changes always update the diagnostics inventory, as in 1.28 |
| `m129-vcopy-off.txt` | the Stage3D vertex loop copies as in 1.28 |
| `m129-vjit-on.txt` (opt-in) | experimental Stage3D vertex-program-to-PowerPC translator ON (off by default) |
| `m128-jit-on.txt` contents (1.29) | `calls=0` `methods=0` `fast=0` `slot=0` `shared=0` `keep=0` `decay=0` turn off the 1.29 parts of the translator; `budget=` default 196608, `hot=` default 512 |

## beta 1.28 (Mission 128)

| File | Turns off |
|---|---|
| `m128-off.txt` | every switchable change of beta 1.28 (the optional machine-code translator and sliced cleanups stay off too) |
| `m128-gpushare-off.txt` | finished BitmapData pictures stay in main memory as well as graphics memory, as in 1.27 |
| `m128-nullobj-off.txt` | `object == null` on ordinary objects uses the general comparison, as in 1.27 |
| `m128-jit-on.txt` (opt-in) | experimental AVM2-to-PowerPC translator ON (off by default; contents may set `budget=<bytes> hot=<n> resume=0/1`) |
| `m128-gcslice-on.txt` (opt-in) | memory-pressure cleanups in short slices (off by default; contents `slice_ms=<n> loops=<n>`) |
| `m128-stackcache-on.txt` (opt-in) | experimental cached-operand-stack interpreter loop (off by default: no gain on PowerPC) |

## beta 1.27 (Mission 127)

| File | Turns off |
|---|---|
| `m127-off.txt` | every switchable change of beta 1.27 (two exact interpreter code changes have no switch and stay: the inline slot read and the removed per-step cleanup in the 1.25 fused steps) |
| `m127-cmpfuse-off.txt` | compare-and-branch / null-test fused AVM2 steps (separate compare and jump, as in 1.26) |
| `m127-s3dlane-off.txt` | one-component vertex-program operations and per-vertex clearing of only the registers read before written (every register cleared, every component computed, as in 1.26) |
| `m127-vgrow-off.txt` | Vector/Array storage of 8 KB and more grows by doubling, as in 1.26 (instead of by a quarter) |
| `m127-gcgrow-off.txt` | a low memory reading alone forces a full memory cleanup at most every 30 loops, as in 1.26 (instead of also needing 1 MB of growth) |

## beta 1.26 (Mission 126)

| File | Turns off |
|---|---|
| `m126-off.txt` | every change of beta 1.26 |
| `m126-gxrtt-off.txt` | Stage3D render-to-texture drawn by the GX graphics chip (every drawing on the CPU rasteriser, as in 1.25) |
| `m126-rttinplace-off.txt` | GPU render-to-texture copies written into the texture in place (a second copy of the texture, as in 1.25) |

## beta 1.25 (Mission 125)

| File | Turns off |
|---|---|
| `m125-off.txt` | every change of beta 1.25 |
| `m125-tiledraster-off.txt` | Stage3D render-to-texture drawn straight into the GX texture tiles (back to the banded untile/raster/re-tile of 1.24) |
| `m125-subgrid-off.txt` | the shared corner-point grid of subdivided Stage3D triangles (each sub-triangle computed on its own, as in 1.24) |
| `m125-clip-off.txt` | the Stage3D clipper shortcuts (whole triangles straight from the shaded vertices; clip planes that cut nothing skipped) |
| `m125-vertex-off.txt` | the direct path for plain `m44` (+ `mov`) Stage3D vertex programs (general interpreter, as in 1.24) |
| `m125-avm2fuse-off.txt` | fused ActionScript 3 instruction pairs/triples (read before any method is prepared) |
| `m125-refill-off.txt` | keeping the pixel memory of a BitmapData that is refilled and written again (every whole fill drops it, as in 1.24) |
| `m125-lazybands-off.txt` | making copyPixels row bands only for rows that change (every band made at once, as in 1.24) |
| `m125-input-off.txt` | reading HOME from every queued Wii Remote report (one reading per update, as in 1.24) |

## beta 1.24 (Mission 124)

| File | Turns off |
|---|---|
| `m124-off.txt` | every change of beta 1.24 |
| `m124-session-off.txt` | the piecewise clean restart on Return to Game List (back to the two-full-copy restart of 1.23, which falls back to the in-place return after big games), and the end-of-game release of Stage3D report texts |
| `m124-allocator-off.txt` | the small-object pool (requests up to 256 bytes go to newlib's malloc directly, as in 1.23) |
| `m124-saves-off.txt` | skipping SharedObject writes whose data is unchanged |
| `m124-s3d-off.txt` | Stage3D fragment programs in the CPU rasteriser on the pre-decoded interpreter |
| `m124-memstep-off.txt` | the bounded-slice memory-pressure collection (only has an effect together with the opt-in `m124-gc-slices-on.txt`) |
| `m124-avm2-off.txt`, `m124-bitmap-off.txt`, `m124-swfstorage-off.txt` | reserved names (no beta 1.24 change behind them) |

## beta 1.23 (Mission 123)

| File | Turns off |
|---|---|
| `m123-off.txt` | every change of beta 1.23 |
| `m123-s3dfast-off.txt` | Stage3D shaders run by the beta 1.22 interpreter (a fresh register set per vertex and per fragment evaluation, vertex copies in the triangle loop) |
| `m123-streambitmap-off.txt` | BitmapData pixels from a library image (JPEG or lossless) decoded into one contiguous buffer (as in 1.22) |
| `m123-writebands-off.txt` | BitmapData of 256 KB and more that a game writes with copyPixels made as one contiguous buffer (as in 1.22) |

## beta 1.22 (Mission 122)

| File | Turns off |
|---|---|
| `m122-off.txt` | every change of beta 1.22 |
| `m122-hbcexit-off.txt` | Exit to Homebrew Channel without the Homebrew Channel's reload stub (a forwarder start) goes to the Wii Menu (as in 1.21) instead of starting the installed Homebrew Channel |
| `m122-rttres-off.txt` | Stage3D render targets: a new full-size copy at every write after a present, no full-clear shortcut, depth/stencil allocated at every bind, the aborting fallback copy and a new band buffer per draw (as in 1.21) |
| `m122-s3dslots-off.txt` | Stage3D vertex-buffer slots appended for the rest of the session, never reused (as in 1.21) |
| `m122-jpegrows-off.txt` | BitmapData pixels from a JPEG library image decoded through the whole RGB24 image (as in 1.21) |

## beta 1.21 (Mission 121)

| File | Turns off |
|---|---|
| `m121-off.txt` | every change of beta 1.21 (the opt-in diagnostics switch is separate) |
| `m121-drawwin-off.txt` | BitmapData.draw renders the union of its region and the target's earlier pending area again (as in 1.20) |
| `m121-clipskip-off.txt` | a clip mask covering the whole draw window is drawn again (as in 1.20) |
| `m121-raster-off.txt` | software rasteriser texture sampling with floorf/roundf and vertex colours for textured draws (as in 1.20) |
| `m121-avm2stack-off.txt` | the ActionScript 3 value stack allocated as one 3.2 MB block at start (as in 1.20) |
| `m121-nocopy-off.txt` | sound bytes read from the SD card copied again when a sound starts (as in 1.20) |
| `m121-escape-off.txt` | no HOME/START 2-second escape from "STILL LOADING" (as in 1.20) |
| `m121-diag.txt` | opt-in: write SD:/wiiflash/m121-diag-log.txt (game start, first frame, slow frames, long scripts, refusals, escape, exit) |

## beta 1.20 (Mission 120)

| File | Turns off |
|---|---|
| `m120-off.txt` | every change of beta 1.20 |
| `m120-coderef-off.txt` | ActionScript 3 method bytecode read in place from the game file (a copy per method body, as in 1.19) |
| `m120-opshrink-off.txt` | prepared (verified) ActionScript 3 code kept without spare room (spare room kept, as in 1.19) |
| `m120-vtshare-off.txt` | identical class property tables shared between a class and its superclass / class object (one table each, as in 1.19) |
| `m120-objslim-off.txt` | an object's table for extra (dynamic) properties and its bound-method list made only when first used (made with every object, as in 1.19) |
| `m120-rttdirect-off.txt` | Stage3D drawing into a texture: textures sampled in place and the target drawn a strip at a time (full copies, as in 1.19; same picture) |

Not switchable (memory layout only, no behaviour change): each class property table entry keeps one name/namespace
pair inline instead of two.

## beta 1.19 (Mission 119)

| File | Turns off |
|---|---|
| `m119-off.txt` | every change of beta 1.19 |
| `m119-mp3stream-off.txt` | external MP3 files (`Sound.load`, `loadSound`) played from the SD card a piece at a time (whole file in memory, as in 1.18) |
| `m119-childmedia-off.txt` | large sounds/pictures of loaded child .swf files kept in `SD:/wiiflash/cache/` (kept in memory, as in 1.18) |
| `m119-cachelimit-off.txt` | the cache size limit (`media_cache_mib`, default 512 MB; 256 MB always left free), least-recently-played eviction and start-up cleanup (1.18 rules) |
| `m119-texmem-off.txt` | Stage3D texture memory savings: no memory before the first upload, 3-byte RGB uploads, and the smaller GX formats below (all textures RGBA8, as in 1.18) |
| `m119-texcompress-off.txt` | the lossy texture formats only (CMPR, RGB5A3); the exact IA8 format for grey textures stays on |

### Stage3D texture formats: approximations (switch `m119-texcompress-off.txt` = exact)

| Texture content | GX format | Memory | Exact? |
|---|---|---|---|
| grey (R = G = B), any alpha | IA8 | 1/2 of RGBA8 | yes |
| opaque colour, 128 x 128 or larger | CMPR (4-bit block compression) | 1/8 of RGBA8 | no: 4 colours per 4x4 block, 5/6/5-bit endpoints |
| colour with only fully transparent / fully opaque pixels, 128 x 128 or larger | RGB5A3 | 1/2 of RGBA8 | no: 5 bits per colour channel |
| anything else (soft alpha, small textures) | RGBA8 | as before | yes |

Measured on Run 3's textures (PC): seven 512 x 512 grey textures in IA8 (exact), one 128 x 128 CMPR texture (mean error
1.0, max 8 of 255 per channel), the 1024 x 1024 soft-alpha texture stays RGBA8; 3,672 KiB saved.

The `media_cache_mib` setting (0 to 512, 0 = no cache) is a line in `SD:/wiiflash/config/browser.txt`, not a switch file.

## beta 1.18 (Mission 118)

| File | Turns off |
|---|---|
| `m118-off.txt` | every change of beta 1.18 |
| `m118-autofolders-off.txt` | automatic game folders (only folders with a `swfii.txt` are games, as in 1.17) |
| `m118-media-ondemand-off.txt` | large sounds/pictures of a game read from `SD:/wiiflash/cache/` on demand (all kept in memory) |
| `m118-bitmapdata-off.txt` | library-image BitmapData decoded on first use and dropped while never written |
| `m118-texupload-off.txt` | Stage3D texture uploads of library images from a temporary decode |
| `m118-deadfunc-off.txt` | skipping unused `newfunction; pop` pairs in AVM2 code |
| `m118-stage3d-gx-off.txt` | Stage3D drawn by the Wii GPU (GX); back to the exact CPU rasteriser of 1.17 |
| `m118-regex-off.txt` | the big-endian fix of the regex engine (restores the old, wrong match positions) |
| `m118-script-time-off.txt` | the 120 s script time limit (back to Flash's 15 s) |
| `m118-hashorder-off.txt` | platform-independent `for..in` property order of AVM2 objects |

### Stage3D on the GPU: approximations (switch `m118-stage3d-gx-off.txt` = exact CPU path)

1. Colours computed per vertex are interpolated linearly in screen space (the CPU path is perspective-correct);
   textures stay perspective-correct.
2. A fragment program whose texture coordinate is computed is evaluated on an 8x8 subdivided triangle (piecewise-linear).
3. Colour values are clamped per vertex.
4. Blend factors GX cannot express are approximated (SourceAlpha/OneMinusSourceAlpha, the common case, is exact).
5. Stencil and scissor are ignored and a partial colour mask is approximated.
6. Not drawn (counted in Diagnostics): several textures in one program, cube or very large textures, results not linear
   in the texel, flow control or depth output, `kil` operands that vary within a draw, more than 196,608 vertices per frame.
7. Render-to-texture draws stay on the exact CPU rasteriser.

Also (since beta 1.16, both paths): only mip level 0 is sampled, `ddx`/`ddy` read 0, anisotropic filtering samples
bilinearly, `drawToBitmapData` is not available.

## beta 1.17 (Mission 117)

| File | Turns off |
|---|---|
| `m117-off.txt` | every change of beta 1.17 |
| `m117-swfii-off.txt` | game folders with `swfii.txt` (folders ignored) |
| `m117-multifile-off.txt` | multi-file loading (web address -> game folder, case-insensitive names, load log) |
| `m117-abcdomain-off.txt` | lazy game classes built in their own ABC domain (Cut the Rope fix) |
| `m117-font-off.txt` | the optional CJK font from `SD:/wiiflash/fonts/` |
| `m117-kbd-pointer-off.txt` | Wii Remote as the mouse with the USB keyboard |
| `m117-show-boot-text.txt` (or `m117-silent-boot-off.txt`) | the silent (black) first boot: shows the start-up text again |

## beta 1.16 - 1.16.2 (Missions 116, 116.1, 116.2)

| File | Turns off |
|---|---|
| `m116-off.txt` | every change of beta 1.16 |
| `m116-relaunch-off.txt` | clean self-restart for "Return to Game List" (in-process return as before) |
| `m116-lazy-off.txt` | lazy loading of a game's ActionScript 3 classes |
| `m116-gc-off.txt` | garbage collection under memory pressure |
| `m116-slab-off.txt` | the slab tier for small allocations refused by newlib |
| `m116-r15-off.txt` | windowed `BitmapData.draw` handing its render buffer over instead of copying it |
| `m1161-off.txt` | every change of beta 1.16.1 |
| `m1161-gxreset-off.txt` | GPU quiesce before a restart and the GPU reset at start-up |
| `m1161-gxwait-off.txt` | bounded waits for the GPU and the video interface (libogc's unbounded waits) |
| `m1161-watchdog-off.txt` | the restart watchdog (second restart, then the HOME message) |
| `m1162-off.txt` | every change of beta 1.16.2 |
| `m1162-show-restart-text.txt` | the silent restart: shows the start-up text after "Return to Game List" again |
| `m1162-scrollbar-off.txt` | the centred game-list scrollbar handle |

## Development missions before beta 1.16

| File | Turns off |
|---|---|
| `m115-off.txt` | every Mission 115 change |
| `m115-read-off.txt` | O(1) in-use memory count (M108 memory readings) |
| `m115-watch-off.txt` | the "still loading" freeze watchdog of M115 (M114 watchdog) |
| `m115-glyph-off.txt` | glyph coverage from outline edges only (M114: from every triangle edge) |
| `m115-mem-off.txt` | M115 memory paths (exact DefineShape record counts, never-written BitmapData registered row by row) |
| `m115-tick-off.txt` | M115 script/tick paths (inlined profile scopes) |
| `m114-off.txt` | every Mission 114 change |
| `m114-text-off.txt` | moving text at exact 1/4-pixel phases (the M113 glyph path) |
| `m114-mem-off.txt` | BitmapData pixels made on first use and ~128 KiB shape batch split |
| `m114-stage3d-off.txt` | Stage3D entirely (`createContext3D` fails) |
| `m113-off.txt` | every Mission 113 change |
| `m113-cliff-off.txt` | the fast exact glyph-coverage path (the M112 code exactly) |
| `m113-area-off.txt` | the area accumulation of the glyph-coverage path (keeps its exact clipping stage) |
| `m112-off.txt` | every Mission 112 change |
| `m112-ic-off.txt` | AVM1 lookup cache (inline cache) |
| `m112-frame-off.txt` | cheap refusals before calling large outlined AVM1 functions |
| `m111-off.txt` | every Mission 111 speed change (the UI fixes stay) |
| `m111-hitinit-off.txt`, `m111-hitcache-off.txt`, `m111-hitscope-off.txt` | the three hitTest bounds-cache changes |
| `m111-fifo32-off.txt` | one 32-bit GX FIFO write per index |
| `m110-off.txt` | every Mission 110 change |
| `m110-overlap-off.txt` | CPU/GPU overlap (flip thread, retire lists) |
| `m110-gc-off.txt` | releasing cache textures when AVM1 objects leave the display list |
| `m110-hit-off.txt` | hitTest bounds written into a caller-owned array |
| `m110-pending-off.txt` | skipping the pending-removal walk while nothing was marked |
| `m109-off.txt` | every Mission 109 AVM1 change |
| `m109-call-off.txt`, `m109-member-off.txt`, `m109-fuse-off.txt`, `m109-target-off.txt`, `m109-alloc-off.txt`, `m109-locals-off.txt` | each AVM1 core change of M109 (calls, clip GetMember, fused Push+Get, SetTarget scopes, allocations, locals) |
| `m108-off.txt` | every Mission 108 change |
| `m108-mem-off.txt` | O(1) memory reading |
| `m108-evict-off.txt` | age eviction that keeps small rebuilt textures while memory is ample |
| `m107-off.txt` | every Mission 107 change |
| `m107-cache-off.txt` | the EditText same-position move fix (shadow cache not invalidated) |
| `m107-glow-off.txt` | glow radius-0 skips |
| `m107-font-off.txt` | glyph-id cache |
| `m107-mem-off.txt` | memory check every 32 loops when calm |
| `m107-rec-off.txt` | recorder header written at start |
| `m106-off.txt` | every Mission 106 change |
| `m106-avm1-off.txt` | AVM1 string caches and SetMember-undefined skip |
| `m106-glow-off.txt` | offset glow fill |
| `m106-tiles-off.txt` | selective big-sheet tiles for bitmaps over 1024 px |
| `m106-rec-off.txt` | chunked, fsynced input-recording writer |
| `m105-off.txt` | every Mission 105 change |
| `m105-avm1-off.txt` | child-name scan length check |
| `m105-timer-off.txt` | profile scopes timed with the CPU timebase |
| `m104-off.txt` | every Mission 104 change |
| `m104-cache-off.txt` | exact ColorMatrix fast path |
| `m104-bigcache-off.txt` | unfiltered caches over 1024 px drawn uncached |
| `m104-retry-off.txt` | cache retry |
| `m104-tiles-off.txt` | big-sheet tiles (`m104-tiles-on.txt` = opt-in in M104) |
| `m103-off.txt` | every Mission 103 change |
| `m103-crop-off.txt` | exact crop textures |
| `m103-big-off.txt` | full-resolution crops of bitmaps over 1024 texels |
| `m103-cull-off.txt` | invisible shapes not drawn |
| `m103-scratch-off.txt` | reused eviction lists |
| `m102-off.txt` | every Mission 102 change (deferred texture registration, eviction order) |
| `m102-age-off.txt` | age-based texture eviction |
| `m100-off.txt` | every Mission 100 change |
| `m100-budget-off.txt` | Rust memory budget = boot heap - thread stacks - 1 MiB |
| `m100-avm1-off.txt` | AVM1 Push string-literal cache |
| `m99-off.txt` | every Mission 99 change |
| `m99-stack-off.txt` | 1 MiB player stack with native stack guard (4 MiB stack) |
| `m99-gx-off.txt` | probe before texture decode and retry backoff |
| `m98-off.txt` | every Mission 98 change |
| `m98-session-off.txt` | memory trim at game unload/load |
| `m98-gradient-off.txt` | exact radial-gradient octant bake |
| `m98-stack-off.txt` | stack fill for high-water marks |
| `m97-off.txt` | every Mission 97 change |
| `m97-bitmap-off.txt` | streamed downscale of bitmaps over 1024 px |
| `m97-avm1-off.txt` | AVM1 path epoch for clip-value pushes |
| `m97-shape-off.txt` | gradient stop table built once per bake |
| `m96-off.txt` | every Mission 96 change |
| `m96-session-off.txt` | session-survivor rules between games |
| `m96-small-off.txt` | tiny allocation tier |
| `m96-submit-off.txt` | anti-aliasing pass submitted by reference |
| `m95-off.txt` | every Mission 95 change |
| `m95-render-off.txt` | mask stencils that do not write alpha, colour-transform alpha fix |
| `m95-decode-off.txt` | direct row-by-row lossless bitmap -> GX texture decode |
| `m94-off.txt` | every Mission 94 change |
| `m94-overflow-off.txt` | small-block overflow into the GX region |
| `m94-residency-off.txt` | texture residency (eviction under memory pressure) |
| `m93-off.txt` | every Mission 93 change (tile-order glow filters, early sound decode) |
| `m92-off.txt` | every Mission 92 change (one-buffer lossless decode, glow memory) |
| `m92-overflow-off.txt` | retrying refused large allocations in the GX region |
| `m91-off.txt` | lazy AVM2 built-ins for AVM1 games |
| `m90-off.txt` | dirty-rectangle `BitmapData.draw` |
| `m76-off.txt` | deadline frame pacing (PAL/NTSC) |
| `m75-off.txt` | AVM1 variable/property lookup paths |
| `m74-off.txt` | AVM1 loop direct back-edges |
| `m73-off.txt` | AVM1 single-pass Push |
| `m72-off.txt` | number-key cache |
| `m71-off.txt` | AVM1 property lookups/dispatch |
| `m70-off.txt` | AVM1 number/boolean fast paths |
| `m69-off.txt` | AVM1 GetMember one-function path |
| `m69-present-off.txt` | no-wait present when behind |
| `m68-off.txt` | name-hash memo |
| `m67-off.txt` | property lookup cache |
| `m67-stage-off.txt` | Flash-like centred stage for NO_SCALE movies |
| `m66-off.txt` | AVM1 dispatch/Push/GetMember fast paths |
| `m63-off.txt` | AVM1/GC changes of Mission 63 |
| `m62-off.txt` | exact-size shape command lists |
| `m61-off.txt` | exact CPU blur/glow filters |
| `m61-fused-off.txt` | fused tiled blur |
| `m60-off.txt` | GX render-to-texture caches |
| `m59-off.txt` | faster garbage-collector pacing |
| `m58-off.txt` | tessellator buffer reuse, region adopting the bridge heap |
| `m57-region-off.txt` | the GX DMA region at the top of MEM2 |

## Opt-in files (diagnostics and experiments)

| File | Turns on |
|---|---|
| `m124-pool-64.txt` ... `m124-pool-1024.txt` | small-object pool threshold for tests (64, 128, 256, 512 or 1024 bytes; default 256) |
| `m124-gc-slices-on.txt` | experiment: memory-pressure collection in bounded slices (tried, no gain) |
| `m117-trace-log.txt` | SD trace log (Ruffle warnings/errors, picker events) |
| `m113-replay.txt` | input replay: first line = recording name, `measure_at=N` |
| `m105-inputrec.txt` | record the input of the next game started |
| `m104-profiler.txt` | Wii sampling profiler during Record Performance |
| `m112-var-on.txt` | experiment: GetVariable own values through the lookup cache |
| `m110-overlap-check.txt` | check mode for the CPU/GPU overlap |
| `m98-pin-trace.txt` | caller trace of tiny Rust allocations |
| `m97-blur-on.txt` | tile-order BlurFilter steps |
| `m104-tiles-on.txt` | big-sheet tiles (M104 opt-in, default since M106) |
| `m1161-test-stall.txt`, `m117-test-kbd-present.txt` | test only: simulate a stalled first frame / a connected keyboard |

The descriptions are one-line summaries of the comments where each switch is read in the source
(`src/wii.rs` start-up block, `src/m1*.rs`, `third_party/ruffle/core/src/wiiflash_*.rs`).
