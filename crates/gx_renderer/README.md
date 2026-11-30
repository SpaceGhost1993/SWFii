# wiiflash_gx — Ruffle RenderBackend for the Wii GX GPU

Reusable Rust crate implementing Ruffle's `RenderBackend` + `CommandHandler`
(pinned Ruffle 7a5f3a15 overlay) on the Nintendo Wii GPU through libogc GX.

```
Ruffle core ──CommandList──▶ GxRenderBackend<D: GxDevice> ──DrawParams──▶ D
   │ register_shape                (src/backend.rs)                    ├─ OgcDevice  (Wii)  src/ogc.rs → c/wiigx.c → libogc GX
   └─ ShapeTessellator (Ruffle's own, lyon)                            └─ SoftDevice (PC)   src/soft.rs (GX-semantics emulation, tests only)
```

* Geometry: Ruffle's own `ShapeTessellator`; vertices become 12-byte GX vertex
  arrays (POS XY f32 + CLR0 RGBA8), 32-byte aligned and cache-flushed once at
  registration; per frame only GX state + 16-bit indices go through the FIFO.
* Colour transform: one TEV stage, `out = src * C1 + C2` (mult 0..1, add signed).
* Textures: GX_TF_RGBA8 (tiled 4x4, AR/GB planes), texcoords generated from
  object-space position with a 2x4 texture matrix.
* Masks: GX has no stencil buffer; Ruffle's WebGL stencil state machine is
  reproduced with the 24-bit depth buffer (depth value = mask nesting level).
* Lifetime: every shape/bitmap handle used in a frame is kept alive until the
  frame's `GX_DrawDone`, so DMA memory is never freed while the GPU reads it.
* `Stats` counts every approximation/unsupported feature; nothing is silently faked.

## Capability matrix (Phase A)

Priority: 1 = first visual milestone, 2 = needed for common games, 3 = deferred.

| Feature | Prio | Status |
|---|---|---|
| Background clear colour | 1 | implemented |
| Solid fills (tessellated, incl. curves) | 1 | implemented |
| Strokes (tessellated by Ruffle) | 1 | implemented |
| Affine transforms (translate/scale/rotate/skew), nesting | 1 | implemented |
| Alpha (vertex alpha, display-object alpha) | 1 | implemented |
| Draw order | 1 | implemented (painter's order of the command list) |
| Colour transforms (mult 0..1, add -1..1) | 1 | implemented; mult > 1 or < 0 clamped + counted |
| Bitmaps (DefineBits*, BitmapData), render_bitmap | 1 | implemented, RGBA8 textures, nearest/bilinear |
| BitmapData updates (update_texture) | 2 | implemented (whole-texture re-tile) |
| Bitmap fills (clamp; repeat on power-of-two) | 2 | implemented; repeat on non-pow2 → clamp + counted |
| Bitmaps > 1024 px | 2 | downscaled to fit + counted |
| Linear gradients (pad/reflect/repeat) | 2 | implemented (256x4 baked texture, GX wrap) |
| Radial / focal gradients | 2 | implemented (64x64 baked texture); non-pad spread / linearRGB counted as approximate |
| Single-level masks (clip layers, `mask` property) | 2 | implemented (depth-buffer levels) |
| Nested masks (depth ≥ 2) | 2 | APPROXIMATED: clipped to innermost mask only, counted |
| Blend: normal, add, multiply, screen, subtract | 2 | implemented via GX_SetBlendMode |
| Blend: layer | 2 | drawn as normal (correct when children don't overlap), counted |
| Blend: darken, lighten, difference, invert, alpha, erase, overlay, hardlight | 3 | UNSUPPORTED → normal, counted |
| Alpha masks (render_alpha_mask) | 3 | UNSUPPORTED → content drawn unclipped, counted |
| Filters (blur, glow, drop shadow, ...) | 3 | UNSUPPORTED (is_filter_supported = false) |
| cacheAsBitmap / offscreen render / BitmapData.draw | 3 | UNSUPPORTED (is_offscreen_supported = false) |
| Stage3D / Context3D | 3 | UNSUPPORTED (error returned) |
| Pixel Bender shaders | 3 | UNSUPPORTED (error returned) |
| Text (device fonts) | 2 | not available: no default font is bundled yet |
| Video | 3 | not implemented |

## Memory

Vertex arrays and textures are ordinary Rust allocations (32-byte aligned)
and therefore come from the same libogc heap as Ruffle (MEM1, spilling into
MEM2). The Wii GPU can fetch vertex arrays and textures from MEM2 as well as
MEM1 (common homebrew practice), so this is expected to be valid for these
resources; it is NOT yet confirmed on this project's hardware test. External framebuffers (XFB) are allocated by
libogc in MEM1 with `SYS_AllocateFramebuffer`; the GX FIFO (256 KiB) comes
from `memalign(32)`. `device_bytes_live()` reports the GX buffer total.

## Tests

`cargo test -p wiiflash_gx` (PC): GX RGBA8 tiling layout and round trip,
alignment, colour-transform quantisation, downscaling. The full pipeline is
exercised on PC by `experiments/ruffle-wii-graphics` (`gfx-host-run`), which
renders real SWFs through real Ruffle into `SoftDevice` and writes PNGs.
`SoftDevice` emulates the semantics the backend relies on; it does not prove
real GX behaviour, which needs a hardware test.
