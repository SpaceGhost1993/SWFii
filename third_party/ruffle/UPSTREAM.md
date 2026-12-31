# Ruffle (fork used by SWFii)

This folder holds the Ruffle crates SWFii builds, taken from upstream Ruffle and modified for the Wii.

- Upstream: https://github.com/ruffle-rs/ruffle
- Base commit: `7a5f3a15e35f61b11dbd9b83edd089851d20e792` (no newer upstream commits were merged)
- Licence: MIT OR Apache-2.0, unchanged (see `LICENSE.md` in this folder, identical to upstream).
- Included crates: `core` (with `core/common`, `core/macros`, `core/build_playerglobal`), `render` (with `render/naga-agal`,
  `render/pixel_bender`), `swf`, `video`, `wstr`, `flv`, `tools/asc` (Ruffle's bundled `asc.jar`, the ActionScript
  compiler used at build time to compile Ruffle's AVM1/AVM2 built-in classes; it needs Java).
- Left out: Ruffle's desktop/web frontends, the other render backends (wgpu, webgl, canvas), the video decoders,
  the `tests` folders and test fixtures. `Cargo.toml` here lists only the included crates; the paths between them were
  changed to fit this layout (`wstr`, `flv` and `tools/asc` came from the same commit, unchanged).

## What SWFii changed

The changes are for the Wii's memory (about 52 MB for the game) and CPU (a 729 MHz PowerPC, big-endian), and add
diagnostics. Most are behind `wiiflash_*` Cargo features (enabled by SWFii's own `Cargo.toml`) and marked with comments
that start `WiiFlash Mission NN` / `Mission NN`. Main areas:

- AVM1 (ActionScript 1/2) interpreter speed: property lookup caches, fast paths for push/get/set/dispatch, scope
  shortcuts, number fast paths.
- AVM2 (ActionScript 3) memory: lazily loaded built-in classes for AVM1 games, lazy game ABC, removal of dead
  `newfunction; pop` pairs, explicit byte order for hashing and for `uploadFromVector`.
- Display objects, shapes and bitmaps: lazy shape parsing, exact-size records, bitmap pixels decoded on first use,
  large SWF media read from the SD card on demand (`swf/src/wiiflash_spill.rs`).
- AVM1: code decoded once into a compact form, property places remembered per call site (`core/src/avm1/wiiflash_m143*.rs`).
- AVM2: a compiler for long loops (PowerPC machine code, `core/src/avm2/wiiflash_m128_jit.rs`, `core/src/wiiflash_ppc.rs`), combined
  steps, direct calls of small functions, compact storage of objects and lists, lists that grow and sort in pieces.
- Memory that is refused becomes a Flash error, a retry or a smaller piece instead of the end of the program.
- Large pictures in rows, squares and tiles; shapes built from the SWF in pieces.
- Stage3D: byte-order-correct buffer uploads and the hooks for SWFii's Stage3D renderer
  (`core/src/avm2/globals/flash/display3D`, `core/src/avm2/object/context3d_object.rs`; the CPU and GX renderer itself
  is SWFii's `crates/gx_renderer`).
- Rendering helpers: twips rounding, tessellator buffer reuse.
- Diagnostics: profiler hooks, memory tags, input log.

Every behaviour change has a rollback switch file on the SD card (see `docs/rollback-switches.md`).

### Files changed against upstream 7a5f3a15 (147 files)

```
Cargo.toml
core/Cargo.toml
core/common/Cargo.toml
core/common/src/avm_string/avm_string.rs
core/common/src/avm_string/context.rs
core/common/src/avm_string/interner.rs
core/common/src/avm_string/repr.rs
core/common/src/avm_string.rs
core/common/src/tag_utils.rs
core/common/src/xml.rs
core/src/avm1/activation.rs
core/src/avm1/function.rs
core/src/avm1/globals/array.rs
core/src/avm1/globals/bitmap_data.rs
core/src/avm1/globals/math.rs
core/src/avm1/globals/movie_clip.rs
core/src/avm1/object/script_object.rs
core/src/avm1/object/stage_object.rs
core/src/avm1/object.rs
core/src/avm1/object_reference.rs
core/src/avm1/property.rs
core/src/avm1/property_map.rs
core/src/avm1/runtime.rs
core/src/avm1/scope.rs
core/src/avm1/value.rs
core/src/avm1.rs
core/src/avm2/activation.rs
core/src/avm2/array.rs
core/src/avm2/bytearray.rs
core/src/avm2/class.rs
core/src/avm2/domain.rs
core/src/avm2/dynamic_map.rs
core/src/avm2/error.rs
core/src/avm2/function.rs
core/src/avm2/globals/array.rs
core/src/avm2/globals/avmplus.rs
core/src/avm2/globals/flash/crypto.rs
core/src/avm2/globals/flash/display/bitmap_data.rs
core/src/avm2/globals/flash/display/graphics.rs
core/src/avm2/globals/flash/display/loader_info.rs
core/src/avm2/globals/flash/display/movie_clip.rs
core/src/avm2/globals/flash/display/shader_job.rs
core/src/avm2/globals/flash/display3D/context_3d.rs
core/src/avm2/globals/flash/display3D/index_buffer_3d.rs
core/src/avm2/globals/flash/display3D/textures/cube_texture.rs
core/src/avm2/globals/flash/display3D/textures/rectangle_texture.rs
core/src/avm2/globals/flash/display3D/textures/texture.rs
core/src/avm2/globals/flash/display3D/vertex_buffer_3d.rs
core/src/avm2/globals/flash/media/sound.rs
core/src/avm2/globals/flash/media/sound_mixer.rs
core/src/avm2/globals/flash/net/URLVariables.as
core/src/avm2/globals/flash/system/application_domain.rs
core/src/avm2/globals/flash/utils/byte_array.rs
core/src/avm2/globals/flash/utils.rs
core/src/avm2/globals/function.rs
core/src/avm2/globals/math.rs
core/src/avm2/globals/string.rs
core/src/avm2/globals/vector.rs
core/src/avm2/globals.rs
core/src/avm2/method.rs
core/src/avm2/object/array_object.rs
core/src/avm2/object/bytearray_object.rs
core/src/avm2/object/class_object.rs
core/src/avm2/object/context3d_object.rs
core/src/avm2/object/event_object.rs
core/src/avm2/object/function_object.rs
core/src/avm2/object/script_object.rs
core/src/avm2/object/vector_object.rs
core/src/avm2/object.rs
core/src/avm2/op.rs
core/src/avm2/optimizer/peephole.rs
core/src/avm2/optimizer/type_aware.rs
core/src/avm2/optimizer.rs
core/src/avm2/property_map.rs
core/src/avm2/regexp.rs
core/src/avm2/scope.rs
core/src/avm2/script.rs
core/src/avm2/stack.rs
core/src/avm2/traits.rs
core/src/avm2/value.rs
core/src/avm2/vector.rs
core/src/avm2/verify.rs
core/src/avm2/vtable.rs
core/src/avm2.rs
core/src/avm_rng.rs
core/src/backend/audio/decoders/mp3.rs
core/src/backend/audio/decoders.rs
core/src/backend/audio/mixer.rs
core/src/backend/audio.rs
core/src/backend/navigator.rs
core/src/backend/ui.rs
core/src/binary_data.rs
core/src/bitmap/bitmap_data.rs
core/src/bitmap/operations/copy_on_cpu.rs
core/src/bitmap/operations.rs
core/src/character.rs
core/src/context.rs
core/src/debug_ui/avm2.rs
core/src/display_object/avm1_button.rs
core/src/display_object/avm2_button.rs
core/src/display_object/bitmap.rs
core/src/display_object/container.rs
core/src/display_object/edit_text.rs
core/src/display_object/graphic.rs
core/src/display_object/loader_display.rs
core/src/display_object/morph_shape.rs
core/src/display_object/movie_clip.rs
core/src/display_object/stage.rs
core/src/display_object/text.rs
core/src/display_object/video.rs
core/src/display_object.rs
core/src/drawing.rs
core/src/ecma_conversions.rs
core/src/font/font_face.rs
core/src/font/glyph.rs
core/src/font.rs
core/src/frame_lifecycle.rs
core/src/html/layout/context.rs
core/src/html/layout.rs
core/src/i18n.rs
core/src/lib.rs
core/src/library.rs
core/src/limits.rs
core/src/loader.rs
core/src/orphan_manager.rs
core/src/player.rs
core/src/system_properties.rs
core/src/tag_utils.rs
core/src/tessellation_cache.rs
render/Cargo.toml
render/naga-agal/Cargo.toml
render/pixel_bender/Cargo.toml
render/src/backend.rs
render/src/bitmap.rs
render/src/commands.rs
render/src/lib.rs
render/src/matrix.rs
render/src/shape_utils.rs
render/src/tessellator.rs
render/src/utils.rs
swf/Cargo.toml
swf/src/avm2/read.rs
swf/src/avm2/types.rs
swf/src/error.rs
swf/src/lib.rs
swf/src/read.rs
swf/src/test_data.rs
```

### Files added by SWFii (50 files)

```
Cargo.lock
core/src/avm1/wiiflash_m109_tests.rs
core/src/avm1/wiiflash_m143.rs
core/src/avm1/wiiflash_m143_exec.rs
core/src/avm1/wiiflash_m145_native.rs
core/src/avm1/wiiflash_m146_census.rs
core/src/avm2/m155_lean.rs
core/src/avm2/m155_native.rs
core/src/avm2/m156_slots.rs
core/src/avm2/optimizer/m155_clean.rs
core/src/avm2/optimizer/wiiflash_m125_fuse.rs
core/src/avm2/optimizer/wiiflash_m127_fuse.rs
core/src/avm2/packed_value.rs
core/src/avm2/wiiflash_m128_jit.rs
core/src/backend/audio/wiiflash_m119.rs
core/src/display_object/m155_walk.rs
core/src/memtag.rs
core/src/shape_cache.rs
core/src/wiiflash_inputlog.rs
core/src/wiiflash_m109.rs
core/src/wiiflash_m110.rs
core/src/wiiflash_m111.rs
core/src/wiiflash_m112.rs
core/src/wiiflash_m120.rs
core/src/wiiflash_m121.rs
core/src/wiiflash_m127.rs
core/src/wiiflash_m128.rs
core/src/wiiflash_m129.rs
core/src/wiiflash_m130_census.rs
core/src/wiiflash_m133_tree.rs
core/src/wiiflash_m138.rs
core/src/wiiflash_m139.rs
core/src/wiiflash_m140.rs
core/src/wiiflash_m142.rs
core/src/wiiflash_m146.rs
core/src/wiiflash_m150.rs
core/src/wiiflash_m151r.rs
core/src/wiiflash_m155.rs
core/src/wiiflash_m1552.rs
core/src/wiiflash_m156.rs
core/src/wiiflash_m156_probe.rs
core/src/wiiflash_ppc.rs
core/src/wiiflash_profile.rs
core/src/wiiflash_push.rs
render/src/wiiflash_m142.rs
render/src/wiiflash_pieces.rs
rustfmt.toml
swf/src/wiiflash_pack.rs
swf/src/wiiflash_seg.rs
swf/src/wiiflash_spill.rs
```
