# Rollback switches

Almost every change to SWFii's behaviour since its development missions can be turned off by an **empty file** in
`SD:/wiiflash/`. SWFii checks for these files when it starts. They exist for comparisons and bug hunting: a normal
player never needs them. Delete the file to turn the change back on.

`mNN` is the development mission that made the change; `mNN-off.txt` turns off every change of that mission at once.
Missions 116 and later shipped as public betas (m116 = beta 1.16, m1161 = 1.16.1, m1162 = 1.16.2, m117 = 1.17,
m118 = 1.18). Earlier missions (before the first public release) have no file per beta.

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
