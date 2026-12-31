//! `GxRenderBackend`: Ruffle's `RenderBackend` + `CommandHandler` on a `GxDevice`.
//!
//! Geometry comes from Ruffle's own `ShapeTessellator` (vertices in pixels,
//! straight-alpha colours, fill indices first so `mask_index_count` is a prefix).
//! Each tessellated draw becomes a DMA vertex array (32-byte aligned, flushed
//! once at registration) plus 16-bit indices; per-frame work is only GX state +
//! index submission. Masks reproduce Ruffle's WebGL stencil state machine with
//! the depth buffer (GX has no stencil): depth level == mask nesting level.

use ruffle_render::wiiflash_pieces::Pieces; // Mission 155.2 (G)
use crate::filters;
use crate::soft::SoftDevice;
use ruffle_render::filters::Filter;
use crate::device::{self, AlignedBuf, DrawParams, GxDevice, GxVertex, Verts, blend, prim, wrap, zmode};
use crate::texels::{self, BakedGradient, MAX_TEX_DIM, TexImage};
use ruffle_render::backend::{
    BitmapCacheEntry, Context3D, Context3DProfile, PixelBenderOutput, PixelBenderTarget, RenderBackend,
    ShapeHandle, ShapeHandleImpl, ViewportDimensions,
};
use ruffle_render::bitmap::{
    Bitmap, BitmapHandle, BitmapHandleImpl, BitmapSource, PixelRegion, PixelSnapping, RgbaBufRead, SyncHandle,
};
use ruffle_render::commands::{CommandHandler, CommandList, RenderBlendMode};
use ruffle_render::error::Error;
use ruffle_render::matrix::Matrix;
use ruffle_render::pixel_bender::{PixelBenderShader, PixelBenderShaderHandle};
use ruffle_render::pixel_bender_support::PixelBenderShaderArgument;
use ruffle_render::quality::StageQuality;
use ruffle_render::shape_utils::DistilledShape;
use ruffle_render::tessellator::{DrawType, ShapeTessellator};
use ruffle_render::transform::Transform;
use std::any::Any;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use swf::{BlendMode, Color, Twips};

/// Mission 51: colour transforms of premultiplied textures in premultiplied form (on); off = the M50 one-stage form.
pub static M51_PREMUL_CT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 52: CPU renders (cacheAsBitmap/filter caches, BitmapData.draw) reuse their buffers (on); off = the M51
/// path, which allocated and freed four to five w*h-sized buffers per render. Same pixels either way.
pub static M52_SCRATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 90: BitmapData.draw on the CPU converts and rasterises only the draw's dirty rectangle (a windowed target in
/// image coordinates) instead of the whole bitmap (a rectangle covering the whole bitmap does the M89 work). A draw that might
/// write outside the rectangle is rendered again over the whole bitmap (the M89 path), so results are identical.
/// Off switch: sd:/wiiflash/m90-off.txt (Wii) / WIIFLASH_M90_OFF=1 (PC harness).
#[path = "backend_m152.rs"]
pub mod m152_band;
pub static M90_WINDOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 90, PC tests: every windowed draw is also rendered by the M89 whole-bitmap path and both results (the whole
/// GX texture and the synced rectangle) are compared; the M89 result is kept. Counts in Stats::m90_verify_*.
pub static M90_VERIFY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Mission 116 (R15): a windowed BitmapData.draw (M90) hands its kept render buffer to the sync handle instead of an
/// exact-size copy of it (one window-sized allocation less while the draw's pixels wait to be read; Run 3's frame-1
/// failure was such a copy). When the handle is dropped the buffer comes back for the next render (M116_RECYCLE). Same
/// pixels. Off switch: sd:/wiiflash/m116-r15-off.txt / m116-off.txt (Wii), WIIFLASH_M116_R15_OFF=1 (PC harness).
pub static M116_R15: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 116 (R15): the buffer of the last dropped windowed sync handle, taken by the next windowed render (one
/// buffer at most; a second one is freed).
static M116_RECYCLE: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
/// Mission 142 (B, PC measurement only, WIIFLASH_M142_TILE_MEASURE): after each tile render, its size as one colour
/// (uniform) and as a run-length code over its texels in GX order (2-byte header per run: a repeat of one texel or n
/// literal texels): the data for choosing a lossless cold-tile representation.
pub static M142_TILE_MEASURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Mission 142 (B): (uniform, run-length bytes) of a GX RGBA8 tiled texture (see M142_TILE_MEASURE).
pub fn m142_tile_cost(data: &[u8]) -> (bool, usize) {
    let texel = |k: usize| -> u32 {
        let (b, i) = (k / 16 * 64, k % 16 * 2);
        u32::from_be_bytes([data[b + i], data[b + i + 1], data[b + 32 + i], data[b + 32 + i + 1]])
    };
    let n = data.len() / 4;
    if n == 0 {
        return (true, 0);
    }
    let (mut size, mut k, mut lit) = (0usize, 0usize, 0usize);
    let first = texel(0);
    let mut uniform = true;
    while k < n {
        let v = texel(k);
        uniform &= v == first;
        let mut r = 1;
        while k + r < n && r < 32767 && texel(k + r) == v {
            r += 1;
        }
        if r >= 3 {
            if lit > 0 {
                size += 2 + lit * 4;
                lit = 0;
            }
            size += 2 + 4;
            k += r;
        } else {
            lit += r;
            if lit >= 32767 {
                size += 2 + lit * 4;
                lit = 0;
            }
            k += r;
        }
    }
    if lit > 0 {
        size += 2 + lit * 4;
    }
    (uniform, size)
}

/// Mission 142 (E4): true when rendering `c` can write the CPU depth plane (masks, also inside blend layers and alpha
/// masks), i.e. when SoftDevice::shade will make the depth plane.
pub fn m142_uses_depth(c: &CommandList) -> bool {
    use ruffle_render::commands::Command;
    c.wiiflash_iter().any(|x| match x {
        Command::PushMask | Command::ActivateMask => true,
        Command::Blend(inner, _) => m142_uses_depth(inner),
        Command::RenderAlphaMask { maskee_commands, mask_commands, .. } => m142_uses_depth(maskee_commands) || m142_uses_depth(mask_commands),
        _ => false,
    })
}
/// Mission 142 (E4): the depth plane of a banded draw (M141 B) is reserved with the band scratch, fallibly (refused ->
/// thinner bands), instead of being allocated infallibly at the first mask write. Off = M141.
pub static M142_BAND_Z: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 155.1 (B2): the player thread's thread-locals (see ruffle_core::wiiflash_m142::prewarm_thread).
pub fn m1551_prewarm_thread() {
    let _ = crate::memtag::current();
    crate::soft::m1551_prewarm();
    crate::s3d::m1551_prewarm();
}
/// Mission 142 (A2): every lazily made lock of this crate made now, at boot (before any game). A std `Mutex` on the
/// Wii boxes its OS mutex at the first lock and a static never frees it: when the first lock happened during a game,
/// that 16-byte box outlived the game wherever it was placed (Dolphin, SM63 -> game list: M116_RECYCLE's box kept a
/// 16 KiB pool page alive high in MEM2 and 11.8 MB of freed heap below the top with it). Nothing else changes.
pub fn m142_prewarm() {
    drop(M116_RECYCLE.lock());
    #[cfg(not(target_os = "rvl-ios"))]
    m103v::m142_prewarm();
    crate::m110::m142_prewarm();
    crate::s3d::m142_prewarm();
}
/// Mission 52: frames without any CPU render after which the reusable buffers are freed.
pub const M52_SCRATCH_IDLE_FRAMES: u64 = 8;
/// Mission 53: cacheAsBitmap/filter caches are drawn and filtered inside their own GX texture buffer (on); off = the
/// M52 path (separate w*h*4 image + w*h*3 colour + w*h alpha buffers, then a copy into the texture). Same pixels.
pub static M53_IN_PLACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 60: cacheAsBitmap/filter caches drawn by the GX into the EFB and copied into their texture
/// (GxDevice::rtt_*), with the CPU rasteriser as the fallback. Filters stay on the CPU. On by default; the Wii turns it
/// off with SD:/wiiflash/m60-off.txt, the PC harness with WIIFLASH_M60_OFF (then exactly M59).
pub static M60_GX_CACHE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 96: true = the first anti-aliasing pass replays the frame's command list by reference (no deep copy);
/// false = sd:/wiiflash/m96-submit-off.txt (M95: clone per frame). Passes replayed by reference (cumulative).
pub static M96_SUBMIT_REF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static M96_SUBMIT_REF_PASSES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 95: during a GX render-to-texture (M60) the EFB has an alpha channel and GX_SetAlphaUpdate(GX_TRUE); colour
/// writes and alpha writes are separate GX bits, so a mask-stencil draw (colour write off) still wrote ALPHA into the
/// cache texture: the mask's shape became opaque over transparent (cleared, black) pixels. On = alpha writes follow
/// colour writes (as in Flash: a mask only changes depth). Off (m95-render-off.txt) = M60..M94 behaviour.
pub static M95_MASK_ALPHA_FIX: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 95: a premultiplied texel with alpha 0 stays transparent under a positive alpha offset (Ruffle's bitmap
/// shader leaves alpha-0 texels alone). M51-M94 lit up the whole rectangle of a cached object / bitmap with an alpha
/// offset. Switched with M95_MASK_ALPHA_FIX (m95-render-off.txt).
pub static M95_CT_ALPHA0_FIX: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 95: the render-fix flags for wiigx.c (bit 0 mask alpha, bit 1 alpha-0 texels).
pub fn m95_render_flags() -> i32 {
    use std::sync::atomic::Ordering::Relaxed;
    M95_MASK_ALPHA_FIX.load(Relaxed) as i32 | (M95_CT_ALPHA0_FIX.load(Relaxed) as i32) << 1
}

/// Mission 60: true if every command of a cache can be drawn by the render-to-texture path: shapes, bitmaps,
/// rectangles, lines and masks under the normal blend mode (LAYER is drawn as normal on both paths). Other blend
/// modes, Stage3D and alpha masks keep the CPU path.
/// Mission 60: a cache larger than the device's region (the EFB) is drawn in up to this many regions (textures are at
/// most 1024 x 1024 and caches at most 640 x 512 pixels, so 2 suffice; 4 is a bound, not a target).
const M60_MAX_REGIONS: u32 = 4;

fn m60_gx_supported(list: &CommandList) -> bool {
    use ruffle_render::commands::Command as C;
    list.wiiflash_iter().all(|c| match c {
        C::Blend(inner, mode) => {
            matches!(mode, RenderBlendMode::Builtin(BlendMode::Normal) | RenderBlendMode::Builtin(BlendMode::Layer)) && m60_gx_supported(inner)
        }
        C::RenderStage3D { .. } | C::RenderAlphaMask { .. } => false,
        _ => true,
    })
}
/// Mission 53: a resized cache's texture buffer is reused by its replacement when it fits (on; see CachePool);
/// off = M52 (always a new zeroed block of the exact size). Same pixels.
pub static M53_POOL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 54: static shapes reuse their one cached tessellation at every scale (on). Off = M53: Ruffle tessellates
/// an identical copy whenever the scale moves 2x away from the cached ones (up to 4 per shape).
pub static M54_SHARE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 54: idle static-shape geometry is freed and rebuilt at its next draw (on). Off = M53 (kept forever).
pub static M54_EVICT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 54: resident static-shape geometry (vertex + index bytes) above which idle shapes are freed.
pub static M54_BUDGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(M54_DEFAULT_BUDGET);
pub const M54_DEFAULT_BUDGET: usize = 3 << 20;
/// Mission 54: frames without a draw before a static shape may be freed.
pub static M54_MIN_IDLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(M54_DEFAULT_MIN_IDLE);
pub const M54_DEFAULT_MIN_IDLE: u32 = 300;
/// Mission 54: frames between censuses / eviction passes (M53: 120).
pub static M54_EVERY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(M54_DEFAULT_EVERY);
pub const M54_DEFAULT_EVERY: u32 = 30;
/// Mission 54: morph-shape ratio frames (each ratio of a shape tween is its own tessellation, usually drawn once per
/// tween) have their own budget and a short idle time; they are rebuilt from the interpolated shape Ruffle keeps.
pub static M54_MORPH_BUDGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(M54_DEFAULT_MORPH_BUDGET);
pub const M54_DEFAULT_MORPH_BUDGET: usize = 1 << 20;
pub static M54_MORPH_MIN_IDLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(M54_DEFAULT_MORPH_MIN_IDLE);
pub const M54_DEFAULT_MORPH_MIN_IDLE: u32 = 30;
/// Mission 54: compare a signature of the freed geometry with the rebuilt geometry (on; counted, never fatal).
pub static M54_VERIFY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 52: the CPU-render buffers kept between renders (see M52_SCRATCH): the RGBA image (initial pixels, then
/// the result) and the CPU target's colour, alpha and depth planes.
#[derive(Default)]
struct OffscreenScratch {
    rgba: Vec<u8>,
    rgb: Vec<[u8; 3]>,
    alpha: Vec<u8>,
    z: Vec<u32>,
    /// Mission 53: four image rows, for re-tiling a cache texture in place.
    band: Vec<u8>,
    last_used_frame: u64,
}
impl OffscreenScratch {
    fn bytes(&self) -> usize {
        self.rgba.capacity() + self.rgb.capacity() * 3 + self.alpha.capacity() + self.z.capacity() * 4 + self.band.capacity()
    }
}

/// Counters for supported work and for every approximation / unsupported
/// feature that was encountered (never silently dropped).
#[derive(Default, Debug, Clone)]
pub struct Stats {
    pub frames: u64,
    /// Mission 51: premultiplied-texture draws whose colour transform has a colour offset (now applied per texel
    /// alpha), and those with an alpha offset (colour approximated, see device::premultiplied_color_transform).
    pub premul_ct_add: u64,
    pub premul_ct_draws: u64,
    pub premul_ct_alpha_offset: u64,
    /// Mission 52: CPU renders that reused the kept buffers without allocating, that had to grow them, how often
    /// the buffers were freed after being idle, and their largest size.
    pub m52_scratch_reuses: u64,
    pub m52_scratch_grows: u64,
    pub m52_scratch_releases: u64,
    pub m52_scratch_peak_bytes: u64,
    /// Mission 53: cache renders drawn inside their own texture buffer; draws of a texture whose buffer was lent to
    /// such a render at that moment (not drawn, counted; not expected: a cache does not contain itself); cache
    /// textures that reused a pooled buffer, that were made new (with headroom: a resize; exact: first texture), and
    /// pooled buffers freed unused.
    pub m53_in_place_renders: u64,
    /// Mission 60: cache renders drawn by the GX (render to texture), those of them with filters (CPU), CPU fallbacks
    /// because the cache needs more than M60_MAX_REGIONS regions, because a command is not supported, or because the device
    /// refused; CPU time of the GX path (including the GPU wait) and its worst single render, microseconds.
    pub m60_gx_renders: u64,
    pub m60_gx_filtered: u64,
    /// Mission 60: GX cache renders drawn in more than one region (larger than the EFB).
    pub m60_gx_split: u64,
    /// Mission 95: mask stencils drawn (push + clear) inside GX render-to-texture caches, and the caches that had one
    /// (= the cache textures the M60-M94 Wii alpha write turned partly opaque black).
    pub m95_rtt_mask_draws: u64,
    pub m95_rtt_masked_caches: u64,
    pub m60_fallback_size: u64,
    pub m60_fallback_cmd: u64,
    pub m60_fallback_refused: u64,
    pub m60_gx_us: u64,
    pub m60_gx_wait_us: u64,
    pub m60_gx_worst_us: u64,
    /// Mission 60: CPU cache renders (the M53 path) and their time, microseconds, for the same comparison.
    pub m60_cpu_renders: u64,
    pub m60_cpu_us: u64,
    pub m53_busy_texture_draws: u64,
    pub m53_pool_reuses: u64,
    pub m53_pool_new_headroom: u64,
    pub m53_pool_new_exact: u64,
    pub m53_pool_freed: u64,
    /// Mission 53 census (every M53_CENSUS_EVERY frames): frame, live shapes, their vertex and index bytes, and
    /// [shapes, bytes] not drawn for 60+ and for 600+ frames.
    pub m53_census_frame: u64,
    pub m53_shapes_live: u64,
    pub m53_shape_vbuf_bytes: u64,
    pub m53_shape_idx_bytes: u64,
    pub m53_idle60: [u64; 2],
    pub m53_idle600: [u64; 2],
    /// Mission 54: census by registration origin (static, static scale variant, morph, drawing, glyph, other):
    /// [resident shapes, resident vertex+index bytes] each.
    pub m54_by_origin: [[u64; 2]; 6],
    /// Mission 54: evicted static shapes and the bytes they had, at the last census.
    pub m54_evicted_now: [u64; 2],
    /// Mission 54: eviction totals: shapes, bytes.
    pub m54_evictions: u64,
    pub m54_evicted_bytes: u64,
    /// Mission 54: rebuilds: count, bytes, total and worst microseconds, signature mismatches.
    pub m54_regens: u64,
    pub m54_regen_bytes: u64,
    pub m54_regen_us: u64,
    pub m54_regen_worst_us: u64,
    pub m54_regen_mismatch: u64,
    /// Mission 54: draws of static shapes, and draws refused because the shape was still freed (expected 0).
    pub m54_static_draws: u64,
    pub m54_evicted_draws: u64,
    /// Mission 54: frames since the oldest resident shape was drawn, at the last census.
    pub m54_oldest_idle: u64,
    /// Mission 54: resident geometry blocks (vertex buffers and index vectors) by size: <1 KiB, <4, <16, <64, <256,
    /// >= 256 KiB: [blocks, bytes].
    pub m54_blocks: [[u64; 2]; 6],
    /// Mission 54: rebuilt draws whose mask index count differed from the first tessellation (restored).
    pub m54_mask_restored: u64,
    /// Mission 54: evictions of static shapes and of morph ratio frames.
    pub m54_evictions_by_class: [u64; 2],
    /// Mission 54: eviction passes that found resident static geometry above the budget.
    pub m54_over_budget_passes: u64,
    /// Mission 56: zero cache textures larger than 1024 made at their downscaled size; bytes of the zero images and
    /// downscaled copies not allocated; the largest zero image avoided (bytes).
    pub m56_big_zero: u64,
    pub m56_big_zero_avoided: u64,
    pub m56_big_zero_largest: u64,
    /// Mission #11: glyph outline edges registered for edge antialiasing.
    pub glyph_aa_edges: u64,
    pub glyph_coverage_hits: u64,
    pub glyph_coverage_misses: u64,
    pub glyph_coverage_fallbacks: u64,
    pub glyph_coverage_build_us: u64,
    pub glyph_coverage_build_worst_us: u64,
    pub glyph_coverage_bytes: usize,
    pub invalid_geometry: u64,
    /// Mission 21: draws the Wii device layer would refuse, by `device::REJECT_NAMES`. PC only;
    /// the Wii counts these in C.
    pub rejected: [u64; 9],
    /// Mission 25: times the last frame was drawn. 2 with hardware anti-aliasing.
    pub frame_passes: u32,
    /// Mission 26, per hardware-AA pass, since the player started: draws and triangles offered, and those skipped.
    pub aa_draws: [u64; 2],
    pub aa_tris: [u64; 2],
    pub aa_culled_draws: [u64; 2],
    pub aa_culled_tris: [u64; 2],
    /// Mask-writing draws outside the pass, kept on purpose.
    pub aa_mask_kept: [u64; 2],
    /// Mission 21: edge smoothing lines submitted (zero unless the setting is on).
    pub edge_lines: u64,
    pub edge_draws: u64,
    pub draws_last_frame: u32,
    pub tris_last_frame: u32,
    pub shapes_registered: u64,
    pub shape_draws_color: u64,
    pub shape_draws_gradient: u64,
    pub shape_draws_bitmap: u64,
    pub bitmaps_registered: u64,
    pub texture_updates: u64,
    pub masks_pushed: u64,
    // approximations / unsupported
    pub mask_nested_approx: u64,
    pub alpha_mask_unclipped: u64,
    pub blend_unsupported: u64,
    pub blend_layer_as_normal: u64,
    pub color_transform_clamped: u64,
    pub gradient_approx: u64,
    pub bitmap_downscaled: u64,
    pub bitmap_repeat_npot_clamped: u64,
    pub bitmap_cache_entries_skipped: u64,
    pub offscreen_unsupported: u64,
    pub stage3d_unsupported: u64,
    pub alloc_failures: u64,
    pub split_draws: u64,
    /// Mission 58: shape draws converted straight into their DMA buffer (no intermediate copies).
    pub m58_direct_draws: u64,
    // Mission #6: offscreen rendering on the CPU (BitmapData.draw)
    pub offscreen_draws: u64,
    pub offscreen_pixels: u64,
    pub offscreen_us: u64,
    /// Mission 90: BitmapData.draw renders done in the dirty rectangle only, their pixels, and those that fell back.
    pub m90_window_draws: u64,
    pub m90_window_pixels: u64,
    pub m90_window_fallbacks: u64,
    pub m90_verify_checked: u64,
    pub m90_verify_mismatch: u64,
    pub offscreen_too_large: u64,
    pub offscreen_reject_scaled: u64,
    pub offscreen_reject_pixels: u64,
    pub offscreen_reject_nested: u64,
    pub offscreen_reject_dims: [u32;4],
    pub backing_peak_bytes:usize,
    pub backing_refused:u64,
    pub backing_draws:u64,
    pub cache_renders: u64,
    pub cache_too_large: u64,
    pub cache_over_budget: u64,
    pub cache_peak_bytes: u64,
    pub filters_applied: u64,
    pub filters_unsupported: u64,
    pub filters_us: u64,
    // Mission #7: identical gradient bakes shared between shapes
    pub gradient_textures_shared: u64,
}

impl Stats {
    pub fn report_lines(&self) -> Vec<String> {
        let mut v = vec![
            format!("frames {} | last frame: {} draws, {} tris", self.frames, self.draws_last_frame, self.tris_last_frame),
            format!(
                "shapes {} (draws: color {}, gradient {} [{} share a texture], bitmap {}) bitmaps {} updates {} masks {}",
                self.shapes_registered, self.shape_draws_color, self.shape_draws_gradient, self.gradient_textures_shared, self.shape_draws_bitmap,
                self.bitmaps_registered, self.texture_updates, self.masks_pushed
            ),
            format!("frame passes {}", self.frame_passes),
            format!("AA culling: pass 1 skipped {} of {} draws, {} of {} tris; pass 2 skipped {} of {} draws, {} of {} tris; mask draws kept outside {} {}",
                self.aa_culled_draws[0], self.aa_draws[0], self.aa_culled_tris[0], self.aa_tris[0],
                self.aa_culled_draws[1], self.aa_draws[1], self.aa_culled_tris[1], self.aa_tris[1], self.aa_mask_kept[0], self.aa_mask_kept[1]),
            format!("glyph coverage: {} hits, {} builds, {} fallbacks; invalid meshes {}", self.glyph_coverage_hits, self.glyph_coverage_misses, self.glyph_coverage_fallbacks, self.invalid_geometry),
            format!("glyph masks {} KiB / 256 KiB; build {} us total, worst {} us (CPU)",self.glyph_coverage_bytes/1024,self.glyph_coverage_build_us,self.glyph_coverage_build_worst_us),
            format!("GX DMA buffers live: {} KiB", device_bytes_live() / 1024),
            format!(
                "offscreen (BitmapData.draw, CPU): {} draws, {} kpixels, {} ms total",
                self.offscreen_draws, self.offscreen_pixels / 1000, self.offscreen_us / 1000
            ),
            format!(
                "M90 offscreen window: {} draws in their dirty rectangle ({} kpixels) | fell back to the whole bitmap {} | verified {} mismatches {} | M90_WINDOW {}",
                self.m90_window_draws, self.m90_window_pixels / 1000, self.m90_window_fallbacks, self.m90_verify_checked, self.m90_verify_mismatch,
                M90_WINDOW.load(Rlx)
            ),
            format!(
                "cacheAsBitmap/filter caches (CPU): {} renders, filters {} applied ({} ms), peak cache memory {} KiB",
                self.cache_renders, self.filters_applied, self.filters_us / 1000, self.cache_peak_bytes / 1024
            ),
        ];
        if self.offscreen_too_large!=0 {
            let [w,h,tw,th]=self.offscreen_reject_dims;
            v.push(format!("offscreen rejects: scaled {} pixel-cap {} nested {}; last logical {}x{} stored {}x{}",self.offscreen_reject_scaled,self.offscreen_reject_pixels,self.offscreen_reject_nested,w,h,tw,th));
        }
        if self.rejected.iter().any(|&n| n != 0) {
            v.push(format!("draws the Wii would refuse: {:?}", device::REJECT_NAMES.iter().zip(self.rejected).filter(|(_, n)| *n != 0).collect::<Vec<_>>()));
        }
        v.push(format!("masks pushed {}; nested {}; edge smoothing: {} draws, {} lines; draws last frame {}", self.masks_pushed, self.mask_nested_approx, self.edge_draws, self.edge_lines, self.draws_last_frame));
        v.push(format!("logical bitmap backing: peak {} KiB / {} KiB; draws {} refused {}",self.backing_peak_bytes/1024,BITMAP_BACKING_BUDGET_BYTES/1024,self.backing_draws,self.backing_refused));
        v.push(format!("bitmap colour transforms (M51 premultiplied form): draws {} | with colour offset {} | with alpha offset {}", self.premul_ct_draws, self.premul_ct_add, self.premul_ct_alpha_offset));
        v.push(format!("CPU render buffers (M52 reuse): reused {} | grown {} | freed when idle {} | peak {} KiB", self.m52_scratch_reuses, self.m52_scratch_grows, self.m52_scratch_releases, self.m52_scratch_peak_bytes / 1024));
        v.push(format!("M53 shapes at frame {}: {} live, vertex {} KiB + index {} KiB | not drawn 60+ frames: {} shapes {} KiB | 600+: {} shapes {} KiB",
            self.m53_census_frame, self.m53_shapes_live, self.m53_shape_vbuf_bytes / 1024, self.m53_shape_idx_bytes / 1024,
            self.m53_idle60[0], self.m53_idle60[1] / 1024, self.m53_idle600[0], self.m53_idle600[1] / 1024));
        {
            let o = &self.m54_by_origin;
            v.push(format!("M56 cache textures over 1024: {} made at GX size without the zero image | not allocated {} KiB, largest {} KiB | M56_BIG_ZERO {}",
                self.m56_big_zero, self.m56_big_zero_avoided / 1024, self.m56_big_zero_largest / 1024, M56_BIG_ZERO.load(std::sync::atomic::Ordering::Relaxed)));
            v.push(format!("M54 geometry by origin, shapes/KiB: static {}/{} | scale copies {}/{} | morph {}/{} | drawing {}/{} | text {}/{} | other {}/{}",
                o[1][0], o[1][1] / 1024, o[2][0], o[2][1] / 1024, o[3][0], o[3][1] / 1024, o[4][0], o[4][1] / 1024, o[5][0], o[5][1] / 1024, o[0][0], o[0][1] / 1024));
            let shares = ruffle_render::backend::WIIFLASH_M54_SCALE_SHARES.load(std::sync::atomic::Ordering::Relaxed);
            let hit = if self.m54_static_draws > 0 { 100.0 - 100.0 * self.m54_regens as f64 / self.m54_static_draws as f64 } else { 100.0 };
            let k = &self.m54_blocks;
            v.push(format!("M54 geometry blocks by size, n/KiB: <1K {}/{} | <4K {}/{} | <16K {}/{} | <64K {}/{} | <256K {}/{} | >=256K {}/{}",
                k[0][0], k[0][1] / 1024, k[1][0], k[1][1] / 1024, k[2][0], k[2][1] / 1024, k[3][0], k[3][1] / 1024, k[4][0], k[4][1] / 1024, k[5][0], k[5][1] / 1024));
            v.push(format!("M54 geometry: morph budget {} KiB, idle {}+ frames | evictions static {} morph {} | census every {} frames | mask counts restored {}",
                M54_MORPH_BUDGET.load(std::sync::atomic::Ordering::Relaxed) / 1024, M54_MORPH_MIN_IDLE.load(std::sync::atomic::Ordering::Relaxed),
                self.m54_evictions_by_class[0], self.m54_evictions_by_class[1], M54_EVERY.load(std::sync::atomic::Ordering::Relaxed), self.m54_mask_restored));
            v.push(format!("M54 geometry: budget {} KiB, idle {}+ frames | freed now {} shapes {} KiB | evictions {} ({} KiB) | rebuilt {} ({} KiB, avg {} us, worst {} us, mismatches {}) | resident hit {:.2}% | scale copies avoided {} | refused {} | oldest idle {} frames | over-budget passes {}",
                M54_BUDGET.load(std::sync::atomic::Ordering::Relaxed) / 1024, M54_MIN_IDLE.load(std::sync::atomic::Ordering::Relaxed),
                self.m54_evicted_now[0], self.m54_evicted_now[1] / 1024, self.m54_evictions, self.m54_evicted_bytes / 1024,
                self.m54_regens, self.m54_regen_bytes / 1024, if self.m54_regens > 0 { self.m54_regen_us / self.m54_regens } else { 0 },
                self.m54_regen_worst_us, self.m54_regen_mismatch, hit, shares, self.m54_evicted_draws, self.m54_oldest_idle, self.m54_over_budget_passes));
        }
        v.push(format!("M60 GX cache renders: {} (with CPU filters {}, split into EFB regions {}) | {} ms, GPU wait+copy {} ms, worst {} us | CPU cache renders {} ({} ms) | CPU fallbacks: too large {} | unsupported command {} | refused {} | M60_GX_CACHE {}",
            self.m60_gx_renders, self.m60_gx_filtered, self.m60_gx_split, self.m60_gx_us / 1000, self.m60_gx_wait_us / 1000, self.m60_gx_worst_us,
            self.m60_cpu_renders, self.m60_cpu_us / 1000, self.m60_fallback_size, self.m60_fallback_cmd, self.m60_fallback_refused,
            M60_GX_CACHE.load(std::sync::atomic::Ordering::Relaxed)));
        v.push(format!("M95 masks inside GX cache renders: {} mask stencil passes in {} cache renders | mask alpha fix {} | alpha-0 texel fix {}",
            self.m95_rtt_mask_draws, self.m95_rtt_masked_caches,
            M95_MASK_ALPHA_FIX.load(std::sync::atomic::Ordering::Relaxed), M95_CT_ALPHA0_FIX.load(std::sync::atomic::Ordering::Relaxed)));
        {
            let d = m95d::snapshot();
            v.push(format!("M95 direct bitmap textures: {} from rows ({} KiB of whole RGBA images not built, largest {} B, band {} B, {} ms) | declined {} | row data given up {} | rebuilds from rows {} | memory recovery: calls {}, textures released {} ({} KiB), retries ok {}, failed {}",
                d[m95d::DIRECT], d[m95d::SAVED_KIB], d[m95d::LARGEST], d[m95d::BAND_MAX], d[m95d::US] / 1000, d[m95d::DECLINED],
                d[m95d::ROWS_FAILED], d[m95d::REBUILD_ROWS], d[m95d::RECLAIM_CALLS], d[m95d::RECLAIM_TEX], d[m95d::RECLAIM_KIB],
                d[m95d::RETRY_OK], d[m95d::RETRY_FAIL]));
        }
        v.push(format!("M53 caches in own texture: {} renders | cache textures: reused {} | new resized {} | new {} | pooled freed {}",
            self.m53_in_place_renders, self.m53_pool_reuses, self.m53_pool_new_headroom, self.m53_pool_new_exact, self.m53_pool_freed));
        let unsup = [
            ("logical backing budget refused",self.backing_refused),
            ("nested mask (clipped to innermost only)", self.mask_nested_approx),
            ("alpha mask drawn unclipped", self.alpha_mask_unclipped),
            ("blend mode unsupported -> normal", self.blend_unsupported),
            ("bitmap colour transform with alpha offset (colour approximated)", self.premul_ct_alpha_offset),
            ("blend LAYER drawn as normal", self.blend_layer_as_normal),
            ("colour mult outside 0..1 clamped", self.color_transform_clamped),
            ("gradient approximated", self.gradient_approx),
            ("bitmap downscaled to 1024", self.bitmap_downscaled),
            ("repeat on non-pow2 bitmap -> clamp", self.bitmap_repeat_npot_clamped),
            ("cacheAsBitmap entries skipped", self.bitmap_cache_entries_skipped),
            ("offscreen render unsupported", self.offscreen_unsupported),
            ("offscreen target too large/downscaled (not drawn)", self.offscreen_too_large),
            ("cache bitmap over size limit (drawn without cache/filters)", self.cache_too_large),
            ("cache memory budget reached (drawn without cache/filters)", self.cache_over_budget),
            ("filter type unsupported (bevel/gradient/convolution/displacement/shader: skipped)", self.filters_unsupported),
            ("Stage3D unsupported", self.stage3d_unsupported),
            ("GX buffer allocation failed", self.alloc_failures),
            ("texture drawn while lent to a CPU render (not drawn)", self.m53_busy_texture_draws),
        ];
        let list: Vec<String> = unsup.iter().filter(|(_, n)| *n > 0).map(|(s, n)| format!("{s}: {n}")).collect();
        if list.is_empty() {
            v.push("unsupported/approximated: none encountered".into());
        } else {
            v.push(format!("UNSUPPORTED/APPROX: {}", list.join("; ")));
        }
        v
    }
}

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed as Rlx};
/// Mission 50 (PC measurement only): cumulative ns of cpu_render steps: 0 clear fill, 1 target setup, 2 rasterise
/// (command execution), 3 read-back, 4 filters + re-tile/upload.
#[cfg(not(target_os = "rvl-ios"))]
pub static M50_CPU_RENDER_NS: [std::sync::atomic::AtomicU64; 5] = [const { std::sync::atomic::AtomicU64::new(0) }; 5];
/// Mission 56 (PC measurement only): stage times of the last in-place cache render, microseconds: clear, draw,
/// filters, re-tile.
#[cfg(not(target_os = "rvl-ios"))]
pub static M56_LAPS: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];
static VTX_LIVE: AtomicUsize = AtomicUsize::new(0);
static VTX_PEAK: AtomicUsize = AtomicUsize::new(0);
static TEX_LIVE: AtomicUsize = AtomicUsize::new(0);
static TEX_PEAK: AtomicUsize = AtomicUsize::new(0);
static TEX_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Bytes of GX vertex/texture buffers currently owned by registered shapes/bitmaps.
pub fn device_bytes_live() -> usize {
    VTX_LIVE.load(Rlx) + TEX_LIVE.load(Rlx)
}
/// Mission #7 explicit counters (cheap, also on the Wii):
/// (texture bytes, texture peak, texture count, vertex bytes, vertex peak).
pub fn device_stats() -> [usize; 5] {
    [TEX_LIVE.load(Rlx), TEX_PEAK.load(Rlx), TEX_COUNT.load(Rlx), VTX_LIVE.load(Rlx), VTX_PEAK.load(Rlx)]
}
/// Restart the peaks (new game session).
pub fn reset_device_peaks() {
    TEX_PEAK.store(TEX_LIVE.load(Rlx), Rlx);
    VTX_PEAK.store(VTX_LIVE.load(Rlx), Rlx);
}

/// Mission 92: GX texture memory by kind (for the out-of-memory screen and reports): bitmaps (SWF images, loaded
/// pictures, BitmapData), cacheAsBitmap/filter caches, gradients, other (glyph coverage, menus, overlay).
pub const TEXCAT_BITMAP: usize = 0;
pub const TEXCAT_CACHE: usize = 1;
pub const TEXCAT_GRADIENT: usize = 2;
pub const TEXCAT_OTHER: usize = 3;
static TEX_CAT: AtomicUsize = AtomicUsize::new(TEXCAT_OTHER);
static TEXC_LIVE: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static TEXC_N: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// Mission 92: (bytes, count) of live GX textures per kind (TEXCAT_*).
pub fn texture_categories() -> [(usize, usize); 4] {
    std::array::from_fn(|i| (TEXC_LIVE[i].load(Rlx), TEXC_N[i].load(Rlx)))
}
/// Mission 92: textures made while this lives are counted as kind `c`; the previous kind is restored on drop.
struct TexCat(usize);
impl TexCat {
    fn set(c: usize) -> Self {
        TexCat(TEX_CAT.swap(c, Rlx))
    }
}
impl Drop for TexCat {
    fn drop(&mut self) {
        TEX_CAT.store(self.0, Rlx);
    }
}

/// An AlignedBuf whose size is accounted in `device_bytes_live` (as texture or vertex memory). Mission 92: the third
/// field is the texture kind (TEXCAT_*).
/// Mission 110 (check mode): the memory one GPU draw reads: its texture (GX RGBA8 tiles) and its vertex array.
#[cold]
fn m110_note_draw(p: &DrawParams, v: &Verts<'_>) {
    if !p.tex.is_null() {
        crate::m110::note_read(p.tex as usize, crate::texels::tiled_size(p.tex_w as u32, p.tex_h as u32));
    }
    if let Verts::Indexed { buf, count, uni, .. } = v {
        crate::m110::note_read(buf.as_ptr() as usize, device::indexed_bytes((*count).max(1), uni.is_some()));
    }
}

struct DmaBuf(AlignedBuf, bool, u8);
impl DmaBuf {
    fn new(len: usize) -> Option<Self> {
        let b = AlignedBuf::new(len)?;
        let c = VTX_LIVE.fetch_add(b.capacity(), Rlx) + b.capacity();
        VTX_PEAK.fetch_max(c, Rlx);
        Some(Self(b, false, 0))
    }
    fn from_tex(t: TexImage) -> (Self, u32, u32) {
        let c = TEX_LIVE.fetch_add(t.data.capacity(), Rlx) + t.data.capacity();
        TEX_PEAK.fetch_max(c, Rlx);
        TEX_COUNT.fetch_add(1, Rlx);
        let cat = TEX_CAT.load(Rlx) & 3;
        TEXC_LIVE[cat].fetch_add(t.data.capacity(), Rlx);
        TEXC_N[cat].fetch_add(1, Rlx);
        #[cfg(not(target_os = "rvl-ios"))]
        m101tex::reg(t.data.as_ptr() as usize, t.w, t.h, cat, t.data.capacity());
        (Self(t.data, true, cat as u8), t.w, t.h)
    }
}
impl Drop for DmaBuf {
    fn drop(&mut self) {
        if self.0.is_stand_in() {
            return; // Mission 53: never counted (see AlignedBuf::stand_in)
        }
        if self.1 {
            #[cfg(not(target_os = "rvl-ios"))]
            m101tex::unreg(self.0.as_ptr() as usize);
            TEX_LIVE.fetch_sub(self.0.capacity(), Rlx);
            TEX_COUNT.fetch_sub(1, Rlx);
            TEXC_LIVE[self.2 as usize & 3].fetch_sub(self.0.capacity(), Rlx);
            TEXC_N[self.2 as usize & 3].fetch_sub(1, Rlx);
        } else {
            VTX_LIVE.fetch_sub(self.0.capacity(), Rlx);
        }
    }
}

struct GxTexture {
    buf: DmaBuf,
    w: u32,
    h: u32,
}

/// Mission 94: a baked gradient texture (shared by every draw with the same bake key, as in Mission #7). Its texels are
/// a pure function of `gradient` and `domain` (`texels::bake_gradient_over`), so under memory pressure the texture can
/// be dropped while no draw has used it for a while and baked again, byte for byte the same, at the next draw.
pub(crate) struct GradSlot {
    tex: RefCell<Option<Rc<GxTexture>>>,
    gradient: ruffle_render::tessellator::Gradient,
    domain: [f32; 4],
    key: Vec<u8>,
    w: u32,
    h: u32,
    last: Cell<u64>,
    rebuilds: Cell<u32>,
    /// Mission 102: the last eviction was an age eviction.
    m102_age: Cell<bool>,
    /// Mission 136 (C1/A4): frame of the last eviction (0 = none pending) and the last reuse distance (0 = never back).
    m136_evict_at: Cell<u64>,
    m136_gap: Cell<u32>,
}

/// Mission 94: residency state of a GX bitmap. `src` is set only for SWF bitmap characters whose compressed bytes are
/// references into the movie data (zero-copy, Mission 34); it decodes the very bytes the texture was made from. Such a
/// texture is never written after registration (character handles only reach shape bitmap fills), so it can be
/// dropped while idle and rebuilt by the same decode and the same registration path.
#[derive(Default)]
struct M94Bmp {
    /// Mission 144 (I3, diagnostics): cache renders into this texture (GX or CPU path) and 1 + the frame of the last one.
    m144_renders: Cell<u32>,
    m144_last: Cell<u64>,
    /// Mission 140 (C): full-resolution tiles of a bitmap larger than the GX limit (None = not tiled).
    m140: RefCell<Option<M140Tiles>>,
    /// Mission 140 (C): the (downscaled) texture was written outside the tiled path since the tiles were last made
    /// equal to it: the tiles are out of date (dropped at the next tiled draw; never shown or read meanwhile).
    m140_stale: Cell<bool>,
    /// Mission 140 (C): 1 + the frame this bitmap was last shown from its tiles (0 = never).
    m140_shown: Cell<u64>,
    /// Mission 136 (B5): frame of the last eviction (reuse distance when rebuilt, m136t).
    m136_evict_at: Cell<u64>,
    /// Mission 136 (C1): frames between the last eviction and the rebuild that followed it (0 = never came back).
    m136_gap: Cell<u32>,
    /// Mission 134 (B2): [x, y, w, h] of the texels with alpha > 0 plus one transparent texel around them (clamped to
    /// the image), found after the first whole-image build; [0; 4] = not known yet.
    m134_bbox: Cell<[u32; 4]>,
    src: RefCell<Option<Box<dyn Fn() -> Option<ruffle_render::bitmap::Bitmap<'static>>>>>,
    /// Mission 95: a source of row decoders of the same pixels (rebuild without the whole RGBA image).
    rows: RefCell<Option<Box<dyn Fn() -> Option<Box<dyn ruffle_render::bitmap::WiiflashRows>>>>>,
    last: Cell<u64>,
    evicted: Cell<bool>,
    rebuilds: Cell<u32>,
    /// Mission 99: consecutive failed rebuilds, frame of the next try, freed-KiB counter at the last failure.
    m99_fails: Cell<u8>,
    m99_retry: Cell<u64>,
    m99_freed: Cell<u32>,
    /// Mission 102: the last eviction was an age eviction (counted when the texture is rebuilt) / deferred handle not built yet.
    m102_age: Cell<bool>,
    m102_deferred: Cell<bool>,
    /// Mission 107: the texture was replaced because its M103 crop changed or M106 switched it to tiles (rebuild reason).
    m107_crop: Cell<bool>,
    /// Mission 103: frame of the last visible draw / last culled (invisible) draw, for once-per-frame byte counts.
    m103_vis: Cell<u64>,
    m103_cull: Cell<u64>,
    /// Mission 103 crop: texel rectangle [x0, y0, w, h] the resident texture holds (w == 0: the whole image) and the
    /// rectangle every draw seen so far needs (union; w == 0: none known). See m103s::CROP_ON.
    m103_crop: Cell<[u32; 4]>,
    m103_want: Cell<[u32; 4]>,
    /// Mission 103: times the crop grew or slid (rebuilds); at CROP_MAX_GROWS the bitmap keeps its whole-image texture.
    m103_grows: Cell<u8>,
    /// Mission 104: full-resolution tiles of an image larger than MAX_TEX_DIM (see m104s::TILES_ON).
    m104_tiles: RefCell<Vec<M104Tile>>,
    /// Mission 104: the last render into this cache texture failed (the core renders it again; m104s::RETRY_ON).
    m104_failed: Cell<bool>,
    /// Mission 105: texture texels per image pixel (x1000) of the last draw (0 = none yet), for scale-switch counts.
    m105_scale: Cell<u32>,
    /// Mission 106: this big image is drawn from tiles (the M103 crop could not hold its draws: see m106t).
    m106_tiled: Cell<bool>,
    /// Mission 128 (J): the core relies on this texture as the only copy of the pixels (never replaced, cropped or
    /// tiled from now on) / something rendered into this texture (render_offscreen: never adopted).
    m128_pin: Cell<bool>,
    m128_gpuw: Cell<bool>,
    /// Mission 143 (B2): the exact code of the texture this bitmap held when it was evicted (restored without decoding).
    m143: RefCell<Option<crate::m143tex::Code>>,
    /// Mission 146 (E4): content key of an immutable character bitmap (see m143tex::KEYED_ON).
    m146_key: Cell<Option<[u8; 36]>>,
    /// Mission 151R (B2): tiles only: the downscaled texture is absent (stand-in, 0 x 0) and every M140 cell is a
    /// texture or an exact code (see M151R_ND).
    m151_nd: Cell<bool>,
}

/// Mission 104: one tile of a big bitmap: texel rectangle [x0, y0, w, h] (grid-aligned, at most MAX_TEX_DIM square),
/// its texture (texels of the whole image at the same positions) and the frame of its last draw.
struct M104Tile {
    rect: [u32; 4],
    tex: GxTexture,
    last: u64,
}

/// Mission 99: failed texture rebuilds (see m94_bitmap_resident). ON = probe before decoding + retry backoff
/// (Wii sd:/wiiflash/m99-gx-off.txt, PC WIIFLASH_M99_GX_OFF = M98). Counters (wrapping u32): failed rebuilds and their
/// microseconds (both modes), refused by the probe (nothing decoded), skipped while backing off, retried early because
/// texture memory was freed, succeeded after earlier failures.
pub mod m99g {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    pub const FAILS: usize = 0;
    pub const FAIL_US: usize = 1;
    pub const PROBE_REFUSED: usize = 2;
    pub const SKIPPED: usize = 3;
    pub const RETRY_FREED: usize = 4;
    pub const RECOVERED: usize = 5;
    pub const N: usize = 6;
    pub static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    #[inline]
    pub fn add(i: usize, v: u64) {
        C[i].fetch_add(v.min(u32::MAX as u64) as u32, Relaxed);
    }
    pub fn snapshot() -> [u32; N] {
        std::array::from_fn(|i| C[i].load(Relaxed))
    }
}

/// Mission 95: direct (row-by-row) bitmap textures and memory-refusal recovery (cumulative, wrapping u32).
/// Mission 97: SWF lossless bitmaps wider or taller than MAX_TEX_DIM made from rows with the box downscale of
/// `texels::downscale_to_fit` (same sums and divisions, so the same texture bytes), instead of decoding the whole RGBA
/// image first and downscaling it (the M96 Super Smash Flash FATAL: 2,994,656 B = the whole 203 x 3688 image of a
/// bitmap whose texture is 51 x 922). Switch ON (Wii: sd:/wiiflash/m97-bitmap-off.txt; PC: WIIFLASH_M97_BITMAP_OFF).
pub mod m97b {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    /// Textures made / whole RGBA images not built (KiB) / largest such image (bytes) / largest scratch (bytes) /
    /// rebuilds after eviction from rows / row data the decoder gave up on (whole-image path then) / microseconds.
    pub const DIRECT: usize = 0;
    pub const SAVED_KIB: usize = 1;
    pub const LARGEST: usize = 2;
    pub const SCRATCH_MAX: usize = 3;
    pub const REBUILD: usize = 4;
    pub const ROWS_FAILED: usize = 5;
    pub const US: usize = 6;
    pub const N: usize = 7;
    pub static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    pub fn add(i: usize, v: u64) {
        C[i].store(C[i].load(Relaxed).wrapping_add(v as u32), Relaxed);
    }
    pub fn max(i: usize, v: u64) {
        C[i].fetch_max(v.min(u32::MAX as u64) as u32, Relaxed);
    }
    pub fn snapshot() -> [u32; N] {
        std::array::from_fn(|i| C[i].load(Relaxed))
    }
}

pub mod m95d {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    /// Textures made from rows / declined to the whole-image path (size, backing) / row data the decoder gave up on.
    pub const DIRECT: usize = 0;
    pub const DECLINED: usize = 1;
    pub const ROWS_FAILED: usize = 2;
    /// KiB of whole RGBA images not built; largest one, bytes; scratch band bytes (largest).
    pub const SAVED_KIB: usize = 3;
    pub const LARGEST: usize = 4;
    pub const BAND_MAX: usize = 5;
    /// Rebuilds after eviction done from rows.
    pub const REBUILD_ROWS: usize = 6;
    /// Recovery: calls (a decoder or texture could not get memory), textures released, KiB released, texture
    /// allocations that succeeded after a release, and that still failed.
    pub const RECLAIM_CALLS: usize = 7;
    pub const RECLAIM_TEX: usize = 8;
    pub const RECLAIM_KIB: usize = 9;
    pub const RETRY_OK: usize = 10;
    pub const RETRY_FAIL: usize = 11;
    /// Microseconds in direct registrations (inflate + convert + tile).
    pub const US: usize = 12;
    pub const N: usize = 13;
    pub static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    pub fn add(i: usize, v: u64) {
        C[i].store(C[i].load(Relaxed).wrapping_add(v as u32), Relaxed);
    }
    pub fn max(i: usize, v: u64) {
        C[i].fetch_max(v.min(u32::MAX as u64) as u32, Relaxed);
    }
    pub fn snapshot() -> [u32; N] {
        std::array::from_fn(|i| C[i].load(Relaxed))
    }
}

/// Mission 94: texture residency switch (m94-off.txt / m94-residency-off.txt: never evict) and counters (cumulative,
/// wrapping u32; Measure Gameplay reports differences).
pub mod m94r {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    /// PC verification only: every frame, evict everything idle for at least this many frames (0 = off).
    pub static FORCE_IDLE: AtomicU32 = AtomicU32::new(0);
    pub const PASSES: usize = 0;
    pub const PASS_US: usize = 1;
    pub const EVICT_GRAD: usize = 2;
    pub const EVICT_GRAD_KIB: usize = 3;
    pub const EVICT_BMP: usize = 4;
    pub const EVICT_BMP_KIB: usize = 5;
    pub const REBUILD_GRAD: usize = 6;
    pub const REBUILD_BMP: usize = 7;
    pub const REBUILD_US: usize = 8;
    pub const REBUILD_KIB: usize = 9;
    pub const REBUILD_AGAIN: usize = 10;
    pub const REBUILD_FAIL: usize = 11;
    pub const SOURCES: usize = 12;
    pub const UNSAFE_SKIP: usize = 13;
    pub const N: usize = 14;
    pub static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    #[inline]
    pub fn add(i: usize, v: u64) {
        C[i].fetch_add(v.min(u32::MAX as u64) as u32, Relaxed);
    }
    pub fn snapshot() -> [u32; N] {
        std::array::from_fn(|i| C[i].load(Relaxed))
    }
}

/// Mission 102: residency switches and counters (cumulative, wrapping u32; also on the Wii for Measure Gameplay).
/// ON = M102 behaviour (Wii m102-off.txt / PC WIIFLASH_M102_OFF: M100 behaviour); AGE_ON = age-based eviction
/// (m102-age-off.txt / WIIFLASH_M102_AGE_OFF); AGE_FRAMES = rendered frames a texture must be idle for an age eviction.
/// Mission 107 (O4a): the slowest bitmap texture build in frame submit since the last `take`: reason, microseconds,
/// image size, texture KiB. Builds happen first, after an eviction (age or pressure), and when an M103 crop changes
/// (re-decodes rows); the reason tells them apart. Diagnostics only (no behaviour change).
/// Mission 108 (O2e): age-eviction churn without memory pressure (SM63 export_2: 229 evicted, 62 rebuilt after an
/// age eviction in 10 s, 0 refusals). Pure policy; see m102_reclaim_mode.
pub mod m108e {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    /// textures kept by the rule (since boot)
    pub static KEPT: AtomicU32 = AtomicU32::new(0);
    /// "ample": the last memory reading (KiB) is at least M94's HIGH (9 MiB)
    pub const AMPLE_KIB: u32 = 9 * 1024;
    /// only textures up to this size that were rebuilt at least once
    pub const SMALL: u64 = 128 << 10;
    /// bytes one age pass may keep this way
    pub const KEEP_MAX: u64 = 4 << 20;
    pub fn on() -> bool {
        ON.load(Relaxed)
    }
    /// keep this texture (rebuilds so far, its bytes, bytes already kept in this pass)?
    pub fn keep(rebuilds: u32, bytes: u64, kept: u64) -> bool {
        rebuilds >= 1 && bytes <= SMALL && kept + bytes <= KEEP_MAX
    }
}

pub mod m107rb {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    pub const FIRST: u32 = 0;
    pub const CROP: u32 = 1;
    pub const AGE: u32 = 2;
    pub const EVICTED: u32 = 3;
    pub const NAMES: [&str; 4] = ["first build", "crop changed", "after age eviction", "after pressure eviction"];
    static WORST: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5]; // us, why, w, h, KiB
    /// builds and their milliseconds by reason, since boot
    pub static BY_WHY: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
    pub static MS_BY_WHY: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
    pub fn note(why: u32, us: u64, w: u32, h: u32, kib: u64) {
        let i = why as usize & 3;
        let us32 = us.min(u32::MAX as u64) as u32;
        BY_WHY[i].fetch_add(1, Relaxed);
        MS_BY_WHY[i].fetch_add((us / 1000) as u32, Relaxed);
        if us32 >= WORST[0].load(Relaxed) {
            WORST[0].store(us32, Relaxed);
            WORST[1].store(why, Relaxed);
            WORST[2].store(w, Relaxed);
            WORST[3].store(h, Relaxed);
            WORST[4].store(kib.min(u32::MAX as u64) as u32, Relaxed);
        }
    }
    /// The slowest build since the last take (None: none), then reset.
    pub fn take() -> Option<String> {
        let us = WORST[0].swap(0, Relaxed);
        if us == 0 {
            return None;
        }
        Some(format!("slowest {:.2} ms: {}x{} image, {} KiB texture, {}", us as f64 / 1000.0, WORST[2].load(Relaxed),
                     WORST[3].load(Relaxed), WORST[4].load(Relaxed), NAMES[WORST[1].load(Relaxed) as usize & 3]))
    }
    /// Since boot: "first build N (M ms), crop changed ..."
    pub fn totals() -> String {
        (0..4).map(|i| format!("{} {} ({} ms)", NAMES[i], BY_WHY[i].load(Relaxed), MS_BY_WHY[i].load(Relaxed))).collect::<Vec<_>>().join(", ")
    }
}

/// Mission 133 (M4): decode-room check before a whole-image bitmap decode (switch m133-decodeguard-off.txt).
pub mod m133d {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    pub static ON: AtomicBool = AtomicBool::new(true);
    /// Rendered frames a texture must be idle before this check may release it.
    pub const MIN_IDLE: u64 = 2;
    pub static REFUSED: AtomicU32 = AtomicU32::new(0);
    pub static EVICTED: AtomicU32 = AtomicU32::new(0);
    pub static EVICTED_KIB: AtomicU32 = AtomicU32::new(0);
    pub static SKIPPED: AtomicU32 = AtomicU32::new(0);
}

/// Mission 134 (B1, switch m134-inframe-off.txt): a texture (re)build that is refused or fails in the middle of a frame
/// makes room at once instead of leaving the bitmap out of this frame (JFC: dinosaurs blinking during attacks, which
/// are frame-by-frame 531x366..879x538 JPEG3 bitmaps rebuilt after pressure evictions): wait for the previous frame's
/// GPU work (M110 drain), release reconstructible textures NOT drawn in this frame (least recently drawn first, larger
/// first), then try once more. Textures drawn in this frame (still referenced by this frame's GX commands) are never
/// released.
pub mod m134r {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    pub static ON: AtomicBool = AtomicBool::new(true);
    /// rebuilds refused/failed that asked for in-frame room; passes run; textures and KiB released; draws rescued
    /// (built on the second try); still refused after the pass
    pub static ASKED: AtomicU32 = AtomicU32::new(0);
    pub static PASSES: AtomicU32 = AtomicU32::new(0);
    pub static EVICTED: AtomicU32 = AtomicU32::new(0);
    pub static EVICTED_KIB: AtomicU32 = AtomicU32::new(0);
    pub static RESCUED: AtomicU32 = AtomicU32::new(0);
    pub static STILL_REFUSED: AtomicU32 = AtomicU32::new(0);
    pub fn line() -> String {
        use std::sync::atomic::Ordering::Relaxed as R;
        format!("inframe {} (asked {}, passes {}, released {} tex {} KiB, rescued {}, still refused {})", ON.load(R) as u8,
            ASKED.load(R), PASSES.load(R), EVICTED.load(R), EVICTED_KIB.load(R), RESCUED.load(R), STILL_REFUSED.load(R))
    }
}

/// Mission 134 (E1, switch m134-shaperetry-off.txt): a shape whose GX buffers could not all be allocated when it was
/// tessellated (memory refused: the draw was left out, and before M134 stayed left out for the shape's whole life, e.g.
/// terrain artwork missing while its collision still works) is tessellated again later: its owner (Graphic / morph
/// shape) sees it as not resident at the retry frame (1, 2, 4 .. 64 frames apart) and rebuilds it after in-frame room
/// was made (m134r). Only static SWF shapes and morph frames (the owners that can rebuild) are retried.
pub mod m134e {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    pub static ON: AtomicBool = AtomicBool::new(true);
    /// shapes registered incomplete; retries; retries that made the shape complete; draws still missing after a retry
    pub static INCOMPLETE: AtomicU32 = AtomicU32::new(0);
    pub static RETRIES: AtomicU32 = AtomicU32::new(0);
    pub static COMPLETED: AtomicU32 = AtomicU32::new(0);
    pub static STILL_SHORT: AtomicU32 = AtomicU32::new(0);
    pub fn line() -> String {
        use std::sync::atomic::Ordering::Relaxed as R;
        format!("shaperetry {} (incomplete shapes {}, retries {}, completed {}, still short {})", ON.load(R) as u8,
            INCOMPLETE.load(R), RETRIES.load(R), COMPLETED.load(R), STILL_SHORT.load(R))
    }
}

/// Mission 147 (B1, switch m147-off.txt; PC WIIFLASH_M147_RETRYGATE_OFF): progress-aware retries of incomplete shapes.
/// Physical beta 1.46 (FPAW2 level 2: "still loading", then the FATAL): an incomplete shape (M134 E1) was rebuilt at
/// +2, +4 .. +64 frames and then every 64 frames for as long as it stayed incomplete, each time converting and
/// tessellating the whole shape again (FPAW2 shape 1022: ~100 ms on the PC, far more on Broadway) whether or not any
/// memory had come free. Now the first three retries keep that schedule (each makes room first: idle textures go before
/// the essential geometry); after that a shape is rebuilt only when texture memory at least its need was freed since its
/// last failure, the obtainable-memory reading fits its need, or 512 frames passed; otherwise it is drawn as it is.
/// Mission 148 (C2): reconstruction-aware geometry residency (switch m148-off.txt; PC WIIFLASH_M148_SHAPES_OFF).
/// - A shape rebuilt after an eviction must be idle 2x / 4x / 8x the class's idle time before it is evicted again (the
///   M54 census evicted Bloons TD5's morph frames that came back within frames: 44 of 102 rebuilt in 120 frames).
/// - Over budget, candidates go in order of idle frames x bytes / rebuild cost (the shape's measured last rebuild, else
///   an estimate from its size), computed only for candidates at the census (every M54_EVERY frames). Protected shapes
///   are freed only while their class is above CAP x its budget, most recently drawn first (cyclic reuse).
/// - Memory pressure (a refusal, M94 hard pass) frees idle geometry below the budget, protection ignored, at the same
///   safe point: essential allocations come before cached geometry. Drawn-last-frame shapes are never freed.
pub mod m148s {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    /// Mission 149 (I): the reuse protection part of the M148 policy (idle x2/x4/x8 after a rebuild, kept up to CAP x
    /// budget); off = rebuilt shapes are ordinary candidates (cost-aware order and pressure eviction unchanged).
    /// Default OFF since M149: no benefit in any tested workload (M148: Bloons neutral, others never over budget;
    /// M149 A/B at 1 MiB budgets, 16 games: Bloons 44 = 44 rebuilds, the 15 kept shapes freed above the cap anyway,
    /// identical output; no other game evicted). Switch kept (m149-protect-on.txt).
    pub static PROTECT: AtomicBool = AtomicBool::new(false);
    /// rebuilds of evicted shapes by frames since their eviction: < 60, < 300, < 1800, >= 1800
    pub static REUSE: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
    /// census candidates kept by the reuse protection (counted per census), and protected shapes freed all the same
    /// because their class was above CAP x its budget
    pub static PROTECTED: AtomicU32 = AtomicU32::new(0);
    pub static CAPPED: AtomicU32 = AtomicU32::new(0);
    /// the protection keeps at most this many times a class's budget resident
    pub const CAP: u64 = 2;
    /// pressure passes, shapes and KiB they freed
    pub static PRESSURE: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
    /// rebuild cost estimate when a shape was never rebuilt: microseconds per KiB of geometry (PC FPAW2/Bloons ~8)
    pub const EST_US_PER_KIB: u64 = 8;
    /// the frames a shape must not have been drawn for to be freed under pressure (2 = not in the last rendered frame)
    pub const PRESSURE_IDLE: u64 = 2;
    pub fn line() -> String {
        let r = |i: usize| REUSE[i].load(Relaxed);
        format!("geometry residency {} (reuse protection {}): rebuilds after eviction by frames since (<60 {}, <300 {}, <1800 {}, later {}), kept by reuse protection {} (freed above {}x budget {}), pressure passes {} ({} shapes, {} KiB)",
            if ON.load(Relaxed) { "on" } else { "off" }, if PROTECT.load(Relaxed) { "on" } else { "off" }, r(0), r(1), r(2), r(3), PROTECTED.load(Relaxed), CAP, CAPPED.load(Relaxed),
            PRESSURE[0].load(Relaxed), PRESSURE[1].load(Relaxed), PRESSURE[2].load(Relaxed))
    }
    /// eviction order key (smaller = first): u64::MAX - idle x bytes / (cost + 100 us)
    pub fn key(idle: u64, bytes: u64, cost_us: u32) -> u64 {
        let cost = if cost_us > 0 { cost_us as u64 } else { (bytes >> 10) * EST_US_PER_KIB };
        let v = (idle.min(1 << 24) as u128 * bytes as u128) / (cost as u128 + 100);
        u64::MAX - v.min(u64::MAX as u128 - 1) as u64
    }
}

/// Mission 156 (H1/I1): bounded gradient textures while memory is short (`m156_gradient_trim`).
pub mod m156g {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    /// what they may keep then
    pub const KEEP: u64 = 4 << 20;
    /// [passes, textures, KiB]
    pub static N: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
    pub static MOST_KIB: AtomicU32 = AtomicU32::new(0);
    pub fn line() -> String {
        let n = |i: usize| N[i].load(Relaxed);
        format!("gradient textures while memory is short: {} passes, {} dropped, {} KiB (most held at a check {} KiB)", n(0), n(1), n(2), MOST_KIB.load(Relaxed))
    }
}

pub mod m147g {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    /// Mission 147 (C2): M138 window search also in a region without any free block
    pub static WIN_FULL: AtomicBool = AtomicBool::new(true);
    /// retries run, retries held by the gate (counted once per due retry), refused conversions reported by owners
    pub static RUN: AtomicU32 = AtomicU32::new(0);
    pub static HELD: AtomicU32 = AtomicU32::new(0);
    pub static BUILD_REFUSED: AtomicU32 = AtomicU32::new(0);
    pub const FREE_TRIES: u32 = 3;
    pub const MAX_WAIT: u64 = 512;
    pub const HOLD_RECHECK: u64 = 64;
    pub fn on() -> bool {
        ON.load(Relaxed)
    }
    pub fn line() -> String {
        format!("shape retry gate {} (retries run {}, held {}, conversions refused by owners {})", on() as u8, RUN.load(Relaxed),
            HELD.load(Relaxed), BUILD_REFUSED.load(Relaxed))
    }
}

/// Mission 134 (B2, switch m134-bbox-off.txt): the texels a non-repeating bitmap fill can sample are intersected with
/// the image's visible box (alpha > 0, plus one transparent texel), so a texture rebuilt after an eviction (an M103 crop
/// texture) holds only that box. Outside it every texel is transparent and GX clamps to the transparent border, so the
/// pixels are unchanged. JFC dinosaur frames (531x366 .. 879x538 JPEG3 with large transparent margins) are rebuilt
/// hundreds of times per fight.
/// Mission 142 (D): an evicted image's box crop used up to 90 % of the image (m142-boxcrop-off.txt = M141: 60 %).
pub static M142_BOX_CROP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// box crops that the 60 % limit would have rebuilt whole (or as another footprint)
pub static M142_BOX_CROPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 142 (F): blend-mode layers drawn as normal since boot, by swf::BlendMode value (layer, darken, difference,
/// invert, alpha, erase, overlay, hardlight, lighten): the owner's SM63 castle export tells whether they occur there.
pub static M142_BLEND_AS_NORMAL: [std::sync::atomic::AtomicU32; 16] = [const { std::sync::atomic::AtomicU32::new(0) }; 16];
pub fn m142_blend_line() -> String {
    use swf::BlendMode as B;
    let names = [(B::Layer, "layer"), (B::Lighten, "lighten"), (B::Darken, "darken"), (B::Difference, "difference"), (B::Invert, "invert"),
                 (B::Alpha, "alpha"), (B::Erase, "erase"), (B::Overlay, "overlay"), (B::HardLight, "hardlight")];
    let v: Vec<String> = names.iter().map(|(m, n)| (n, M142_BLEND_AS_NORMAL[*m as usize & 15].load(Rlx)))
        .filter(|(_, c)| *c != 0).map(|(n, c)| format!("{n} {c}")).collect();
    format!("blend as normal: {}", if v.is_empty() { "none".to_string() } else { v.join(", ") })
}
pub mod m134b {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    pub static ON: AtomicBool = AtomicBool::new(true);
    /// boxes measured; images whose box is smaller than the image; footprints narrowed by a box; texels of those
    /// images outside their box (sum, in KiB of RGBA8)
    pub static MEASURED: AtomicU32 = AtomicU32::new(0);
    pub static SMALLER: AtomicU32 = AtomicU32::new(0);
    pub static NARROWED: AtomicU32 = AtomicU32::new(0);
    pub static SAVED_KIB: AtomicU32 = AtomicU32::new(0);
    pub fn line() -> String {
        use std::sync::atomic::Ordering::Relaxed as R;
        format!("bbox {} (measured {}, smaller {} saving {} KiB per full build, fills narrowed {})", ON.load(R) as u8,
            MEASURED.load(R), SMALLER.load(R), SAVED_KIB.load(R), NARROWED.load(R))
    }
    /// Box of the texels with alpha > 0 in a w x h GX RGBA8 tiled texture, grown by one texel and clamped; None when
    /// every texel is transparent.
    pub fn alpha_bbox(data: &[u8], w: u32, h: u32) -> Option<[u32; 4]> {
        let bw = w.div_ceil(4);
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
        for ty in 0..h.div_ceil(4) {
            for tx in 0..bw {
                let block = ((ty * bw + tx) * 64) as usize;
                let Some(ar) = data.get(block..block + 32) else { return Some([0, 0, w, h]) };
                if ar.iter().step_by(2).all(|&a| a == 0) {
                    continue;
                }
                for k in 0..16u32 {
                    if ar[(k * 2) as usize] != 0 {
                        let (x, y) = (tx * 4 + k % 4, ty * 4 + k / 4);
                        if x < w && y < h {
                            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                        }
                    }
                }
            }
        }
        if x0 == u32::MAX {
            return None;
        }
        let (x0, y0) = (x0.saturating_sub(1), y0.saturating_sub(1));
        let (x1, y1) = ((x1 + 2).min(w), (y1 + 2).min(h));
        Some([x0, y0, x1 - x0, y1 - y0])
    }
    /// `fp` ([x, y, w, h]) narrowed to `bbox`; `fp` unchanged when the box is unknown, and the box itself when they do
    /// not overlap (any non-empty rectangle is exact then: the draw samples only transparent texels).
    pub fn narrow(fp: [u32; 4], bbox: [u32; 4]) -> [u32; 4] {
        if bbox[2] == 0 {
            return fp;
        }
        let (x0, y0) = (fp[0].max(bbox[0]), fp[1].max(bbox[1]));
        let (x1, y1) = ((fp[0] + fp[2]).min(bbox[0] + bbox[2]), (fp[1] + fp[3]).min(bbox[1] + bbox[3]));
        if x1 <= x0 || y1 <= y0 { bbox } else { [x0, y0, x1 - x0, y1 - y0] }
    }
}

pub mod m102s {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    pub static AGE_ON: AtomicBool = AtomicBool::new(true);
    pub static AGE_FRAMES: AtomicU32 = AtomicU32::new(DEFAULT_AGE_FRAMES); // u32: no 64-bit atomics on the Wii
    /// Default idle threshold for an age eviction (rendered frames; ~6 s on the Wii at 50+ loops/s, 10 s at 30 fps).
    pub const DEFAULT_AGE_FRAMES: u32 = 300;
    /// Most bytes / textures one age pass releases (bounded work per frame).
    pub const AGE_MAX_BYTES: u64 = 8 << 20;
    pub const AGE_MAX_TEX: u32 = 16;
    pub const DEFERRED: usize = 0;
    pub const DEFERRED_BUILT: usize = 1;
    pub const AGE_PASSES: usize = 2;
    pub const AGE_EVICT: usize = 3;
    pub const AGE_EVICT_KIB: usize = 4;
    pub const AGE_US: usize = 5;
    pub const REBUILD_AFTER_AGE: usize = 6;
    pub const REBUILD_AFTER_AGE_US: usize = 7;
    pub const PRESS_EVICT: usize = 8;
    pub const PRESS_EVICT_KIB: usize = 9;
    pub const HEADROOM_REFUSED: usize = 10;
    pub const DEMAND_PASSES: usize = 11;
    pub const DEMAND_EVICT_KIB: usize = 12;
    /// failed rebuilds by step: row decode refused (texture), whole-image decode refused, texture of the decoded image refused
    pub const FAIL_ROWS: usize = 13;
    pub const FAIL_DECODE: usize = 14;
    pub const FAIL_REGISTER: usize = 15;
    /// critical passes (free room below the floor), textures and KiB they released, rebuilds refused by the margin
    pub const CRIT_PASSES: usize = 16;
    pub const CRIT_EVICT: usize = 17;
    pub const CRIT_EVICT_KIB: usize = 18;
    pub const CRIT_GATE: usize = 19;
    pub const N: usize = 20;
    /// Critical floor and rebuild margin (KiB of obtainable memory). Below FLOOR the safe point releases textures that
    /// were already rebuilt after an eviction, even ones drawn in the last frame (GX is finished with them); such a
    /// texture is rebuilt again only while at least FLOOR + MARGIN stays obtainable after it. First builds (deferred
    /// SWF bitmaps, never evicted) are not affected. AVAIL_KIB = obtainable memory at the last check (u32::MAX = not
    /// known), lowered by every rebuild until the next check. Set by the pressure controller.
    pub static FLOOR_KIB: AtomicU32 = AtomicU32::new(DEFAULT_FLOOR_KIB);
    pub const DEFAULT_FLOOR_KIB: u32 = 768;
    pub const MARGIN_KIB: u32 = 1024;
    pub static AVAIL_KIB: AtomicU32 = AtomicU32::new(u32::MAX);
    /// A texture built at a draw must leave this much obtainable (the frame's own infallible allocations, e.g. a CPU
    /// cache render's depth plane, come after it). Bytes.
    pub static HEADROOM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(DEFAULT_HEADROOM);
    pub const DEFAULT_HEADROOM: usize = 1 << 20;
    /// Bytes asked for by draws whose texture was refused (reset by the next safe-point eviction pass).
    pub static DEMAND: AtomicU32 = AtomicU32::new(0); // saturating
    pub static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    #[inline]
    pub fn add(i: usize, v: u64) {
        C[i].fetch_add(v.min(u32::MAX as u64) as u32, Relaxed);
    }
    pub fn snapshot() -> [u32; N] {
        std::array::from_fn(|i| C[i].load(Relaxed))
    }
    pub fn on() -> bool {
        ON.load(Relaxed)
    }
    pub fn age_on() -> bool {
        ON.load(Relaxed) && AGE_ON.load(Relaxed)
    }
}

/// Mission 103: select-screen memory. CULL: a shape whose every pixel would be left unchanged (alpha 0 under the final
/// colour transform with normal blending, or entirely outside the frame buffer) is not drawn, so none of its textures is
/// rebuilt or marked as drawn for it (it becomes idle and may be evicted; identical pictures). GATE: a texture whose
/// rebuild failed is retried only after texture memory was freed or obtainable memory grew to fit it (bounded: at most
/// RETRY_MAX_FRAMES), and a rebuild is not attempted (no probe allocation) when the last obtainable-memory reading plus
/// what was freed since cannot hold it. WIDE: the critical pass may release any rebuildable texture not drawn in the
/// current frame (M102: only textures rebuilt before), and the floor is FLOOR_KIB. SCRATCH: eviction passes reuse their
/// candidate lists. Switches (Wii sd:/wiiflash/): m103-off.txt (all), m103-cull-off.txt, m103-scratch-off.txt.
/// Mission 104: switches and counters. ON (m104-off.txt = M103); TILES_ON (big-sheet tiles; OFF by default = M103 crops,
/// opt-in m104-tiles-on.txt: SSF Training HUD icons went missing with tiles, cause open for M105). Counters (wrapping u32): tiles built, their microseconds and the worst build, tile draws,
/// tiles dropped by the per-bitmap bound, tiles released by residency passes (and KiB), draws of big bitmaps that fell
/// back to the M103 path (footprint larger than a tile or the build failed), live tile KiB (gauge).
/// Mission 105: big-sheet (an image larger than MAX_TEX_DIM) draw paths, counted per draw (Measure line), and an
/// optional PC per-draw log (WIIFLASH_M105_BIGLOG=1: one line per big-sheet draw: frame, image, path, footprint,
/// texture rectangle and size, texels per image pixel).
pub mod m105b {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub const TILE: usize = 0;
    pub const CROP: usize = 1;
    pub const DOWNSCALED: usize = 2;
    pub const SKIPPED: usize = 3;
    /// consecutive draws of the same image whose texture scale (texels per image pixel) changed
    pub const RES_SWITCH: usize = 4;
    pub const N: usize = 5;
    pub static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    pub static LOG: AtomicBool = AtomicBool::new(false);
    pub fn add(i: usize) {
        C[i].fetch_add(1, Relaxed);
    }
    pub fn line() -> String {
        let c: [u32; N] = std::array::from_fn(|i| C[i].load(Relaxed));
        format!("big-sheet draws since boot: tile {}, full-res crop {}, downscaled {}, skipped (rebuilding) {}; scale switches {}",
            c[TILE], c[CROP], c[DOWNSCALED], c[SKIPPED], c[RES_SWITCH])
    }
}

/// Mission 106: big-sheet tiles by default, but only for images the M103 crop cannot serve: a draw that the crop would
/// have to slide for (union over MAX_TEX_DIM), grow again after M106_GROWS crops, or replace by the whole downscaled
/// image. Every other image keeps its single M103 crop (same memory and picture as M105). m106-tiles-off.txt = M105
/// (tiles only with m104-tiles-on.txt); m104-tiles-on.txt = M105's tiles for every big image (SELECTIVE off).
pub mod m106t {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static SELECTIVE: AtomicBool = AtomicBool::new(true);
    /// crops after which a still-growing image switches to tiles
    pub const GROWS: u8 = 4;
    /// images switched to tiles, of which because the crop would slide / grow again / go whole
    pub static SWITCHED: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
    pub fn line() -> String {
        format!("images on tiles {} (crop would slide {}, grow again after {} crops {}, fall back to the whole image {}); other big images keep one crop{}",
            SWITCHED.iter().map(|a| a.load(Relaxed)).sum::<u32>(), SWITCHED[0].load(Relaxed), GROWS, SWITCHED[1].load(Relaxed), SWITCHED[2].load(Relaxed),
            if SELECTIVE.load(Relaxed) { "" } else { " (SELECTIVE OFF: m104-tiles-on.txt tiles every big image)" })
    }
}

pub mod m104s {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    pub static TILES_ON: AtomicBool = AtomicBool::new(false);
    /// Line Rider fix (m104-bigcache-off.txt = M103): a cacheAsBitmap cache WITHOUT filters larger than the GX texture
    /// limit (1024) gets no cache texture, so the core draws the object without the cache (the same picture) instead of a
    /// texture that can never be drawn (M103: the object vanished; Line Rider's `world` clip during a ride on a long
    /// track). A cache with filters keeps the M103 behaviour (drawing it without its filters would change the picture).
    pub static BIGCACHE_ON: AtomicBool = AtomicBool::new(true);
    /// Line Rider fix 2 (m104-retry-off.txt = M103): a cache render that failed (CPU fallback refused, e.g. a fragmented
    /// heap on the Wii) left a blank or stale texture that M103 kept drawing until the object changed (a line drawn and
    /// then invisible). Now the cache is rendered again in the next frame until a render succeeds.
    pub static RETRY_ON: AtomicBool = AtomicBool::new(true);
    /// PC verification only: every n-th cache render fails (WIIFLASH_M104_SIM_CACHE_FAIL=n; 0 = never).
    pub static SIM_FAIL_EVERY: AtomicU32 = AtomicU32::new(0);
    pub static SIM_FAIL_COUNT: AtomicU32 = AtomicU32::new(0);
    /// grid step (texels) of tile edges in a dimension larger than MAX_TEX_DIM
    pub const TILE: u32 = 256;
    /// tiles kept per bitmap (least recently drawn dropped first; never one drawn in the current frame)
    pub const MAX_TILES: usize = 16;
    pub const BUILDS: usize = 0;
    pub const BUILD_US: usize = 1;
    pub const BUILD_WORST_US: usize = 2;
    pub const DRAWS: usize = 3;
    pub const DROPPED: usize = 4;
    pub const RELEASED: usize = 5;
    pub const RELEASED_KIB: usize = 6;
    pub const FALLBACK: usize = 7;
    pub const LIVE_KIB: usize = 8;
    pub const BUILD_FAILED: usize = 9;
    /// cache entries (cacheAsBitmap / filters) the renderer could not draw (their texture keeps its old texels), of
    /// which the cache texture was over the GX limit (made at a smaller size; never drawn)
    pub const CACHE_SKIPPED: usize = 10;
    pub const CACHE_TOO_LARGE: usize = 11;
    /// ColorMatrix filters applied and their microseconds
    pub const CMATRIX: usize = 12;
    pub const CMATRIX_US: usize = 13;
    /// cache textures (caches without filters) refused because a side exceeds the GX limit (the core then draws the
    /// object without the cache: the same picture)
    pub const CACHE_UNCACHED: usize = 14;
    /// cache renders that failed and were marked for a new render (retry on)
    pub const CACHE_RETRY_MARKED: usize = 15;
    pub const N: usize = 16;
    pub static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    #[inline]
    pub fn add(i: usize, v: u64) {
        C[i].fetch_add(v.min(u32::MAX as u64) as u32, Relaxed);
    }
    #[inline]
    pub fn sub(i: usize, v: u64) {
        C[i].fetch_sub(v.min(u32::MAX as u64) as u32, Relaxed);
    }
    pub fn snapshot() -> [u32; N] {
        std::array::from_fn(|i| C[i].load(Relaxed))
    }
    pub fn on() -> bool {
        ON.load(Relaxed)
    }
    pub fn retry_on() -> bool {
        ON.load(Relaxed) && RETRY_ON.load(Relaxed)
    }
    pub fn bigcache_on() -> bool {
        ON.load(Relaxed) && BIGCACHE_ON.load(Relaxed)
    }
    pub fn tiles_on() -> bool {
        ON.load(Relaxed) && TILES_ON.load(Relaxed) && super::m103s::crop_on()
    }
}

pub mod m103s {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    pub static CULL_ON: AtomicBool = AtomicBool::new(true);
    pub static SCRATCH_ON: AtomicBool = AtomicBool::new(true);
    /// Crop textures: a SWF bitmap built by the renderer (deferred / evicted, lossless rows source, not downscaled)
    /// holds only the texel rectangle its fills' geometry can sample (+ CROP_MARGIN texels for filtering, 4x4-tile
    /// aligned); the draw's texgen is rebased to it. A draw that needs texels outside makes it grow (union).
    pub static CROP_ON: AtomicBool = AtomicBool::new(true);
    pub const CROP_MARGIN: f64 = 2.0;
    /// a crop above this share of the whole image is not worth it: the whole image is built
    pub const CROP_MAX_SHARE: f64 = 0.6;
    /// Bitmaps larger than MAX_TEX_DIM (GX limit; M97 box-downscales them by a whole factor) get full-resolution crops
    /// when the texels their draws sample fit in MAX_TEX_DIM x MAX_TEX_DIM (m103-big-off.txt = M97 downscale).
    pub static BIG_ON: AtomicBool = AtomicBool::new(true);
    /// texels added on each side when a crop grows (fewer rebuilds while an animation walks through a sheet)
    pub const CROP_GROW_PAD: u32 = 32;
    /// growths / slides per bitmap before it keeps its whole-image texture (bounds rebuild work)
    pub const CROP_MAX_GROWS: u8 = 32;
    /// Critical floor with M103 (KiB of obtainable memory, plus the PC model's reserve); M102: 768.
    pub const FLOOR_KIB: u32 = 1536;
    /// Longest wait before a failed rebuild is tried again when nothing was freed (rendered frames).
    pub const RETRY_MAX_FRAMES: u64 = 512;
    /// culled shapes (alpha 0 / outside the frame), textured draws among them whose texture was evicted (rebuild not
    /// attempted), rebuilds gated (retry: nothing freed since the failure / not attempted: obtainable memory too low)
    pub const CULL_ALPHA: usize = 0;
    pub const CULL_OFF: usize = 1;
    pub const CULL_EVICTED: usize = 2;
    pub const GATE_RETRY: usize = 3;
    pub const GATE_AVAIL: usize = 4;
    /// textures released by the widened critical pass that M102 would have kept (never rebuilt), and their KiB
    pub const WIDE_EVICT: usize = 5;
    pub const WIDE_EVICT_KIB: usize = 6;
    /// per frame (last finished frame): KiB of distinct textures drawn visibly / skipped as invisible; maxima since boot
    pub const VIS_KIB: usize = 7;
    pub const CULL_KIB: usize = 8;
    pub const VIS_MAX_KIB: usize = 9;
    pub const CULL_MAX_KIB: usize = 10;
    pub const VIS_N: usize = 11;
    pub const CULL_N: usize = 12;
    /// rebuild attempts (decode started) and failures since boot
    pub const ATTEMPTS: usize = 13;
    pub const ATTEMPT_FAILS: usize = 14;
    /// crop textures built, KiB they saved against whole images, crops grown (rebuilt larger), draws skipped because a
    /// grown crop could not be built
    pub const CROP_BUILDS: usize = 15;
    pub const CROP_SAVED_KIB: usize = 16;
    pub const CROP_GROW: usize = 17;
    pub const CROP_SKIP: usize = 18;
    /// full-resolution crops of images larger than MAX_TEX_DIM built, crops that slid (union too large for GX), bitmaps
    /// that reached CROP_MAX_GROWS
    pub const CROP_BIG: usize = 19;
    pub const CROP_SLIDE: usize = 20;
    pub const CROP_CAPPED: usize = 21;
    /// crop-build row scratch kept now / largest (KiB)
    pub const SCRATCH_KIB: usize = 22;
    pub const SCRATCH_MAX_KIB: usize = 23;
    pub const N: usize = 24;
    pub static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    /// running sums of the current frame (bytes, distinct textures)
    pub static ACC: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
    /// M99_FREED_KIB when AVAIL_KIB was last measured (frees since then count as obtainable)
    pub static AVAIL_FREED_BASE: AtomicU32 = AtomicU32::new(0);
    #[inline]
    pub fn add(i: usize, v: u64) {
        C[i].fetch_add(v.min(u32::MAX as u64) as u32, Relaxed);
    }
    pub fn snapshot() -> [u32; N] {
        std::array::from_fn(|i| C[i].load(Relaxed))
    }
    pub fn on() -> bool {
        ON.load(Relaxed)
    }
    pub fn cull_on() -> bool {
        ON.load(Relaxed) && CULL_ON.load(Relaxed)
    }
    pub fn scratch_on() -> bool {
        ON.load(Relaxed) && SCRATCH_ON.load(Relaxed)
    }
    pub fn crop_on() -> bool {
        ON.load(Relaxed) && CROP_ON.load(Relaxed)
    }
    pub fn big_on() -> bool {
        crop_on() && BIG_ON.load(Relaxed)
    }
    /// End of a rendered frame: publish the frame's sums.
    pub fn frame_done() {
        let v = ACC[0].swap(0, Relaxed) >> 10;
        let c = ACC[1].swap(0, Relaxed) >> 10;
        C[VIS_KIB].store(v, Relaxed);
        C[CULL_KIB].store(c, Relaxed);
        C[VIS_N].store(ACC[2].swap(0, Relaxed), Relaxed);
        C[CULL_N].store(ACC[3].swap(0, Relaxed), Relaxed);
        C[VIS_MAX_KIB].fetch_max(v, Relaxed);
        C[CULL_MAX_KIB].fetch_max(c, Relaxed);
    }
}

/// Mission 103 (PC harness only, WIIFLASH_M103_VIS_AT=<frames>): every distinct bitmap texture a shape draw used in those
/// frames, with its class (visible / culled alpha 0 / culled outside / refused), size, residency, texels -> device
/// pixels and the device rectangle, written to stdout as "M103 vis f<frame>: ...".
#[cfg(not(target_os = "rvl-ios"))]
pub mod m103v {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
    static ON: AtomicU8 = AtomicU8::new(0);
    struct St {
        at: Vec<u64>,
        rows: HashMap<usize, (u8, u32, u32, u64, bool, f64, [f32; 4])>,
    }
    static S: Mutex<Option<St>> = Mutex::new(None);
    /// Mission 142 (A2): see backend::m142_prewarm.
    pub fn m142_prewarm() {
        drop(S.lock());
    }
    pub fn wanted(frame: u64) -> bool {
        if ON.load(Relaxed) == 1 {
            return false;
        }
        let mut g = S.lock().unwrap();
        if ON.load(Relaxed) == 0 {
            let at: Vec<u64> = std::env::var("WIIFLASH_M103_VIS_AT").ok()
                .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_default();
            if at.is_empty() {
                ON.store(1, Relaxed);
                return false;
            }
            *g = Some(St { at, rows: HashMap::new() });
            ON.store(2, Relaxed);
        }
        g.as_ref().is_some_and(|s| s.at.contains(&frame))
    }
    /// class 0 visible, 1 culled alpha, 2 culled outside, 3 refused (evicted, rebuild failed/gated)
    pub fn note(key: usize, class: u8, w: u32, h: u32, bytes: u64, resident: bool, mag: f64, rect: [f32; 4]) {
        if let Some(s) = S.lock().unwrap().as_mut() {
            let e = s.rows.entry(key).or_insert((class, w, h, bytes, resident, mag, rect));
            if class == 0 && e.0 != 0 {
                *e = (class, w, h, bytes, resident, mag, rect);
            }
        }
    }
    pub fn frame_done(frame: u64) {
        if ON.load(Relaxed) != 2 {
            return;
        }
        let mut g = S.lock().unwrap();
        let Some(s) = g.as_mut() else { return };
        if s.rows.is_empty() {
            return;
        }
        const CL: [&str; 4] = ["visible", "culled-alpha0", "culled-outside", "refused"];
        let mut sum = [(0u64, 0u32); 4];
        let mut v: Vec<_> = s.rows.drain().collect();
        v.sort_by_key(|(_, r)| (r.0, std::cmp::Reverse(r.3)));
        for (_, r) in &v {
            sum[r.0 as usize].0 += r.3;
            sum[r.0 as usize].1 += 1;
        }
        println!("M103 vis f{frame}: visible {} KiB in {} | culled alpha0 {} KiB in {} | culled outside {} KiB in {} | refused {} KiB in {}",
                 sum[0].0 >> 10, sum[0].1, sum[1].0 >> 10, sum[1].1, sum[2].0 >> 10, sum[2].1, sum[3].0 >> 10, sum[3].1);
        for (_, r) in &v {
            println!("M103 vis f{frame}:   {:<14} {:>4}x{:<4} {:>6} KiB {} texel->px {:.3} rect {:.0},{:.0} {:.0},{:.0}",
                     CL[r.0 as usize], r.1, r.2, r.3 >> 10, if r.4 { "resident" } else { "evicted " }, r.5, r.6[0], r.6[1], r.6[2], r.6[3]);
        }
    }
}

/// Mission 102: residency census types (see GxRenderBackend::m102_census).
pub mod m102c {
    /// texture kinds: SWF bitmap with an exact rebuild source, other bitmap (owned bytes, BitmapData, written),
    /// cacheAsBitmap/filter/render-target texture, gradient
    pub const K_SWF: u8 = 0;
    pub const K_OTHER: u8 = 1;
    pub const K_CACHE: u8 = 2;
    pub const K_GRAD: u8 = 3;
    pub const KIND_NAMES: [&str; 4] = ["swf-bitmap", "other-bitmap", "cache/filter", "gradient"];
    /// reasons
    pub const R_ELIGIBLE: u8 = 0;
    pub const R_RECENT: u8 = 1;
    pub const R_EVICTED: u8 = 2;
    pub const R_NO_SOURCE: u8 = 3;
    pub const R_BACKING: u8 = 4;
    pub const R_CACHE: u8 = 5;
    pub const R_STAND_IN: u8 = 6;
    pub const R_SHARED: u8 = 7;
    pub const NR: usize = 8;
    pub const REASON_NAMES: [&str; NR] = [
        "idle, rebuildable (evictable)",
        "drawn within the age threshold",
        "already evicted",
        "no exact rebuild source",
        "CPU backing kept",
        "cache/filter/render target",
        "stand-in (lent to the CPU renderer)",
        "gradient texture shared by a pending draw",
    ];
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Census {
        pub count: [u32; NR],
        pub bytes: [u64; NR],
        /// resident bytes not drawn for at least the age threshold (any reason except evicted)
        pub idle_bytes: u64,
    }
    impl Census {
        pub fn add(&mut self, r: u8, b: u64) {
            self.count[r as usize] += 1;
            self.bytes[r as usize] += b;
        }
        pub fn resident(&self) -> u64 {
            self.bytes.iter().sum()
        }
    }
    #[derive(Clone, Copy, Debug)]
    pub struct Row {
        pub kind: u8,
        pub w: u32,
        pub h: u32,
        pub bytes: u64,
        pub idle: u64,
        pub rebuilds: u32,
        pub reason: u8,
        pub strong: u32,
    }
}

/// Registered bitmap (Ruffle bitmaps are premultiplied RGBA).
pub struct GxBitmap {
    tex: RefCell<GxTexture>,
    /// Bytes charged to the cacheAsBitmap/filter cache budget (0 for ordinary bitmaps).
    cache_bytes: u64,
    cache_live: Option<Arc<std::sync::atomic::AtomicUsize>>,
    backing:RefCell<Option<Vec<u8>>>,
    backing_live:Option<Arc<AtomicUsize>>,
    /// Mission 53: cacheAsBitmap/filter cache textures only: where this texture's buffer goes when the cache is
    /// dropped during a render (a resize), so the replacement can reuse it (see CachePool).
    pool: Option<Rc<RefCell<CachePool>>>,
    /// Size Ruffle believes the bitmap has (may differ from texture if downscaled).
    width: u32,
    height: u32,
    /// Mission 94: residency (eviction and rebuild of immutable SWF bitmap textures).
    m94: M94Bmp,
}
impl fmt::Debug for GxBitmap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GxBitmap({}x{})", self.width, self.height)
    }
}
impl BitmapHandleImpl for GxBitmap {}
impl Drop for GxBitmap {
    fn drop(&mut self) {
        // Mission 146 (E4): a keyed character bitmap leaves its exact code for a later load of the same image
        if let Some(key) = self.m94.m146_key.get()
            && crate::m143tex::KEYED_ON.load(Rlx)
            && crate::m143tex::ON.load(Rlx)
            && !crate::m143tex::KEYED_ENDING.load(Rlx)
        {
            match self.m94.m143.get_mut().take() {
                Some(c) => {
                    crate::m143tex::kadd(crate::m143tex::K_KEPT, 1);
                    crate::m143tex::keyed_put(key, c);
                }
                None => {
                    let crop = self.m94.m103_crop.get();
                    let ok = !self.m94.evicted.get() && !self.m94.m102_deferred.get() && !self.m94.m128_gpuw.get()
                        && !self.m94.m128_pin.get();
                    let t = self.tex.get_mut();
                    let need = texels::tiled_size(t.w, t.h);
                    if ok && need > 0 && !t.buf.0.is_stand_in() && t.buf.0.as_slice().len() >= need {
                        crate::m143tex::keyed_encode(key, &t.buf.0.as_slice()[..need], t.w, t.h, crop);
                    }
                }
            }
        }
        if let (Some(l),Some(p))=(&self.backing_live,self.backing.get_mut().as_ref()){l.fetch_sub(p.len(),Rlx);}
        if let Some(l) = &self.cache_live {
            l.fetch_sub(self.cache_bytes as usize, std::sync::atomic::Ordering::Relaxed);
        }
        // Mission 53: no reference to this texture is left (the GX keep list holds the textures of a frame until
        // GX_DrawDone), so its buffer can be handed to the next cache texture of this render.
        if let Some(pool) = &self.pool
            && let Ok(mut pool) = pool.try_borrow_mut()
        {
            let t = self.tex.get_mut();
            if pool.open && pool.bufs.len() < M53_POOL_SLOTS && t.buf.0.len() >= M53_POOL_MIN_BYTES && !t.buf.0.is_stand_in() {
                let t = std::mem::replace(t, GxTexture { buf: DmaBuf(AlignedBuf::stand_in(), true, 0), w: 0, h: 0 });
                pool.bufs.push(t.buf);
                pool.received += 1;
            }
        }
    }
}

/// Mission 53: cache-texture buffers released while a frame's render is being prepared, kept only until that
/// render's cache textures exist (freed at the end of submit_frame). Ruffle drops a cache texture whose object changed
/// size right before it creates the new one (Mission 52), so the new texture can take the old buffer when it fits,
/// instead of a fresh large block per frame. Textures of a growing cache get 1/8 headroom so that a few pixels more
/// next frame still fit. The buffers stay counted as GX texture memory while they wait here.
#[derive(Default)]
pub struct CachePool {
    bufs: Vec<DmaBuf>,
    /// Set by `wiiflash_begin_render` (Ruffle is about to prepare a frame), cleared by submit_frame. Cache textures
    /// dropped at any other time (for example when the GC frees an object) are freed at once, as before.
    open: bool,
    received: u64,
}
/// Mission 53: buffers the pool keeps at most, and the smallest buffer worth keeping (smaller ones are freed).
pub const M53_POOL_SLOTS: usize = 2;
/// Mission 53: frames between shape-residency censuses.
pub const M53_CENSUS_EVERY: u64 = 120;
pub const M53_POOL_MIN_BYTES: usize = 64 << 10;

/// Mission 92: cumulative renderer phase times (microseconds, wrapping u32) and counts since boot. Measure Gameplay keeps
/// a snapshot at its start and end and reports the difference per loop; nothing is stored per draw or per loop. One
/// clock read pair per phase call (shape registration, bitmap registration, cache render, frame), not per draw.
pub mod m92_phase {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    /// submit_frame as a whole (cache renders + display list + GPU finish)
    pub const SUBMIT: usize = 0;
    /// cacheAsBitmap / filter cache renders (inside SUBMIT)
    pub const CACHE: usize = 1;
    /// CPU filters inside cache renders (blur, glow, drop shadow, colour matrix)
    pub const FILTER: usize = 2;
    /// GPU waits + EFB copies of GX cache renders
    pub const CACHE_GPU: usize = 3;
    /// shape registration (tessellation, GX geometry, lazy bitmap decodes of bitmap fills); before SUBMIT
    pub const SHAPE: usize = 4;
    /// bitmap registration (RGBA -> GX texture)
    pub const BITMAP: usize = 5;
    /// the frame's display list replayed into GX (inside SUBMIT)
    pub const LIST: usize = 6;
    /// end_frame: waiting for the GPU to finish the frame (inside SUBMIT)
    pub const END_FRAME: usize = 7;
    /// BitmapData.draw (CPU)
    pub const OFFSCREEN: usize = 8;
    /// texel untile/tile around CPU filters (inside CACHE)
    pub const TEXCONV: usize = 9;
    /// Mission 94: evicted gradient / SWF bitmap textures rebuilt at their next draw (inside LIST or CACHE)
    pub const REBUILD: usize = 10;
    /// Mission 94: residency passes (evictions), between frames, outside SUBMIT
    pub const RECLAIM: usize = 11;
    /// Mission 94: Mission 54 rebuilds of evicted shape geometry (during Ruffle's display-list walk, before SUBMIT)
    pub const REGEN: usize = 12;
    pub const N: usize = 13;
    pub static US: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    pub static COUNT: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    #[inline]
    pub fn add(i: usize, t: std::time::Instant) {
        US[i].fetch_add(t.elapsed().as_micros() as u32, Relaxed);
        COUNT[i].fetch_add(1, Relaxed);
    }
    #[inline]
    pub fn add_us(i: usize, us: u64) {
        US[i].fetch_add(us as u32, Relaxed);
    }
    /// (microseconds, counts) now.
    /// Adds the time from its creation to its drop (every return path of a function).
    pub struct Guard(pub usize, pub std::time::Instant);
    impl Drop for Guard {
        #[inline]
        fn drop(&mut self) {
            add(self.0, self.1);
        }
    }
    pub fn snapshot() -> ([u32; N], [u32; N]) {
        (std::array::from_fn(|i| US[i].load(Relaxed)), std::array::from_fn(|i| COUNT[i].load(Relaxed)))
    }
}

impl GxBitmap {
    /// Mission 140 (C): every write of the texture outside the tiled path (M140 sed pass over all writers): tiles stale.
    fn tex_mut(&self) -> std::cell::RefMut<'_, GxTexture> {
        self.m94.m140_stale.set(true);
        self.tex.borrow_mut()
    }
}

/// Mission 140 (C): runtime switch (off by default; SD:/wiiflash/m140-tiles-on.txt, PC WIIFLASH_M140_TILES).
pub static M140_TILES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Mission 141 (C2): Developer Settings "Bitmaps larger than 1024: Automatic" (default): tiles are made while the
/// last obtainable-memory reading (m102s::AVAIL_KIB) leaves at least 4 x the new tiles + M141_TILES_AUTO_RESERVE, and the
/// tile budget is then also at most a quarter of that reading; otherwise the draw takes the M139 scaled path (never
/// worse than M139: the bitmap keeps its downscaled texture). M140_TILES_ON ("Full") skips the memory rule.
pub static M141_TILES_AUTO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub const M141_TILES_AUTO_RESERVE: usize = 6 << 20;
/// Mission 144 (C): code-first streaming tile draws. A draw into a tiled bitmap no longer makes every touched tile a
/// full RGBA8 texture first (M140-M143: the Automatic rule then needed 4 x those textures + 6 MiB free; physical beta
/// 1.43 FPAW2: tiled 2, refused for memory 10, so the level's text was drawn downscaled): a tile that is a texture is
/// drawn in place; any other tile is decoded from its exact code (or started from the downscaled texture) into ONE
/// scratch tile, drawn, and kept as its exact code (M142 tile code; FPA2 measured 1.1 % of RGBA8). Textures are then
/// made only for tiles that are shown (M142 restore, within the cap and the Automatic rule), and a uniform tile is shown
/// from a 4x4 texture of its colour (never inflated). The tile size of a new tiling is a multiple of lcm(f, 4), so each
/// downscale block lies in one tile and the downscaled texture is updated tile by tile. Copy-on-write in two passes:
/// pass 1 (fallible) draws and encodes into new codes without touching the downscaled texture; the commit (infallible)
/// swaps the codes in and rebuilds the draw's downscale blocks from the texture tiles / new codes (decoded into the
/// scratch tile); a refusal in pass 1 takes the M141 refusal path (untiled; the texture is unchanged = the tiles'
/// downscale before the draw). Admission charges that working set (scratch tile + row buffer), not every tile as a
/// texture. m144-tilestream-off.txt = M143.
pub static M144_TILE_STREAM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 144 (C): [streamed draws, tiles kept as code, texture tiles drawn in place, draws refused and restored,
/// uniform cells shown from a colour texture, colour textures made, last working set KiB, tiles started from the
/// downscaled texture]
pub static M144_TILE_STATS: [std::sync::atomic::AtomicU32; 13] = [const { std::sync::atomic::AtomicU32::new(0) }; 13];
/// Mission 144 (C20): applyFilter read-back covers the whole target (m144-filtersync-off.txt = M143: written bounds only).
pub static M144_FILTER_SYNC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 144 (I1): Difference groups requested while rendering offscreen (counted on PC and Wii).
pub static M144_DIFF_OFFSCREEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 144 (I1): BlendMode.DIFFERENCE drawn as Difference (m144-difference-off.txt = M143: drawn as Normal).
pub static M144_DIFFERENCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 144 (C19): CPU writes by rows refresh the live tiles they touch (m144-rowtiles-off.txt = M144 w4: stale).
pub static M144_ROW_TILES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 144 (C19 evidence): [8] = banded CPU writes (row updates) of a big bitmap whose tiles were live (made stale),
/// [9] = contiguous CPU writes that updated live tiles exactly (update_texture)
pub const M144_UNI_MAX: usize = 32;
/// Mission 144 (J1): streamed tile draws refused because the CPU draw target could not be reserved
pub static M144_STREAM_REFUSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 144 (C, PC harness only): a pinned obtainable-memory reading for the Automatic tile rule (0 = the real one;
/// WIIFLASH_M144_AVAIL_KIB), so the M143 and M144 admission rules can be compared at the physical memory level.
#[cfg(not(target_os = "rvl-ios"))]
pub static M144_PC_AVAIL_KIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
fn m144_avail_kib() -> u32 {
    #[cfg(not(target_os = "rvl-ios"))]
    {
        let v = M144_PC_AVAIL_KIB.load(Rlx);
        if v != 0 {
            return v;
        }
    }
    let v = m102s::AVAIL_KIB.load(Rlx);
    if v == u32::MAX || !M151R_TILE_ACCT.load(Rlx) {
        return v;
    }
    v.saturating_sub(M151R_TILE_TAKEN_KIB.load(Rlx))
}
/// Mission 144 (C6/C12, Dolphin w1 FPA2 OOM): shown-tile textures are budgeted: tiles take at most half of (tile
/// texture memory + the obtainable reading), tiles not shown this frame are cooled to their exact code before a restore
/// is refused, and new tilings use 256-px tiles (m144-tilebudget-off.txt = M144 w1: no budget, 512-px tiles).
pub static M144_TILE_BUDGET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// [restores that needed a cooling pass, tiles cooled by it, restores refused by the budget, lowest budget KiB]
pub static M144_TB_STATS: [std::sync::atomic::AtomicU32; 4] = [const { std::sync::atomic::AtomicU32::new(0) }; 4];
fn m144_tile_budget() -> usize {
    let cap = M140_TILE_CAP.load(Rlx);
    let auto = !M140_TILES_ON.load(Rlx) && M141_TILES_AUTO.load(Rlx);
    let av = m144_avail_kib();
    if !M144_TILE_BUDGET.load(Rlx) || !auto || av == u32::MAX {
        return cap;
    }
    let b = cap.min((M140_TILE_LIVE.load(Rlx) + av as usize * 1024) / 2);
    let k = (b >> 10) as u32;
    let lo = M144_TB_STATS[3].load(Rlx);
    if lo == 0 || k < lo {
        M144_TB_STATS[3].store(k.max(1), Rlx);
    }
    b
}
pub fn m144_tile_budget_line() -> String {
    let v: Vec<u32> = M144_TB_STATS.iter().map(|a| a.load(Rlx)).collect();
    format!("tile budget {} (tile size {} px, restores after a cooling pass {}, tiles cooled {}, refused by the budget {}, lowest budget {} KiB)",
        M144_TILE_BUDGET.load(Rlx) as u8,
        if M144_TILE_BUDGET.load(Rlx) && !M140_TILE_SIZE_SET.load(Rlx) { 256 } else { M140_TILE_SIZE.load(Rlx) }, v[0], v[1], v[2], v[3])
}
fn m144_add(i: usize, n: u32) {
    M144_TILE_STATS[i].fetch_add(n, Rlx);
}
/// Mission 144 (C): the export line.
pub fn m144_tile_line() -> String {
    let v: Vec<u32> = M144_TILE_STATS.iter().map(|a| a.load(Rlx)).collect();
    format!("tile stream {} (draws {}, tiles kept as code {}, texture tiles drawn in place {}, refused (bitmap unchanged) {}, \
             uniform cells shown {}, colour textures {}, working set {} KiB, started from the downscale {}) | CPU writes to \
             tiled bitmaps: by rows (tiles made stale) {}, whole pixels (tiles updated) {}, by rows with tiles refreshed {} \
             (cells {}, cell refreshes refused {}) | draw targets refused {}",
            M144_TILE_STREAM.load(Rlx) as u8, v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10], v[11], v[12],
            M144_STREAM_REFUSED.load(Rlx))
}
/// Mission 151R (B2): tiles-only large BitmapData. A never-written BitmapData larger than the GX limit is registered as
/// its M140 tiles alone, every cell an exact uniform code of the fill colour (m142tile::Cold::uniform_of), WITHOUT the
/// M97 downscaled texture (physical beta 1.49 FPAW2: that texture, 960 x 504 = 1,935,360 B in one block, was refused
/// with a 1,134 KiB largest free piece, so six level draws were skipped and the level stayed black). Draws take the
/// M144 streamed path (transactional for these bitmaps, no downscale pass), display takes the tiles (a cell whose
/// texture is refused is shown from a small per-cell downscaled texture), and every other consumer first rebuilds the
/// downscaled texture from the cells (m151_materialize; fallible), after which the bitmap is an ordinary M140 tiled
/// bitmap. m151r-nd-off.txt / WIIFLASH_M151R_ND_OFF = beta 1.51.
pub static M151R_ND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 151R counters: see M151R_NAMES.
pub static M151R_STATS: [std::sync::atomic::AtomicU32; 20] = [const { std::sync::atomic::AtomicU32::new(0) }; 20];
pub const M151R_NAMES: [&str; 20] = ["tiles-only bitmaps made", "made downscaled later (other use)", "rebuild refused (that use skipped)",
    "cell low textures made", "cells shown low-res", "cells not shown (no memory)", "draws needing recovery", "recovered draws",
    "draws lost (reported)", "Automatic rule bypassed", "largest made KiB", "transactional cells drawn", "hot cells rewritten at commit",
    "row updates by cells", "CPU backing copies refused (no memory)", "window draw planes refused (no memory)",
    "tile restores held after a refused restore", "tile KiB charged against the memory reading",
    "refused textures registered as cells instead", "refused textures: cell fallback refused too"];
pub const ND_MADE: usize = 0;
pub const ND_MAT: usize = 1;
pub const ND_MAT_REFUSED: usize = 2;
pub const ND_LOW_MADE: usize = 3;
pub const ND_LOW_SHOWN: usize = 4;
pub const ND_NOT_SHOWN: usize = 5;
pub const ND_RECOVER: usize = 6;
pub const ND_RECOVERED: usize = 7;
pub const ND_LOST: usize = 8;
pub const ND_AUTO_BYPASS: usize = 9;
pub const ND_LARGEST_KIB: usize = 10;
pub const ND_CELLS: usize = 11;
pub const ND_HOT_COMMIT: usize = 12;
pub const ND_ROWS: usize = 13;
pub const ND_BACKING_OOM: usize = 14;
/// M151R (r16, PC MODEL): BitmapData.draw window render whose CPU colour/alpha/depth planes were refused.
pub const WIN_PLANES_OOM: usize = 15;
pub const TILE_HELD: usize = 16;
pub const TILE_CHARGED: usize = 17;
pub const SMALL_CELLS: usize = 18;
pub const SMALL_CELLS_REFUSED: usize = 19;
/// Mission 151R (r22/r23, PC MODEL, FPAW2 level 3 entry): a written BitmapData up to MAX_TEX_DIM a side whose texture
/// needs one contiguous block (720 x 480 = 1,382,400 B; up to 3.2 MB) was refused (after the M95 recovery) while the
/// heap had 10-12 MiB free in ~2000 pieces: the bitmap had no texture at all (level 3 sky and player missing for 900+
/// frames). With M151R_SMALL_CELLS such a bitmap (more than one 256-px cell) is registered tiles-only instead, its cells
/// made from its rows (exact codes, one cell scratch): the form big never-written bitmaps have (M151R_ND). Only where the
/// texture was refused, so nothing changes while memory is available. m151r-smallcells-off.txt = off.
pub static M151R_SMALL_CELLS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 151R (r18/r19, PC MODEL, FPAW2 level 2): full-resolution display tiles (256 KiB each, restored from their
/// exact code by m142_restore_shown) were admitted against the obtainable-memory reading of the last memory step (every
/// 8-32 loops; the sum of ALL free pieces), which nothing they took reduced: in one frame they could take nearly all of
/// it (r18: 22-26 MiB of tiles in level 2) and the essential allocations after them (shape vertex buffers, low-res cells)
/// were refused. With M151R_TILE_ACCT: (1) every tile texture made or restored since the reading is charged against it
/// (m144_avail_kib), (2) a refused restore holds further restores until the next reading (the cells are shown from their
/// low-res textures meanwhile, as when the budget refuses). m151r-tilemem-off.txt / WIIFLASH_M151R_TILEMEM_OFF = rt2.
pub static M151R_TILE_ACCT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static M151R_TILE_TAKEN_KIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static M151R_TILE_HOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A new obtainable-memory reading was stored (m94 memory step): nothing taken since it, restores allowed again.
pub fn m151r_reading_reset() {
    M151R_TILE_TAKEN_KIB.store(0, Rlx);
    M151R_TILE_HOLD.store(false, Rlx);
}
fn m151r_tile_charge(bytes: usize) {
    if M151R_TILE_ACCT.load(Rlx) {
        let k = (bytes >> 10) as u32;
        M151R_TILE_TAKEN_KIB.fetch_add(k, Rlx);
        m151r_add(TILE_CHARGED, k);
    }
}
/// Mission 151R (C1): the last render_offscreen could not do its draw (see RenderBackend::wiiflash_offscreen_lost).
pub static M151R_LAST_LOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn m151r_add(i: usize, n: u32) {
    M151R_STATS[i].fetch_add(n, Rlx);
}
pub fn m151r_line() -> String {
    let v: Vec<String> = M151R_NAMES.iter().zip(&M151R_STATS).map(|(n, a)| format!("{n} {}", a.load(Rlx))).collect();
    format!("tiles-only big bitmaps {} ({})", M151R_ND.load(Rlx) as u8, v.join(", "))
}

/// Mission 144 (F1): vertex-buffer census of registered shape draws (bytes as allocated, 12 B per vertex): [draws,
/// bytes, of them draws whose vertices all have one colour, their bytes, of them white (gradient/bitmap fills), their
/// bytes, draws with <= 16 colours, their bytes, draws with <= 256 colours, their bytes, vertices, index bytes]
pub static M144_VB: [std::sync::atomic::AtomicU32; 12] = [const { std::sync::atomic::AtomicU32::new(0) }; 12];
fn m144_vb_census(rgba: &mut dyn Iterator<Item = [u8; 4]>, bytes: usize, nidx: usize) {
    let mut first = None;
    let mut distinct: [[u8; 4]; 17] = [[0; 4]; 17];
    let (mut nd, mut n, mut many) = (0usize, 0u32, false);
    let mut uniform = true;
    for c in rgba {
        n += 1;
        match first {
            None => first = Some(c),
            Some(f) if f != c => uniform = false,
            _ => {}
        }
        if !many && !distinct[..nd].contains(&c) {
            if nd == 17 {
                many = true;
            } else {
                distinct[nd] = c;
                nd += 1;
            }
        }
    }
    let a = |i: usize, v: usize| { M144_VB[i].fetch_add(v as u32, Rlx); };
    a(0, 1);
    a(1, bytes);
    a(10, n as usize);
    a(11, nidx * 2);
    if uniform {
        a(2, 1);
        a(3, bytes);
        if first == Some([255; 4]) {
            a(4, 1);
            a(5, bytes);
        }
    }
    if !many && nd <= 16 {
        a(6, 1);
        a(7, bytes);
    }
}
pub fn m144_vb_line() -> String {
    let v: Vec<u32> = M144_VB.iter().map(|a| a.load(Rlx)).collect();
    let pct = |b: u32| b as f64 * 100.0 / v[1].max(1) as f64;
    format!("vertex census: draws {} = {} KiB ({} vertices, indices {} KiB) | one colour {} draws {} KiB ({:.1} %), of them white {} draws {} KiB ({:.1} %) | <= 16 colours {} draws {} KiB ({:.1} %)",
        v[0], v[1] >> 10, v[10], v[11] >> 10, v[2], v[3] >> 10, pct(v[3]), v[4], v[5] >> 10, pct(v[5]), v[6], v[7] >> 10, pct(v[7]))
        + &format!(" | compact vertices {} (draws {}, {} KiB saved; 12-byte draws {})", M144_VB_COMPACT.load(Rlx) as u8,
            M144_VB_STATS[0].load(Rlx), M144_VB_STATS[1].load(Rlx) as u64 * 4 >> 10, M144_VB_STATS[2].load(Rlx))
}
/// [auto tiled draws, auto refused for memory]
pub static M141_TILES_AUTO_STATS: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0) }; 2];
/// Mission 140 (C): PC tests only: tile bitmaps of any size (exactness check against the plain path).
pub static M140_TILE_FORCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Mission 140 (C): tile edge in pixels (multiple of 4, 64..=1024).
pub static M140_TILE_SIZE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(512);
/// Mission 144 (C12): the tile size was chosen by a switch file (then the tile budget keeps it).
pub static M140_TILE_SIZE_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Mission 140 (C): bytes of tile textures allowed at once (all bitmaps); beyond it a draw takes the M139 path.
pub static M140_TILE_CAP: AtomicUsize = AtomicUsize::new(16 << 20);
pub static M140_TILE_LIVE: AtomicUsize = AtomicUsize::new(0);
pub static M140_TILE_PEAK: AtomicUsize = AtomicUsize::new(0);
/// Mission 140 (C) counters, see M140_TILE_NAMES.
pub static M140_TILE_STATS: [std::sync::atomic::AtomicU32; 14] = [const { std::sync::atomic::AtomicU32::new(0) }; 14]; // 32-bit: the Wii has no 64-bit atomics
pub const M140_TILE_NAMES: [&str; 14] = ["tiled draws", "tile renders", "tiles made", "refused budget", "refused memory",
    "untiled after refusal", "stale dropped", "ineligible", "cells from tiles", "cells from texture", "row reads",
    "row reads from texture (stale)", "exact CPU updates", "untiled (not shown recently, budget)"];
const T_DRAWS: usize = 0; const T_RENDERS: usize = 1; const T_MADE: usize = 2; const T_BUDGET: usize = 3;
const T_MEMORY: usize = 4; const T_UNTILED: usize = 5; const T_STALE: usize = 6; const T_INELIGIBLE: usize = 7;
const T_CELL_TILE: usize = 8; const T_CELL_TEX: usize = 9; const T_ROWS: usize = 10; const T_ROWS_STALE: usize = 11;
const T_UPDATE: usize = 12; const T_EVICT: usize = 13;
/// Mission 140 (C): a tiled bitmap shown within this many frames is never untiled to make room (no eviction ping-pong).
const M140_KEEP_SHOWN_FRAMES: u64 = 30;
fn m140_count(i: usize, n: u64) {
    M140_TILE_STATS[i].fetch_add(n as u32, Rlx);
}

/// Mission 140 (C): a bitmap larger than GX's 1024 limit kept at full resolution as a grid of t x t textures (edge
/// tiles exactly as large as needed). Lazy and sparse: a tile exists only once a draw touched it; a missing tile is
/// the downscaled texture's pixels (nearest), which the bitmap keeps as its M139 representation: after every tiled
/// draw the touched blocks of the downscaled texture are rebuilt from the tiles (box filter, as downscale_to_fit), so
/// fills, filters and every other path that knows only the downscaled texture stay exactly as in M139.
pub(crate) struct M140Tiles {
    t: u32,
    /// Downscale factor of the texture (logical pixel x is texel x / f).
    f: u32,
    cols: u32,
    tiles: Vec<Option<GxTexture>>,
    bytes: usize,
    /// Mission 142 (B2): a tile that is not a texture may be kept as its exact code (crate::m142tile).
    cold: Vec<Option<crate::m142tile::Cold>>,
    /// Mission 142 (B2): rendered frame of the last draw into / display of each tile.
    used: Vec<std::cell::Cell<u64>>,
    /// Mission 151R (B2): per cell, its downscaled texture (factor f) for a tiles-only bitmap whose cell texture was
    /// refused (empty Vec for other bitmaps; an entry is dropped whenever the cell's pixels change).
    low: Vec<RefCell<Option<GxTexture>>>,
}
impl M140Tiles {
    /// Mission 142 (B2): hot tiles `can(k)` accepts become their code (texture freed), until `enough()`. Returns
    /// (tiles, texture bytes freed, codes refused). The caller makes sure the GPU no longer reads them.
    fn m142_cool(&mut self, can: impl Fn(usize) -> bool, enough: impl Fn() -> bool) -> (u32, usize, u32) {
        let (mut n, mut freed, mut refused) = (0u32, 0usize, 0u32);
        for k in 0..self.tiles.len() {
            if enough() {
                break;
            }
            if !can(k) {
                continue;
            }
            if let Some(c) = self.cold[k].as_ref() {
                // Mission 155.2: a cold cell's pieces are display textures like a hot tile
                if let Some(p) = c.parts.borrow_mut().take() {
                    freed += p.bytes;
                    n += 1;
                }
                continue;
            }
            let Some(t) = self.tiles[k].as_ref() else { continue };
            if t.buf.0.is_stand_in() {
                continue;
            }
            match crate::m142tile::Cold::encode(t.buf.0.as_slice(), t.w) {
                Some(c) => {
                    let b = texels::tiled_size(t.w, t.h);
                    self.tiles[k] = None;
                    self.cold[k] = Some(c);
                    self.bytes -= b;
                    M140_TILE_LIVE.fetch_sub(b, Rlx);
                    freed += b;
                    n += 1;
                    crate::m142tile::add(crate::m142tile::COMPRESSED, 1);
                }
                None => {
                    refused += 1;
                    crate::m142tile::add(crate::m142tile::COMPRESS_REFUSED, 1);
                }
            }
        }
        (n, freed, refused)
    }
    fn m142_hot_bytes(&self) -> usize {
        self.bytes
    }
    /// [x, y, w, h] of tile (i, j) of a w x h bitmap.
    fn cell(&self, w: u32, h: u32, i: u32, j: u32) -> [u32; 4] {
        let (x, y) = (i * self.t, j * self.t);
        [x, y, (w - x).min(self.t), (h - y).min(self.t)]
    }
    /// The logical pixel (x, y) if its tile exists.
    fn px(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        let (i, j) = (x / self.t, y / self.t);
        let k = (j * self.cols + i) as usize;
        if let Some(t) = self.tiles[k].as_ref() {
            return Some(texels::tiled_texel(t.buf.0.as_slice(), t.w, x - i * self.t, y - j * self.t));
        }
        // Mission 142 (B2): a cold tile is read from its code
        self.cold[k].as_ref().map(|c| c.px(x - i * self.t, y - j * self.t))
    }
}
/// Mission 155.2 (F/G): the pieces of one cold cell (m1552parts). Their buffers may still be read by the GPU when the code
/// they belong to is replaced: they are handed over and freed with this frame's other retired buffers.
pub(crate) struct M1552Parts {
    pay: u32,
    tex: Vec<GxTexture>,
    bytes: usize,
}
thread_local! { static M1552_RETIRED: RefCell<Vec<DmaBuf>> = const { RefCell::new(Vec::new()) }; }
impl Drop for M1552Parts {
    fn drop(&mut self) {
        M140_TILE_LIVE.fetch_sub(self.bytes, Rlx);
        for t in self.tex.drain(..) {
            let mut b = Some(t.buf);
            let _ = M1552_RETIRED.try_with(|r| {
                if let Ok(mut r) = r.try_borrow_mut() {
                    if r.try_reserve(1).is_ok() {
                        r.extend(b.take());
                    }
                }
            });
            // no room for one list entry: never freed under the GPU's reads (4 to 64 KiB stay taken)
            std::mem::forget(b);
        }
    }
}
impl Drop for M140Tiles {
    fn drop(&mut self) {
        M140_TILE_LIVE.fetch_sub(self.bytes, Rlx);
    }
}
/// Mission 140 (C): texel (x, y) of a w-wide tiled RGBA8 texture := p (RGBA); inverse of texels::tiled_texel.
fn m140_put(data: &mut [u8], w: u32, x: u32, y: u32, p: [u8; 4]) {
    let bw = w.next_multiple_of(4) / 4;
    let block = (((y / 4) * bw + x / 4) * 64) as usize;
    let i = (((y % 4) * 4 + x % 4) * 2) as usize;
    data[block + i] = p[3];
    data[block + i + 1] = p[0];
    data[block + 32 + i] = p[1];
    data[block + 32 + i + 1] = p[2];
}
/// Mission 140 (C): the downscaled texture's texel for logical pixel (x, y) (factor f, clamped).
fn m140_tex_px(t: &GxTexture, f: u32, x: u32, y: u32) -> [u8; 4] {
    if t.w == 0 || t.h == 0 {
        return [0; 4];
    }
    texels::tiled_texel(t.buf.0.as_slice(), t.w, (x / f).min(t.w - 1), (y / f).min(t.h - 1))
}

fn m144_gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a.max(1) } else { m144_gcd(b, a % b) }
}

/// Mission 147 (C2 fixture): is this bitmap's texture evicted (rebuilt from its source at its next draw)?
pub fn wiiflash_bitmap_evicted(h: &BitmapHandle) -> bool {
    as_gx_bitmap(h).is_some_and(|g| g.m94.evicted.get())
}

fn as_gx_bitmap(h: &BitmapHandle) -> Option<&GxBitmap> {
    (&*h.0 as &dyn Any).downcast_ref::<GxBitmap>()
}

/// Mission 128 (J): the texture holds every pixel of a width x height RGBA bitmap, written only by the CPU (tile_rgba8
/// from the core's pixels): whole-image RGBA8, resident, not a crop / tiles / backing / cache / stand-in, never
/// rendered into, and not rebuildable from a source (such textures are never evicted).
fn m128_plain(g: &GxBitmap, width: u32, height: u32) -> bool {
    let t = g.tex.borrow();
    let need = (((width + 3) & !3) * ((height + 3) & !3) * 4) as usize;
    g.width == width
        && g.height == height
        && t.w == width
        && t.h == height
        && !t.buf.0.is_stand_in()
        && t.buf.0.as_slice().len() >= need
        && !g.m94.evicted.get()
        && !g.m94.m102_deferred.get()
        && !g.m94.m128_gpuw.get()
        && g.m94.m103_crop.get()[2] == 0
        && !g.m94.m106_tiled.get()
        && g.m94.m104_tiles.borrow().is_empty()
        && g.m94.src.borrow().is_none()
        && g.m94.rows.borrow().is_none()
        && g.backing.borrow().is_none()
        && g.cache_live.is_none()
        && g.pool.is_none()
}

/// Mission 128 (J): the readback registered in ruffle_render (WIIFLASH_M128_READBACK): an adopted texture's pixels.
fn m128_readback(h: &BitmapHandle, width: u32, height: u32, out: &mut [u8]) -> bool {
    let Some(g) = as_gx_bitmap(h) else { return false };
    if !g.m94.m128_pin.get() || !m128_plain(g, width, height) || out.len() != (width * height * 4) as usize {
        return false;
    }
    let t = g.tex.borrow();
    texels::untile_rgba8_region(t.buf.0.as_slice(), width, [0, 0, width, height], out);
    true
}

/// Mission 49 (PC harness, read-only): (texture width, height, bytes, FNV-1a of the tiled texture bytes, logical
/// width, height, has backing) of a GX bitmap, to compare the textures two code paths produce.
pub fn texture_fingerprint(h: &BitmapHandle) -> Option<(u32, u32, usize, u64, u32, u32, bool)> {
    let g = as_gx_bitmap(h)?;
    let t = g.tex.borrow();
    let s = t.buf.0.as_slice();
    let f = s.iter().fold(0xcbf29ce484222325u64, |a, &x| (a ^ x as u64).wrapping_mul(0x100000001b3));
    Some((t.w, t.h, s.len(), f, g.width, g.height, g.backing.borrow().is_some()))
}

#[derive(Clone)]
enum DrawKind {
    Color,
    Gradient { slot: Rc<GradSlot>, wrap_s: u8, wrap_t: u8, tm: [f32; 6] },
    Bitmap { handle: BitmapHandle, tm: [f32; 6], linear: bool, wrap: u8 },
}

struct ShapeDraw {
    kind: DrawKind,
    vbuf: DmaBuf,
    nverts: usize,
    idx: Vec<u16>,
    mask_idx: usize,
    /// Mission #11: glyph edge-antialiasing pass (GX lines along the outline).
    aa_lines: bool,
    /// Mission 21: index pairs of the mesh's outline. Built the first time edge smoothing draws this
    /// shape, so a player that never turns the setting on spends no time or memory on it.
    edges: std::sync::OnceLock<Vec<u16>>,
    /// Mission 26: object-space box of the vertices. Built the first time hardware AA needs it, so a player that
    /// never turns the setting on spends no time on it.
    bounds: BoundsCell,
    /// Mission 144 (F2): Some(rgba) = compact vertex layout (8-byte positions + this one colour stored after them).
    uni: Option<[u8; 4]>,
    /// Mission 146 (G): display list of the full index array (see `m146dl`).
    m146: m146dl::Slot,
}

/// Mission 146 (G): GX display lists for hot cached shape draws (switch m146-dl-off.txt; PC: WIIFLASH_M146_DL_PCVERIFY
/// builds lists on the PC too and checks each use by decoding it).
///
/// A ShapeDraw drawn in full (not its mask prefix) M146_HOT times gets one list (`device::dl::build`: the primitive
/// headers and index words the FIFO path writes), when the live list bytes stay under M146_CAP. The list is owned by the
/// ShapeDraw next to its vertex buffer, so it lives exactly as long (shapes drawn this frame are kept until the GPU is
/// done; replaced draws are retired with their vertex buffers). A list is only used for the primitive it was built for.
pub mod m146dl {
    use super::*;
    pub static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    pub static PCVERIFY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    pub const HOT: u16 = 8;
    pub static CAP: AtomicUsize = AtomicUsize::new(2 << 20);
    pub static LIVE: AtomicUsize = AtomicUsize::new(0);
    pub static PEAK: AtomicUsize = AtomicUsize::new(0);
    /// built, refused (budget), refused (allocation), refused (invalid draw), draws through a list, index words not
    /// written through the FIFO, PC verify checks, PC verify differences
    pub static C: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];
    pub struct List {
        pub buf: DmaBuf,
        pub bytes: u32,
        pub prim: u8,
    }
    impl Drop for List {
        fn drop(&mut self) {
            LIVE.fetch_sub(self.buf.0.capacity(), Rlx);
        }
    }
    #[derive(Default)]
    pub struct Slot {
        pub draws: Cell<u16>,
        /// Some(None) = refused for good (invalid draw); Some(Some) = built.
        pub list: std::cell::OnceCell<Option<List>>,
    }
    pub fn line() -> String {
        let c: Vec<usize> = C.iter().map(|a| a.load(Rlx)).collect();
        format!("display lists {}: built {} (refused budget {} memory {} invalid {}), draws via list {}, index words saved {} | live {} KiB (peak {} KiB, cap {} KiB){}",
            if ON.load(Rlx) { "on" } else { "off" }, c[0], c[1], c[2], c[3], c[4], c[5], LIVE.load(Rlx) >> 10, PEAK.load(Rlx) >> 10, CAP.load(Rlx) >> 10,
            if PCVERIFY.load(Rlx) { format!(" | PC verify {} checked, {} differences", c[6], c[7]) } else { String::new() })
    }
}

/// Mission 144 (F2): one-colour draws keep positions only (switch m144-vbcompact-off.txt / WIIFLASH_M144_VBCOMPACT_OFF).
pub static M144_VB_COMPACT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

impl ShapeDraw {
    /// Mission 144 (F2): bytes of the vertex array in use (either layout).
    fn vbytes(&self) -> usize {
        device::indexed_bytes(self.nverts, self.uni.is_some()).min(self.vbuf.0.as_slice().len())
    }
    /// Mission 144 (F2): the vertices as GxVertex (borrowed for the 12-byte layout).
    fn verts(&self) -> std::borrow::Cow<'_, [GxVertex]> {
        device::indexed_vertices(&self.vbuf.0, self.nverts, self.uni)
    }
    /// Mission 144 (F2): object-space bounds of every vertex (cached).
    fn obj_bounds(&self) -> Option<[f32; 4]> {
        *self.bounds.get_or_init(|| device::indexed_bounds(&self.vbuf.0, self.nverts, self.uni))
    }
    /// Mission 146 (G): this draw's display list for a full draw with primitive `pr`, built at its HOT-th full draw
    /// (None: not hot yet, off, refused, other primitive, device without lists).
    fn m146_list(&self, pr: u8, dev: &mut dyn GxDevice) -> Option<&m146dl::List> {
        use m146dl as m;
        if !m::ON.load(Rlx) || !(dev.dl_supported() || m::PCVERIFY.load(Rlx)) {
            return None;
        }
        if let Some(l) = self.m146.list.get() {
            return l.as_ref().filter(|l| l.prim == pr);
        }
        let n = self.m146.draws.get() + 1;
        self.m146.draws.set(n);
        if n < m::HOT {
            return None;
        }
        let bytes = device::dl::bytes(pr, self.idx.len());
        if m::LIVE.load(Rlx) + bytes > m::CAP.load(Rlx) {
            m::C[1].fetch_add(1, Rlx);
            self.m146.draws.set(0); // try again after HOT more draws
            return None;
        }
        let Some(mut buf) = DmaBuf::new(bytes) else {
            m::C[2].fetch_add(1, Rlx);
            self.m146.draws.set(0);
            return None;
        };
        let built = device::dl::build(pr, &self.idx, self.nverts, buf.0.as_mut_slice());
        let list = match built {
            Some(size) => {
                dev.dl_flush(&buf.0, size as u32);
                let live = m::LIVE.fetch_add(buf.0.capacity(), Rlx) + buf.0.capacity();
                m::PEAK.fetch_max(live, Rlx);
                m::C[0].fetch_add(1, Rlx);
                Some(m::List { buf, bytes: size as u32, prim: pr })
            }
            None => {
                m::C[3].fetch_add(1, Rlx);
                None
            }
        };
        let _ = self.m146.list.set(list);
        self.m146.list.get().and_then(|l| l.as_ref())
    }

    /// Mission 144 (F2): the device view of this draw with `idx`.
    fn dverts<'a>(&'a self, idx: &'a [u16]) -> Verts<'a> {
        Verts::Indexed { buf: &self.vbuf.0, count: self.nverts, idx, uni: self.uni }
    }
}

/// Mission 153 (C1): `collect` with an exact fallible reservation.
fn m153_collect<T>(it: impl ExactSizeIterator<Item = T>) -> Option<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(it.len()).ok()?;
    v.extend(it);
    Some(v)
}

/// Mission 144 (F2): the vertex buffer of one draw: compact (positions + one colour) when every vertex has the same
/// colour and the switch is on, else the 12-byte GxVertex layout. None = refused (allocation).
fn m144_vbuf(n: usize, pos: impl Fn(usize) -> (f32, f32), col: impl Fn(usize) -> [u8; 4]) -> Option<(DmaBuf, Option<[u8; 4]>)> {
    let c0 = if n > 0 { col(0) } else { [0; 4] };
    let uni = (n > 0 && M144_VB_COMPACT.load(Rlx) && (1..n).all(|i| col(i) == c0)).then_some(c0);
    let mut b = DmaBuf::new(device::indexed_bytes(n, uni.is_some()))?;
    let out = b.0.as_mut_slice();
    match uni {
        Some(c) => {
            for i in 0..n {
                let (x, y) = pos(i);
                out[i * 8..i * 8 + 4].copy_from_slice(&x.to_ne_bytes());
                out[i * 8 + 4..i * 8 + 8].copy_from_slice(&y.to_ne_bytes());
            }
            out[n * 8..n * 8 + 4].copy_from_slice(&c);
            M144_VB_STATS[0].fetch_add(1, Rlx);
            M144_VB_STATS[1].fetch_add(n as u32, Rlx);
        }
        None => {
            for i in 0..n {
                let (x, y) = pos(i);
                out[i * 12..i * 12 + 4].copy_from_slice(&x.to_ne_bytes());
                out[i * 12 + 4..i * 12 + 8].copy_from_slice(&y.to_ne_bytes());
                out[i * 12 + 8..i * 12 + 12].copy_from_slice(&col(i));
            }
            M144_VB_STATS[2].fetch_add(1, Rlx);
        }
    }
    Some((b, uni))
}
/// Mission 144 (F2): [compact draws built, vertices built compact (4 bytes saved each), 12-byte draws built]
pub static M144_VB_STATS: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3]; // u32: PPC32 has no 64-bit atomics
type BoundsCell = std::sync::OnceLock<Option<[f32; 4]>>;

/// Mission 21: edge smoothing line alpha, 0 = off. Read on every draw, so it can change while a game runs.
pub static EDGE_AA: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Mission 25: the Hardware anti-aliasing setting. Off by default, never saved.
pub static HARDWARE_AA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Mission 30: the AA image quality presets: name and vertical copy filter, the same values as wgx_set_aa_preset's table. Index 0 is libogc's filter, as in M29.
pub const AA_PRESETS: [(&str, [u8; 7]); 3] = [
    ("Balanced", [4, 8, 12, 16, 12, 8, 4]),
    ("Sharper", [0, 2, 16, 28, 16, 2, 0]),
    ("Smooth", [6, 8, 10, 16, 10, 8, 6]),
];
/// Mission 30: the selected preset, an index into AA_PRESETS. Balanced by default, never saved.
pub static AA_PRESET: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Mission 41: the user's preferred presentation, set when WiiFlash starts on the Wii: hardware AA on with this preset
/// (index into AA_PRESETS: 1 = "Sharper", vertical copy filter 0,2,16,28,16,2,0). The statics above keep their M30
/// initial values, so PC tools that set them explicitly behave as before.
pub const STARTUP_AA_PRESET: u8 = 1;
/// Mission 41: applies the startup graphics defaults (hardware AA on + STARTUP_AA_PRESET) if the video mode supports
/// hardware AA; otherwise leaves AA off, as the menu would. Called once at startup, before any game.
pub fn apply_startup_graphics_defaults(hardware_aa_supported: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    if hardware_aa_supported {
        HARDWARE_AA.store(true, Relaxed);
        AA_PRESET.store(STARTUP_AA_PRESET, Relaxed);
    }
}
/// Mission 23: experimental per-game frame width on the 16:9 path. Off by default.
pub static ADAPTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Alpha used when the pause-menu setting is on. Chosen by the Mission 21 fixture sweep.
pub const EDGE_AA_ALPHA: u8 = 48;
/// Larger meshes get no edge lines: bounds the extra work per shape.
pub const EDGE_MAX_INDICES: usize = 12288;
/// Mission 21: scale passed to the tessellator, as f32 bits. 1.0 = upstream behaviour.
pub static TESS_SCALE_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

/// Every edge used by exactly one triangle, as index pairs into the same vertex buffer.
fn boundary_edges(idx: &[u16]) -> Vec<u16> {
    if idx.len() > EDGE_MAX_INDICES { return Vec::new(); }
    let mut all: Vec<u32> = Vec::with_capacity(idx.len());
    for t in idx.chunks_exact(3) {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            all.push(((a.min(b) as u32) << 16) | a.max(b) as u32);
        }
    }
    all.sort_unstable();
    let mut out = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let mut j = i + 1;
        while j < all.len() && all[j] == all[i] { j += 1; }
        if j - i == 1 {
            out.push((all[i] >> 16) as u16);
            out.push(all[i] as u16);
        }
        i = j;
    }
    out.shrink_to_fit();
    out
}

/// Mission #11: shape id marking text glyph outlines. The WiiFlash core overlay
/// (core/src/font/glyph.rs) registers glyph shapes with this id; upstream uses 0.
pub const GLYPH_SHAPE_ID: u16 = 0xFFFF;
/// Default alpha (0..=255) of the glyph edge lines when enabled (chosen on PC
/// against a 2x supersampled reference of the 16:9 squeezed path).
pub const GLYPH_AA_ALPHA: u8 = 40;
/// Glyph edge antialiasing at render time: 0 = off, otherwise the line alpha.
/// Read on every glyph draw, so it can be toggled while a game runs.
pub static GLYPH_AA: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(not(target_os="rvl-ios"))]
pub static GLYPH_EDGE_ONLY: std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
fn glyph_coverage_enabled()->bool {
    #[cfg(target_os="rvl-ios")] {true}
    #[cfg(not(target_os="rvl-ios"))] {!GLYPH_EDGE_ONLY.load(std::sync::atomic::Ordering::Relaxed)}
}
/// Outline of a triangle mesh: every edge used by exactly one triangle, as a
/// LINES vertex list (two vertices per edge); alpha is applied at draw time.
/// Single-sample GX rasterisation drops glyph strokes narrower than a pixel
/// (pixel centres missed); 1-px lines along the outline restore partial
/// coverage, approximating the antialiasing Flash/Ruffle (MSAA) apply to text.
fn outline_lines(verts: &[GxVertex], idx: &[u32]) -> Vec<GxVertex> {
    // Mission 149 (H): the edge table is reserved fallibly and the result in one exact
    // block (edges counted first; before: a Vec grown by doubling, up to 2x its final size, e.g. 416 KiB). Same
    // vertices in the same order. Refused = no outline (as a refused DMA buffer: counted by the caller's empty check).
    let m149 = M149_OUTLINE.load(std::sync::atomic::Ordering::Relaxed);
    let mut count: std::collections::HashMap<(u32, u32), u32> = std::collections::HashMap::new();
    // unique edges of a triangle mesh = (3 T + boundary edges) / 2: idx.len() / 2 + a 1/8 margin for the boundary (the
    // first M149 version reserved idx.len() = 2x the map M148 grew to: 832 KiB vs 416 KiB on PC for JFC). A mesh with a
    // larger boundary grows the map once more, as before.
    if m149 && count.try_reserve(idx.len() / 2 + idx.len() / 8).is_err() {
        M149_OUTLINE_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Vec::new();
    }
    for t in idx.chunks_exact(3) {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *count.entry((a.min(b), a.max(b))).or_insert(0) += 1;
        }
    }
    let mut out = Vec::new();
    if m149 {
        let singles = idx.chunks_exact(3)
            .map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])].iter().filter(|&&(a, b)| count.get(&(a.min(b), a.max(b))) == Some(&1)).count())
            .sum::<usize>();
        if out.try_reserve_exact(singles * 2).is_err() {
            M149_OUTLINE_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Vec::new();
        }
    }
    for t in idx.chunks_exact(3) {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            if count.get(&(a.min(b), a.max(b))) == Some(&1) {
                for i in [a, b] {
                    let Some(&v) = verts.get(i as usize) else { return Vec::new() };
                    out.push(v);
                }
            }
        }
    }
    out
}

/// Mission 149 (H): fallible, exact-size outline construction (off = M148).
pub static M149_OUTLINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 149 (H): outlines not built for lack of memory.
pub static M149_OUTLINE_REFUSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub struct GxShape {
    /// Mission 54: emptied while the shape is evicted (see M54_EVICT), refilled by wiiflash_regenerate_shape.
    draws: RefCell<Pieces<ShapeDraw>>,
    glyph_id: u64,
    /// Mission 53 (census only): the backend frame number of the last draw of this shape.
    last_drawn: std::cell::Cell<u64>,
    /// Mission 54: ruffle_render::backend::WIIFLASH_ORIGIN_* of the registration.
    origin: u8,
    /// Mission 54: geometry freed by the idle eviction; its signature and byte count when freed.
    evicted: std::cell::Cell<bool>,
    m54_sig: std::cell::Cell<u64>,
    m54_bytes: std::cell::Cell<u32>,
    /// Mission 54: mask index counts of the evicted draws (draw 0 here, the others in m54_masks), restored after a
    /// rebuild: Ruffle's tessellator carries `is_stroke` over from the previous shape, so the count of a shape that
    /// starts with a stroke depends on tessellation order.
    m54_mask0: std::cell::Cell<u32>,
    m54_masks: RefCell<Vec<u32>>,
    /// Mission 134 (E1): draws left out of the last tessellation because a GX buffer could not be allocated (0 =
    /// complete), the bytes those draws asked for, the frame of the next retry and the retries so far.
    m134_short: std::cell::Cell<u32>,
    m134_need: std::cell::Cell<u32>,
    /// Mission 138 (A): the largest vertex buffer refused in the last build (bytes)
    m138_max: std::cell::Cell<u32>,
    m134_retry: std::cell::Cell<u64>,
    m134_tries: std::cell::Cell<u32>,
    /// Mission 152 (B4): (BitmapData.draw number, rebuilds asked for in it)
    m152_try: std::cell::Cell<(u32, u32)>,
    /// the last try of this draw gained something (room, fewer missing parts): two more tries are worth it
    m152_gain: std::cell::Cell<bool>,
    /// the last BitmapData.draw whose source uses this shape (its geometry must stay until that draw ran)
    m152_seen: std::cell::Cell<u32>,
    /// Mission 147 (B1): texture memory freed so far (M99_FREED_KIB) at the last failed build, and that build's frame
    m147_freed: std::cell::Cell<u32>,
    m147_last: std::cell::Cell<u64>,
    /// Mission 147 (A3b): an evicted shape whose rebuild was refused waits for its retry frame (drawn empty until then)
    m147_wait: std::cell::Cell<bool>,
    /// Mission 148 (C2): frame of the last eviction, rebuilds after an eviction (saturating), last rebuild time (us)
    m148_evicted_at: std::cell::Cell<u64>,
    m148_rebuilds: std::cell::Cell<u8>,
    m148_cost_us: std::cell::Cell<u32>,
}
impl fmt::Debug for GxShape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GxShape({} draws)", self.draws.borrow().len())
    }
}
impl GxShape {
    /// Mission 54: eviction class: 0 = static SWF shape (Graphic, first tessellation or scale copy), 1 = morph ratio
    /// frame. Only these owners rebuild a freed shape before drawing it; text glyphs and drawings are never freed.
    fn m54_class(&self) -> Option<usize> {
        use ruffle_render::backend::{WIIFLASH_ORIGIN_MORPH, WIIFLASH_ORIGIN_STATIC, WIIFLASH_ORIGIN_STATIC_VARIANT};
        match self.origin {
            _ if self.glyph_id != 0 => None,
            WIIFLASH_ORIGIN_STATIC | WIIFLASH_ORIGIN_STATIC_VARIANT => Some(0),
            WIIFLASH_ORIGIN_MORPH => Some(1),
            _ => None,
        }
    }
    fn m54_evictable(&self) -> bool {
        self.m54_class().is_some()
    }
    /// Mission 152 (B4): part of this shape is missing for want of memory and its owner can rebuild it.
    fn m152_missing(&self) -> bool {
        m134e::ON.load(Rlx) && self.m54_class().is_some() && if self.evicted.get() { self.m147_wait.get() } else { self.m134_short.get() > 0 }
    }
    /// None = no BitmapData.draw collects its source now; Some(true) = rebuild now; Some(false) = tried enough in this draw.
    fn m152_due(&self) -> Option<bool> {
        let n = ruffle_render::backend::WIIFLASH_M152_DRAW.load(Rlx);
        let (seq, tries) = self.m152_try.get();
        let max = ruffle_render::backend::WIIFLASH_M152_TRIES;
        (n != 0).then_some(seq != n || tries < max || (tries < max * 2 && self.m152_gain.get()))
    }
    fn m152_note(&self) {
        let n = ruffle_render::backend::WIIFLASH_M152_DRAW.load(Rlx);
        if n != 0 {
            let (seq, tries) = self.m152_try.get();
            self.m152_try.set((n, if seq == n { tries + 1 } else { 1 }));
            self.m152_gain.set(false);
            M152_SHAPES_N[0].fetch_add(1, Rlx);
        }
    }
}
/// Mission 152 (B4): PC only: each try to complete a shape for a draw, on stderr.
fn m152_trace(_f: impl FnOnce() -> String) {
    #[cfg(not(target_os = "rvl-ios"))]
    eprintln!("M152 shape: {}", _f());
}
/// Mission 152 (B4): m152_broad_room: [passes, KiB of tiles, KiB of geometry]
pub static M152_ROOM: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];
/// Mission 152 (B4): [rebuilds inside a BitmapData.draw, shapes completed by them, uses of a shape still incomplete,
/// gradient fills left out of a draw]
pub static M152_SHAPES_N: [std::sync::atomic::AtomicU32; 4] = [const { std::sync::atomic::AtomicU32::new(0) }; 4];

/// Mission 139 (B4): shape draws the tessellator left out for want of memory (retried as incomplete shapes).
pub static M139_TESS_DROPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Mission 115: texture updates from rows (never-written BitmapData): [same-size re-tiles, downscaled rebuilds].
pub mod m115u {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    pub const SAME: usize = 0;
    pub const BIG: usize = 1;
    pub static C: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
    pub fn add(i: usize, n: u32) {
        C[i].fetch_add(n, Relaxed);
    }
    pub fn get(i: usize) -> u32 {
        C[i].load(Relaxed)
    }
}

/// Mission 54: vertex + index (+ edge-line index) bytes held by a shape's draws.
#[cfg(not(target_os = "rvl-ios"))]
fn m97_shape_trace() -> bool {
    static E: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *E.get_or_init(|| std::env::var_os("WIIFLASH_M97_SHAPE_TRACE").is_some())
}

fn m54_draw_bytes(draws: &Pieces<ShapeDraw>) -> (usize, usize) {
    let v = draws.iter().map(|d| d.vbuf.0.capacity()).sum();
    let i = draws.iter().map(|d| d.idx.capacity() * 2 + d.edges.get().map_or(0, |e| e.capacity() * 2)).sum();
    (v, i)
}

/// Mission 54: everything a draw puts on screen: vertices, indices, mask split, kind, gradient texels and texgen,
/// bitmap handle identity, sampling and wrap. Equal before eviction and after the rebuild = same drawing.
fn m54_signature(draws: &Pieces<ShapeDraw>) -> u64 {
    m54_signature_of(draws.len(), draws.iter())
}
fn m54_signature_of<'a>(n: usize, draws: impl Iterator<Item = &'a ShapeDraw>) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |x: u64| h = (h ^ x).wrapping_mul(0x0000_0100_0000_01b3);
    let words = |b: &[u8], mix: &mut dyn FnMut(u64)| {
        for c in b.chunks(4) {
            let mut w = [0u8; 4];
            w[..c.len()].copy_from_slice(c);
            mix(u32::from_ne_bytes(w) as u64);
        }
    };
    mix(n as u64);
    for d in draws {
        mix(d.nverts as u64);
        mix(d.mask_idx as u64);
        mix(d.aa_lines as u64);
        words(&d.vbuf.0.as_slice()[..d.vbytes()], &mut mix); // Mission 144 (F2): either layout (colour included)
        mix(d.idx.len() as u64);
        for &i in &d.idx {
            mix(i as u64);
        }
        match &d.kind {
            DrawKind::Color => mix(1),
            DrawKind::Gradient { slot, wrap_s, wrap_t, tm } => {
                mix(2);
                mix(*wrap_s as u64);
                mix(*wrap_t as u64);
                tm.iter().for_each(|v| mix(v.to_bits() as u64));
                mix(slot.w as u64);
                mix(slot.h as u64);
                // Mission 94: the bake key determines the texels exactly (and the texture may be evicted)
                words(&slot.key, &mut mix);
            }
            DrawKind::Bitmap { handle, tm, linear, wrap } => {
                mix(3);
                mix(Arc::as_ptr(&handle.0) as *const u8 as usize as u64);
                tm.iter().for_each(|v| mix(v.to_bits() as u64));
                mix(*linear as u64);
                mix(*wrap as u64);
            }
        }
    }
    h
}
impl ShapeHandleImpl for GxShape {}

/// Mission 54 PC-only diagnostic: what differs when a rebuilt shape's check value is not the evicted one's.
#[cfg(not(target_os = "rvl-ios"))]
mod m54_dbg {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static MAP: Mutex<Option<HashMap<usize, (u8, Vec<String>)>>> = Mutex::new(None);
    fn on() -> bool {
        *ON.get_or_init(|| std::env::var_os("M54_MISMATCH_DEBUG").is_some())
    }
    fn describe(draws: &Pieces<ShapeDraw>) -> Vec<String> {
        draws
            .iter()
            .map(|d| {
                let one = m54_signature_of(1, std::iter::once(d));
                let mut g = 0xcbf2_9ce4_8422_2325u64;
                for b in &d.vbuf.0.as_slice()[..d.vbytes()] {
                    g = (g ^ *b as u64).wrapping_mul(0x100_0000_01b3);
                }
                for i in &d.idx {
                    g = (g ^ *i as u64).wrapping_mul(0x100_0000_01b3);
                }
                let k = match &d.kind {
                    DrawKind::Color => "color".to_string(),
                    DrawKind::Gradient { slot, .. } => format!("gradient {}x{}", slot.w, slot.h),
                    DrawKind::Bitmap { handle, tm, linear, wrap } => {
                        format!("bitmap ptr {:x} tm {:?} linear {} wrap {}", Arc::as_ptr(&handle.0) as *const u8 as usize, tm, linear, wrap)
                    }
                };
                format!("nverts {} idx {} mask {} aa {} geom {:016x} sig {:016x} {}", d.nverts, d.idx.len(), d.mask_idx, d.aa_lines, g, one, k)
            })
            .collect()
    }
    pub(super) fn store(key: usize, origin: u8, draws: &Pieces<ShapeDraw>) {
        if on() {
            MAP.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, (origin, describe(draws)));
        }
    }
    pub(super) fn report(key: usize, draws: &Pieces<ShapeDraw>) {
        if !on() {
            return;
        }
        let new = describe(draws);
        let g = MAP.lock().unwrap();
        let (origin, old) = g.as_ref().and_then(|m| m.get(&key)).cloned().unwrap_or((255, vec![]));
        eprintln!("M54 MISMATCH shape {key:x} origin {origin}: {} draws before, {} after", old.len(), new.len());
        for i in 0..old.len().max(new.len()) {
            let (a, b) = (old.get(i).map(|s| s.as_str()).unwrap_or("-"), new.get(i).map(|s| s.as_str()).unwrap_or("-"));
            if a != b {
                eprintln!("  draw {i}
    before {a}
    after  {b}");
            }
        }
    }
}

/// Ruffle's 3x3 column-major uv matrix -> GX 2x4 texgen rows (s,t).
fn texgen(m: &[[f32; 3]; 3]) -> [f32; 6] {
    [m[0][0], m[1][0], m[2][0], m[0][1], m[1][1], m[2][1]]
}

fn matrix6(m: &Matrix) -> [f32; 6] {
    [m.a, m.b, m.c, m.d, m.tx.to_pixels() as f32, m.ty.to_pixels() as f32]
}

/// Split geometry so every part has <= 65536 vertices (16-bit GX indices).
/// Triangles keep their order, so the mask prefix stays a prefix in each part.
/// Mission 153 (C1): takes the vertices (the usual mesh of <= 65,536 vertices is passed through, before: copied) and every
/// list is fallible: None = refused, nothing returned.
fn split_u16(verts: Vec<GxVertex>, idx: &[u32], mask: usize) -> Option<Vec<(Vec<GxVertex>, Vec<u16>, usize)>> {
    if idx.len()%3 != 0 || mask>idx.len() || mask%3 != 0 ||
        verts.iter().any(|v| !v.x.is_finite() || !v.y.is_finite()) ||
        idx.iter().any(|&i| i as usize>=verts.len()) { return Some(Vec::new()); }
    let mut out = Vec::new();
    out.try_reserve_exact(verts.len().div_ceil(65533).max(1)).ok()?;
    if verts.len() <= 65536 {
        let ix = m153_collect(idx.iter().map(|&i| i as u16))?;
        out.push((verts, ix, mask));
        return Some(out);
    }
    let mut map = std::collections::HashMap::new();
    let (mut v, mut ix, mut mk) = (Vec::new(), Vec::new(), 0usize);
    for (t, tri) in idx.chunks(3).enumerate() {
        if v.len() + 3 > 65536 {
            out.try_reserve(1).ok()?;
            out.push((std::mem::take(&mut v), std::mem::take(&mut ix), mk));
            map.clear();
            mk = 0;
        }
        v.try_reserve(3).ok()?;
        ix.try_reserve(3).ok()?;
        map.try_reserve(3).ok()?;
        for &i in tri {
            let n = *map.entry(i).or_insert_with(|| {
                v.push(verts[i as usize]);
                v.len() - 1
            });
            ix.push(n as u16);
        }
        if t * 3 < mask {
            mk += tri.len();
        }
    }
    out.try_reserve(1).ok()?;
    out.push((v, ix, mk));
    Some(out)
}

#[derive(Copy, Clone, PartialEq, Debug)]
enum MaskState {
    NoMask,
    DrawMaskStencil,
    DrawMaskedContent,
    ClearMaskStencil,
}

// Mission 12: at most 256 cached coverage masks / 256 KiB tiled texels per
// player. Evict only masks not referenced by this frame, after the previous DrawDone. Scratch coverage is at most 16 KiB, plus a <=18 KiB tiled output texture
// and transformed vertices. No full-screen framebuffer is allocated.
const GLYPH_CACHE_BYTES: usize=256*1024;
const GLYPH_CACHE_ENTRIES: usize=256;
#[derive(PartialEq,Eq,Hash,Clone,Copy)]
struct GlyphKey { id:u64, draw:usize, matrix:[u32;7] }
struct GlyphCoverage { key:GlyphKey, texture:GxTexture, bounds:[f32;4], last_used:u64, built:u64, quant:bool }
/// Mission 114: the same glyph at any sub-pixel phase (translation fraction zeroed).
#[inline(always)] fn glyph_family(k:&GlyphKey)->GlyphKey {let mut f=*k;f.matrix[4]=0;f.matrix[5]=0;f}

/// Integrate the tessellated fill over each EFB pixel by triangle clipping.
/// Store straight RGB and coverage alpha, so the original shape's colour
/// transform and blend mode can still be applied at submission time.
fn coverage_image(d:&ShapeDraw, m:[f32;6], xs:f32)->Option<(TexImage,[f32;4])> {
    if d.nverts==0 || d.nverts>4096 || d.idx.len()>24576 || d.idx.len()%3!=0 || !m.iter().all(|v| v.is_finite()) || !xs.is_finite() || xs<=0. {return None;}
    let cow=d.verts(); let verts:&[GxVertex]=&cow; // Mission 144 (F2)
    let color=verts[0].rgba;
    if verts.iter().any(|v| v.rgba!=color) {return None;}
    let mut b=[f32::INFINITY,f32::INFINITY,f32::NEG_INFINITY,f32::NEG_INFINITY];
    for v in verts {
        let x=(m[0]*v.x+m[2]*v.y+m[4])*xs; let y=m[1]*v.x+m[3]*v.y+m[5];
        b[0]=b[0].min(x);b[1]=b[1].min(y);b[2]=b[2].max(x);b[3]=b[3].max(y);
    }
    if !b.iter().all(|v|v.is_finite()) {return None;}
    b=[b[0].floor()-1.,b[1].floor()-1.,b[2].ceil()+1.,b[3].ceil()+1.];
    let w=(b[2]-b[0]) as u32; let h=(b[3]-b[1]) as u32;
    if w==0 || h==0 || w>128 || h>128 || w as u64*h as u64>4096 {return None;}
    let points:Vec<_>=verts.iter().map(|v|[(m[0]*v.x+m[2]*v.y+m[4])*xs-b[0],m[1]*v.x+m[3]*v.y+m[5]-b[1]]).collect();
    let mut coverage=vec![0f32;(w*h) as usize];
    for tri in d.idx.chunks_exact(3) {
        let t=[points[tri[0] as usize],points[tri[1] as usize],points[tri[2] as usize]];
        let x0=t.iter().map(|v|v[0]).fold(f32::INFINITY,f32::min).floor().max(0.) as u32;
        let y0=t.iter().map(|v|v[1]).fold(f32::INFINITY,f32::min).floor().max(0.) as u32;
        let x1=t.iter().map(|v|v[0]).fold(f32::NEG_INFINITY,f32::max).ceil().min(w as f32) as u32;
        let y1=t.iter().map(|v|v[1]).fold(f32::NEG_INFINITY,f32::max).ceil().min(h as f32) as u32;
        for y in y0..y1 {for x in x0..x1 {
            coverage[(y*w+x) as usize]+=crate::glyph_coverage::pixel_area(t,x as f32,y as f32);
        }}
    }
    let mut rgba=vec![0;(w*h*4) as usize];
    for (px,area) in rgba.chunks_exact_mut(4).zip(coverage) {
        px[..3].copy_from_slice(&color[..3]);px[3]=(area.clamp(0.,1.)*color[3] as f32).round() as u8;
    }
    Some((TexImage::from_rgba(&rgba,w,h)?,b))
}

/// Mission 113: `coverage_image` with the same result bytes (see crate::m113): same checks, same float operations in
/// the same order, pixels provably outside a triangle skipped (their Mission 12 area is exactly 0.0), exact inline
/// floor/ceil (round stays the platform's, as in Mission 12), reused scratch, texels written in GX tile order directly (padding texels stay 0 as in from_rgba).
fn coverage_image_m113(d:&ShapeDraw, m:[f32;6], xs:f32, sc:&mut crate::m113::Scratch)->Option<(TexImage,[f32;4])> {
    use crate::m113::{floor_exact as fl, ceil_exact as ce};
    if d.nverts==0 || d.nverts>4096 || d.idx.len()>24576 || d.idx.len()%3!=0 || !m.iter().all(|v| v.is_finite()) || !xs.is_finite() || xs<=0. {return None;}
    let cow=d.verts(); let verts:&[GxVertex]=&cow; // Mission 144 (F2)
    let color=verts[0].rgba;
    if verts.iter().any(|v| v.rgba!=color) {return None;}
    let mut b=[f32::INFINITY,f32::INFINITY,f32::NEG_INFINITY,f32::NEG_INFINITY];
    for v in verts {
        let x=(m[0]*v.x+m[2]*v.y+m[4])*xs; let y=m[1]*v.x+m[3]*v.y+m[5];
        b[0]=b[0].min(x);b[1]=b[1].min(y);b[2]=b[2].max(x);b[3]=b[3].max(y);
    }
    if !b.iter().all(|v|v.is_finite()) {return None;}
    b=[fl(b[0])-1.,fl(b[1])-1.,ce(b[2])+1.,ce(b[3])+1.];
    let w=(b[2]-b[0]) as u32; let h=(b[3]-b[1]) as u32;
    if w==0 || h==0 || w>128 || h>128 || w as u64*h as u64>4096 {return None;}
    // Mission 156 (A1): the owner's Run 3 level 10 crash was the edge list below growing in one infallible block. Every
    // list here is now asked for at its final size and may be refused: the two caches are optional (same values computed
    // per texel), without the others the glyph is drawn from its triangles (the caller's existing fallback).
    use crate::m113::room;
    let points=&mut sc.points; if !room(points,verts.len()) {return None;}
    points.extend(verts.iter().map(|v|[(m[0]*v.x+m[2]*v.y+m[4])*xs-b[0],m[1]*v.x+m[3]*v.y+m[5]-b[1]]));
    let mut bufs=[[[0f32;2];8];2];
    // Mission 113 AREA: accumulated f64 area; texels near a rounding boundary recomputed exactly (Mission 12 order).
    if crate::m113::area_on() {
        let stride=w as usize+2;
        let acc=&mut sc.acc; let mut ok=room(acc,stride*h as usize);
        if ok {acc.resize(stride*h as usize,0f64);}
        if !ok {
            // no room for the accumulation cells: the exact path below
        } else if crate::m113::OUTLINE.load(std::sync::atomic::Ordering::Relaxed) && room(&mut sc.keys,d.idx.len()) {
            // Mission 115 (O2.a): interior edges cancel; only the outline is accumulated (m115-glyph-off.txt = M114)
            ok=crate::m113::acc_outline(acc,stride,h as usize,points,&d.idx,&mut sc.keys);
        } else {
            for tri in d.idx.chunks_exact(3) {
                let t=[points[tri[0] as usize],points[tri[1] as usize],points[tri[2] as usize]];
                ok&=crate::m113::acc_triangle(acc,stride,h as usize,&t);
            }
        }
        if ok {
            #[cfg(not(target_os="rvl-ios"))]
            let m12:Option<Vec<f32>>=if crate::m113::VERIFY.load(std::sync::atomic::Ordering::Relaxed) {
                let mut v=vec![0f32;(w*h) as usize];
                for tri in d.idx.chunks_exact(3) {
                    let t=[points[tri[0] as usize],points[tri[1] as usize],points[tri[2] as usize]];
                    let x0=t.iter().map(|v|v[0]).fold(f32::INFINITY,f32::min).floor().max(0.) as u32;
                    let y0=t.iter().map(|v|v[1]).fold(f32::INFINITY,f32::min).floor().max(0.) as u32;
                    let x1=t.iter().map(|v|v[0]).fold(f32::NEG_INFINITY,f32::max).ceil().min(w as f32) as u32;
                    let y1=t.iter().map(|v|v[1]).fold(f32::NEG_INFINITY,f32::max).ceil().min(h as f32) as u32;
                    for y in y0..y1 {for x in x0..x1 {v[(y*w+x) as usize]+=crate::glyph_coverage::pixel_area(t,x as f32,y as f32);}}
                }
                Some(v)
            } else {None};
            let a=color[3] as f64; let tol=a*crate::m113::DELTA+1e-3;
            let boxes=&mut sc.boxes; boxes.clear(); let mut listed=false; // Mission 156: listed = the triangle boxes are cached
            // Mission 115 (O2.a): edges() once per triangle instead of once per (exact texel, triangle) - the same
            // values (a pure function of the triangle), so the same bytes; m115-glyph-off.txt = per texel (M114).
            let mut cache_edges=crate::m113::OUTLINE.load(std::sync::atomic::Ordering::Relaxed) && d.idx.len()/3<=crate::m113::EDGE_CACHE_TRIS;
            let edges_c=&mut sc.edges; edges_c.clear();
            let mut img=TexImage::zeroed(w,h)?;
            let (mut exact,mut evaluated,mut skipped)=(0u32,0u32,0u32);
            {
                let out=img.data.as_mut_slice();
                let bw=w.next_multiple_of(4)/4;
                for y in 0..h {
                    let mut run=0f64;
                    for x in 0..w {
                        run+=acc[y as usize*stride+x as usize];
                        #[cfg(not(target_os="rvl-ios"))]
                        if let Some(v)=&m12 {
                            let e=((run-v[(y*w+x) as usize] as f64).abs()*1e9).min(u32::MAX as f64) as u32;
                            crate::m113::AREA_MAX_ERR_NANO.fetch_max(e,std::sync::atomic::Ordering::Relaxed);
                        }
                        let byte=match crate::m113::area_byte(run,a,tol) {
                            Some(b)=>b,
                            None=>{
                                // exact Mission 12 sum for this texel: triangles in order, the same boxes and clipping
                                exact+=1;
                                let tri_box=|tri:&[u16]|{
                                    let t=[points[tri[0] as usize],points[tri[1] as usize],points[tri[2] as usize]];
                                    let x0=fl(t.iter().map(|v|v[0]).fold(f32::INFINITY,f32::min)).max(0.) as u16;
                                    let y0=fl(t.iter().map(|v|v[1]).fold(f32::INFINITY,f32::min)).max(0.) as u16;
                                    let x1=ce(t.iter().map(|v|v[0]).fold(f32::NEG_INFINITY,f32::max)).min(w as f32) as u16;
                                    let y1=ce(t.iter().map(|v|v[1]).fold(f32::NEG_INFINITY,f32::max)).min(h as f32) as u16;
                                    ([x0,y0,x1,y1],t)
                                };
                                if exact==1 {
                                    let n=d.idx.len()/3;
                                    listed=room(boxes,n); cache_edges=cache_edges && room(edges_c,n);
                                    if listed || cache_edges {
                                        for tri in d.idx.chunks_exact(3) {
                                            let (bx,t)=tri_box(tri);
                                            if listed {boxes.push(bx);}
                                            if cache_edges {edges_c.push(crate::m113::edges(&t));}
                                        }
                                    }
                                }
                                let mut sum=0f32;
                                for (k,tri) in d.idx.chunks_exact(3).enumerate() {
                                    let bx=if listed {boxes[k]} else {tri_box(tri).0};
                                    if (x as u16)<bx[0] || (x as u16)>=bx[2] || (y as u16)<bx[1] || (y as u16)>=bx[3] {continue;}
                                    let t=[points[tri[0] as usize],points[tri[1] as usize],points[tri[2] as usize]];
                                    let out=if cache_edges {edges_c[k].outside(x as f64,y as f64)} else {crate::m113::edges(&t).outside(x as f64,y as f64)};
                                    if out {skipped+=1;continue;}
                                    evaluated+=1;
                                    sum+=crate::m113::pixel_area(t,x as f32,y as f32,&mut bufs);
                                }
                                (sum.clamp(0.,1.)*color[3] as f32).round() as u8 // platform round, as Mission 12
                            }
                        };
                        let block=(((y/4)*bw+x/4)*64) as usize; let i=(((y%4)*4+x%4)*2) as usize;
                        out[block+i]=byte;
                        out[block+i+1]=color[0];out[block+32+i]=color[1];out[block+32+i+1]=color[2];
                    }
                }
            }
            crate::m113::count(&crate::m113::AREA_EXACT_TEXELS,exact);
            crate::m113::count(&crate::m113::PIXELS_EVAL,evaluated);
            crate::m113::count(&crate::m113::PIXELS_SKIPPED,skipped);
            crate::m113::count(&crate::m113::TEXELS_BUILT,w*h);
            return Some((img,b));
        }
    }
    let coverage=&mut sc.coverage; if !room(coverage,(w*h) as usize) {return None;} coverage.resize((w*h) as usize,0f32);
    let (mut evaluated,mut skipped)=(0u32,0u32);
    for tri in d.idx.chunks_exact(3) {
        let t=[points[tri[0] as usize],points[tri[1] as usize],points[tri[2] as usize]];
        let x0=fl(t.iter().map(|v|v[0]).fold(f32::INFINITY,f32::min)).max(0.) as u32;
        let y0=fl(t.iter().map(|v|v[1]).fold(f32::INFINITY,f32::min)).max(0.) as u32;
        let x1=ce(t.iter().map(|v|v[0]).fold(f32::NEG_INFINITY,f32::max)).min(w as f32) as u32;
        let y1=ce(t.iter().map(|v|v[1]).fold(f32::NEG_INFINITY,f32::max)).min(h as f32) as u32;
        let ed=crate::m113::edges(&t);
        for y in y0..y1 {
            let row=(y*w) as usize;
            for x in x0..x1 {
                if ed.outside(x as f64,y as f64) {skipped+=1;continue;}
                evaluated+=1;
                coverage[row+x as usize]+=crate::m113::pixel_area(t,x as f32,y as f32,&mut bufs);
            }
        }
    }
    let mut img=TexImage::zeroed(w,h)?;
    {
        let out=img.data.as_mut_slice();
        let bw=w.next_multiple_of(4)/4;
        for y in 0..h {for x in 0..w {
            let area=coverage[(y*w+x) as usize];
            let block=(((y/4)*bw+x/4)*64) as usize; let i=(((y%4)*4+x%4)*2) as usize;
            out[block+i]=(area.clamp(0.,1.)*color[3] as f32).round() as u8; // platform round, as Mission 12
            out[block+i+1]=color[0];out[block+32+i]=color[1];out[block+32+i+1]=color[2];
        }}
    }
    crate::m113::count(&crate::m113::PIXELS_EVAL,evaluated);
    crate::m113::count(&crate::m113::PIXELS_SKIPPED,skipped);
    crate::m113::count(&crate::m113::TEXELS_BUILT,w*h);
    Some((img,b))
}

pub struct GxRenderBackend<D: GxDevice> {
    dev: D,
    dims: ViewportDimensions,
    tess: ShapeTessellator,
    mask_state: MaskState,
    num_masks: u32,
    blend_stack: Vec<u8>,
    /// Mission 26: the hardware-AA pass being drawn. None in every other case, so AA off pays one check per draw.
    aa_pass: Option<usize>,
    #[cfg(not(target_os = "rvl-ios"))]
    pub test: crate::cull_test::CullTest,
    /// Handles used by the frame being drawn: kept alive until the GPU is done
    /// (end_frame waits for GX_DrawDone), so DMA memory is never freed early.
    keep_shapes: Vec<ShapeHandle>,
    /// Mission 153 (C1): see backend_m152::keep_once
    m153_keep_limit: [usize; 2],
    keep_bitmaps: Vec<BitmapHandle>,
    /// Mission 140 (C): bitmaps that hold tiles (weak; for the budget's eviction of tiles not shown recently).
    m140_tiled: Vec<std::sync::Weak<dyn BitmapHandleImpl>>,
    /// Mission 144 (C): 4x4 textures of uniform tiles' colours (bounded: M144_UNI_MAX; kept for the backend's life)
    m144_uni: Vec<([u8; 4], GxTexture)>,
    /// Mission 144 (I1): frame of the last Difference group; the device holds a backdrop buffer
    m144_diff_frame: u64,
    m144_diff_live: bool,
    /// Mission 134 (B1): an in-frame room pass is running (the keep lists are then expected to be non-empty).
    m134_in_frame: bool,
    /// Mission 138 (A): window eviction: the address range an eviction pass is limited to, and the segment scratch.
    m138_range: Option<(usize, usize)>,
    m138_segs: Vec<(usize, usize, u64)>,
    /// Mission 138 (A): the largest vertex buffer refused while building a shape (reset before each retry)
    m138_fail_max: usize,
    /// Mission 134 (E1): bytes of GX buffers refused during the current m54_build_draws.
    m134_fail_bytes: u64,
    /// Mission 52: buffers kept between CPU renders.
    scratch: OffscreenScratch,
    /// Mission 152 (B3): the one tile-sized buffer of streamed tiled draws, kept until the session ends (it was
    /// allocated for every draw: 254 KB in one block in the middle of a level load).
    m152_cell: Vec<u8>,
    /// Mission 53: cache-texture buffers released during the current render (see CachePool).
    cache_pool: Rc<RefCell<CachePool>>,
    /// Mission 53 (census only): every registered shape; dead entries are dropped at each census.
    shape_reg: Vec<std::sync::Weak<GxShape>>,
    /// Mission 54: eviction candidates (last draw frame, index in shape_reg, class), kept to avoid a new list per census.
    m54_cands: Vec<(u64, u32, u8)>,
    /// Mission 148 (C2): Some = this backend's policy regardless of the switch (unit tests)
    pub m148_test: Option<bool>,
    glyph_serial: u64,
    glyph_cache: Vec<GlyphCoverage>,
    glyph_cache_bytes: usize,
    /// Mission 113 (switch read at creation): glyph-coverage index (key -> position in glyph_cache, the same entry
    /// the Mission 12 scan finds: keys are unique) and build scratch (bounded by Mission 12's 4096-vertex limit).
    m113_on: bool,
    m113_index: crate::m113::KeyIndex<GlyphKey>,
    /// Mission 114: glyph family -> newest cache entry of that glyph (any phase); moving-text frame state.
    /// Mission 114 (O3): the GX texture of the presented Stage3D frame: (front image key, generation, handle, size).
    s3d_front: Option<(usize, u64, BitmapHandle, (u32, u32))>,
    m114_fam: crate::m113::KeyIndex<GlyphKey>,
    m114: crate::m114::State,
    /// Mission 114 (read at creation): moving-text phase quantisation and the glyph cache bound.
    m114_q: u32,
    m114_entries: usize,
    m114_bytes: usize,
    /// Mission 114: entries / bytes of the quantised moving-text pool (the rest is the Mission 113 exact pool).
    m114_qn: usize,
    m114_qb: usize,
    m113_scratch: crate::m113::Scratch,
    quality: StageQuality,
    pub stats: Stats,
    /// Host pointer position in EFB pixels; drawn on top of Ruffle's output
    /// (Ruffle itself never draws a system cursor).
    pub cursor: Option<(f32, f32)>,
    /// Mission 18: status text on top of the frame; inactive unless set.
    pub overlay: crate::overlay::TextOverlay,
    /// Mission #6: while Some, every draw goes to this CPU target (render_offscreen).
    offscreen: Option<SoftDevice>,
    /// Mission 139 (E): while a BitmapData.draw renders straight into a DOWNSCALED texture (bitmap > 1024), every
    /// offscreen draw's position matrix is scaled by (texture / logical size).
    m139_off_scale: Option<(f32, f32)>,
    /// Mission 121 (C): the next render_offscreen's own region (wiiflash_m121_draw_region).
    m121_own: Option<PixelRegion>,
    /// Mission 60: a cache is being drawn by the device's render-to-texture target (draws go to `dev`, not the screen).
    m60_rtt: bool,
    /// Bytes of live cacheAsBitmap/filter cache textures (shared with their handles, released on drop).
    cache_live: Arc<std::sync::atomic::AtomicUsize>,
    backing_live:Arc<AtomicUsize>,
    /// false = behave like Mission #5 (no offscreen/caches/filters); for A/B measurements.
    pub offscreen_enabled: bool,
    /// Mission #7: baked gradient textures by exact bake inputs (weak: a texture
    /// is freed with the last shape using it).
    grad_cache: std::collections::HashMap<Vec<u8>, (std::rc::Weak<GradSlot>, u8, u8, bool, [f32; 4])>,
    /// Mission 94: bitmaps with a rebuild source (weak: the handle's owners decide its lifetime).
    m94_bitmaps: Vec<std::sync::Weak<dyn BitmapHandleImpl>>,
    /// Mission 103: candidate lists of the eviction passes, kept between passes (m103s::SCRATCH_ON).
    m103_cands: Vec<(u64, std::cmp::Reverse<u64>, u8, usize)>,
    m103_slots: Vec<Rc<GradSlot>>,
    m103_bmps: Vec<Arc<dyn BitmapHandleImpl>>,
    /// Mission 103: texture buffers replaced during a frame (a crop that grew); freed after end_frame (GPU finished).
    m103_retired: Vec<DmaBuf>,
    /// Mission 103: row scratch of crop builds (full row band, crop band), kept (bounded by 2 x 16 x MAX_TEX_DIM x 4 B).
    m103_band: (Vec<u8>, Vec<u8>),
    /// Mission 137 (C1): a texture reserved before its row source was built (taken by the *_from_rows of the same size)
    m137_pre: Option<AlignedBuf>,
    /// Mission 102: every live GX bitmap (weak, bounded by periodic pruning) for the residency census.
    m102_all: Vec<std::sync::Weak<dyn BitmapHandleImpl>>,
    /// Mission 110: the keep lists of the frame the GPU may still be drawing (end_frame left it in flight). Released by
    /// `m110_sync` only after the device reports the frame finished. Swapped with the keep lists (no allocation), so
    /// they are bounded by one frame's draws exactly as the keep lists are; their memory stays counted (live).
    m110_shapes: Vec<ShapeHandle>,
    m110_bitmaps: Vec<BitmapHandle>,
    /// Mission 118: Stage3D frames drawn by GX this frame / the frame in flight (their vertices are in the FIFO; their
    /// texture buffers are read by the GPU until it finishes).
    keep_s3d: Vec<std::rc::Rc<crate::s3dgx::Frame>>,
    m110_s3d: Vec<std::rc::Rc<crate::s3dgx::Frame>>,
    /// Mission 118: (front, frame number) whose written textures were last flushed from the data cache.
    s3d_gx_flushed: (usize, u64),
    m110_retired: Vec<DmaBuf>,
}

/// Largest BitmapData drawn offscreen on the CPU (pixels); larger targets are
/// refused (reported, not faked) to bound time and memory on the Wii.
pub const OFFSCREEN_MAX_PIXELS: u64 = 1024 * 1024;
/// Mission 139 (E): BitmapData.draw into a downscaled (> 1024) bitmap renders into its texture (m139-scaleddraw-off.txt).
/// Mission 139 (F3): textures built by the fused JPEG row-to-tile path.
/// Mission 140 (C): uses of bitmaps larger than the GX texture limit: [shown as a Bitmap (render_bitmap), used as a
/// bitmap fill (render_shape), drawn into (BitmapData.draw)].
pub static M140_OVERSIZED_USE: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];
pub static M139_FUSED_TILES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static M139_SCALED_DRAW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 139 (E): [scaled draws done, refused (memory), scaled read-backs (upscaled rows)]
pub static M139_SCALED: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];
/// Mission 141 (B): the M139 scaled draw rendered in bands of rows (at most M141_BAND_BYTES of RGBA each, buffers kept in
/// the M52 scratch, every allocation fallible) instead of one whole-texture CPU target. Beta 1.40 (Wii) FATAL in FPA World
/// 2 after level 1: BitmapData.draw -> m139_scaled_render -> SoftDevice::with_rgba's 2,457,600 B zeroed depth plane, with
/// a 2,019 KiB largest block; the whole-texture path needed ~16 bytes per texel at once (rgba 4n + rgb 3n + alpha n +
/// depth 4n + result 4n = 9.8 MB for 1024x600). Same pixels (every pixel depends only on itself, M90/M140). Off: M139.
pub static M141_SCALED_BANDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// PC test only (WIIFLASH_M141_BAND_NARROW): the first range is one row, so the overflow path renders the rest.
pub static M141_BAND_NARROW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Mission 141 (D1, PC only): WIIFLASH_M141_TEXLOG prints one line per bitmap texture eviction and rebuild attempt.
pub static M141_TEXLOG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static M141_BAND_BYTES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(256 * 1024);
/// [banded draws, bands rendered, draws needing the rows outside the region (overflow), refusals (no band memory),
///  PC verify mismatches]
pub static M141_BAND_STATS: [std::sync::atomic::AtomicU32; 6] = [const { std::sync::atomic::AtomicU32::new(0) }; 6]; // [5] = draws done with smaller bands
pub const BITMAP_BACKING_BUDGET_BYTES:usize=2*1024*1024;
/// Largest cacheAsBitmap/filter cache (pixels). Larger objects get no cache:
/// Ruffle then draws them directly, without their filters (as before Mission #6).
pub const CACHE_MAX_PIXELS: u64 = 640 * 512;
/// Total memory of all live cacheAsBitmap/filter cache textures. Past it, new
/// caches are refused and Ruffle draws those objects directly (no cache, no filters).
pub const CACHE_BUDGET_BYTES: u64 = 8 << 20;
/// Mission 45: texture uploads without the temporary full-size copies (same texture bytes). On by default;
/// the PC harness turns it off with WIIFLASH_M45_OFF=1 for A/B comparisons.
pub static M45_LOW_PEAK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 56: an all-zero texture larger than MAX_TEX_DIM is made at its downscaled size directly (same bytes as the
/// M45 path: zero image, downscale_to_fit, from_rgba), without the w*h*4 zero image and the downscaled copy. On by
/// default; the PC harness switches it off with WIIFLASH_M56_OFF.
pub static M56_BIG_ZERO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 49: RGB bitmaps (JPEG without alpha) are tiled / downscaled into the GX texture straight from their RGB
/// pixels, without first building the w*h*4 RGBA copy (`Bitmap::to_rgba`). Same texture bytes. On by default; the PC
/// harness turns it off with WIIFLASH_M49_OFF=1 for A/B comparisons (then exactly the M47 path).
pub static M49_RGB_DIRECT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 121 (C): a BitmapData.draw renders the window of its OWN region (given by the core) instead of the union
/// with the target's earlier pending area, and its sync handle reads that union from the GX texture only when Ruffle
/// resolves it (the texture holds every windowed result). Only for plain, unbacked bitmaps without an M94 source
/// (never evicted or replaced). Same pixels. Switches m121-drawwin-off.txt (core + this) / m121-lazysync-off.txt.
pub static M121_DRAW_WINDOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 146 (J2): tiled (> 1024) bitmaps render a draw's own region only (see render_offscreen). Wii:
/// sd:/wiiflash/m146-tileown-off.txt, PC: WIIFLASH_M146_TILEOWN_OFF. Counter: draws narrowed.
pub static M146_TILE_OWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static M146_TILE_OWN_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 146 (J3): CPU read-backs of tiled bitmaps decode code tiles per block row (see wiiflash_resolve_rows).
/// Wii: sd:/wiiflash/m146-tilerows-off.txt, PC: WIIFLASH_M146_TILEROWS_OFF. Counter: read-backs done that way.
pub static M146_TILE_ROWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static M146_TILE_ROWS_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 121 (C), diagnostics: [lazy draws, own-window kpx rendered, union kpx not rendered, lazy syncs resolved,
/// resolved kpx].
/// Mission 121: a 64-bit diagnostics counter on targets without 64-bit atomics (PowerPC 32): two 32-bit halves with a
/// carry. Written by one thread only (the player thread); readers may see a torn value at a carry (diagnostics only).
pub struct M121Cnt(std::sync::atomic::AtomicU32, std::sync::atomic::AtomicU32);
impl M121Cnt {
    pub const fn new() -> Self {
        Self(std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0))
    }
    #[inline]
    pub fn fetch_add(&self, v: u64, _o: std::sync::atomic::Ordering) {
        use std::sync::atomic::Ordering::Relaxed;
        let (lo, c) = self.0.load(Relaxed).overflowing_add(v as u32);
        self.0.store(lo, Relaxed);
        self.1.store(self.1.load(Relaxed).wrapping_add((v >> 32) as u32 + c as u32), Relaxed);
    }
    pub fn load(&self, _o: std::sync::atomic::Ordering) -> u64 {
        use std::sync::atomic::Ordering::Relaxed;
        (self.1.load(Relaxed) as u64) << 32 | self.0.load(Relaxed) as u64
    }
}
pub static M121_STATS: [M121Cnt; 5] = [const { M121Cnt::new() }; 5];
/// Mission 121 (C), diagnostics: microseconds of the windowed render's phases [untile, target setup, command
/// execution, plane merge, re-tile], and pixels shaded by the software rasteriser during command execution.
pub static M121_PHASE_US: [M121Cnt; 6] = [const { M121Cnt::new() }; 6];

/// Mission 121 (C): a BitmapData.draw whose clipRect mask covers every pixel sample of the render window renders its
/// content without the two mask passes (they would only write the window's throwaway depth plane, and every masked
/// pixel would pass the test). Switch m121-clipskip-off.txt.
pub static M121_CLIP_SKIP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 121 (C), diagnostics: draws rendered without their covering clip mask passes.
pub static M121_CLIP_SKIPS: M121Cnt = M121Cnt::new();

/// Mission 121 (C): the content commands of `cmds` when it is exactly BitmapData.draw's clip pattern (PushMask,
/// DrawRect m, ActivateMask, content without masks or blends, DeactivateMask, DrawRect m, PopMask) and the axis-aligned
/// rectangle m contains every pixel sample of the window `win` ([x, y, w, h]; samples at px + 0.5 + 1/1024, computed
/// with the same vertex arithmetic as the rasteriser: x = m[0]*vx + m[2]*vy + m[4]).
fn m121_clip_content(cmds: &CommandList, win: [u32; 4]) -> Option<CommandList> {
    use ruffle_render::commands::Command as C;
    let c = &cmds.commands;
    let n = c.len();
    if n < 7 || !cmds.wiiflash_more.is_empty() {
        return None;
    }
    let (C::PushMask, C::DrawRect { matrix: m, .. }, C::ActivateMask) = (&c[0], &c[1], &c[2]) else { return None };
    let (C::DeactivateMask, C::DrawRect { matrix: m2, .. }, C::PopMask) = (&c[n - 3], &c[n - 2], &c[n - 1]) else { return None };
    if m != m2 {
        return None;
    }
    let mid = &c[3..n - 3];
    if mid.iter().any(|k| matches!(k, C::PushMask | C::ActivateMask | C::DeactivateMask | C::PopMask | C::Blend(..) | C::RenderAlphaMask { .. })) {
        return None;
    }
    let f = matrix6(m);
    if f.iter().any(|v| !v.is_finite()) || f[1] != 0.0 || f[2] != 0.0 || !(f[0] > 0.0) || !(f[3] > 0.0) {
        return None;
    }
    let (x0, x1) = (f[4], f[0] * 1.0 + f[2] * 0.0 + f[4]);
    let (y0, y1) = (f[5], f[1] * 0.0 + f[3] * 1.0 + f[5]);
    let (l, t, r, b) = (win[0] as f32, win[1] as f32, (win[0] + win[2]) as f32, (win[1] + win[3]) as f32);
    if !(x0 <= l && y0 <= t && x1 >= r && y1 >= b) {
        return None;
    }
    let mut out = CommandList::new();
    out.commands.try_reserve_exact(mid.len()).ok()?; // Mission 155.2 (H): refused = drawn with its mask passes
    out.commands.extend(mid.iter().cloned());
    Some(out)
}

/// Pixels of the dirty region after an offscreen draw (rows from the region's top-left).
#[derive(Debug)]
struct GxSync {
    rgba: Vec<u8>,
    stride: u32,
    /// Mission 116 (R15): `rgba` is the windowed render's own buffer; it goes back to M116_RECYCLE when dropped.
    recycle: bool,
    /// Mission 121 (C): Some = no pixels yet; resolving reads this region of this bitmap's GX texture.
    lazy: Option<(BitmapHandle, PixelRegion)>,
    /// Mission 139 (E): `lazy` reads a DOWNSCALED texture (nearest texel per logical pixel).
    m139_scaled: bool,
    /// Mission 140 (C): `lazy` reads the bitmap's full-resolution tiles (M140Tiles).
    m140_tiled: bool,
}
impl SyncHandle for GxSync {}
impl Drop for GxSync {
    fn drop(&mut self) {
        if self.recycle {
            let mut slot = M116_RECYCLE.lock().unwrap_or_else(|e| e.into_inner());
            if slot.capacity() == 0 {
                *slot = std::mem::take(&mut self.rgba);
            }
        }
    }
}

fn region_sync(full: &[u8], w: u32, r: PixelRegion) -> GxSync {
    let stride = r.width() * 4;
    let mut rgba = Vec::with_capacity((stride * r.height()) as usize);
    for y in r.y_min..r.y_max {
        let a = ((y * w + r.x_min) * 4) as usize;
        rgba.extend_from_slice(&full[a..a + stride as usize]);
    }
    GxSync { rgba, stride, recycle: false, lazy: None, m139_scaled: false, m140_tiled: false }
}

/// Mission 110: a backend is never dropped (session end, game switch) while its last frame is in flight: everything
/// it owns may be read by that frame.
impl<D: GxDevice> Drop for GxRenderBackend<D> {
    fn drop(&mut self) {
        if self.dev.gpu_busy() {
            self.dev.sync_gpu();
        }
    }
}

impl<D: GxDevice + 'static> GxRenderBackend<D> {
    /// (live, peak, budget) bytes of cacheAsBitmap/filter cache textures.
    pub fn cache_bytes(&self) -> (u64, u64, u64) {
        (self.cache_live.load(std::sync::atomic::Ordering::Relaxed) as u64, self.stats.cache_peak_bytes, CACHE_BUDGET_BYTES)
    }

    pub fn new(dev: D) -> Self {
        let _ = ruffle_render::backend::WIIFLASH_M128_READBACK.set(m128_readback); // Mission 128 (J)
        let (w, h) = dev.dims();
        Self {
            dev,
            dims: ViewportDimensions { width: w, height: h, scale_factor: 1.0 },
            tess: ShapeTessellator::new(),
            mask_state: MaskState::NoMask,
            num_masks: 0,
            blend_stack: Vec::new(),
            aa_pass: None,
            #[cfg(not(target_os = "rvl-ios"))]
            test: crate::cull_test::CullTest::from_env(),
            keep_shapes: Vec::new(),
            m153_keep_limit: [256; 2],
            keep_bitmaps: Vec::new(),
            m140_tiled: Vec::new(),
            m144_uni: Vec::new(),
            m144_diff_frame: 0,
            m144_diff_live: false,
            m134_in_frame: false,
            m138_range: None,
            m138_segs: Vec::new(),
            m138_fail_max: 0,
            m134_fail_bytes: 0,
            scratch: OffscreenScratch::default(),
            m152_cell: Vec::new(),
            cache_pool: Rc::new(RefCell::new(CachePool::default())),
            shape_reg: Vec::new(),
            m54_cands: Vec::new(),
            m148_test: None,
            glyph_serial: 0, glyph_cache: Vec::new(), glyph_cache_bytes: 0,
            m113_on: crate::m113::on(), m113_index: Default::default(), m113_scratch: Default::default(), s3d_front: None, m114_fam: Default::default(), m114: Default::default(),
            // u32::MAX = moving-text path off (m114-text-off / m113-cliff-off); 0 = bilinear shift only (PC experiment)
            m114_q: if crate::m113::on() && crate::m114::text_on() {crate::m114::Q.load(std::sync::atomic::Ordering::Relaxed)} else {u32::MAX},
            m114_entries: if crate::m113::on() && crate::m114::text_on() {crate::m114::CACHE_ENTRIES.load(std::sync::atomic::Ordering::Relaxed) as usize} else {GLYPH_CACHE_ENTRIES},
            m114_qn: 0, m114_qb: 0,
            m114_bytes: if crate::m113::on() && crate::m114::text_on() {crate::m114::CACHE_KIB.load(std::sync::atomic::Ordering::Relaxed) as usize*1024} else {GLYPH_CACHE_BYTES},
            quality: StageQuality::High,
            stats: Stats::default(),
            cursor: None,
            overlay: crate::overlay::TextOverlay::default(),
            offscreen: None,
            m139_off_scale: None,
            m121_own: None,
            m60_rtt: false,
            cache_live: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            backing_live:Arc::new(AtomicUsize::new(0)),
            offscreen_enabled: true,
            grad_cache: std::collections::HashMap::new(),
            m94_bitmaps: Vec::new(),
            m103_cands: Vec::new(),
            m103_slots: Vec::new(),
            m103_bmps: Vec::new(),
            m103_retired: Vec::new(),
            m103_band: (Vec::new(), Vec::new()),
            m137_pre: None,
            m102_all: Vec::new(),
            m110_shapes: Vec::new(),
            m110_bitmaps: Vec::new(),
            keep_s3d: Vec::new(),
            m110_s3d: Vec::new(),
            s3d_gx_flushed: (0, 0),
            m110_retired: Vec::new(),
        }
    }
    pub fn device(&self) -> &D {
        &self.dev
    }
    /// Mission 110: the device after any in-flight frame has finished (what reading GPU output needs).
    pub fn device_synced(&mut self) -> &D {
        self.m110_sync();
        &self.dev
    }
    /// Mission 110: true while a frame is in flight or its handles are still held.
    pub fn m110_in_flight(&self) -> bool {
        self.dev.gpu_busy() || !self.m110_shapes.is_empty() || !self.m110_bitmaps.is_empty() || !self.m110_retired.is_empty() || !self.m110_s3d.is_empty()
    }
    /// Mission 110: wait for the in-flight frame (if any), then release what it held. Called before every operation that
    /// frees, reuses, overwrites or reads GPU-visible memory, at the start of the next frame, and by memory pressure.
    pub fn m110_sync(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        crate::m110::SYNC_CALLS.fetch_add(1, Relaxed);
        if self.dev.gpu_busy() {
            let t = std::time::Instant::now();
            self.dev.sync_gpu();
            crate::m110::note_wait(t.elapsed().as_micros() as u64);
        }
        // The device reports nothing in flight now: the frame has completed (its read set ends here), so what it
        // held may be released.
        if crate::m110::checking() {
            crate::m110::frame_completed();
        }
        if !self.m110_shapes.is_empty() || !self.m110_bitmaps.is_empty() || !self.m110_retired.is_empty() || !self.m110_s3d.is_empty() {
            self.m110_shapes.clear();
            self.m110_bitmaps.clear();
            self.m110_retired.clear();
            self.m110_s3d.clear();
        }
    }
    /// Mission 110: non-blocking: release the in-flight frame's handles if the GPU has already finished it.
    pub fn m110_poll(&mut self) {
        if !self.dev.gpu_busy() && self.m110_in_flight() {
            self.m110_sync();
        }
    }
    /// Mission 110: memory pressure (low memory, critical floor, a pressure pass): drain first.
    pub fn m110_pressure_drain(&mut self) {
        if self.m110_in_flight() {
            crate::m110::PRESSURE_DRAINS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.m110_sync();
        }
    }
    /// Mission 52: a CPU render's result buffer goes back to the kept buffers (M52_SCRATCH), or is freed (M51 path).
    fn m52_keep(&mut self, out: Vec<u8>) {
        if M52_SCRATCH.load(Rlx) && out.capacity() > self.scratch.rgba.capacity() {
            self.scratch.rgba = out;
        }
    }
    /// Mission 52: bytes held by the kept CPU-render buffers (for memory reports).
    pub fn m52_scratch_bytes(&self) -> usize {
        self.scratch.bytes()
    }
    pub fn device_mut(&mut self) -> &mut D {
        &mut self.dev
    }

    fn current_blend(&self, premultiplied: bool) -> u8 {
        let b = self.blend_stack.last().copied().unwrap_or(blend::NORMAL);
        match (b, premultiplied) {
            (blend::NORMAL, true) => blend::PREMULTIPLIED,
            (blend::ADD, true) => blend::ADD_PREMULTIPLIED,
            (blend::DIFFERENCE, true) => blend::DIFFERENCE_PREMULTIPLIED,
            (b, _) => b,
        }
    }

    /// Fill depth/colour-write state for the current mask state.
    fn apply_mask_state(&self, p: &mut DrawParams) {
        match self.mask_state {
            MaskState::NoMask => {
                p.zmode = zmode::OFF;
                p.color_write = 1;
            }
            MaskState::DrawMaskStencil => {
                p.zmode = zmode::WRITE;
                p.zlevel = self.num_masks;
                p.color_write = 0;
                p._pad = 1;
            }
            MaskState::DrawMaskedContent => {
                p.zmode = zmode::TEST_EQUAL;
                p.zlevel = self.num_masks;
                p.color_write = 1;
            }
            MaskState::ClearMaskStencil => {
                p.zmode = zmode::WRITE;
                p.zlevel = self.num_masks - 1;
                p.color_write = 0;
                p._pad = 2;
            }
        }
    }

    fn drawing_mask(&self) -> bool {
        matches!(self.mask_state, MaskState::DrawMaskStencil | MaskState::ClearMaskStencil)
    }

    fn set_color_transform(&mut self, p: &mut DrawParams, t: &Transform) {
        let (mul, add, approx) =
            device::quantize_color_transform(t.color_transform.mult_rgba_normalized(), t.color_transform.add_rgba_normalized());
        if approx {
            self.stats.color_transform_clamped += 1;
        }
        p.mul = mul;
        p.add = add;
    }

    /// Mission 51: a premultiplied texture (bitmap, bitmap fill, cache texture) drawn with normal or add blending gets
    /// its colour transform in premultiplied form (device::premultiplied_color_transform), as Flash/Ruffle apply it to
    /// unpremultiplied colour. Other blend modes keep the M50 path. Off switch for A/B: M51_PREMUL_CT.
    fn premultiplied_texture_ct(&mut self, p: &mut DrawParams) {
        if p.tex.is_null() || !matches!(p.blend, blend::PREMULTIPLIED | blend::ADD_PREMULTIPLIED)
            || !M51_PREMUL_CT.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if p.mul == [255; 4] && p.add == [0; 4] {
            return; // identity: both forms draw the same; keep the one-stage path
        }
        self.stats.premul_ct_draws += 1;
        let (m, a, approx) = device::premultiplied_color_transform(p.mul, p.add);
        if a[..3] != [0; 3] {
            self.stats.premul_ct_add += 1;
        }
        if approx {
            self.stats.premul_ct_alpha_offset += 1;
        }
        p.mul = m;
        p.add = a;
        p._pad = device::PAD_PREMUL_CT;
    }

    fn submit(&mut self, p: &DrawParams, v: Verts<'_>, tris: u32) {
        self.stats.draws_last_frame += 1;
        self.stats.tris_last_frame += tris;
        self.dev_draw(p, v);
    }

    /// Mission 139 (E): see render_offscreen. None = not this case (or switched off / memory refused): the old path runs.
    fn m139_scaled_render(&mut self, handle: &BitmapHandle, commands: &CommandList, bounds: PixelRegion) -> Option<GxSync>
    where
        D: 'static,
    {
        if !M139_SCALED_DRAW.load(Rlx) || self.offscreen.is_some() {
            return None;
        }
        let g = as_gx_bitmap(handle)?;
        let (w, h) = (g.width, g.height);
        let (tw, th) = {
            let t = g.tex.borrow();
            (t.w, t.h)
        };
        if (tw == w && th == h) || g.backing.borrow().is_some() || tw == 0 || th == 0 || (tw as u64) * (th as u64) > OFFSCREEN_MAX_PIXELS {
            return None;
        }
        #[cfg(not(target_os = "rvl-ios"))]
        {
            // Mission 140 (C, PC diagnostics): which oversized bitmaps are drawn into (first 64 draws)
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if std::env::var_os("WIIFLASH_M140_OVERSIZED").is_some() && N.fetch_add(1, Rlx) < 64 {
                eprintln!("M140 oversized draw: bitmap {:p} {w}x{h} (texture {tw}x{th}) region {}x{} at {},{}", g as *const _, bounds.width(), bounds.height(), bounds.x_min, bounds.y_min);
            }
        }
        let _memtag = crate::memtag::scope(crate::memtag::OFFSCREEN);
        if M141_SCALED_BANDS.load(Rlx) {
            #[cfg(not(target_os = "rvl-ios"))]
            let before = std::env::var_os("WIIFLASH_M141_BAND_VERIFY").map(|_| g.tex.borrow().buf.0.as_slice().to_vec());
            let r = self.m141_banded_scaled(g, commands, bounds, w, h, tw, th);
            #[cfg(not(target_os = "rvl-ios"))]
            if let (Some(b), true) = (before, r) {
                // PC verify: the banded texture against the M139 whole-texture render of the same commands
                let banded = g.tex.borrow().buf.0.as_slice().to_vec();
                g.tex_mut().buf.0.as_mut_slice().copy_from_slice(&b);
                M141_SCALED_BANDS.store(false, Rlx);
                let _ = self.m139_scaled_render(handle, commands, bounds);
                M141_SCALED_BANDS.store(true, Rlx);
                if *g.tex.borrow().buf.0.as_slice() != banded[..] {
                    M141_BAND_STATS[4].fetch_add(1, Rlx);
                    eprintln!("M141 band verify: MISMATCH {w}x{h} (texture {tw}x{th})");
                }
                return Some(GxSync { rgba: Vec::new(), stride: 0, recycle: false, lazy: Some((handle.clone(), { let mut q = bounds; q.clamp(w, h); q })), m139_scaled: true, m140_tiled: false });
            }
            if !r {
                self.stats.alloc_failures += 1;
                M139_SCALED[1].fetch_add(1, Rlx);
                return None;
            }
            M139_SCALED[0].fetch_add(1, Rlx);
            M140_OVERSIZED_USE[2].fetch_add(1, Rlx);
            let mut q = bounds;
            q.clamp(w, h);
            return Some(GxSync { rgba: Vec::new(), stride: 0, recycle: false, lazy: Some((handle.clone(), q)), m139_scaled: true, m140_tiled: false });
        }
        let n4 = (tw * th * 4) as usize;
        let mut rgba: Vec<u8> = Vec::new();
        if rgba.try_reserve_exact(n4).is_err() {
            self.stats.alloc_failures += 1;
            M139_SCALED[1].fetch_add(1, Rlx);
            return None;
        }
        rgba.resize(n4, 0);
        texels::untile_rgba8(g.tex.borrow().buf.0.as_slice(), tw, th, &mut rgba);
        let saved = (self.mask_state, self.num_masks, std::mem::take(&mut self.blend_stack));
        self.mask_state = MaskState::NoMask;
        self.num_masks = 0;
        self.offscreen = Some(SoftDevice::with_rgba(tw, th, &rgba));
        self.m139_off_scale = Some((tw as f32 / w as f32, th as f32 / h as f32));
        let (d0, t0r) = (self.stats.draws_last_frame, self.stats.tris_last_frame);
        commands.execute_ref(self);
        (self.stats.draws_last_frame, self.stats.tris_last_frame) = (d0, t0r);
        self.m139_off_scale = None;
        let dev = self.offscreen.take().expect("offscreen target");
        (self.mask_state, self.num_masks, self.blend_stack) = saved;
        let out = dev.rgba_bytes();
        drop(dev);
        {
            let mut t = g.tex_mut();
            texels::tile_rgba8(&out, tw, th, tw as usize * 4, t.buf.0.as_mut_slice());
            self.dev.flush(&t.buf.0);
        }
        M139_SCALED[0].fetch_add(1, Rlx);
        M140_OVERSIZED_USE[2].fetch_add(1, Rlx);
        let mut r = bounds;
        r.clamp(w, h);
        Some(GxSync { rgba: Vec::new(), stride: 0, recycle: false, lazy: Some((handle.clone(), r)), m139_scaled: true, m140_tiled: false })
    }

    /// Mission 141 (B): see M141_SCALED_BANDS. The rows of the draw region (scaled, +1 texel) are rendered band by band
    /// (full texture width, windows of the whole texture), each band written into the texture at once; when any write
    /// might reach rows outside that range (window overflow against m141_rows), the remaining rows are rendered too, so
    /// the texture ends exactly as the M139 whole-texture render leaves it. False = no memory for one band (nothing
    /// was changed: the buffers are obtained before the first band).
    fn m141_banded_scaled(&mut self, g: &GxBitmap, commands: &CommandList, bounds: PixelRegion, w: u32, h: u32, tw: u32, th: u32) -> bool
    where
        D: 'static,
    {
        if M116_R15.load(Rlx) {
            self.scratch.last_used_frame = self.stats.frames;
        }
        let mut rgba = std::mem::take(&mut self.scratch.rgba);
        // The band scratch (RGBA + rgb + alpha + Mission 142 E4: the depth plane), fallibly; refused -> a quarter of the
        // band height, down to 4 rows (memory pressure: thinner bands, same pixels). The depth plane is still made only
        // by renders that draw masks (SoftDevice::shade), but always within this capacity: no allocation mid-render.
        let mut bytes = M141_BAND_BYTES.load(Rlx);
        let mut smaller = false;
        let m142_need_z = M142_BAND_Z.load(Rlx) && m142_uses_depth(commands);
        let rows = loop {
            let rows = ((bytes / (tw * 4).max(1)) & !3).max(4).min(th.next_multiple_of(4));
            let n_max = (tw * rows) as usize;
            if crate::soft::m138_try_reserve(&mut rgba, n_max * 4)
                && crate::soft::m138_try_reserve(&mut self.scratch.rgb, n_max)
                && crate::soft::m138_try_reserve(&mut self.scratch.alpha, n_max)
                && (!m142_need_z || crate::soft::m138_try_reserve(&mut self.scratch.z, n_max))
            {
                break rows;
            }
            if rows <= 4 {
                self.scratch.rgba = rgba;
                M141_BAND_STATS[3].fetch_add(1, Rlx);
                ruffle_render::utils::WIIFLASH_M138_CPU_BUF_REFUSED.fetch_add(1, Rlx);
                return false;
            }
            bytes /= 4;
            smaller = true;
        };
        if smaller {
            M141_BAND_STATS[5].fetch_add(1, Rlx);
        }
        let (sy, _) = (th as f32 / h as f32, tw as f32 / w as f32);
        let mut q = bounds;
        q.clamp(w, h);
        let (ra, rb) = if q.height() == 0 {
            (0, th)
        } else {
            (((q.y_min as f32 * sy).floor() as u32).saturating_sub(1), (((q.y_max as f32 * sy).ceil() as u32) + 1).min(th))
        };
        let (ra, rb) = if M141_BAND_NARROW.load(Rlx) { let m = (ra + rb) / 2; (m, (m + 1).min(th)) } else { (ra, rb) };
        let saved = (self.mask_state, self.num_masks, std::mem::take(&mut self.blend_stack));
        self.m139_off_scale = Some((tw as f32 / w as f32, th as f32 / h as f32));
        let (d0, t0r) = (self.stats.draws_last_frame, self.stats.tris_last_frame);
        let mut bands = 0u32;
        let mut overflow = false;
        // The rows of the region first; then (only on overflow) the rows above and below it.
        let mut spans: [(u32, u32); 3] = [(ra, rb), (0, 0), (0, 0)];
        let mut si = 0;
        while si < 3 {
            let (a, b) = spans[si];
            let mut y = a;
            while y < b {
                let bh = rows.min(b - y);
                let win = [0, y, tw, bh];
                let n4 = (tw * bh * 4) as usize;
                rgba.clear();
                rgba.resize(n4, 0); // within the reserved capacity
                texels::untile_rgba8_region(g.tex.borrow().buf.0.as_slice(), tw, win, &mut rgba);
                self.mask_state = MaskState::NoMask;
                self.num_masks = 0;
                self.blend_stack.clear();
                let s = &mut self.scratch;
                let mut dev = SoftDevice::with_rgba_window(tw, th, win, &rgba, std::mem::take(&mut s.rgb), std::mem::take(&mut s.alpha), std::mem::take(&mut s.z));
                dev.m141_rows = Some(if si == 0 { (ra, rb) } else { (0, th) });
                self.offscreen = Some(dev);
                commands.execute_ref(self);
                let dev = self.offscreen.take().expect("offscreen target");
                overflow |= si == 0 && dev.window_overflow;
                let (rgb, alpha, z) = dev.into_rgba_parts(&mut rgba);
                (self.scratch.rgb, self.scratch.alpha, self.scratch.z) = (rgb, alpha, z);
                {
                    let mut t = g.tex_mut();
                    texels::tile_rgba8_region(&rgba[..n4], tw as usize * 4, tw, th, win, t.buf.0.as_mut_slice());
                }
                bands += 1;
                y += bh;
            }
            if si == 0 && overflow {
                spans[1] = (0, ra);
                spans[2] = (rb, th);
                M141_BAND_STATS[2].fetch_add(1, Rlx);
            } else if si == 0 {
                break;
            }
            si += 1;
        }
        (self.stats.draws_last_frame, self.stats.tris_last_frame) = (d0, t0r);
        self.m139_off_scale = None;
        (self.mask_state, self.num_masks, self.blend_stack) = saved;
        self.dev.flush(&g.tex.borrow().buf.0);
        self.scratch.rgba = rgba;
        M141_BAND_STATS[0].fetch_add(1, Rlx);
        M141_BAND_STATS[1].fetch_add(bands, Rlx);
        true
    }

    /// Mission 151R (B2): the tiles-only form of a w x h bitmap (> MAX_TEX_DIM) whose every pixel is `px` (RGBA):
    /// M140 cells (tile size as a new M144 tiling) each holding the exact uniform code, no texture at all. None = not
    /// enabled here (switches) or a few hundred bytes refused (the caller takes the M97 path).
    fn m151_nd_new(&mut self, w: u32, h: u32, px: [u8; 4]) -> Option<BitmapHandle> {
        let auto = !M140_TILES_ON.load(Rlx) && M141_TILES_AUTO.load(Rlx);
        if !M151R_ND.load(Rlx) || !(M140_TILES_ON.load(Rlx) || auto) || !crate::m142tile::ON.load(Rlx) || !M144_TILE_STREAM.load(Rlx) {
            return None;
        }
        let f = w.max(h).div_ceil(MAX_TEX_DIM).max(1);
        let ts = if M144_TILE_BUDGET.load(Rlx) && !M140_TILE_SIZE_SET.load(Rlx) { 256 } else { M140_TILE_SIZE.load(Rlx) };
        let ts = (ts & !3).clamp(64, MAX_TEX_DIM);
        let q = f * 4 / m144_gcd(f, 4);
        let ts = (ts / q).max(1) * q;
        if ts % f != 0 || ts % 4 != 0 {
            return None;
        }
        let (cols, rows) = (w.div_ceil(ts), h.div_ceil(ts));
        let n = (cols * rows) as usize;
        let (mut tiles, mut cold, mut used, mut low): (Vec<Option<GxTexture>>, Vec<Option<crate::m142tile::Cold>>, Vec<Cell<u64>>, Vec<RefCell<Option<GxTexture>>>) =
            Default::default();
        if tiles.try_reserve_exact(n).is_err() || cold.try_reserve_exact(n).is_err() || used.try_reserve_exact(n).is_err()
            || low.try_reserve_exact(n).is_err() || self.m140_tiled.try_reserve(1).is_err()
        {
            return None;
        }
        for k in 0..n as u32 {
            let (i, j) = (k % cols, k / cols);
            let (cw, ch) = ((w - i * ts).min(ts), (h - j * ts).min(ts));
            cold.push(Some(crate::m142tile::Cold::uniform_of(px, cw, ch)?));
            tiles.push(None);
            used.push(Cell::new(0));
            low.push(RefCell::new(None));
        }
        let tl = M140Tiles { t: ts, f, cols, tiles, bytes: 0, cold, used, low };
        let m94 = M94Bmp::default();
        m94.m151_nd.set(true);
        *m94.m140.borrow_mut() = Some(tl);
        let g = GxBitmap {
            tex: RefCell::new(GxTexture { buf: DmaBuf(AlignedBuf::stand_in(), true, 0), w: 0, h: 0 }),
            width: w,
            height: h,
            cache_bytes: 0,
            cache_live: None,
            backing: RefCell::new(None),
            backing_live: None,
            pool: None,
            m94,
        };
        let hd = self.m102_new(g);
        self.m140_tiled.retain(|w| w.strong_count() > 0);
        self.m140_tiled.push(std::sync::Arc::downgrade(&hd.0));
        m151r_add(ND_MADE, 1);
        Some(hd)
    }

    /// Mission 151R (r23): a w x h bitmap (up to MAX_TEX_DIM a side) whose texture block was refused, as a tiles-only
    /// bitmap: uniform rows give uniform cells; other rows are written into the cells by m151_rows_into_cells (random
    /// access rows; fallible, one cell scratch). None = refused or rows without random access (nothing kept).
    fn m151r_small_cells(&mut self, rows: &mut dyn ruffle_render::bitmap::WiiflashRows, w: u32, h: u32) -> Option<BitmapHandle> {
        let px = rows.wiiflash_uniform();
        let hd = self.m151_nd_new(w, h, px.unwrap_or([0; 4]))?;
        if px.is_none() {
            let g = as_gx_bitmap(&hd)?;
            if !matches!(self.m151_rows_into_cells(g, rows, true), Some(Ok(()))) {
                return None;
            }
        }
        Some(hd)
    }

    /// Mission 151R (B2): a tiles-only bitmap gets its M97 downscaled texture again, built from its cells (box filter as
    /// downscale_to_fit, the same bytes M144 pass 2 keeps), for a consumer that knows only that texture; it is an
    /// ordinary M140 tiled bitmap afterwards. Fallible (one block of the downscaled size + one cell scratch, with one
    /// M95 recovery); false = refused, the bitmap stays tiles-only and the caller skips its use (counted). true at once
    /// for any other bitmap.
    fn m151_materialize(&mut self, g: &GxBitmap) -> bool {
        if !g.m94.m151_nd.get() {
            return true;
        }
        self.m110_sync(); // the cell low textures are freed below
        let (w, h) = (g.width, g.height);
        let (nw, nh, f) = texels::m97_fit(w, h);
        let need = texels::tiled_size(nw, nh);
        let data = match AlignedBuf::new(need) {
            Some(d) => d,
            None => {
                self.m95_recover(need);
                match AlignedBuf::new(need) {
                    Some(d) => d,
                    None => {
                        m151r_add(ND_MAT_REFUSED, 1);
                        self.stats.alloc_failures += 1;
                        return false;
                    }
                }
            }
        };
        let mut img = TexImage { w: nw, h: nh, data };
        {
            let b = g.m94.m140.borrow();
            let Some(tl) = b.as_ref() else {
                m151r_add(ND_MAT_REFUSED, 1);
                return false;
            };
            if tl.f != f {
                m151r_add(ND_MAT_REFUSED, 1);
                return false;
            }
            let ts = tl.t;
            let mut scratch: Vec<u8> = Vec::new();
            if scratch.try_reserve_exact(texels::tiled_size(ts, ts)).is_err() {
                m151r_add(ND_MAT_REFUSED, 1);
                return false;
            }
            for k in 0..tl.tiles.len() {
                let (i, j) = (k as u32 % tl.cols, k as u32 / tl.cols);
                let c = tl.cell(w, h, i, j);
                let (src, sw): (&[u8], u32) = match tl.tiles[k].as_ref() {
                    Some(t) if !t.buf.0.is_stand_in() => (t.buf.0.as_slice(), t.w),
                    _ => {
                        scratch.clear();
                        scratch.resize(texels::tiled_size(c[2], c[3]), 0);
                        if let Some(cd) = tl.cold[k].as_ref() {
                            cd.decode_into(&mut scratch);
                        }
                        (&scratch, c[2])
                    }
                };
                let out = img.data.as_mut_slice();
                for sy in c[1] / f..(c[1] + c[3]).div_ceil(f) {
                    for sx in c[0] / f..(c[0] + c[2]).div_ceil(f) {
                        let (mut acc, mut n) = ([0u32; 4], 0u32);
                        for y in sy * f..((sy + 1) * f).min(h) {
                            for x in sx * f..((sx + 1) * f).min(w) {
                                let p = texels::tiled_texel(src, sw, x - c[0], y - c[1]);
                                for ch in 0..4 {
                                    acc[ch] += p[ch] as u32;
                                }
                                n += 1;
                            }
                        }
                        let n = n.max(1);
                        m140_put(out, nw, sx, sy, acc.map(|a| (a / n) as u8));
                    }
                }
            }
        }
        let Some(tex) = self.finish_upload(img) else {
            m151r_add(ND_MAT_REFUSED, 1);
            return false;
        };
        *g.tex.borrow_mut() = tex; // the tiled path itself: the tiles stay valid (not a foreign write)
        if let Some(tl) = g.m94.m140.borrow_mut().as_mut() {
            for l in &tl.low {
                l.borrow_mut().take();
            }
        }
        g.m94.m151_nd.set(false);
        m151r_add(ND_MAT, 1);
        M151R_STATS[ND_LARGEST_KIB].fetch_max((need >> 10) as u32, Rlx);
        true
    }

    /// Mission 151R (B2): the gate for a handle used by a path that knows only the single texture (see m151_materialize).
    fn m151_need_ds(&mut self, handle: &BitmapHandle) -> bool {
        match as_gx_bitmap(handle) {
            Some(g) if g.m94.m151_nd.get() => self.m151_materialize(g),
            _ => true,
        }
    }

    /// Mission 151R (B2): cell k of a tiles-only bitmap as its downscaled (factor f) texture, made from its code when
    /// its full texture was refused (box filter as downscale_to_fit). Kept in `tl.low[k]` until the cell changes.
    /// None = refused (the cell is not shown this frame: counted).
    fn m151_low_tex(&mut self, tl: &M140Tiles, k: usize, c: [u32; 4]) -> Option<(*const u8, u32, u32)> {
        let l = tl.low.get(k)?;
        if let Some(t) = l.borrow().as_ref() {
            return Some((t.buf.0.as_ptr(), t.w, t.h));
        }
        let cd = tl.cold[k].as_ref()?;
        let f = tl.f;
        let (lw, lh) = (c[2].div_ceil(f), c[3].div_ceil(f));
        let mut img = TexImage::zeroed(lw, lh)?;
        let bw = c[2].next_multiple_of(4) / 4;
        let mut row: Vec<[u8; 4]> = Vec::new();
        if row.try_reserve_exact((bw * 16) as usize).is_err() {
            return None;
        }
        row.resize((bw * 16) as usize, [0; 4]);
        let mut acc: Vec<[u32; 5]> = Vec::new();
        if acc.try_reserve_exact(lw as usize).is_err() {
            return None;
        }
        acc.resize(lw as usize, [0; 5]);
        let mut br_have = u32::MAX;
        for sy in 0..lh {
            acc.fill([0; 5]);
            for y in sy * f..((sy + 1) * f).min(c[3]) {
                if y / 4 != br_have {
                    cd.block_row(y / 4, &mut row);
                    br_have = y / 4;
                }
                for x in 0..c[2] {
                    let p = row[((x / 4) * 16 + (y % 4) * 4 + x % 4) as usize];
                    let a = &mut acc[(x / f) as usize];
                    for ch in 0..4 {
                        a[ch] += p[ch] as u32;
                    }
                    a[4] += 1;
                }
            }
            for sx in 0..lw {
                let a = acc[sx as usize];
                let n = a[4].max(1);
                m140_put(img.data.as_mut_slice(), lw, sx, sy, [a[0] / n, a[1] / n, a[2] / n, a[3] / n].map(|v| v as u8));
            }
        }
        let t = self.finish_upload(img)?;
        let out = (t.buf.0.as_ptr(), t.w, t.h);
        *l.borrow_mut() = Some(t);
        m151r_add(ND_LOW_MADE, 1);
        Some(out)
    }

    /// Mission 151R (B2): CPU rows into the cells of a tiles-only bitmap (the core's update after a CPU write).
    /// Uniform rows (a whole-bitmap fill) make every cell that colour's code; other rows need random access
    /// (wiiflash_rows_at; else None = the update_texture path) and update only the cells their dirty region touches.
    /// Transactional: every new code is made first (fallible: refused = Some(Err), nothing changed, the core keeps the
    /// bitmap dirty and tries again at its next use), then committed (texture cells rewritten in place).
    fn m151_rows_into_cells(&mut self, g: &GxBitmap, rows: &mut dyn ruffle_render::bitmap::WiiflashRows, whole: bool) -> Option<Result<(), Error>> {
        // Mission 155.2 (F/G): the cell scratch (one block of up to 256 KiB) is the one the draws keep. Asked for anew at
        // every update, its refusal left the picture without the drawn pixels, uncounted (Fancy Pants 2: the ground)
        let mut scratch = std::mem::take(&mut self.m152_cell);
        let r = self.m1552_rows_into_cells(g, rows, whole, &mut scratch);
        if m152_band::BANDS_ON.load(Rlx) {
            self.m152_cell = scratch;
        }
        if matches!(r, Some(Err(_))) {
            crate::m1552parts::STATS[5].fetch_add(1, Rlx);
        }
        r
    }
    fn m1552_rows_into_cells(&mut self, g: &GxBitmap, rows: &mut dyn ruffle_render::bitmap::WiiflashRows, whole: bool, scratch: &mut Vec<u8>) -> Option<Result<(), Error>> {
        let (w, h) = (g.width, g.height);
        if (rows.width(), rows.height()) != (w, h) {
            return None;
        }
        self.m110_sync(); // texture cells are rewritten and low textures freed below
        let uni = rows.wiiflash_uniform();
        // whole (Mission 151R r23): a new tiles-only bitmap's first fill (its cells are placeholders, not the old pixels)
        let r = if uni.is_some() || whole { [0, 0, w, h] } else { rows.wiiflash_dirty().unwrap_or([0, 0, w, h]) };
        let refused = || Some(Err(Error::Unimplemented("tiles-only bitmap: cell update refused".into())));
        let mut pending: Vec<(usize, crate::m142tile::Cold)> = Vec::new();
        {
            let b = g.m94.m140.borrow();
            let tl = b.as_ref()?;
            let (ts, cols) = (tl.t, tl.cols);
            if pending.try_reserve_exact(tl.tiles.len()).is_err() {
                return refused();
            }
            let mut band: Vec<u8> = Vec::new();
            scratch.clear();
            if uni.is_none() && (scratch.try_reserve_exact(texels::tiled_size(ts, ts)).is_err() || band.try_reserve_exact(ts.min(w) as usize * 16).is_err()) {
                return refused();
            }
            for k in 0..tl.tiles.len() {
                let (i, j) = (k as u32 % cols, k as u32 / cols);
                let c = tl.cell(w, h, i, j);
                if !(r[0] < c[0] + c[2] && c[0] < r[0] + r[2] && r[1] < c[1] + c[3] && c[1] < r[1] + r[3]) {
                    continue;
                }
                if let Some(px) = uni {
                    let Some(cd) = crate::m142tile::Cold::uniform_of(px, c[2], c[3]) else { return refused() };
                    pending.push((k, cd));
                    continue;
                }
                scratch.clear();
                scratch.resize(texels::tiled_size(c[2], c[3]), 0);
                match (tl.tiles[k].as_ref(), tl.cold[k].as_ref()) {
                    (Some(t), _) if !t.buf.0.is_stand_in() => {
                        let n = scratch.len().min(t.buf.0.as_slice().len());
                        scratch[..n].copy_from_slice(&t.buf.0.as_slice()[..n]);
                    }
                    (_, Some(cd)) => cd.decode_into(scratch),
                    _ => {}
                }
                let (ya, yb) = (r[1].max(c[1]), (r[1] + r[3]).min(c[1] + c[3]));
                let mut y = ya - (ya - c[1]) % 4;
                while y < yb {
                    let n = (yb - y).min(4);
                    band.clear();
                    band.resize((n * c[2] * 4) as usize, 0);
                    match rows.wiiflash_rows_at(c[0], y, c[2], &mut band) {
                        Some(Ok(())) => {}
                        None => return None,
                        Some(Err(())) => return Some(Err(Error::Unimplemented("tiles-only bitmap: rows unreadable".into()))),
                    }
                    texels::tile_rgba8_region(&band, c[2] as usize * 4, c[2], c[3], [0, y - c[1], c[2], n], scratch);
                    y += n;
                }
                let Some(cd) = crate::m142tile::Cold::encode(scratch, c[2]) else { return refused() };
                pending.push((k, cd));
            }
        }
        // Commit (nothing below can fail)
        let mut b = g.m94.m140.borrow_mut();
        let tl = b.as_mut()?;
        let n = pending.len() as u32;
        for (k, cd) in pending {
            if let Some(l) = tl.low.get(k) && let Some(t) = l.borrow_mut().take() {
                self.m110_retired.push(t.buf);
            }
            match tl.tiles[k].as_mut() {
                Some(t) if !t.buf.0.is_stand_in() => {
                    cd.decode_into(t.buf.0.as_mut_slice());
                    self.dev.flush(&t.buf.0);
                    tl.cold[k] = None;
                }
                _ => tl.cold[k] = Some(cd),
            }
        }
        m151r_add(ND_ROWS, n);
        Some(Ok(()))
    }

    /// Mission 151R (C1): synchronous recovery before a refused draw into a tiles-only bitmap is retried: drain the GPU,
    /// cool every tile texture not shown this frame to its exact code, then the M95 reclaim of idle reconstructible
    /// textures for `need` bytes. Bounded: one pass of each, nothing repeated.
    fn m151_recover(&mut self, need: usize) {
        self.m110_pressure_drain();
        let _ = self.m142_tile_pass(0, u32::MAX);
        self.m95_recover(need);
    }

    /// Mission 140 (C): BitmapData.draw into a bitmap larger than the GX limit, at full resolution: the commands are
    /// rasterised once per touched tile (CPU SoftDevice window = tile ∩ draw region, logical coordinates; every pixel
    /// depends only on itself, M90), written into the tile, and the downscaled texture is rebuilt over the touched
    /// blocks. Transactional: every tile and the render buffer are obtained before anything is drawn; a refusal leaves
    /// the bitmap exactly as it was (and an already tiled bitmap untiled: its texture equals the tiles' downscale) and
    /// returns None, so the draw takes the M139 path. None also for anything not eligible.
    fn m140_tiled_render(&mut self, handle: &BitmapHandle, commands: &CommandList, bounds: PixelRegion) -> Option<GxSync>
    where
        D: 'static,
    {
        let auto = !M140_TILES_ON.load(Rlx) && M141_TILES_AUTO.load(Rlx);
        if !(M140_TILES_ON.load(Rlx) || auto) || self.offscreen.is_some() {
            return None;
        }
        let g = as_gx_bitmap(handle)?;
        let (w, h) = (g.width, g.height);
        // Mission 151R (r23): a tiles-only bitmap of any size takes this path (its cells are its only pixels)
        if !(w > MAX_TEX_DIM || h > MAX_TEX_DIM || M140_TILE_FORCE.load(Rlx) || g.m94.m151_nd.get()) || w == 0 || h == 0 {
            return None;
        }
        // Mission 151R (B2): a tiles-only bitmap: its cells are the only copy of its pixels (never stale, never untiled)
        let nd = g.m94.m151_nd.get();
        // Stale tiles (the texture was written by another path): the texture is the truth (render_offscreen has
        // already waited for the GPU: M110 sync)
        if !nd && g.m94.m140_stale.replace(false) && g.m94.m140.borrow_mut().take().is_some() {
            m140_count(T_STALE, 1);
        }
        let f = w.max(h).div_ceil(MAX_TEX_DIM).max(1);
        let ok = nd || {
            let t = g.tex.borrow();
            !t.buf.0.is_stand_in() && t.w == w.div_ceil(f) && t.h == h.div_ceil(f)
        };
        if !ok || g.backing.borrow().is_some() || g.m94.src.borrow().is_some() || g.m94.rows.borrow().is_some() {
            m140_count(T_INELIGIBLE, 1);
            return None;
        }
        let mut r = bounds;
        r.clamp(w, h);
        if r.width() == 0 || r.height() == 0 {
            return None;
        }
        let _memtag = crate::memtag::scope(crate::memtag::OFFSCREEN);
        let had = g.m94.m140.borrow().is_some();
        let refuse = |why: usize| {
            m140_count(why, 1);
            if !nd && g.m94.m140.borrow_mut().take().is_some() && had {
                m140_count(T_UNTILED, 1);
            }
            None
        };
        if !had {
            // Mission 144 (C12): 256-px tiles under the tile budget (a shown region inflates less), unless chosen
            let ts = if M144_TILE_BUDGET.load(Rlx) && !M140_TILE_SIZE_SET.load(Rlx) { 256 } else { M140_TILE_SIZE.load(Rlx) };
            let ts = (ts & !3).clamp(64, MAX_TEX_DIM);
            // Mission 144 (C): a multiple of lcm(f, 4), so every downscale block lies in one tile
            let q = if M144_TILE_STREAM.load(Rlx) { f * 4 / m144_gcd(f, 4) } else { 4 };
            let ts = (ts / q).max(1) * q;
            let (cols, rows) = (w.div_ceil(ts), h.div_ceil(ts));
            let mut v: Vec<Option<GxTexture>> = Vec::new();
            if v.try_reserve_exact((cols * rows) as usize).is_err() {
                return refuse(T_MEMORY);
            }
            v.resize_with((cols * rows) as usize, || None);
            let (mut cold, mut used) = (Vec::new(), Vec::new());
            if cold.try_reserve_exact((cols * rows) as usize).is_err() || used.try_reserve_exact((cols * rows) as usize).is_err() {
                return refuse(T_MEMORY);
            }
            cold.resize_with((cols * rows) as usize, || None);
            used.resize_with((cols * rows) as usize, || std::cell::Cell::new(0));
            self.m140_tiled.retain(|w| w.strong_count() > 0);
            if self.m140_tiled.try_reserve(1).is_err() {
                return refuse(T_MEMORY);
            }
            self.m140_tiled.push(std::sync::Arc::downgrade(&handle.0));
            *g.m94.m140.borrow_mut() = Some(M140Tiles { t: ts, f, cols, tiles: v, bytes: 0, cold, used, low: Vec::new() });
        }
        let (ts, cols) = {
            let b = g.m94.m140.borrow();
            let tl = b.as_ref().expect("m140 tiles");
            (tl.t, tl.cols)
        };
        // Whole downscale blocks around the region: every pixel the texture rebuild reads lies in a tile made here.
        let e = [r.x_min / f * f, r.y_min / f * f, (r.x_max.div_ceil(f) * f).min(w), (r.y_max.div_ceil(f) * f).min(h)];
        // Mission 144 (C): streamed (see M144_TILE_STREAM); its working set
        let stream = M144_TILE_STREAM.load(Rlx) && crate::m142tile::ON.load(Rlx) && ts % f == 0 && ts % 4 == 0;
        let ws = texels::tiled_size(ts, ts) + (ts * ts * 4) as usize;
        // Budget: room for this draw's new tiles, made by untiling bitmaps NOT shown from their tiles recently (their
        // downscaled texture equals the tiles' downscale: they look as in M139 from then on), least recently shown
        // first. A bitmap shown in the last M140_KEEP_SHOWN_FRAMES frames is never untiled; then the draw is refused.
        let need: usize = {
            let b = g.m94.m140.borrow();
            let tl = b.as_ref().expect("m140 tiles");
            let mut n = 0;
            for j in e[1] / ts..=(e[3] - 1) / ts {
                for i in e[0] / ts..=(e[2] - 1) / ts {
                    if tl.tiles[(j * cols + i) as usize].is_none() {
                        let c = tl.cell(w, h, i, j);
                        n += texels::tiled_size(c[2], c[3]);
                    }
                }
            }
            if stream { ws } else { n }
        };
        // Mission 141 (C2): the Automatic mode's memory rule (see M141_TILES_AUTO)
        let mut cap = M140_TILE_CAP.load(Rlx);
        if auto {
            let avail = m144_avail_kib();
            if avail != u32::MAX {
                let avail = avail as usize * 1024;
                // Mission 144 (C): a streamed draw's need is transient (freed when the draw ends; what stays is codes,
                // ~1 % of RGBA8): 2x instead of the 4x kept for resident tile textures
                if avail < need * (if stream { 2 } else { 4 }) + M141_TILES_AUTO_RESERVE {
                    // Mission 151R (B2): a tiles-only bitmap has no M139 path to fall back to: its draw goes on (the
                    // allocations below are fallible, with a synchronous recovery)
                    if nd && stream {
                        m151r_add(ND_AUTO_BYPASS, 1);
                    } else {
                        M141_TILES_AUTO_STATS[1].fetch_add(1, Rlx);
                        return refuse(T_BUDGET);
                    }
                }
                cap = cap.min(avail / 4);
            }
            M141_TILES_AUTO_STATS[0].fetch_add(1, Rlx);
        }
        if M140_TILE_LIVE.load(Rlx) + need > cap {
            let now = self.stats.frames as u64 + 1;
            let mut victims: Vec<(u64, BitmapHandle)> = Vec::new();
            if victims.try_reserve(self.m140_tiled.len()).is_ok() {
                for wk in &self.m140_tiled {
                    let Some(a) = wk.upgrade() else { continue };
                    let vh = BitmapHandle(a);
                    let Some(vg) = as_gx_bitmap(&vh) else { continue };
                    if std::ptr::eq(vg, g) || vg.m94.m140.borrow().is_none() {
                        continue;
                    }
                    let shown = vg.m94.m140_shown.get();
                    if shown + M140_KEEP_SHOWN_FRAMES < now || shown == 0 {
                        victims.push((shown, vh));
                    }
                }
                victims.sort_by_key(|v| v.0);
                // Mission 142 (B2): this bitmap's own tiles outside the draw, not shown recently, first
                if crate::m142tile::ON.load(Rlx) && let Some(tl) = g.m94.m140.borrow_mut().as_mut() {
                    let (c0, c1, r0, r1) = (e[0] / ts, (e[2] - 1) / ts, e[1] / ts, (e[3] - 1) / ts);
                    let used: Vec<u64> = tl.used.iter().map(|u| u.get()).collect();
                    let _ = tl.m142_cool(|k| {
                        let (i, j) = (k as u32 % cols, k as u32 / cols);
                        (!(c0..=c1).contains(&i) || !(r0..=r1).contains(&j)) && used[k] + M140_KEEP_SHOWN_FRAMES < now
                    }, || M140_TILE_LIVE.load(Rlx) + need <= cap);
                }
                for (_, vh) in victims {
                    if M140_TILE_LIVE.load(Rlx) + need <= cap {
                        break;
                    }
                    if let Some(vg) = as_gx_bitmap(&vh) {
                        // Mission 142 (B2): the victim's tiles become their exact code (its full-resolution pixels
                        // stay); untiled as in M141 only when a code is refused (after the M110 sync of render_offscreen)
                        let mut untile = !crate::m142tile::ON.load(Rlx);
                        if !untile && let Some(vt) = vg.m94.m140.borrow_mut().as_mut() {
                            let (_, _, refused) = vt.m142_cool(|_| true, || M140_TILE_LIVE.load(Rlx) + need <= cap);
                            untile = refused > 0;
                            if untile {
                                crate::m142tile::add(crate::m142tile::UNTILED, 1);
                            }
                        }
                        // Mission 151R (B2): a tiles-only victim keeps its tiles (they are its only pixels)
                        if untile && !vg.m94.m151_nd.get() {
                            drop(vg.m94.m140.borrow_mut().take());
                            m140_count(T_EVICT, 1);
                        }
                    }
                }
            }
        }
        if stream {
            if !nd {
                return self.m144_stream_draw(handle, g, commands, r, e, [w, h, f, ts, cols], had);
            }
            // Mission 151R (C1): a refused draw into a tiles-only bitmap (nothing changed: transactional) gets one
            // synchronous recovery and one retry; still refused = reported as lost (renderer flag -> core OutOfMemory)
            // with a consistent lazy sync (the cells as they were), never a silent success and never untiled
            if let Some(sy) = self.m144_stream_draw(handle, g, commands, r, e, [w, h, f, ts, cols], had) {
                return Some(sy);
            }
            m151r_add(ND_RECOVER, 1);
            self.m151_recover(ws);
            if let Some(sy) = self.m144_stream_draw(handle, g, commands, r, e, [w, h, f, ts, cols], had) {
                m151r_add(ND_RECOVERED, 1);
                return Some(sy);
            }
            m151r_add(ND_LOST, 1);
            M151R_LAST_LOST.store(true, Rlx);
            return Some(GxSync { rgba: Vec::new(), stride: 0, recycle: false, lazy: Some((handle.clone(), r)), m139_scaled: false, m140_tiled: true });
        }
        if nd {
            // not reachable (tiles-only bitmaps are made only with streaming on); a consistent refusal
            return refuse(T_INELIGIBLE);
        }
        let mut made: Vec<(usize, TexImage)> = Vec::new();
        let mut pending = 0usize;
        let mut fail = None;
        {
            let b = g.m94.m140.borrow();
            let tl = b.as_ref().expect("m140 tiles");
            let sc = g.tex.borrow();
            'outer: for j in e[1] / ts..=(e[3] - 1) / ts {
                for i in e[0] / ts..=(e[2] - 1) / ts {
                    let k = (j * cols + i) as usize;
                    if tl.tiles[k].is_some() {
                        continue;
                    }
                    let c = tl.cell(w, h, i, j);
                    let bytes = texels::tiled_size(c[2], c[3]);
                    if M140_TILE_LIVE.load(Rlx) + pending + bytes > cap {
                        fail = Some(T_BUDGET);
                        break 'outer;
                    }
                    if made.try_reserve(1).is_err() {
                        fail = Some(T_MEMORY);
                        break 'outer;
                    }
                    let Some(mut img) = TexImage::zeroed(c[2], c[3]) else {
                        fail = Some(T_MEMORY);
                        break 'outer;
                    };
                    if let Some(cd) = tl.cold[k].as_ref() {
                        // Mission 142 (B2): a cold tile is its texture again, exactly
                        cd.decode_into(img.data.as_mut_slice());
                        crate::m142tile::add(crate::m142tile::RESTORED, 1);
                    } else {
                    // The tile starts as what the bitmap shows there now: the downscaled texture (nearest)
                    for y in 0..c[3] {
                        for x in 0..c[2] {
                            let p = m140_tex_px(&sc, f, c[0] + x, c[1] + y);
                            if p != [0; 4] {
                                m140_put(img.data.as_mut_slice(), c[2], x, y, p);
                            }
                        }
                    }
                    }
                    pending += bytes;
                    made.push((k, img));
                }
            }
        }
        if let Some(why) = fail {
            drop(made);
            return refuse(why);
        }
        let mut rgba: Vec<u8> = Vec::new();
        // Mission 151R (r16): the per-tile CPU target planes too (with_rgba_window reserves them infallibly), so the
        // commit below really cannot fail; within these capacities every tile window reuses them.
        let np = (ts * ts) as usize;
        let planes = {
            let s = &mut self.scratch;
            crate::soft::m138_try_reserve(&mut s.rgb, np) && crate::soft::m138_try_reserve(&mut s.alpha, np)
                && (!m142_uses_depth(commands) || crate::soft::m138_try_reserve(&mut s.z, np))
        };
        if !planes || rgba.try_reserve_exact((ts * ts * 4) as usize).is_err() {
            drop(made);
            if !planes {
                m151r_add(WIN_PLANES_OOM, 1);
            }
            return refuse(T_MEMORY);
        }
        // Commit (nothing below can fail)
        let n_made = made.len() as u64;
        for (k, img) in made {
            let tex = self.finish_upload(img).expect("finish_upload");
            let mut b = g.m94.m140.borrow_mut();
            let tl = b.as_mut().expect("m140 tiles");
            tl.bytes += texels::tiled_size(tex.w, tex.h);
            tl.tiles[k] = Some(tex);
            tl.cold[k] = None; // Mission 142 (B2)
        }
        m151r_tile_charge(pending);
        let live = M140_TILE_LIVE.fetch_add(pending, Rlx) + pending;
        M140_TILE_PEAK.fetch_max(live, Rlx);
        m140_count(T_MADE, n_made);
        // One window per touched tile
        let saved = (self.mask_state, self.num_masks, std::mem::take(&mut self.blend_stack));
        self.mask_state = MaskState::NoMask;
        self.num_masks = 0;
        let (d0, t0r) = (self.stats.draws_last_frame, self.stats.tris_last_frame);
        let mut renders = 0u64;
        for j in r.y_min / ts..=(r.y_max - 1) / ts {
            for i in r.x_min / ts..=(r.x_max - 1) / ts {
                let k = (j * cols + i) as usize;
                if let Some(tl) = g.m94.m140.borrow().as_ref() {
                    tl.used[k].set(self.stats.frames as u64 + 1); // Mission 142 (B2)
                }
                let c = [i * ts, j * ts, (w - i * ts).min(ts), (h - j * ts).min(ts)];
                let (x0, y0) = (c[0].max(r.x_min), c[1].max(r.y_min));
                let (x1, y1) = ((c[0] + c[2]).min(r.x_max), (c[1] + c[3]).min(r.y_max));
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                let win = [x0, y0, x1 - x0, y1 - y0];
                let local = [x0 - c[0], y0 - c[1], win[2], win[3]];
                let n4 = (win[2] * win[3] * 4) as usize;
                rgba.clear();
                rgba.resize(n4, 0);
                {
                    let b = g.m94.m140.borrow();
                    let tex = b.as_ref().and_then(|tl| tl.tiles[k].as_ref()).expect("m140 tile");
                    texels::untile_rgba8_region(tex.buf.0.as_slice(), tex.w, local, &mut rgba);
                }
                let s = &mut self.scratch;
                self.offscreen = Some(SoftDevice::with_rgba_window(w, h, win, &rgba, std::mem::take(&mut s.rgb), std::mem::take(&mut s.alpha), std::mem::take(&mut s.z)));
                commands.execute_ref(self);
                let dev = self.offscreen.take().expect("offscreen target");
                let (rgb, alpha, z) = dev.into_rgba_parts(&mut rgba);
                (self.scratch.rgb, self.scratch.alpha, self.scratch.z) = (rgb, alpha, z);
                let mut b = g.m94.m140.borrow_mut();
                let tex = b.as_mut().and_then(|tl| tl.tiles[k].as_mut()).expect("m140 tile");
                texels::tile_rgba8_region(&rgba[..n4], win[2] as usize * 4, tex.w, tex.h, local, tex.buf.0.as_mut_slice());
                self.dev.flush(&tex.buf.0);
                renders += 1;
                #[cfg(not(target_os = "rvl-ios"))]
                if M142_TILE_MEASURE.load(Rlx) {
                    let (u, rle) = m142_tile_cost(tex.buf.0.as_slice());
                    eprintln!("M142TILE f={} bmp={:p} k={} {}x{} raw={} rle={} uniform={}", self.stats.frames, g as *const _, k,
                              tex.w, tex.h, tex.buf.0.as_slice().len(), rle, u);
                }
            }
        }
        (self.stats.draws_last_frame, self.stats.tris_last_frame) = (d0, t0r);
        (self.mask_state, self.num_masks, self.blend_stack) = saved;
        // The downscaled texture over the touched blocks, from the tiles (box filter as downscale_to_fit)
        {
            let b = g.m94.m140.borrow();
            let tl = b.as_ref().expect("m140 tiles");
            let mut sc = g.tex.borrow_mut(); // the tiled path itself: not a foreign write (no tex_mut)
            let tw = sc.w;
            for sy in e[1] / f..e[3].div_ceil(f) {
                for sx in e[0] / f..e[2].div_ceil(f) {
                    let (mut acc, mut n) = ([0u32; 4], 0u32);
                    for y in sy * f..((sy + 1) * f).min(h) {
                        for x in sx * f..((sx + 1) * f).min(w) {
                            let p = tl.px(x, y).unwrap_or([0; 4]);
                            for ch in 0..4 {
                                acc[ch] += p[ch] as u32;
                            }
                            n += 1;
                        }
                    }
                    let n = n.max(1);
                    m140_put(sc.buf.0.as_mut_slice(), tw, sx, sy, acc.map(|a| (a / n) as u8));
                }
            }
            self.dev.flush(&sc.buf.0);
        }
        m140_count(T_DRAWS, 1);
        m140_count(T_RENDERS, renders);
        Some(GxSync { rgba: Vec::new(), stride: 0, recycle: false, lazy: Some((handle.clone(), r)), m139_scaled: false, m140_tiled: true })
    }

    /// Mission 144 (C): the streamed draw (see M144_TILE_STREAM). `d` = [w, h, f, tile size, cols]; `e` = the draw
    /// region widened to whole downscale blocks. Returns None after a refusal (the bitmap is as before the draw, then
    /// untiled as every M140 refusal).
    fn m144_stream_draw(&mut self, handle: &BitmapHandle, g: &GxBitmap, commands: &CommandList, r: PixelRegion, e: [u32; 4], d: [u32; 5], had: bool) -> Option<GxSync>
    where
        D: 'static,
    {
        let mut scratch = std::mem::take(&mut self.m152_cell);
        let s = self.m152_stream_draw(handle, g, commands, r, e, d, had, &mut scratch);
        if m152_band::BANDS_ON.load(Rlx) {
            self.m152_cell = scratch;
        }
        s
    }
    #[allow(clippy::too_many_arguments)]
    fn m152_stream_draw(&mut self, handle: &BitmapHandle, g: &GxBitmap, commands: &CommandList, r: PixelRegion, e: [u32; 4], d: [u32; 5], had: bool, scratch: &mut Vec<u8>) -> Option<GxSync>
    where
        D: 'static,
    {
        let [w, h, f, ts, cols] = d;
        // Mission 151R (B2): tiles-only: every cell (texture cells too) is drawn in the scratch and written back only at
        // the commit, so a refusal changes nothing; no downscaled texture to update (pass 2)
        let nd = g.m94.m151_nd.get();
        let refuse = || {
            m144_add(3, 1);
            m140_count(T_MEMORY, 1);
            if !nd && g.m94.m140.borrow_mut().take().is_some() && had {
                m140_count(T_UNTILED, 1);
            }
            None
        };
        let (bx0, by0, bx1, by1) = (e[0] / f, e[1] / f, e[2].div_ceil(f), e[3].div_ceil(f));
        let (i0, i1, j0, j1) = (e[0] / ts, (e[2] - 1) / ts, e[1] / ts, (e[3] - 1) / ts);
        let ntiles = ((i1 - i0 + 1) * (j1 - j0 + 1)) as usize;
        // Everything the draw needs, before anything changes (fallible)
        scratch.clear();
        let m152_cells = crate::soft::m152::CELLS_ON.load(Rlx);
        let mut rgba: Vec<u8> = Vec::new();
        let mut pending: Vec<(usize, crate::m142tile::Cold)> = Vec::new();
        if scratch.try_reserve_exact(texels::tiled_size(ts, ts)).is_err()
            || (!m152_cells && rgba.try_reserve_exact((ts * ts * 4) as usize).is_err())
            || pending.try_reserve_exact(ntiles).is_err()
        {
            return refuse();
        }
        M144_TILE_STATS[6].store(((scratch.capacity() + rgba.capacity()) / 1024) as u32, Rlx);
        let saved = (self.mask_state, self.num_masks, std::mem::take(&mut self.blend_stack));
        self.mask_state = MaskState::NoMask;
        self.num_masks = 0;
        let (d0, t0r) = (self.stats.draws_last_frame, self.stats.tris_last_frame);
        let now = self.stats.frames as u64 + 1;
        let (mut renders, mut in_place, mut from_down, mut failed) = (0u64, 0u32, 0u32, false);
        // Mission 152 (A4): the triangle boxes shared by this draw's cells (one cell: nothing to share)
        let mut m152_chunks = (ntiles > 1 && crate::soft::m152::CULL_ON.load(Rlx)).then(|| Box::new(crate::soft::m152::Chunks::default()));
        'tiles: for j in j0..=j1 {
            for i in i0..=i1 {
                let k = (j * cols + i) as usize;
                let c = [i * ts, j * ts, (w - i * ts).min(ts), (h - j * ts).min(ts)];
                let tsz = texels::tiled_size(c[2], c[3]);
                let hot_tex = {
                    let b = g.m94.m140.borrow();
                    let tl = b.as_ref().expect("m140 tiles");
                    tl.used[k].set(now);
                    tl.tiles[k].as_ref().is_some_and(|t| !t.buf.0.is_stand_in())
                };
                let hot = hot_tex && !nd;
                let m150_t = std::time::Instant::now();
                // Mission 152 (A5): a cell with exact pixels (texture or code) that the draw does not touch stays as it
                // is; a uniform cell is decoded only when something was drawn into it
                let (m152_keep, m152_uni) = if m152_cells {
                    let b = g.m94.m140.borrow();
                    let cd = b.as_ref().and_then(|tl| tl.cold[k].as_ref());
                    (hot_tex || cd.is_some(), if hot_tex { None } else { cd.and_then(|c| c.uniform()) })
                } else {
                    (false, None)
                };
                let mut m152_same = m152_keep;
                if hot {
                    in_place += 1;
                } else if m152_uni.is_some() {
                    if nd {
                        m151r_add(ND_CELLS, 1);
                    }
                } else if hot_tex {
                    // Mission 151R: the texture cell's bytes into the scratch (written back at the commit)
                    scratch.clear();
                    scratch.resize(tsz, 0);
                    let b = g.m94.m140.borrow();
                    let tex = b.as_ref().and_then(|tl| tl.tiles[k].as_ref()).expect("m140 tile");
                    let n = tsz.min(tex.buf.0.as_slice().len());
                    scratch[..n].copy_from_slice(&tex.buf.0.as_slice()[..n]);
                    m151r_add(ND_CELLS, 1);
                } else {
                    if nd {
                        m151r_add(ND_CELLS, 1);
                    }
                    // the tile's pixels now: its code, else what the bitmap shows there (the downscaled texture)
                    scratch.clear();
                    scratch.resize(tsz, 0);
                    let b = g.m94.m140.borrow();
                    let tl = b.as_ref().expect("m140 tiles");
                    if let Some(cd) = tl.cold[k].as_ref() {
                        cd.decode_into(scratch);
                    } else {
                        from_down += 1;
                        let sc = g.tex.borrow();
                        for y in 0..c[3] {
                            for x in 0..c[2] {
                                let p = m140_tex_px(&sc, f, c[0] + x, c[1] + y);
                                if p != [0; 4] {
                                    m140_put(scratch, c[2], x, y, p);
                                }
                            }
                        }
                    }
                }
                m150_stream_t(0, m150_t);
                // the draw's window in this tile
                let (x0, y0) = (c[0].max(r.x_min), c[1].max(r.y_min));
                let (x1, y1) = ((c[0] + c[2]).min(r.x_max), (c[1] + c[3]).min(r.y_max));
                if x1 > x0 && y1 > y0 && m152_cells {
                    // Mission 152 (A5, B3): in windows of at most 252 x 252, smaller when memory is broken up
                    let win = [x0, y0, x1 - x0, y1 - y0];
                    let mut px = if hot { m152_band::Px::Tile(g, k, c) } else { m152_band::Px::Cell(scratch, c, m152_uni) };
                    let n0 = m152_band::BANDS_N[3].load(Rlx);
                    let end = self.m152_windows(commands, [w, h], win, &mut m152_chunks, (0, 0), &mut px);
                    drop(px);
                    if m152_band::BANDS_N[3].load(Rlx) != n0 {
                        m152_band::BANDS_N[6].fetch_add(1, Rlx);
                    }
                    let m152_band::End::Done(touched) = end else {
                        M144_STREAM_REFUSED.fetch_add(1, Rlx);
                        failed = true;
                        break 'tiles;
                    };
                    if m152_uni.is_some() {
                        crate::soft::m152::CELLS_N[1].fetch_add(1, Rlx);
                    }
                    m152_same = !touched && m152_keep;
                    if touched && hot {
                        let b = g.m94.m140.borrow();
                        self.dev.flush(&b.as_ref().and_then(|tl| tl.tiles[k].as_ref()).expect("m140 tile").buf.0);
                    }
                    renders += 1;
                } else if x1 > x0 && y1 > y0 {
                    let win = [x0, y0, x1 - x0, y1 - y0];
                    let local = [x0 - c[0], y0 - c[1], win[2], win[3]];
                    let n4 = (win[2] * win[3] * 4) as usize;
                    // Mission 144 (J1, PC site injection): the CPU draw target's planes are reserved fallibly first
                    // (with_rgba_reusing reserves them infallibly); a refusal takes this draw's controlled refusal path.
                    let np = n4 / 4;
                    rgba.clear();
                    let sp = &mut self.scratch;
                    sp.rgb.clear();
                    sp.alpha.clear();
                    if rgba.try_reserve_exact(n4).is_err() || sp.rgb.try_reserve_exact(np).is_err() || sp.alpha.try_reserve_exact(np).is_err() {
                        M144_STREAM_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        failed = true;
                        break 'tiles;
                    }
                    rgba.resize(n4, 0);
                    if hot {
                        let b = g.m94.m140.borrow();
                        let tex = b.as_ref().and_then(|tl| tl.tiles[k].as_ref()).expect("m140 tile");
                        texels::untile_rgba8_region(tex.buf.0.as_slice(), tex.w, local, &mut rgba);
                    } else {
                        texels::untile_rgba8_region(scratch, c[2], local, &mut rgba);
                    }
                    let s = &mut self.scratch;
                    self.offscreen = Some(SoftDevice::with_rgba_window(w, h, win, &rgba, std::mem::take(&mut s.rgb), std::mem::take(&mut s.alpha), std::mem::take(&mut s.z)));
                    if let (Some(mut c), Some(o)) = (m152_chunks.take(), self.offscreen.as_mut()) {
                        c.restart();
                        o.m152_set_chunks(c);
                    }
                    m150_stream_t(1, m150_t);
                    let m150_t = std::time::Instant::now();
                    commands.execute_ref(self);
                    m150_stream_t(2, m150_t);
                    let m150_t = std::time::Instant::now();
                    let mut dev = self.offscreen.take().expect("offscreen target");
                    m152_chunks = dev.m152_take_chunks();
                    let (rgb, alpha, z) = dev.into_rgba_parts(&mut rgba);
                    (self.scratch.rgb, self.scratch.alpha, self.scratch.z) = (rgb, alpha, z);
                    if hot {
                        let mut b = g.m94.m140.borrow_mut();
                        let tex = b.as_mut().and_then(|tl| tl.tiles[k].as_mut()).expect("m140 tile");
                        texels::tile_rgba8_region(&rgba[..n4], win[2] as usize * 4, tex.w, tex.h, local, tex.buf.0.as_mut_slice());
                        self.dev.flush(&tex.buf.0);
                    } else {
                        texels::tile_rgba8_region(&rgba[..n4], win[2] as usize * 4, c[2], c[3], local, scratch);
                    }
                    renders += 1;
                    m150_stream_t(3, m150_t);
                }
                let m150_t = std::time::Instant::now();
                if m152_same {
                    crate::soft::m152::CELLS_N[0].fetch_add(1, Rlx);
                } else if !hot {
                    match crate::m142tile::Cold::encode(scratch, c[2]) {
                        Some(cd) => pending.push((k, cd)),
                        None => {
                            failed = true;
                            break 'tiles;
                        }
                    }
                }
                m150_stream_t(4, m150_t);
            }
        }
        (self.stats.draws_last_frame, self.stats.tris_last_frame) = (d0, t0r);
        (self.mask_state, self.num_masks, self.blend_stack) = saved;
        if failed {
            // pass 1 changed no code and not the downscaled texture (texture tiles drawn in place are dropped with the
            // tiling by the refusal path): the bitmap's texture is what it was, as every M140 refusal requires
            drop(pending);
            return refuse();
        }
        // Commit (nothing below can fail): the codes, then pass 2 = this draw's downscale blocks tile by tile (box filter
        // as downscale_to_fit; every block lies in one tile), from the texture tile or from the new code decoded into
        // the scratch tile (no allocation)
        let coded = pending.len() as u32;
        let m150_t5 = std::time::Instant::now();
        if nd {
            // Mission 151R (B2): the commit of a tiles-only draw: a texture cell gets its new pixels in place (decoded
            // from the new code, no allocation; the GPU is idle: render_offscreen's M110 sync), any other cell keeps
            // the new code; the cell's low texture (old pixels) goes
            let mut b = g.m94.m140.borrow_mut();
            let tl = b.as_mut().expect("m140 tiles");
            let mut hot_n = 0u32;
            for (k, cd) in pending {
                if let Some(l) = tl.low.get(k) && let Some(t) = l.borrow_mut().take() {
                    self.m110_retired.push(t.buf);
                }
                match tl.tiles[k].as_mut() {
                    Some(t) if !t.buf.0.is_stand_in() => {
                        cd.decode_into(t.buf.0.as_mut_slice());
                        self.dev.flush(&t.buf.0);
                        tl.cold[k] = None;
                        hot_n += 1;
                    }
                    _ => tl.cold[k] = Some(cd),
                }
            }
            drop(b);
            m151r_add(ND_HOT_COMMIT, hot_n);
            m150_stream_t(5, m150_t5);
            m144_add(0, 1);
            m144_add(1, coded);
            m144_add(7, from_down);
            m140_count(T_DRAWS, 1);
            m140_count(T_RENDERS, renders);
            return Some(GxSync { rgba: Vec::new(), stride: 0, recycle: false, lazy: Some((handle.clone(), r)), m139_scaled: false, m140_tiled: true });
        }
        {
            let mut b = g.m94.m140.borrow_mut();
            let tl = b.as_mut().expect("m140 tiles");
            for (k, cd) in pending {
                tl.cold[k] = Some(cd);
            }
        }
        for j in j0..=j1 {
            for i in i0..=i1 {
                let k = (j * cols + i) as usize;
                let c = [i * ts, j * ts, (w - i * ts).min(ts), (h - j * ts).min(ts)];
                let b = g.m94.m140.borrow();
                let tl = b.as_ref().expect("m140 tiles");
                let (src, sw): (&[u8], u32) = match tl.tiles[k].as_ref() {
                    Some(t) if !t.buf.0.is_stand_in() => (t.buf.0.as_slice(), t.w),
                    _ => {
                        let tsz = texels::tiled_size(c[2], c[3]);
                        scratch.clear();
                        scratch.resize(tsz, 0);
                        if let Some(cd) = tl.cold[k].as_ref() {
                            cd.decode_into(scratch);
                        }
                        (&scratch[..], c[2])
                    }
                };
                let mut sc = g.tex.borrow_mut(); // the tiled path itself: not a foreign write (no tex_mut)
                let tw = sc.w;
                for sy in (c[1] / f).max(by0)..(c[1] + c[3]).div_ceil(f).min(by1) {
                    for sx in (c[0] / f).max(bx0)..(c[0] + c[2]).div_ceil(f).min(bx1) {
                        let (mut acc, mut n) = ([0u32; 4], 0u32);
                        for y in sy * f..((sy + 1) * f).min(h) {
                            for x in sx * f..((sx + 1) * f).min(w) {
                                let p = texels::tiled_texel(src, sw, x - c[0], y - c[1]);
                                for ch in 0..4 {
                                    acc[ch] += p[ch] as u32;
                                }
                                n += 1;
                            }
                        }
                        let n = n.max(1);
                        m140_put(sc.buf.0.as_mut_slice(), tw, sx, sy, acc.map(|a| (a / n) as u8));
                    }
                }
            }
        }
        self.dev.flush(&g.tex.borrow().buf.0);
        m150_stream_t(5, m150_t5);
        m144_add(0, 1);
        m144_add(1, coded);
        m144_add(2, in_place);
        m144_add(7, from_down);
        m140_count(T_DRAWS, 1);
        m140_count(T_RENDERS, renders);
        Some(GxSync { rgba: Vec::new(), stride: 0, recycle: false, lazy: Some((handle.clone(), r)), m139_scaled: false, m140_tiled: true })
    }

    /// Mission 144 (C): the 4x4 texture of a uniform tile's colour (bounded cache; None = full or refused).
    fn m144_uni_tex(&mut self, p: [u8; 4]) -> Option<(*const u8, u16, u16)> {
        if let Some((_, t)) = self.m144_uni.iter().find(|(c, _)| *c == p) {
            return Some((t.buf.0.as_ptr(), t.w as u16, t.h as u16));
        }
        if self.m144_uni.len() >= M144_UNI_MAX || self.m144_uni.try_reserve(1).is_err() {
            return None;
        }
        let mut img = TexImage::zeroed(4, 4)?;
        for y in 0..4 {
            for x in 0..4 {
                m140_put(img.data.as_mut_slice(), 4, x, y, p);
            }
        }
        let t = self.finish_upload(img)?;
        let out = (t.buf.0.as_ptr(), t.w as u16, t.h as u16);
        self.m144_uni.push((p, t));
        m144_add(5, 1);
        Some(out)
    }

    /// Mission 155.2 (F/G): the cells [i0, i1, j0, j1] (inclusive, side `ts`) of the region `r` ([x0, y0, x1, y1] of the
    /// picture, drawn by `m` with r's corner at 0,0) that can touch the frame buffer. Same rule and margin as
    /// m103_invisible: into an offscreen target, or with terms that cannot be trusted, every cell counts. None = none.
    fn m1552_seen_cells(&self, m: &[f32; 6], r: [u32; 4], ts: u32) -> Option<[u32; 4]> {
        if r[2] <= r[0] || r[3] <= r[1] {
            return None;
        }
        let all = [r[0] / ts, (r[2] - 1) / ts, r[1] / ts, (r[3] - 1) / ts];
        if !crate::m1552parts::ON.load(Rlx) || self.aa_pass.is_some() || self.offscreen.is_some() || self.m60_rtt || self.dev.display_frame().is_some() {
            return Some(all);
        }
        let (dw, dh) = self.dev.dims();
        let (xs, left) = (self.dev.pixel_scale_x(), self.dev.view_left());
        let out = crate::m1552parts::seen(m, r, ts, all, [xs, left], [dw as f32 * xs, dh as f32], device::AA_CULL_PAD as f32);
        let n = |a: [u32; 4]| (a[1] - a[0] + 1) * (a[3] - a[2] + 1);
        crate::m1552parts::STATS[6].fetch_add(n(all) - out.map_or(0, n), Rlx);
        out
    }

    /// Mission 142 (B2): the cold tiles of `region` (Mission 155.2: its cells `seen`) become textures again before they are shown, within the tile budget
    /// (and the Automatic mode's memory rule); a refused one is shown from the downscaled texture this frame (M141).
    fn m142_restore_shown(&mut self, g: &GxBitmap, seen: [u32; 4]) {
        let (w, h) = (g.width, g.height);
        let mut want: Vec<(usize, [u32; 4])> = Vec::new();
        {
            let b = g.m94.m140.borrow();
            let Some(tl) = b.as_ref() else { return };
            let now = self.stats.frames as u64 + 1;
            for j in seen[2]..=seen[3] {
                for i in seen[0]..=seen[1] {
                    let k = (j * tl.cols + i) as usize;
                    // Mission 144 (C12): shown this frame (a cooling pass below must not take this bitmap's shown tiles)
                    if M144_TILE_BUDGET.load(Rlx) {
                        tl.used[k].set(now);
                    }
                    // Mission 144 (C): a uniform cell is shown from its colour texture (never inflated)
                    let uni = M144_TILE_STREAM.load(Rlx) && tl.cold[k].as_ref().is_some_and(|c| c.uniform().is_some());
                    // Mission 155.2: a cell that is shown from its pieces is complete
                    if tl.tiles[k].is_none() && !uni && tl.cold[k].as_ref().is_some_and(|c| c.parts.borrow().is_none()) {
                        if want.try_reserve(1).is_err() {
                            return;
                        }
                        want.push((k, tl.cell(w, h, i, j)));
                    }
                }
            }
        }
        let auto = !M140_TILES_ON.load(Rlx) && M141_TILES_AUTO.load(Rlx);
        let mut cooled = false;
        // Mission 151R: a restore was refused since the last memory reading: shown low-res until the next one
        if M151R_TILE_ACCT.load(Rlx) && M151R_TILE_HOLD.load(Rlx) {
            if !want.is_empty() {
                m151r_add(TILE_HELD, want.len() as u32);
            }
            return;
        }
        for (k, c) in want {
            let bytes = texels::tiled_size(c[2], c[3]);
            // Mission 144 (C12): over the budget, tiles not shown this frame become their exact code first (once per
            // call); still over: this cell is shown from the downscaled texture this frame (M141), never an OOM
            if M144_TILE_BUDGET.load(Rlx) && M140_TILE_LIVE.load(Rlx) + bytes > m144_tile_budget() {
                if !cooled {
                    cooled = true;
                    let (n, _) = self.m142_tile_pass(0, u32::MAX);
                    M144_TB_STATS[0].fetch_add(1, Rlx);
                    M144_TB_STATS[1].fetch_add(n, Rlx);
                }
                if M140_TILE_LIVE.load(Rlx) + bytes > m144_tile_budget() {
                    M144_TB_STATS[2].fetch_add(1, Rlx);
                    crate::m142tile::add(crate::m142tile::RESTORE_REFUSED, 1);
                    continue;
                }
            }
            let avail = m144_avail_kib();
            let auto_ok = !auto || avail == u32::MAX || (avail as usize) * 1024 >= bytes * 4 + M141_TILES_AUTO_RESERVE;
            if M140_TILE_LIVE.load(Rlx) + bytes > M140_TILE_CAP.load(Rlx) || !auto_ok {
                crate::m142tile::add(crate::m142tile::RESTORE_REFUSED, 1);
                continue;
            }
            let Some(mut img) = TexImage::zeroed(c[2], c[3]) else {
                if self.m1552_make_parts(g, k, c) {
                    continue;
                }
                crate::m142tile::add(crate::m142tile::RESTORE_REFUSED, 1);
                if M151R_TILE_ACCT.load(Rlx) {
                    M151R_TILE_HOLD.store(true, Rlx);
                    break;
                }
                continue;
            };
            if let Some(cd) = g.m94.m140.borrow().as_ref().and_then(|tl| tl.cold[k].as_ref()) {
                cd.decode_into(img.data.as_mut_slice());
            }
            let Some(tex) = self.finish_upload(img) else {
                if M151R_TILE_ACCT.load(Rlx) {
                    M151R_TILE_HOLD.store(true, Rlx);
                    break;
                }
                continue;
            };
            m151r_tile_charge(bytes);
            let mut b = g.m94.m140.borrow_mut();
            let Some(tl) = b.as_mut() else { return };
            tl.bytes += bytes;
            tl.tiles[k] = Some(tex);
            tl.cold[k] = None;
            let live = M140_TILE_LIVE.fetch_add(bytes, Rlx) + bytes;
            M140_TILE_PEAK.fetch_max(live, Rlx);
            crate::m142tile::add(crate::m142tile::RESTORED, 1);
        }
    }

    /// Mission 155.2 (F/G): cell `k` (`c` = its place and size) as small textures; false = refused as well.
    fn m1552_make_parts(&mut self, g: &GxBitmap, k: usize, c: [u32; 4]) -> bool {
        use crate::m1552parts as p;
        if !p::ON.load(Rlx) {
            return false;
        }
        let b = g.m94.m140.borrow();
        let Some(cd) = b.as_ref().and_then(|tl| tl.cold[k].as_ref()) else { return false };
        let mut tex: Vec<GxTexture> = Vec::new();
        let made = p::make(cd, c[2], c[3]).filter(|(_, v)| tex.try_reserve_exact(v.len()).is_ok());
        let Some((pay, v)) = made else {
            p::STATS[3].fetch_add(1, Rlx);
            return false;
        };
        let mut bytes = 0;
        for t in v {
            bytes += texels::tiled_size(t.w, t.h);
            tex.extend(self.finish_upload(t));
        }
        p::STATS[0].fetch_add(1, Rlx);
        p::STATS[1].fetch_add(tex.len() as u32, Rlx);
        p::STATS[2].fetch_add((bytes >> 10) as u32, Rlx);
        m151r_tile_charge(bytes);
        let live = M140_TILE_LIVE.fetch_add(bytes, Rlx) + bytes;
        M140_TILE_PEAK.fetch_max(live, Rlx);
        *cd.parts.borrow_mut() = Some(M1552Parts { pay, tex, bytes });
        true
    }

    /// Mission 142 (B2): between frames, hot tiles not drawn into or shown for `idle` rendered frames become their code
    /// (at most `max` tiles). Returns (tiles, texture bytes freed).
    pub fn m142_tile_pass(&mut self, idle: u64, max: u32) -> (u32, u64) {
        if !crate::m142tile::ON.load(Rlx) || self.m140_tiled.is_empty() {
            return (0, 0);
        }
        let now = self.stats.frames as u64 + 1;
        let cand = |tl: &M140Tiles, k: usize| (tl.tiles[k].is_some() || tl.cold[k].as_ref().is_some_and(|c| c.parts.borrow().is_some())) && tl.used[k].get() + idle < now;
        let any = self.m140_tiled.iter().filter_map(|wk| wk.upgrade()).any(|a| {
            let vh = BitmapHandle(a);
            as_gx_bitmap(&vh).is_some_and(|vg| vg.m94.m140.borrow().as_ref().is_some_and(|tl| (0..tl.tiles.len()).any(|k| cand(tl, k))))
        });
        if !any {
            return (0, 0);
        }
        self.m110_pressure_drain(); // the GPU must not read a texture freed here
        crate::m142tile::add(crate::m142tile::PASSES, 1);
        let (mut n, mut freed) = (0u32, 0u64);
        let list: Vec<_> = self.m140_tiled.iter().filter_map(|wk| wk.upgrade()).collect();
        for a in list {
            if n >= max {
                break;
            }
            let vh = BitmapHandle(a);
            let Some(vg) = as_gx_bitmap(&vh) else { continue };
            let mut b = vg.m94.m140.borrow_mut();
            let Some(tl) = b.as_mut() else { continue };
            let used: Vec<u64> = tl.used.iter().map(|u| u.get()).collect();
            let done = std::cell::Cell::new(n);
            let (k, f, _) = tl.m142_cool(|k| used[k] + idle < now && { let d = done.get() < max; if d { done.set(done.get() + 1); } d }, || false);
            n += k;
            freed += f as u64;
        }
        (n, freed)
    }

    /// Mission 140 (C): a tiled bitmap shown as a Bitmap: one quad per tile cell of the region, from the tile when it
    /// exists, else from the downscaled texture (what that part has always been). False = not tiled (or stale).
    fn m140_render_bitmap_tiled(&mut self, bitmap: &BitmapHandle, g: &GxBitmap, matrix: &Matrix, transform: &Transform, smoothing: bool, region: PixelRegion) -> bool {
        if g.m94.m140_stale.get() || region.width() == 0 || region.height() == 0 {
            return false;
        }
        // Mission 155.2 (F/G): only the cells that can touch the frame buffer are made textures and drawn
        let Some(ts) = g.m94.m140.borrow().as_ref().map(|t| t.t) else { return false };
        if g.tex.borrow().buf.0.is_stand_in() && !g.m94.m151_nd.get() {
            return false;
        }
        let Some(seen) = self.m1552_seen_cells(&matrix6(matrix), [region.x_min, region.y_min, region.x_max.min(g.width), region.y_max.min(g.height)], ts) else {
            return true; // wholly outside
        };
        if crate::m142tile::ON.load(Rlx) {
            self.m142_restore_shown(g, seen);
        }
        let b = g.m94.m140.borrow();
        let Some(tl) = b.as_ref() else { return false };
        let sc = g.tex.borrow();
        let nd = g.m94.m151_nd.get(); // Mission 151R (B2): no downscaled texture; the cells are everything
        if sc.buf.0.is_stand_in() && !nd {
            return false;
        }
        let (w, h) = (g.width, g.height);
        let (bw, bh) = (w as f32, h as f32);
        let v = |x: f32, y: f32| GxVertex { x, y, rgba: [255; 4] };
        let ts = tl.t;
        g.m94.m140_shown.set(self.stats.frames as u64 + 1);
        let [i0, i1, j0, j1] = seen;
        #[cfg(not(target_os = "rvl-ios"))]
        if m105b::LOG.load(Rlx) {
            // Mission 155.2 (PC trace): T texture, P pieces, U/u uniform (opaque / transparent), c code only, - nothing
            let mut t = String::new();
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let k = (j * tl.cols + i) as usize;
                    t.push(match (tl.tiles[k].is_some(), tl.cold[k].as_ref()) {
                        (true, _) => 'T',
                        (_, Some(c)) if c.parts.borrow().is_some() => 'P',
                        (_, Some(c)) => c.uniform().map_or('c', |u| if u[3] == 0 { 'u' } else { 'U' }),
                        _ => '-',
                    });
                }
                t.push('/');
            }
            println!("m1552cells f={} {w}x{h} nd={nd} f{} region=[{},{},{},{}] at {:.0},{:.0} cells {t}", self.stats.frames, tl.f,
                region.x_min, region.y_min, region.x_max, region.y_max, matrix.tx.to_pixels(), matrix.ty.to_pixels());
        }
        // Mission 143 (C): a smoothed draw across interior seams: each cell stops half a texel before an interior seam
        // and seam textures (the texels on both sides, from both tiles) cover the gaps exactly once, so every sample
        // reads the same neighbours as from one whole texture. None = not needed / not possible (the M142 picture).
        let seams = self.m143_seams(tl, &sc, w, h, smoothing, [i0, i1, j0, j1], [region.x_min, region.x_max, region.y_min, region.y_max]);
        let half = |on: bool| if on && seams.is_some() { 0.5f32 } else { 0.0 };
        for j in j0..=j1 {
            for i in i0..=i1 {
                let c = tl.cell(w, h, i, j);
                let (x0, y0) = (c[0].max(region.x_min), c[1].max(region.y_min));
                let (x1, y1) = ((c[0] + c[2]).min(region.x_max), (c[1] + c[3]).min(region.y_max));
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                let (lx0, ly0) = ((x0 - region.x_min) as f32 + half(i > i0), (y0 - region.y_min) as f32 + half(j > j0));
                let (lx1, ly1) = ((x1 - region.x_min) as f32 - half(i < i1), (y1 - region.y_min) as f32 - half(j < j1));
                let verts = [v(lx0, ly0), v(lx1, ly0), v(lx1, ly1), v(lx0, ly0), v(lx1, ly1), v(lx0, ly1)];
                let mut p = DrawParams::new(matrix6(matrix));
                self.apply_mask_state(&mut p);
                tl.used[(j * tl.cols + i) as usize].set(self.stats.frames as u64 + 1); // Mission 142 (B2)
                // Mission 144 (C): a uniform cell without a texture: its colour texture (exact: every texel the same)
                let kk = (j * tl.cols + i) as usize;
                let ut = if M144_TILE_STREAM.load(Rlx) && tl.tiles[kk].is_none() {
                    tl.cold[kk].as_ref().and_then(|c| c.uniform()).and_then(|u| self.m144_uni_tex(u))
                } else {
                    None
                };
                // Mission 155.2 (F/G): a cell in pieces: one quad per piece, texel for texel the whole cell's picture
                if tl.tiles[kk].is_none() && ut.is_none() {
                    if let Some(cd) = tl.cold[kk].as_ref() {
                        let ps = cd.parts.borrow();
                        if let Some(ps) = ps.as_ref() {
                            crate::m1552parts::STATS[4].fetch_add(1, Rlx);
                            let nx = c[2].div_ceil(ps.pay);
                            for (q, t) in ps.tex.iter().enumerate() {
                                let (sx, nw, ax, _) = crate::m1552parts::span(q as u32 % nx, ps.pay, c[2]);
                                let (sy, nh, ay, _) = crate::m1552parts::span(q as u32 / nx, ps.pay, c[3]);
                                let (px0, py0) = ((c[0] + sx).max(x0), (c[1] + sy).max(y0));
                                let (px1, py1) = ((c[0] + sx + nw).min(x1), (c[1] + sy + nh).min(y1));
                                if px1 <= px0 || py1 <= py0 {
                                    continue;
                                }
                                let f = |a: u32, o: u32| (a - o) as f32;
                                let (lx0, ly0, lx1, ly1) = (f(px0, region.x_min), f(py0, region.y_min), f(px1, region.x_min), f(py1, region.y_min));
                                let verts = [v(lx0, ly0), v(lx1, ly0), v(lx1, ly1), v(lx0, ly0), v(lx1, ly1), v(lx0, ly1)];
                                let mut p = DrawParams::new(matrix6(matrix));
                                self.apply_mask_state(&mut p);
                                let (tw, th) = (t.w as f32, t.h as f32);
                                p.tex = t.buf.0.as_ptr();
                                p.tex_w = t.w as u16;
                                p.tex_h = t.h as u16;
                                p.tm = [1.0 / tw, 0.0, (region.x_min as f32 - (c[0] + ax) as f32) / tw, 0.0, 1.0 / th, (region.y_min as f32 - (c[1] + ay) as f32) / th];
                                p.linear = smoothing as u8;
                                self.set_color_transform(&mut p, transform);
                                p.blend = self.current_blend(true);
                                self.premultiplied_texture_ct(&mut p);
                                self.submit(&p, Verts::Direct(&verts), 2);
                            }
                            continue;
                        }
                    }
                }
                match tl.tiles[(j * tl.cols + i) as usize].as_ref() {
                    Some(t) if !t.buf.0.is_stand_in() => {
                        let (tw, th) = (t.w as f32, t.h as f32);
                        p.tex = t.buf.0.as_ptr();
                        p.tex_w = t.w as u16;
                        p.tex_h = t.h as u16;
                        p.tm = [1.0 / tw, 0.0, (region.x_min as f32 - c[0] as f32) / tw, 0.0, 1.0 / th, (region.y_min as f32 - c[1] as f32) / th];
                        m140_count(T_CELL_TILE, 1);
                    }
                    _ if ut.is_some() => {
                        let (tp, tw4, th4) = ut.expect("uniform texture");
                        p.tex = tp;
                        p.tex_w = tw4;
                        p.tex_h = th4;
                        p.tm = [0.0, 0.0, 0.5, 0.0, 0.0, 0.5];
                        m144_add(4, 1);
                    }
                    _ if nd => {
                        // Mission 151R (B2): this cell's own downscaled texture (what the whole downscaled texture
                        // would show here); refused = the cell is not drawn this frame (counted)
                        let Some((tp, lw, lh)) = self.m151_low_tex(tl, kk, c) else {
                            m151r_add(ND_NOT_SHOWN, 1);
                            continue;
                        };
                        let (sw, sh) = ((lw * tl.f) as f32, (lh * tl.f) as f32);
                        p.tex = tp;
                        p.tex_w = lw as u16;
                        p.tex_h = lh as u16;
                        p.tm = [1.0 / sw, 0.0, (region.x_min as f32 - c[0] as f32) / sw, 0.0, 1.0 / sh, (region.y_min as f32 - c[1] as f32) / sh];
                        m151r_add(ND_LOW_SHOWN, 1);
                    }
                    _ => {
                        p.tex = sc.buf.0.as_ptr();
                        p.tex_w = sc.w as u16;
                        p.tex_h = sc.h as u16;
                        p.tm = [1.0 / bw, 0.0, region.x_min as f32 / bw, 0.0, 1.0 / bh, region.y_min as f32 / bh];
                        m140_count(T_CELL_TEX, 1);
                    }
                }
                p.linear = smoothing as u8;
                self.set_color_transform(&mut p, transform);
                p.blend = self.current_blend(true);
                self.premultiplied_texture_ct(&mut p);
                self.submit(&p, Verts::Direct(&verts), 2);
            }
        }
        if let Some(seams) = seams {
            for (q, t, ox, oy) in seams {
                // q = [x0, y0, x1, y1] in bitmap pixels (half-texel edges); the texture's texel (0, 0) is pixel (ox, oy)
                let (lx0, ly0, lx1, ly1) = (q[0] - region.x_min as f32, q[1] - region.y_min as f32, q[2] - region.x_min as f32, q[3] - region.y_min as f32);
                let verts = [v(lx0, ly0), v(lx1, ly0), v(lx1, ly1), v(lx0, ly0), v(lx1, ly1), v(lx0, ly1)];
                let mut p = DrawParams::new(matrix6(matrix));
                self.apply_mask_state(&mut p);
                let (tw, th) = (t.w as f32, t.h as f32);
                p.tex = t.buf.0.as_ptr();
                p.tex_w = t.w as u16;
                p.tex_h = t.h as u16;
                p.tm = [1.0 / tw, 0.0, (region.x_min as f32 - ox as f32) / tw, 0.0, 1.0 / th, (region.y_min as f32 - oy as f32) / th];
                p.linear = 1;
                self.set_color_transform(&mut p, transform);
                p.blend = self.current_blend(true);
                self.premultiplied_texture_ct(&mut p);
                self.submit(&p, Verts::Direct(&verts), 2);
                // read by the GPU until this frame is done
                self.m103_retired.push(t.buf);
            }
        }
        drop(sc);
        drop(b);
        self.keep_bitmaps.push(bitmap.clone());
        true
    }

    /// Mission 143 (C): the seam textures of a smoothed tiled draw over cells i0..=i1 x j0..=j1 (every touched cell must
    /// be a real tile): per interior vertical seam and row a strip of the 2 texels on each side (quad: half a texel each
    /// side of the seam, the cell's rows minus half a texel at interior horizontal seams), the same for horizontal seams
    /// per column, and a 4x4 corner where seams cross. Each: (quad [x0, y0, x1, y1] in bitmap pixels, texture, its
    /// origin pixel). None = no interior seam, smoothing off, a cell neither a tile nor drawn from a full-resolution
    /// texture, or a texture refused (then the cells
    /// are drawn as in M142).
    #[allow(clippy::type_complexity)]
    fn m143_seams(&mut self, tl: &M140Tiles, sc: &GxTexture, w: u32, h: u32, smoothing: bool, r: [u32; 4], rg: [u32; 4]) -> Option<Vec<([f32; 4], GxTexture, u32, u32)>> {
        let [i0, i1, j0, j1] = r;
        if !smoothing || (i1 == i0 && j1 == j0) || !crate::m143tex::SEAMS.load(Rlx) {
            return None;
        }
        crate::m143tex::SEAM_STATS[0].fetch_add(1, Rlx);
        // a cell's pixels are exact when it is a tile, or when the texture it is drawn from instead is full resolution
        let full = tl.f == 1 && !sc.buf.0.is_stand_in() && sc.w >= w && sc.h >= h;
        // Mission 144 (C): a uniform cell (shown from its colour texture) is exact too
        let uni = |k: usize| M144_TILE_STREAM.load(Rlx) && tl.cold[k].as_ref().is_some_and(|c| c.uniform().is_some());
        let real = |i: u32, j: u32| {
            let k = (j * tl.cols + i) as usize;
            full || tl.tiles[k].as_ref().is_some_and(|t| !t.buf.0.is_stand_in()) || (tl.tiles[k].is_none() && uni(k))
        };
        if !(j0..=j1).all(|j| (i0..=i1).all(|i| real(i, j))) {
            crate::m143tex::SEAM_STATS[2].fetch_add(1, Rlx);
            return None;
        }
        let ts = tl.t;
        let n = ((i1 - i0) * (j1 - j0 + 1) + (j1 - j0) * (i1 - i0 + 1) + (i1 - i0) * (j1 - j0)) as usize;
        let mut out: Vec<([f32; 4], GxTexture, u32, u32)> = Vec::new();
        if out.try_reserve_exact(n).is_err() {
            crate::m143tex::SEAM_STATS[2].fetch_add(1, Rlx);
            return None;
        }
        // the cell's [start, end) along one axis, inside the drawn region [rlo, rhi), half a texel off at interior seams
        let span = |a: u32, lo: u32, hi: u32, len: u32, rlo: u32, rhi: u32| -> (f32, f32) {
            let s = (a * ts).max(rlo);
            let e = (a * ts + ts).min(len).min(rhi);
            (s as f32 + if a > lo { 0.5 } else { 0.0 }, e as f32 - if a < hi { 0.5 } else { 0.0 })
        };
        // texture of pixels [ox, ox + tw) x [oy, oy + th) from the tiles
        let mut make = |this: &mut Self, ox: u32, oy: u32, tw: u32, th: u32| -> Option<GxTexture> {
            let mut t = TexImage::zeroed(tw, th)?;
            for y in 0..th {
                for x in 0..tw {
                    let (px, py) = (ox + x, oy + y);
                    let (i, j) = (px / ts, py / ts);
                    let c = match tl.tiles[(j * tl.cols + i) as usize].as_ref() {
                        Some(tex) if !tex.buf.0.is_stand_in() => texels::tiled_texel(tex.buf.0.as_slice(), tex.w, px - i * ts, py - j * ts),
                        _ if full => texels::tiled_texel(sc.buf.0.as_slice(), sc.w, px, py),
                        None if uni((j * tl.cols + i) as usize) => tl.cold[(j * tl.cols + i) as usize].as_ref().and_then(|c| c.uniform()).unwrap_or([0; 4]),
                        _ => return None,
                    };
                    m140_put(t.data.as_mut_slice(), tw, x, y, c);
                }
            }
            crate::m143tex::SEAM_STATS[1].fetch_add(1, Rlx);
            this.finish_upload(t)
        };
        let mut ok = true;
        'all: {
            for i in i0 + 1..=i1 {
                let sx = i * ts;
                let (ox, tw) = (sx - 2, (w - (sx - 2)).min(4));
                for j in j0..=j1 {
                    let (y0, y1) = span(j, j0, j1, h, rg[2], rg[3]);
                    let (oy, th) = (j * ts, (h - j * ts).min(ts));
                    let Some(t) = make(self, ox, oy, tw, th) else { ok = false; break 'all };
                    out.push(([sx as f32 - 0.5, y0, sx as f32 + 0.5, y1], t, ox, oy));
                }
            }
            for j in j0 + 1..=j1 {
                let sy = j * ts;
                let (oy, th) = (sy - 2, (h - (sy - 2)).min(4));
                for i in i0..=i1 {
                    let (x0, x1) = span(i, i0, i1, w, rg[0], rg[1]);
                    let (ox, tw) = (i * ts, (w - i * ts).min(ts));
                    let Some(t) = make(self, ox, oy, tw, th) else { ok = false; break 'all };
                    out.push(([x0, sy as f32 - 0.5, x1, sy as f32 + 0.5], t, ox, oy));
                }
                for i in i0 + 1..=i1 {
                    let sx = i * ts;
                    let (ox, tw) = (sx - 2, (w - (sx - 2)).min(4));
                    let Some(t) = make(self, ox, oy, tw, th) else { ok = false; break 'all };
                    out.push(([sx as f32 - 0.5, sy as f32 - 0.5, sx as f32 + 0.5, sy as f32 + 0.5], t, ox, oy));
                }
            }
        }
        if !ok {
            self.stats.alloc_failures += 1;
            crate::m143tex::SEAM_STATS[2].fetch_add(1, Rlx);
            // not drawn yet: freed now (dropping the textures counts them out)
            return None;
        }
        Some(out)
    }

    /// Rasterise `commands` on the CPU into bitmap `handle`: over its current
    /// pixels (clear = None) or over a cleared texture; then apply `filters`;
    /// re-tile into the GX texture. Returns the premultiplied RGBA result.
    fn cpu_render(
        &mut self,
        handle: &BitmapHandle,
        clear: Option<Color>,
        commands: CommandList,
        filt: &[Filter],
        max_pixels: u64,
    ) -> Option<(Vec<u8>, u32, u32)>
    where
        D: 'static,
    {
        let _memtag = crate::memtag::scope(crate::memtag::OFFSCREEN);
        let g = as_gx_bitmap(handle)?;
        let (w, h) = (g.width, g.height);
        let same_size = {
            let t = g.tex.borrow();
            t.w == w && t.h == h
        };
        let backed=g.backing.borrow().is_some();
        if (!same_size && !backed) || (w as u64) * (h as u64) > max_pixels || self.offscreen.is_some() {
            self.stats.offscreen_too_large += 1;
            if !same_size && !backed {
                m104s::add(m104s::CACHE_TOO_LARGE, 1);
            }
            self.stats.offscreen_reject_scaled += (!same_size) as u64;
            self.stats.offscreen_reject_pixels += ((w as u64)*(h as u64)>max_pixels) as u64;
            self.stats.offscreen_reject_nested += self.offscreen.is_some() as u64;
            let t=g.tex.borrow();self.stats.offscreen_reject_dims=[w,h,t.w,t.h];
            return None;
        }
        #[cfg(not(target_os = "rvl-ios"))]
        let mut m50t = std::time::Instant::now();
        #[cfg(not(target_os = "rvl-ios"))]
        let mut m50_lap = |i: usize| { M50_CPU_RENDER_NS[i].fetch_add(m50t.elapsed().as_nanos() as u64, Rlx); m50t = std::time::Instant::now(); };
        // Mission 52: with M52_SCRATCH the image and the CPU target's planes come from the kept buffers (allocated
        // only when they are too small), and the result is written back into the image buffer instead of a fifth
        // w*h*4 allocation. On the Wii, the M51 path made five w*h-sized allocations per render (4N, 3N, N, 4N, 4N
        // bytes) and freed them again, every frame for an animated filtered object; a 640x339 cache needed three
        // separate 848 KiB blocks per frame.
        let m52 = M52_SCRATCH.load(Rlx);
        let n4 = (w * h * 4) as usize;
        let mut rgba = if m52 {
            self.scratch.last_used_frame = self.stats.frames;
            let (n, s) = (n4 / 4, &self.scratch);
            // (the depth plane is made only for renders with masks: see SoftDevice::with_rgba_reusing)
            let grows = s.rgba.capacity() < n4 || s.rgb.capacity() < n || s.alpha.capacity() < n;
            if grows { self.stats.m52_scratch_grows += 1; } else { self.stats.m52_scratch_reuses += 1; }
            let mut v = std::mem::take(&mut self.scratch.rgba);
            v.clear();
            // Mission 138 (B): every plane of the CPU target is reserved fallibly up front (the colour and alpha planes
            // are then reused by with_rgba_reusing without growing); refused = no CPU render (None: the core draws
            // without the cache, or BitmapData.draw reports its error) instead of the FATAL of an infallible reserve.
            if ruffle_render::utils::WIIFLASH_M138_CPU_BUF.load(Rlx) {
                let ok = crate::soft::m138_try_reserve(&mut v, n4)
                    && crate::soft::m138_try_reserve(&mut self.scratch.rgb, n)
                    && crate::soft::m138_try_reserve(&mut self.scratch.alpha, n);
                if !ok {
                    self.scratch.rgba = v;
                    ruffle_render::utils::WIIFLASH_M138_CPU_BUF_REFUSED.fetch_add(1, Rlx);
                    self.stats.alloc_failures += 1;
                    return None;
                }
            }
            crate::soft::m52_reserve(&mut v, n4);
            v.resize(n4, 0);
            v
        } else {
            let mut v: Vec<u8> = Vec::new();
            if ruffle_render::utils::WIIFLASH_M138_CPU_BUF.load(Rlx) && v.try_reserve_exact(n4).is_err() {
                ruffle_render::utils::WIIFLASH_M138_CPU_BUF_REFUSED.fetch_add(1, Rlx);
                self.stats.alloc_failures += 1;
                return None;
            }
            v.resize(n4, 0);
            v
        };
        match clear {
            None => if let Some(p)=g.backing.borrow().as_ref(){rgba.copy_from_slice(p);}else{texels::untile_rgba8(g.tex.borrow().buf.0.as_slice(), w, h, &mut rgba)},
            Some(c) => {
                let a = c.a as u32;
                let px = [(c.r as u32 * a / 255) as u8, (c.g as u32 * a / 255) as u8, (c.b as u32 * a / 255) as u8, c.a];
                for p in rgba.chunks_exact_mut(4) {
                    p.copy_from_slice(&px);
                }
            }
        }
        // Save the on-screen state; the offscreen pass starts unmasked with normal blending.
        let saved = (self.mask_state, self.num_masks, std::mem::take(&mut self.blend_stack));
        self.mask_state = MaskState::NoMask;
        self.num_masks = 0;
        #[cfg(not(target_os = "rvl-ios"))]
        m50_lap(0);
        self.offscreen = Some(if m52 {
            let s = &mut self.scratch;
            SoftDevice::with_rgba_reusing(w, h, &rgba, std::mem::take(&mut s.rgb), std::mem::take(&mut s.alpha), std::mem::take(&mut s.z))
        } else {
            SoftDevice::with_rgba(w, h, &rgba)
        });
        // The target owns copies of these pixels. Keeping the initialization
        // vector until return needlessly overlaps the result allocation by4N.
        // Mission 52: with M52_SCRATCH the vector is kept and receives the result.
        #[allow(unused_mut)]
        let mut rgba = Some(rgba);
        #[cfg(feature="offscreen-fast")]
        if !m52 { rgba = None; }
        #[cfg(not(target_os = "rvl-ios"))]
        m50_lap(1);
        let (d0, t0r) = (self.stats.draws_last_frame, self.stats.tris_last_frame);
        commands.execute(self);
        (self.stats.draws_last_frame, self.stats.tris_last_frame) = (d0, t0r);
        #[cfg(not(target_os = "rvl-ios"))]
        m50_lap(2);
        let dev = self.offscreen.take().expect("offscreen target");
        (self.mask_state, self.num_masks, self.blend_stack) = saved;
        let mut out = if m52 {
            let mut o = rgba.take().expect("M52 keeps the image buffer");
            let (rgb, alpha, z) = dev.into_rgba_parts(&mut o);
            (self.scratch.rgb, self.scratch.alpha, self.scratch.z) = (rgb, alpha, z);
            self.stats.m52_scratch_peak_bytes = self.stats.m52_scratch_peak_bytes.max((self.scratch.bytes() + o.capacity()) as u64);
            o
        } else {
            let o = dev.rgba_bytes();
            #[cfg(feature="offscreen-fast")]
            drop(dev);
            o
        };
        #[cfg(not(target_os = "rvl-ios"))]
        m50_lap(3);
        if !filt.is_empty() {
            let tf = std::time::Instant::now();
            let _memtag = crate::memtag::scope(crate::memtag::FILTER);
            for f in filt {
                if filters::apply_m61(&mut out, w, h, f) {
                    self.stats.filters_applied += 1;
                } else {
                    self.stats.filters_unsupported += 1;
                }
            }
            { let m92u = tf.elapsed().as_micros() as u64; self.stats.filters_us += m92u; m92_phase::add_us(m92_phase::FILTER, m92u); }
        }
        if backed {
            g.backing.borrow_mut().as_mut().unwrap().copy_from_slice(&out);
            let tex=self.upload(&out,w,h)?;
            *g.tex_mut()=tex;
            self.stats.backing_draws+=1;
        } else {
            let mut t = g.tex_mut();
            texels::tile_rgba8(&out, w, h, w as usize * 4, t.buf.0.as_mut_slice());
            self.dev.flush(&t.buf.0);
        }
        #[cfg(not(target_os = "rvl-ios"))]
        m50_lap(4);
        Some((out, w, h))
    }

    /// Mission 90: BitmapData.draw into the dirty rectangle `bounds` only: that rectangle is read from the GX texture,
    /// rasterised in a windowed CPU target (image coordinates, so identical pixels) and written back; the rest of the
    /// texture is untouched. None (nothing changed, `commands` not used) when the whole-bitmap path must run instead:
    /// switched off, target not a plain same-size bitmap, empty rectangle, a nested render, or a draw
    /// that might write outside the rectangle (counted as a fallback). Returns the synced rectangle and its pixels.
    fn m90_window_render(&mut self, handle: &BitmapHandle, commands: &CommandList, bounds: PixelRegion, own: Option<PixelRegion>) -> Option<(GxSync, u64)>
    where
        D: 'static,
    {
        let _memtag = crate::memtag::scope(crate::memtag::OFFSCREEN);
        if self.offscreen.is_some() || !M52_SCRATCH.load(Rlx) {
            return None;
        }
        let g = as_gx_bitmap(handle)?;
        let (w, h) = (g.width, g.height);
        let plain = {
            let t = g.tex.borrow();
            t.w == w && t.h == h
        };
        if !plain || g.backing.borrow().is_some() || (w as u64) * (h as u64) > OFFSCREEN_MAX_PIXELS {
            return None;
        }
        let mut r = bounds;
        r.clamp(w, h);
        // Mission 121 (C): the draw's own region when the sync can be lazy (see M121_DRAW_WINDOW)
        let union = r;
        let lazy = own.is_some() && M121_DRAW_WINDOW.load(Rlx) && g.m94.src.borrow().is_none() && g.m94.rows.borrow().is_none();
        if lazy {
            let mut o = own.unwrap();
            o.clamp(w, h);
            r = o;
        }
        let (rw, rh) = (r.width(), r.height());
        if rw == 0 || rh == 0 {
            return None;
        }
        let win = [r.x_min, r.y_min, rw, rh];
        let n4 = (rw * rh * 4) as usize;
        // The kept CPU-render buffers (M52) serve here too; a window never needs more than a whole-bitmap render.
        let r15 = M116_R15.load(Rlx);
        if r15 {
            self.scratch.last_used_frame = self.stats.frames;
        }
        let mut rgba = std::mem::take(&mut self.scratch.rgba);
        if r15 && rgba.capacity() == 0 {
            rgba = std::mem::take(&mut *M116_RECYCLE.lock().unwrap_or_else(|e| e.into_inner()));
        }
        rgba.clear();
        // Mission 138 (B): fallible, as in cpu_render (None = the caller's whole-bitmap path or error)
        if ruffle_render::utils::WIIFLASH_M138_CPU_BUF.load(Rlx) && !crate::soft::m138_try_reserve(&mut rgba, n4) {
            self.scratch.rgba = rgba;
            ruffle_render::utils::WIIFLASH_M138_CPU_BUF_REFUSED.fetch_add(1, Rlx);
            self.stats.alloc_failures += 1;
            return None;
        }
        // Mission 151R (r16, PC MODEL, FPAW2 level 2 after two game overs): the CPU target's colour (3 B/px) and alpha
        // planes were reserved infallibly by with_rgba_reusing (1,974,069 B abort on the Wii model); reserved fallibly
        // here first, plus the depth plane when the commands draw masks (as M142). Refused = None: the caller's
        // whole-bitmap path (fallible) or the core's controlled draw refusal.
        if ruffle_render::utils::WIIFLASH_M138_CPU_BUF.load(Rlx) {
            let np = (rw * rh) as usize;
            let s = &mut self.scratch;
            if !(crate::soft::m138_try_reserve(&mut s.rgb, np) && crate::soft::m138_try_reserve(&mut s.alpha, np)
                && (!m142_uses_depth(commands) || crate::soft::m138_try_reserve(&mut s.z, np)))
            {
                self.scratch.rgba = rgba;
                ruffle_render::utils::WIIFLASH_M138_CPU_BUF_REFUSED.fetch_add(1, Rlx);
                self.stats.alloc_failures += 1;
                m151r_add(WIN_PLANES_OOM, 1);
                return None;
            }
        }
        crate::soft::m52_reserve(&mut rgba, n4);
        rgba.resize(n4, 0);
        let m121_t = std::time::Instant::now();
        texels::untile_rgba8_region(g.tex.borrow().buf.0.as_slice(), w, win, &mut rgba);
        M121_PHASE_US[0].fetch_add(m121_t.elapsed().as_micros() as u64, Rlx);
        let m121_t = std::time::Instant::now();
        let saved = (self.mask_state, self.num_masks, std::mem::take(&mut self.blend_stack));
        self.mask_state = MaskState::NoMask;
        self.num_masks = 0;
        let s = &mut self.scratch;
        self.offscreen = Some(SoftDevice::with_rgba_window(w, h, win, &rgba, std::mem::take(&mut s.rgb), std::mem::take(&mut s.alpha), std::mem::take(&mut s.z)));
        M121_PHASE_US[1].fetch_add(m121_t.elapsed().as_micros() as u64, Rlx);
        let m121_t = std::time::Instant::now();
        let (d0, t0r) = (self.stats.draws_last_frame, self.stats.tris_last_frame);
        match M121_CLIP_SKIP.load(Rlx).then(|| m121_clip_content(commands, win)).flatten() {
            Some(content) => {
                M121_CLIP_SKIPS.fetch_add(1, Rlx);
                content.execute(self);
            }
            // Mission 144 (J3 sweep: an infallible clone of the whole command list, 37,080 B, Bloons TD 5): executed
            // by reference, the same commands in the same order, no copy
            None => commands.execute_ref(self),
        }
        (self.stats.draws_last_frame, self.stats.tris_last_frame) = (d0, t0r);
        M121_PHASE_US[2].fetch_add(m121_t.elapsed().as_micros() as u64, Rlx);
        let m121_t = std::time::Instant::now();
        let dev = self.offscreen.take().expect("offscreen target");
        (self.mask_state, self.num_masks, self.blend_stack) = saved;
        let overflow = dev.window_overflow;
        let (rgb, alpha, z) = dev.into_rgba_parts(&mut rgba);
        M121_PHASE_US[3].fetch_add(m121_t.elapsed().as_micros() as u64, Rlx);
        (self.scratch.rgb, self.scratch.alpha, self.scratch.z) = (rgb, alpha, z);
        if overflow {
            self.scratch.rgba = rgba;
            self.stats.m90_window_fallbacks += 1;
            return None;
        }
        if lazy {
            // Mission 121 (C): the window goes into the texture; the sync reads the union from there when resolved
            let m121_t = std::time::Instant::now();
            {
                let mut t = g.tex_mut();
                texels::tile_rgba8_region(&rgba[..n4], rw as usize * 4, w, h, win, t.buf.0.as_mut_slice());
                self.dev.flush(&t.buf.0);
            }
            M121_PHASE_US[4].fetch_add(m121_t.elapsed().as_micros() as u64, Rlx);
            self.scratch.rgba = rgba;
            self.stats.m90_window_draws += 1;
            self.stats.m90_window_pixels += (rw * rh) as u64;
            let up = (union.width() as u64 * union.height() as u64).saturating_sub((rw * rh) as u64);
            M121_STATS[0].fetch_add(1, Rlx);
            M121_STATS[1].fetch_add((rw * rh) as u64, Rlx);
            M121_STATS[2].fetch_add(up, Rlx);
            return Some((GxSync { rgba: Vec::new(), stride: 0, recycle: false, lazy: Some((handle.clone(), union)), m139_scaled: false, m140_tiled: false }, (rw * rh) as u64));
        }
        // The synced rectangle as an exact-size copy (as region_sync makes on the M89 path); the buffer stays kept.
        // Mission 116 (R15): the buffer itself (truncated to the window) is the synced rectangle; no copy.
        let out = if r15 {
            rgba.truncate(n4);
            rgba
        } else {
            let out = rgba[..n4].to_vec();
            self.scratch.rgba = rgba;
            out
        };
        {
            let mut t = g.tex_mut();
            texels::tile_rgba8_region(&out, rw as usize * 4, w, h, win, t.buf.0.as_mut_slice());
            self.dev.flush(&t.buf.0);
        }
        self.stats.m90_window_draws += 1;
        self.stats.m90_window_pixels += (rw * rh) as u64;
        Some((GxSync { rgba: out, stride: rw * 4, recycle: r15, lazy: None, m139_scaled: false, m140_tiled: false }, (rw * rh) as u64))
    }

    /// The single place where draws reach a device: the GX device, or the
    /// CPU target while an offscreen render is in progress.
    /// Mission 114: on a glyph-coverage miss, the newest cache entry of the same glyph at another phase if this draw is
    /// MOVING text, or None = build exactly (first sight, an entry of this glyph already built at its exact phase in this
    /// frame, or text that stopped: see crate::m114).
    fn m114_moving(&mut self,key:&GlyphKey,fh:u64,x:f32,y:f32)->Option<usize> {
        use crate::m114 as c14;
        if self.m114_q==u32::MAX {return None;}
        let fr=self.stats.frames;
        let j=*self.m114_fam.get(&glyph_family(key))?;
        if self.glyph_cache[j].built==fr {return None;}
        if !self.m114.was_near(fh,x,y) {c14::count(&c14::NEW_TEXT,1);return None;}
        let h=std::hash::BuildHasher::hash_one(&std::hash::BuildHasherDefault::<crate::m113::KeyHasher>::default(),key);
        if self.m114.prev.contains(&h) {
            // stopped text: exact build (kept in the set, so a build the cache refuses stays on the Mission 113
            // fallback in the next frames instead of alternating with the moving path)
            if self.m114.budget>0 {self.m114.budget-=1;self.m114.remember(h);self.m114.still_pending=true;return None;}
            c14::count(&c14::DEFERRED,1);
        }
        self.m114.remember(h);
        Some(j)
    }

    /// Builds the exact coverage of `key` (draw `d` under the phase matrix `m`) into the glyph cache (Mission 12 /
    /// Mission 113 code, unchanged). None = no room or not representable (the caller falls back).
    fn glyph_build(&mut self,id:u64,draw:usize,key:GlyphKey,d:&ShapeDraw,m:[f32;6],xs:f32,exact_phase:bool)->Option<usize> {
        use crate::m113 as c13;
        use crate::m114 as c14;
        let on=self.m113_on;
        // Mission 114: two pools. Exact-phase entries keep the Mission 113 bound and rules (256 entries / 256 KiB, a
        // build is refused when every entry was drawn in this frame), so still text falls back exactly where Mission
        // 113 did; quantised moving-text phases use the rest of the Mission 114 bound and are evicted among themselves.
        let quant=!exact_phase;
        let (cap_n,cap_b)=if quant {(self.m114_entries.saturating_sub(GLYPH_CACHE_ENTRIES),self.m114_bytes.saturating_sub(GLYPH_CACHE_BYTES))} else {(GLYPH_CACHE_ENTRIES,GLYPH_CACHE_BYTES)};
        let pool=|s:&Self|if quant {(s.m114_qn,s.m114_qb)} else {(s.glyph_cache.len()-s.m114_qn,s.glyph_cache_bytes-s.m114_qb)};
        let (n,b)=pool(self);
        if (n>=cap_n || b>=cap_b) &&
            !self.glyph_cache.iter().any(|e|e.quant==quant && e.last_used<self.stats.frames) {return None;}
        let build_start=std::time::Instant::now();
        let built=if on {coverage_image_m113(d,m,xs,&mut self.m113_scratch)} else {coverage_image(d,m,xs)};
        c14::count(&c14::T_IMAGE,build_start.elapsed().as_micros() as u32);
        #[cfg(not(target_os="rvl-ios"))]
        if on && c13::VERIFY.load(std::sync::atomic::Ordering::Relaxed) {
            c13::count(&c13::VERIFY_N,1);
            let old=coverage_image(d,m,xs);
            let same=match (&built,&old) {
                (None,None)=>true,
                (Some((a,ab)),Some((o,ob)))=>a.w==o.w && a.h==o.h && ab.map(f32::to_bits)==ob.map(f32::to_bits) && a.data.as_slice()==o.data.as_slice(),
                _=>false,
            };
            if !same {c13::count(&c13::VERIFY_DIFF,1);println!("m113 verify: glyph coverage texels differ (id {id} draw {draw})");}
        }
        let (image,bounds)=built?;
        // Mission 156 (A1): the cache's own lists grow only when they can
        if self.glyph_cache.try_reserve(1).is_err() || self.m113_index.try_reserve(1).is_err() || self.m114_fam.try_reserve(1).is_err() {crate::m113::refused();return None;}
        let t_evict=std::time::Instant::now();
        loop {
            let (n,b)=pool(self);
            if !(n>=cap_n || b+image.data.capacity()>cap_b) {break;}
            let victim=self.glyph_cache.iter().enumerate().filter(|(_,e)|e.quant==quant && e.last_used<self.stats.frames).min_by_key(|(_,e)|e.last_used).map(|(i,_)|i)?;
            self.glyph_evict(victim);
        }
        c14::count(&c14::T_EVICT,t_evict.elapsed().as_micros() as u32);
        let t_up=std::time::Instant::now();
        let (buf,w,h)=DmaBuf::from_tex(image);self.dev.flush(&buf.0);self.glyph_cache_bytes+=buf.0.capacity();
        c14::count(&c14::T_UPLOAD,t_up.elapsed().as_micros() as u32);c14::count(&c14::FLUSHES,1);
        let i=self.glyph_cache.len();self.glyph_cache.push(GlyphCoverage{key,texture:GxTexture{buf,w,h},bounds,last_used:self.stats.frames,built:if exact_phase {self.stats.frames} else {0},quant});
        if quant {self.m114_qn+=1;self.m114_qb+=self.glyph_cache[i].texture.buf.0.capacity();}
        if on {self.m113_index.insert(key,i);self.m114_fam.insert(glyph_family(&key),i);}
        self.stats.glyph_coverage_bytes=self.glyph_cache_bytes;
        let us=build_start.elapsed().as_micros() as u64;
        self.stats.glyph_coverage_build_us=self.stats.glyph_coverage_build_us.saturating_add(us);
        self.stats.glyph_coverage_build_worst_us=self.stats.glyph_coverage_build_worst_us.max(us);
        c13::count(&c13::COV_BUILDS,1);c13::count(&c13::BUILD_US,us as u32);
        c13::CACHE_BYTES.store(self.glyph_cache_bytes as u32,std::sync::atomic::Ordering::Relaxed);
        c13::CACHE_ENTRIES.store(self.glyph_cache.len() as u32,std::sync::atomic::Ordering::Relaxed);
        self.stats.glyph_coverage_misses+=1;
        Some(i)
    }

    /// Removes one glyph-cache entry (swap_remove; the indexes follow the moved entry). Only entries not drawn in the
    /// current frame are passed here (the M110 overlap keeps textures of earlier frames alive until the GPU is done).
    fn glyph_evict(&mut self,victim:usize) {
        let old=self.glyph_cache.swap_remove(victim);self.glyph_cache_bytes-=old.texture.buf.0.capacity();
        if old.quant {self.m114_qn-=1;self.m114_qb-=old.texture.buf.0.capacity();}
        if self.m113_on {
            self.m113_index.remove(&old.key);
            if let Some(moved)=self.glyph_cache.get(victim) {self.m113_index.insert(moved.key,victim);}
            // Mission 114: family index (newest entry per glyph) follows the removal and the swap
            let of=glyph_family(&old.key);
            if self.m114_fam.get(&of)==Some(&victim) {self.m114_fam.remove(&of);}
            let last=self.glyph_cache.len();
            if let Some(moved)=self.glyph_cache.get(victim) {
                let mf=glyph_family(&moved.key);
                if self.m114_fam.get(&mf)==Some(&last) {self.m114_fam.insert(mf,victim);}
            }
        }
        self.stats.glyph_coverage_bytes=self.glyph_cache_bytes;
        crate::m113::CACHE_BYTES.store(self.glyph_cache_bytes as u32,std::sync::atomic::Ordering::Relaxed);
        crate::m113::CACHE_ENTRIES.store(self.glyph_cache.len() as u32,std::sync::atomic::Ordering::Relaxed);
    }

    /// Mission 114, memory pressure: drop the quantised moving-text pool (entries of earlier frames only); the glyph
    /// cache is then within the Mission 113 bound again (moving text rebuilds its phases as needed).
    pub fn m114_release_glyphs(&mut self)->u64 {
        let before=self.glyph_cache_bytes;
        while let Some(v)=self.glyph_cache.iter().position(|e|e.quant && e.last_used<self.stats.frames) {
            self.glyph_evict(v);
        }
        (before-self.glyph_cache_bytes) as u64
    }

    fn draw_glyph_coverage(&mut self,id:u64,draw:usize,d:&ShapeDraw,p:&DrawParams)->bool {
        // Alpha-add and nonstandard blends require a different coverage equation;
        // keep their existing vector path. No approximation is hidden here.
        if p.add[3]!=0 || !matches!(p.blend,blend::NORMAL|blend::ADD) {self.stats.glyph_coverage_fallbacks+=1;return false;}
        let xs=self.dev.pixel_scale_x();
        let mut tx=(p.m[4]*xs).floor(); let mut ty=p.m[5].floor();
        let m=[p.m[0],p.m[1],p.m[2],p.m[3],p.m[4]-tx/xs,p.m[5]-ty];
        let key=GlyphKey{id,draw,matrix:[m[0].to_bits(),m[1].to_bits(),m[2].to_bits(),m[3].to_bits(),m[4].to_bits(),m[5].to_bits(),xs.to_bits()]};
        use crate::m113 as c13;
        use crate::m114 as c14;
        let on=self.m113_on;
        c13::count(&c13::COV_DRAWS,1);
        // Mission 114: every draw records its glyph's position for the next frame's moving-text test
        let fh=if self.m114_q!=u32::MAX {
            self.m114.rotate(self.stats.frames);
            let fh=std::hash::BuildHasher::hash_one(&std::hash::BuildHasherDefault::<crate::m113::KeyHasher>::default(),glyph_family(&key));
            self.m114.note_draw(fh,tx,ty);fh
        } else {0};
        let found=if on {
            let f=self.m113_index.get(&key).copied();
            #[cfg(not(target_os="rvl-ios"))]
            if c13::VERIFY.load(std::sync::atomic::Ordering::Relaxed) {
                c13::count(&c13::VERIFY_N,1);
                if f!=self.glyph_cache.iter().position(|e|e.key==key) {c13::count(&c13::VERIFY_DIFF,1);println!("m113 verify: glyph index differs");}
            }
            f
        } else {self.glyph_cache.iter().position(|e|e.key==key)};
        // Mission 114: (dx, dy) = bilinear shift of a cached phase (fallback of the moving-text path)
        let mut shift:Option<(f32,f32)>=None;
        let i=if let Some(i)=found {self.stats.glyph_coverage_hits+=1;c13::count(&c13::COV_HITS,1);i} else if let Some(j)=self.m114_moving(&key,fh,tx,ty) {
            // MOVING text: the exact coverage at the nearest 1/Q-pixel phase (cached, or built within the per-frame
            // budget), drawn like an exact hit at that phase: the glyph lands at most 1/(2Q) pixel from its true
            // position. Over budget, or if the build fails: the newest cached phase shifted bilinearly.
            let q=self.m114_q;
            let mut done=None;
            if q>0 {
                let qf=q as f32;
                let (fx,fy)=(m[4]*xs,m[5]);
                // round() without a libm call (fx, fy are the sub-pixel fractions, >= 0 up to rounding)
                let (mut qx,mut qy)=(((fx*qf+0.5) as i32) as f32,((fy*qf+0.5) as i32) as f32);
                let (mut qtx,mut qty)=(tx,ty);
                if qx>=qf {qx=0.;qtx+=1.;}
                if qy>=qf {qy=0.;qty+=1.;}
                let qm=[m[0],m[1],m[2],m[3],qx/qf/xs,qy/qf];
                let qkey=GlyphKey{id,draw,matrix:[key.matrix[0],key.matrix[1],key.matrix[2],key.matrix[3],qm[4].to_bits(),qm[5].to_bits(),key.matrix[6]]};
                let k=match self.m113_index.get(&qkey).copied() {
                    Some(k)=>{c14::count(&c14::Q_HITS,1);Some(k)},
                    None if self.m114.qbudget>0 => {
                        self.m114.qbudget-=1;
                        let k=self.glyph_build(id,draw,qkey,d,qm,xs,false);
                        if k.is_some() {c14::count(&c14::Q_BUILDS,1);}
                        k
                    },
                    None=>None,
                };
                if let Some(k)=k {
                    #[cfg(not(target_os="rvl-ios"))]
                    if c13::VERIFY.load(std::sync::atomic::Ordering::Relaxed) {
                        let ex=coverage_image_m113(d,m,xs,&mut self.m113_scratch);
                        let g=&self.glyph_cache[k];
                        let tex=unsafe {std::slice::from_raw_parts(g.texture.buf.0.as_ptr(),texels::tiled_size(g.texture.w,g.texture.h))};
                        let b=g.bounds;
                        let bc=[b[0]+(qtx-tx),b[1]+(qty-ty),b[2]+(qtx-tx),b[3]+(qty-ty)];
                        c14::verify(&c14::V[0],ex.as_ref().map(|(e,b)|(e.data.as_slice(),e.w,e.h,*b)),tex,g.texture.w,g.texture.h,bc,0.,0.);
                    }
                    tx=qtx;ty=qty;done=Some(k);
                }
            }
            match done {
                Some(k)=>k,
                None=>{
                    // the glyph entry may have moved if a build above evicted entries: look the family up again
                    let j=match self.m114_fam.get(&glyph_family(&key)).copied() {Some(j)=>j,None=>j};
                    if j>=self.glyph_cache.len() || glyph_family(&self.glyph_cache[j].key)!=glyph_family(&key) {
                        self.stats.glyph_coverage_fallbacks+=1;c13::count(&c13::COV_FALLBACKS,1);return false;
                    }
                    c14::count(&c14::APPROX,1);
                    let c=self.glyph_cache[j].key.matrix;
                    let (dx,dy)=((m[4]-f32::from_bits(c[4]))*xs,m[5]-f32::from_bits(c[5]));
                    shift=Some((dx,dy));
                    #[cfg(not(target_os="rvl-ios"))]
                    if c13::VERIFY.load(std::sync::atomic::Ordering::Relaxed) {
                        let ex=coverage_image_m113(d,m,xs,&mut self.m113_scratch);
                        let g=&self.glyph_cache[j];
                        let tex=unsafe {std::slice::from_raw_parts(g.texture.buf.0.as_ptr(),texels::tiled_size(g.texture.w,g.texture.h))};
                        c14::verify(&c14::V[1],ex.as_ref().map(|(e,b)|(e.data.as_slice(),e.w,e.h,*b)),tex,g.texture.w,g.texture.h,g.bounds,dx,dy);
                    }
                    j
                }
            }
        } else {
            let still=std::mem::take(&mut self.m114.still_pending);
            match self.glyph_build(id,draw,key,d,m,xs,true) {
                Some(i)=>{if still {c14::count(&c14::STILL_BUILDS,1);}i},
                None=>{self.stats.glyph_coverage_fallbacks+=1;c13::count(&c13::COV_FALLBACKS,1);return false;}
            }
        };
        self.glyph_cache[i].last_used=self.stats.frames;
        let g=&self.glyph_cache[i];let b=g.bounds;
        // Mission 114: a bilinear fallback draws the cached phase shifted by the sub-pixel difference (|dx|, |dy| < 1)
        let (sx,sy)=shift.unwrap_or((0.,0.));
        let x0=(b[0]+tx+sx)/xs;let y0=b[1]+ty+sy;let x1=(b[2]+tx+sx)/xs;let y1=b[3]+ty+sy;
        let v=|x,y|GxVertex{x,y,rgba:[255;4]};
        let verts=[v(x0,y0),v(x1,y0),v(x1,y1),v(x0,y0),v(x1,y1),v(x0,y1)];
        let mut q=*p;q.m=[1.,0.,0.,1.,0.,0.];q.prim=prim::TRIANGLES;
        q.tex=g.texture.buf.0.as_ptr();q.tex_w=g.texture.w as u16;q.tex_h=g.texture.h as u16;q.linear=0;
        if shift.is_some() {q.linear=1;q.wrap_s=device::wrap::CLAMP;q.wrap_t=device::wrap::CLAMP;}
        q.tm=[1./(x1-x0),0.,-x0/(x1-x0),0.,1./(y1-y0),-y0/(y1-y0)];
        self.stats.draws_last_frame+=1;self.stats.tris_last_frame+=2;
        self.dev_draw(&q,Verts::Direct(&verts));true
    }

    /// Mission 146 (G): the buffer of a retired list (its live count drops now; the buffer is freed when retired ones are).
    fn m146_unlist(l: m146dl::List) -> DmaBuf {
        let l = std::mem::ManuallyDrop::new(l);
        m146dl::LIVE.fetch_sub(l.buf.0.capacity(), Rlx);
        // SAFETY: `l` is never dropped (ManuallyDrop); its buffer is moved out exactly once.
        unsafe { std::ptr::read(&l.buf) }
    }

    fn dev_draw(&mut self, p: &DrawParams, v: Verts<'_>) {
        self.dev_draw_cached(p, v, None)
    }

    /// Mission 26: true if this draw cannot write a pixel the current pass keeps. The draw is only skipped at the
    /// device: Ruffle's commands and the backend's mask and blend state were already processed in order, and every
    /// draw on the Wii sets all its own GX state (set_state in wiigx.c), so a skipped draw leaves nothing behind.
    /// Unknown bounds keep the draw. Mask-writing draws always stay; masked content is checked like any other draw,
    /// because it only reads the mask and writes colour.
    fn aa_skips(&mut self, pass: usize, p: &DrawParams, v: Verts<'_>, cached: Option<&BoundsCell>) -> bool {
        let tris = match (p.prim, v) {
            (prim::TRIANGLES, Verts::Indexed { idx, .. }) => idx.len() / 3,
            (prim::TRIANGLES, Verts::Direct(d)) => d.len() / 3,
            _ => 0,
        } as u64;
        self.stats.aa_draws[pass] += 1;
        self.stats.aa_tris[pass] += tris;
        let rows = device::AA_PASS_ROWS[pass];
        #[cfg(not(target_os = "rvl-ios"))]
        let (pad, enabled, cull_masks) = (self.test.pad, self.test.cull, self.test.cull_masks);
        #[cfg(target_os = "rvl-ios")]
        let (pad, enabled, cull_masks) = (device::AA_CULL_PAD, true, false);
        if !enabled {
            return false;
        }
        let bounds = match v {
            Verts::Direct(d) => device::object_bounds(d),
            Verts::Indexed { buf, count, uni, .. } => {
                let all = || device::indexed_bounds(buf, count, uni); // Mission 144 (F2)
                match cached {
                    Some(c) => *c.get_or_init(all),
                    None => all(),
                }
            }
        };
        let outside = bounds.and_then(|b| device::screen_y_range(&p.m, &b)).is_some_and(|(y0, y1)| device::outside_rows(y0, y1, rows, pad));
        if !outside {
            return false;
        }
        if p.zmode == zmode::WRITE && !cull_masks {
            self.stats.aa_mask_kept[pass] += 1;
            return false;
        }
        self.stats.aa_culled_draws[pass] += 1;
        self.stats.aa_culled_tris[pass] += tris;
        true
    }

    fn dev_draw_cached(&mut self, p: &DrawParams, v: Verts<'_>, cached: Option<&BoundsCell>) {
        self.dev_draw_cached_dl(p, v, cached, None)
    }

    /// `dev_draw_cached` with an optional display list of the same indexed draw (Mission 146 G; used only for the
    /// final device draw on screen, not for render-to-texture/offscreen or the M110 checking path).
    fn dev_draw_cached_dl(&mut self, p: &DrawParams, v: Verts<'_>, cached: Option<&BoundsCell>, list: Option<&m146dl::List>) {
        #[cfg(not(target_os = "rvl-ios"))]
        if !p.tex.is_null() {
            m101tex::draw(p, self.stats.frames); // Mission 101 A4 census (PC harness only, env-gated)
        }
        #[cfg(not(target_os="rvl-ios"))]
        if self.offscreen.is_none() {
            if let Some(r) = device::reject_reason(p, &v) {
                self.stats.rejected[r] += 1;
                if self.stats.rejected.iter().sum::<u64>() <= 12 {
                    println!("gx-reject: {} frame {} prim {} zmode {} m {:?} tex {}x{} tm {:?}", device::REJECT_NAMES[r], self.stats.frames, p.prim, p.zmode, p.m, p.tex_w, p.tex_h, p.tm);
                }
                if std::env::var_os("WIIFLASH_APPLY_REJECT").is_some() { return; }
            }
        }
        if let (Some(pass), true) = (self.aa_pass, self.offscreen.is_none()) {
            let skip = self.aa_skips(pass, p, v, cached);
            #[cfg(not(target_os = "rvl-ios"))]
            {
                let frame = self.stats.frames;
                let dev = &mut self.dev;
                self.test.observe(frame, pass, p, v, skip, |q, w| dev.audit_draw(q, w));
            }
            if skip {
                return;
            }
        }
        match self.offscreen.as_mut() {
            Some(o) => match self.m139_off_scale {
                Some((sx, sy)) => {
                    let mut q = *p;
                    q.m = [p.m[0] * sx, p.m[1] * sy, p.m[2] * sx, p.m[3] * sy, p.m[4] * sx, p.m[5] * sy];
                    o.draw(&q, v)
                }
                None => o.draw(p, v),
            },
            None => {
                if crate::m110::checking() {
                    m110_note_draw(p, &v);
                }
                match list {
                    Some(l) if self.dev.dl_supported() => {
                        let nidx = if let Verts::Indexed { idx, .. } = v { idx.len() } else { 0 };
                        m146dl::C[4].fetch_add(1, Rlx);
                        m146dl::C[5].fetch_add(nidx, Rlx);
                        self.dev.draw_dl(p, v, &l.buf.0, l.bytes)
                    }
                    Some(l) => {
                        // PC verify: the list must submit exactly these indices with this primitive.
                        m146dl::C[6].fetch_add(1, Rlx);
                        if let Verts::Indexed { idx, .. } = v {
                            let dec = device::dl::decode(&l.buf.0.as_slice()[..l.bytes as usize]);
                            let ch = device::dl::chunks(p.prim, idx.len());
                            let same = l.prim == p.prim && dec.len() == ch.len()
                                && dec.iter().zip(ch).all(|((c, ids), (o, n))| *c == device::dl::command(p.prim) && ids.as_slice() == &idx[o..o + n]);
                            if !same {
                                m146dl::C[7].fetch_add(1, Rlx);
                            }
                        }
                        self.dev.draw(p, v)
                    }
                    None => self.dev.draw(p, v),
                }
            }
        }
    }

    #[inline]
    fn note_command(&mut self, _kind: usize) {
        #[cfg(not(target_os = "rvl-ios"))]
        if let Some(pass) = self.aa_pass { self.test.commands[pass][_kind] += 1; }
    }

    fn draw_unit_quad(&mut self, color: Color, matrix: Matrix, pr: u8) {
        self.note_command(2);
        let c = [color.r, color.g, color.b, color.a];
        let v = |x: f32, y: f32| GxVertex { x, y, rgba: c };
        let verts: Vec<GxVertex> = match pr {
            prim::TRIANGLES => vec![v(0., 0.), v(1., 0.), v(1., 1.), v(0., 0.), v(1., 1.), v(0., 1.)],
            prim::LINES => vec![v(0., 0.), v(1., 0.)],
            _ => vec![v(0., 0.), v(1., 0.), v(1., 1.), v(0., 1.), v(0., 0.)],
        };
        let mut p = DrawParams::new(matrix6(&matrix));
        p.prim = pr;
        p.blend = self.current_blend(false);
        self.apply_mask_state(&mut p);
        let tris = if pr == prim::TRIANGLES { 2 } else { 0 };
        self.submit(&p, Verts::Direct(&verts), tris);
    }

    fn draw_cursor(&mut self, x: f32, y: f32) {
        let v = |dx: f32, dy: f32, c: [u8; 4]| GxVertex { x: dx, y: dy, rgba: c };
        let (k, w) = ([0, 0, 0, 255], [255, 255, 255, 255]);
        // Arrow: black outline triangle, white inner triangle.
        let verts = [v(-1., -2., k), v(15., 13., k), v(-1., 20., k), v(1., 2., w), v(11., 12., w), v(1., 16., w)];
        let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, x, y]);
        p.blend = blend::NORMAL;
        self.dev.draw(&p, Verts::Direct(&verts));
    }

    fn logical_backing(&mut self,rgba:&[u8],w:u32,h:u32)->Option<Vec<u8>> {
        if !cfg!(feature="bitmap-backing") || (w<=MAX_TEX_DIM && h<=MAX_TEX_DIM) {return None;}
        let bytes=(w as u64)*(h as u64)*4;
        if (w as u64)*(h as u64)>OFFSCREEN_MAX_PIXELS || bytes>BITMAP_BACKING_BUDGET_BYTES as u64 ||
           self.backing_live.load(Rlx)>BITMAP_BACKING_BUDGET_BYTES.saturating_sub(bytes as usize) {
            self.stats.backing_refused+=1;return None;
        }
        // Mission 151R (G1/B3): the backing is optional (None = no backing, as for the budget above), so its copy is
        // fallible: a refused copy no longer depends on a pressure-GC retry of an infallible to_vec (PC MODEL: the
        // FPAW2 level 3 load refused this 311,040 B copy). With M151R_ND off (= 1.51) the old infallible copy stays.
        let pixels=if M151R_ND.load(Rlx) {
            let mut v=Vec::new();
            if v.try_reserve_exact(rgba.len()).is_err() {self.stats.backing_refused+=1;m151r_add(ND_BACKING_OOM,1);return None;}
            v.extend_from_slice(rgba);v
        } else {rgba.to_vec()};
        let live=self.backing_live.fetch_add(pixels.len(),Rlx)+pixels.len();
        self.stats.backing_peak_bytes=self.stats.backing_peak_bytes.max(live);Some(pixels)
    }

    fn upload(&mut self, rgba: &[u8], w: u32, h: u32) -> Option<GxTexture> {
        // Mission 45: no full copy of the pixels when they need no downscaling (the copy was only read once).
        let low_peak = M45_LOW_PEAK.load(std::sync::atomic::Ordering::Relaxed);
        // Mission 141 (B): an oversized image straight into its downscaled texture (no infallible nw x nh RGBA copy)
        if (w > MAX_TEX_DIM || h > MAX_TEX_DIM) && M141_SCALED_BANDS.load(Rlx) {
            self.stats.bitmap_downscaled += 1;
            let Some(t) = texels::m141_downscaled_tex(rgba, w, h) else {
                self.stats.alloc_failures += 1;
                return None;
            };
            return self.finish_upload(t);
        }
        let (rgba, w, h): (std::borrow::Cow<[u8]>, u32, u32) = if w > MAX_TEX_DIM || h > MAX_TEX_DIM {
            self.stats.bitmap_downscaled += 1;
            let (v, w, h) = texels::downscale_to_fit(rgba, w, h);
            (v.into(), w, h)
        } else if low_peak {
            (rgba.into(), w, h)
        } else {
            (rgba.to_vec().into(), w, h)
        };
        let Some(t) = TexImage::from_rgba(&rgba, w, h) else {
            self.stats.alloc_failures += 1;
            return None;
        };
        drop(rgba);
        self.finish_upload(t)
    }

    /// Mission 95/97 `wiiflash_register_rows`; Mission 137: `immutable` = a character bitmap without a CPU backing.
    fn m137_register_rows(&mut self, rows: &mut dyn ruffle_render::bitmap::WiiflashRows, immutable: bool) -> Option<Result<BitmapHandle, Error>> {
        let (w, h) = (rows.width(), rows.height());
        // CPU-backed bitmaps need the whole image: the M94 path. Mission 97: larger than MAX_TEX_DIM is downscaled
        // from rows (m97b; before M97 and with the switch off: the whole-image path).
        let big = w > MAX_TEX_DIM || h > MAX_TEX_DIM;
        let backing = self.backing_would_fit(w, h);
        if w == 0 || h == 0 || (big && !m97b::ON.load(Rlx)) || (backing && !immutable) {
            m95d::add(m95d::DECLINED, 1);
            return None;
        }
        let _memtag = crate::memtag::scope(crate::memtag::TEXTURE);
        let _m92 = m92_phase::Guard(m92_phase::BITMAP, std::time::Instant::now());
        let _cat = TexCat::set(TEXCAT_BITMAP);
        let t0 = std::time::Instant::now();
        let reg = self.stats.bitmaps_registered;
        // Mission 151R (B2): a never-written big BitmapData: tiles only, no downscaled texture (see M151R_ND)
        if big && !immutable && let Some(px) = rows.wiiflash_uniform() && let Some(hd) = self.m151_nd_new(w, h, px) {
            self.stats.bitmaps_registered = reg + 1;
            return Some(Ok(hd));
        }
        let made = if big { self.m97_tex_downscaled_from_rows(rows, true) } else { self.m95_tex_from_rows(rows, true) };
        let tex = match made {
            Ok(t) => t,
            Err(None) => return None,
            Err(Some(e)) => {
                self.stats.bitmaps_registered = reg + 1;
                // Mission 151R (r23): the texture block was refused (rows not read yet): the bitmap as cells
                if !big && !immutable && M151R_SMALL_CELLS.load(Rlx) && M151R_ND.load(Rlx) && (w > 256 || h > 256) {
                    if let Some(hd) = self.m151r_small_cells(rows, w, h) {
                        m151r_add(SMALL_CELLS, 1);
                        return Some(Ok(hd));
                    }
                    m151r_add(SMALL_CELLS_REFUSED, 1);
                }
                return Some(Err(e));
            }
        };
        self.stats.bitmaps_registered = reg + 1;
        let full = w as u64 * h as u64 * 4;
        if big {
            self.stats.bitmap_downscaled += 1;
            if cfg!(feature = "bitmap-backing") {
                self.stats.backing_refused += 1; // what logical_backing counts on the whole-image path for this size
            }
            m97b::add(m97b::DIRECT, 1);
            m97b::add(m97b::SAVED_KIB, full / 1024);
            m97b::max(m97b::LARGEST, full);
            m97b::add(m97b::US, t0.elapsed().as_micros() as u64);
            if backing {
                ruffle_render::utils::m137_stats::CHAR_ROWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            return Some(Ok(self.m102_new(GxBitmap { tex: RefCell::new(tex), width: w, height: h, cache_bytes: 0, cache_live: None, backing: RefCell::new(None), backing_live: None, pool: None, m94: M94Bmp::default() })));
        }
        m95d::add(m95d::DIRECT, 1);
        m95d::add(m95d::SAVED_KIB, full / 1024);
        m95d::max(m95d::LARGEST, full);
        m95d::add(m95d::US, t0.elapsed().as_micros() as u64);
        Some(Ok(self.m102_new(GxBitmap { tex: RefCell::new(tex), width: w, height: h, cache_bytes: 0, cache_live: None, backing: RefCell::new(None), backing_live: None, pool: None, m94: M94Bmp::default() })))
    }

    /// Mission 49: true when `logical_backing` would keep a copy of a w x h bitmap (same test, no side effects).
    fn backing_would_fit(&self, w: u32, h: u32) -> bool {
        let bytes = (w as u64) * (h as u64) * 4;
        cfg!(feature = "bitmap-backing")
            && (w > MAX_TEX_DIM || h > MAX_TEX_DIM)
            && (w as u64) * (h as u64) <= OFFSCREEN_MAX_PIXELS
            && bytes <= BITMAP_BACKING_BUDGET_BYTES as u64
            && self.backing_live.load(Rlx) <= BITMAP_BACKING_BUDGET_BYTES.saturating_sub(bytes as usize)
    }

    /// Mission 49: `register_bitmap` for an RGB bitmap without the RGBA copy. Returns None (caller takes the M47 path)
    /// when a logical backing would be kept, since the backing needs the RGBA pixels anyway (bounded at 2 MiB).
    /// Texture bytes, statistics and errors are those of the M47 path: `upload` of `to_rgba()` of the same bitmap.
    fn register_rgb(&mut self, rgb: &[u8], w: u32, h: u32) -> Option<Result<BitmapHandle, Error>> {
        if self.backing_would_fit(w, h) {
            return None;
        }
        let big = w > MAX_TEX_DIM || h > MAX_TEX_DIM;
        let t = if big {
            self.stats.bitmap_downscaled += 1;
            let (v, nw, nh) = texels::downscale_rgb_to_fit(rgb, w, h);
            TexImage::from_rgba(&v, nw, nh)
        } else {
            TexImage::from_rgb(rgb, w, h)
        };
        let Some(t) = t else {
            self.stats.alloc_failures += 1;
            return Some(Err(Error::Unimplemented("GX texture allocation failed".into())));
        };
        let tex = self.finish_upload(t)?;
        if big && cfg!(feature = "bitmap-backing") {
            // `logical_backing` would have refused this bitmap (backing_would_fit is false): count it as M47 does.
            self.stats.backing_refused += 1;
        }
        Some(Ok(self.m102_new(GxBitmap {
            tex: RefCell::new(tex),
            width: w,
            height: h,
            cache_bytes: 0,
            cache_live: None,
            backing: RefCell::new(None),
            backing_live: None,
            pool: None,
            m94: M94Bmp::default(),
        })))
    }

    fn finish_upload(&mut self, t: TexImage) -> Option<GxTexture> {
        let (buf, w, h) = DmaBuf::from_tex(t);
        self.dev.flush(&buf.0);
        Some(GxTexture { buf, w, h })
    }

    /// Mission 45: a transparent (all-zero) texture, byte-identical to `upload` of a zero image, without allocating
    /// that image and its copy (2 x w*h*4 bytes less at the peak of creating a cacheAsBitmap/filter cache).
    fn upload_zeroed(&mut self, w: u32, h: u32) -> Option<GxTexture> {
        if M56_BIG_ZERO.load(Rlx) && M45_LOW_PEAK.load(Rlx) && (w > MAX_TEX_DIM || h > MAX_TEX_DIM) {
            // Mission 56: the texture `upload` makes from a w x h zero image: downscale_to_fit's size, all zero.
            self.stats.bitmap_downscaled += 1;
            let f = w.max(h).div_ceil(MAX_TEX_DIM);
            let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
            self.stats.m56_big_zero += 1;
            self.stats.m56_big_zero_avoided += (w as u64) * (h as u64) * 4 + (nw as u64) * (nh as u64) * 4;
            self.stats.m56_big_zero_largest = self.stats.m56_big_zero_largest.max((w as u64) * (h as u64) * 4);
            let Some(t) = TexImage::zeroed(nw, nh) else {
                self.stats.alloc_failures += 1;
                return None;
            };
            return self.finish_upload(t);
        }
        if !M45_LOW_PEAK.load(std::sync::atomic::Ordering::Relaxed) || w > MAX_TEX_DIM || h > MAX_TEX_DIM {
            return self.upload(&vec![0u8; (w * h * 4) as usize], w, h);
        }
        let Some(t) = TexImage::zeroed(w, h) else {
            self.stats.alloc_failures += 1;
            return None;
        };
        self.finish_upload(t)
    }

    /// Mission 53: an all-zero cache texture (same bytes as `upload_zeroed`). With M53_POOL it takes a buffer released
    /// during this render when one fits (at least the tiled size, at most 1/4 larger); otherwise every waiting buffer
    /// is freed FIRST and a new one is made, with 1/8 headroom when buffers were waiting (a cache is being resized).
    fn m53_cache_texture(&mut self, w: u32, h: u32) -> Option<GxTexture> {
        if !M53_POOL.load(Rlx) || w > MAX_TEX_DIM || h > MAX_TEX_DIM {
            return self.upload_zeroed(w, h);
        }
        let need = texels::tiled_size(w, h);
        let mut pool = self.cache_pool.borrow_mut();
        let fit = (0..pool.bufs.len())
            .filter(|&i| { let l = pool.bufs[i].0.len(); l >= need && l - need <= need / 4 })
            .min_by_key(|&i| pool.bufs[i].0.len());
        if let Some(i) = fit {
            let mut buf = pool.bufs.swap_remove(i);
            drop(pool);
            buf.0.as_mut_slice().fill(0);
            self.dev.flush(&buf.0);
            self.stats.m53_pool_reuses += 1;
            return Some(GxTexture { buf, w, h });
        }
        let resizing = !pool.bufs.is_empty();
        self.stats.m53_pool_freed += pool.bufs.len() as u64;
        pool.bufs.clear();
        drop(pool);
        let len = if resizing { need + need / 8 } else { need };
        let Some(data) = AlignedBuf::new(len) else {
            self.stats.alloc_failures += 1;
            return None;
        };
        if resizing { self.stats.m53_pool_new_headroom += 1; } else { self.stats.m53_pool_new_exact += 1; }
        self.finish_upload(TexImage { w, h, data })
    }

    /// Mission 54: the tessellation of a shape into GX draws (Mission 53's register_shape body, unchanged), used by
    /// register_shape and by the rebuild of an evicted shape.
    /// Mission 153 (C1): a draw left out for want of memory (`bytes` = the refused request, or close to it).
    fn m153_refused(&mut self, bytes: usize) {
        self.stats.alloc_failures += 1;
        self.m134_fail_bytes += bytes as u64;
        self.m138_fail_max = self.m138_fail_max.max(bytes);
    }

    fn m54_build_draws(&mut self, shape: DistilledShape, bitmap_source: &dyn BitmapSource, glyph_aa: bool) -> Pieces<ShapeDraw> {
        // (Mission 139 B4 note: see M139_TESS_DROPPED)
        let tess_scale = if glyph_aa { 1.0 } else { f32::from_bits(TESS_SCALE_BITS.load(std::sync::atomic::Ordering::Relaxed)) };
        let mesh = self.tess.tessellate_shape_with_scale(shape, bitmap_source, tess_scale);
        // Mission 139 (B4): draws the tessellator left out for want of memory count as refused draws (the shape is
        // incomplete: M134 E1 retries it, M138 window reclaim for the largest one)
        let (m139_n, m139_bytes, m139_max) = self.tess.wiiflash_m139_take();
        if m139_n > 0 {
            self.stats.alloc_failures += m139_n as u64;
            self.m134_fail_bytes += m139_bytes as u64;
            self.m138_fail_max = self.m138_fail_max.max(m139_max);
            M139_TESS_DROPPED.fetch_add(m139_n, std::sync::atomic::Ordering::Relaxed);
        }
        let mut draws = Pieces::new();
        // Mission 153 (C1): every list of this function is fallible: a refusal counts like a refused vertex buffer (the shape is
        // incomplete and built again later), it no longer ends the program
        for draw in mesh.draws {
            if draw.indices.len()%3!=0 || draw.mask_index_count as usize>draw.indices.len() || draw.mask_index_count%3!=0 ||
                draw.vertices.iter().any(|v| !v.x.is_finite() || !v.y.is_finite()) ||
                draw.indices.iter().any(|&i| i as usize>=draw.vertices.len()) {
                self.stats.invalid_geometry+=1; continue;
            }
            let kind = match &draw.draw_type {
                DrawType::Color => {
                    self.stats.shape_draws_color += 1;
                    DrawKind::Color
                }
                DrawType::Gradient { matrix, gradient } => {
                    self.stats.shape_draws_gradient += 1;
                    // Extent of this draw in gradient (uv) space, so non-pad radial
                    // spreads can be baked exactly where the shape is drawn.
                    let m = matrix;
                    let (mut u0, mut u1, mut v0, mut v1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
                    for v in &draw.vertices {
                        let u = m[0][0] * v.x + m[1][0] * v.y + m[2][0];
                        let w = m[0][1] * v.x + m[1][1] * v.y + m[2][1];
                        (u0, u1, v0, v1) = (u0.min(u), u1.max(u), v0.min(w), v1.max(w));
                    }
                    if !(u0 < u1 && v0 < v1) {
                        (u0, u1, v0, v1) = (0.0, 1.0, 0.0, 1.0);
                    }
                    let Some(g) = mesh.gradients.get(*gradient) else {
                        self.stats.alloc_failures += 1;
                        continue;
                    };
                    let key = texels::gradient_bake_key(g, [u0, u1, v0, v1]);
                    let shared = self.grad_cache.get(&key).and_then(|(wk, ws, wt, ap, d)| Some((wk.upgrade()?, *ws, *wt, *ap, *d)));
                    let (slot, wrap_s, wrap_t, approximate, d) = if let Some(hit) = shared {
                        self.stats.gradient_textures_shared += 1;
                        hit
                    } else {
                        let baked = texels::bake_gradient_over(g, [u0, u1, v0, v1]);
                        // Mission 136 (A5): a refused first bake no longer drops the gradient draw from the shape for
                        // good: the slot is registered without a texture (like an evicted one) and baked at draw time
                        // (m94_grad_tex, with in-frame room and one retry). Switch m136-gradient-off.txt: M134 rule.
                        let (tex, wrap_s, wrap_t, approximate, d, w, h) = match baked {
                            Some((BakedGradient { image, wrap_s, wrap_t, approximate }, d)) => {
                                let (buf, w, h) = {
                                    let _cat = TexCat::set(TEXCAT_GRADIENT);
                                    DmaBuf::from_tex(image)
                                };
                                self.dev.flush(&buf.0);
                                (Some(Rc::new(GxTexture { buf, w, h })), wrap_s, wrap_t, approximate, d, w, h)
                            }
                            None if m136g::lazy_on() && m94r::ON.load(std::sync::atomic::Ordering::Relaxed) => {
                                m136g::add(m136g::LAZY_SLOTS, 1);
                                let (d, w, h, wrap_s, wrap_t, approximate) = texels::gradient_meta(g, [u0, u1, v0, v1]);
                                (None, wrap_s, wrap_t, approximate, d, w, h)
                            }
                            None => {
                                self.stats.alloc_failures += 1;
                                continue;
                            }
                        };
                        // Mission 94: the slot keeps the bake inputs, so the texture can be dropped and baked again.
                        let slot = Rc::new(GradSlot {
                            tex: RefCell::new(tex),
                            gradient: g.clone(),
                            domain: [u0, u1, v0, v1],
                            key: key.clone(),
                            w,
                            h,
                            last: Cell::new(self.stats.frames),
                            rebuilds: Cell::new(0),
                            m102_age: Cell::new(false),
                            m136_evict_at: Cell::new(0),
                            m136_gap: Cell::new(0),
                        });
                        if self.grad_cache.len() >= 4096 {
                            self.grad_cache.retain(|_, v| v.0.strong_count() > 0);
                        }
                        self.grad_cache.insert(key, (Rc::downgrade(&slot), wrap_s, wrap_t, approximate, d));
                        (slot, wrap_s, wrap_t, approximate, d)
                    };
                    if approximate {
                        self.stats.gradient_approx += 1;
                    }
                    // texgen: s = (u - u0) / (u1 - u0), t = (v - v0) / (v1 - v0)
                    let t = texgen(matrix);
                    let (su, sv) = (1.0 / (d[1] - d[0]), 1.0 / (d[3] - d[2]));
                    let tm = [t[0] * su, t[1] * su, (t[2] - d[0]) * su, t[3] * sv, t[4] * sv, (t[5] - d[2]) * sv];
                    DrawKind::Gradient { slot, wrap_s, wrap_t, tm }
                }
                DrawType::Bitmap(b) => {
                    self.stats.shape_draws_bitmap += 1;
                    let Some(handle) = bitmap_source.bitmap_handle(b.bitmap_id, self) else {
                        // Ruffle's own backends also skip bitmap fills whose bitmap is missing.
                        continue;
                    };
                    let mut w = wrap::CLAMP;
                    if b.is_repeating {
                        let pot = as_gx_bitmap(&handle)
                            .map(|g| {
                                let t = g.tex.borrow();
                                t.w.is_power_of_two() && t.h.is_power_of_two()
                            })
                            .unwrap_or(false);
                        if pot {
                            w = wrap::REPEAT;
                        } else {
                            self.stats.bitmap_repeat_npot_clamped += 1;
                        }
                    }
                    DrawKind::Bitmap { handle, tm: texgen(&b.matrix), linear: b.is_smoothed, wrap: w }
                }
            };
            // Mission 58: direct path (no Vec<GxVertex>, no split copy) for draws that need neither AA lines nor a split.
            let glyph_lines = glyph_aa && matches!(kind, DrawKind::Color);
            if !glyph_lines && draw.vertices.len() <= 65536
                && ruffle_render::tessellator::WIIFLASH_M58_REUSE.load(std::sync::atomic::Ordering::Relaxed)
            {
                self.stats.m58_direct_draws += 1;
                let pi = m153_collect(draw.indices.iter().map(|&i| i as u16)).filter(|_| draws.try_reserve(1).is_ok());
                let Some(pi) = pi else {
                    self.m153_refused(draw.indices.len() * 2);
                    continue;
                };
                // GxVertex is repr(C) {x: f32, y: f32, rgba: [u8; 4]}: native-endian floats, then the colour bytes;
                // Mission 144 (F2): one-colour draws keep positions + the colour (m144_vbuf)
                let vs = &draw.vertices;
                let Some((vbuf, uni)) = m144_vbuf(vs.len(), |i| (vs[i].x, vs[i].y), |i| { let c = &vs[i].color; [c.r, c.g, c.b, c.a] }) else {
                    self.stats.alloc_failures += 1;
                    self.m134_fail_bytes += (draw.vertices.len() * 12) as u64;
                    self.m138_fail_max = self.m138_fail_max.max(draw.vertices.len() * 12);
                    continue;
                };
                self.dev.flush(&vbuf.0);
                m144_vb_census(&mut draw.vertices.iter().map(|v| [v.color.r, v.color.g, v.color.b, v.color.a]), vbuf.0.capacity(), pi.len());
                draws.push(ShapeDraw { kind, vbuf, nverts: draw.vertices.len(), idx: pi, mask_idx: draw.mask_index_count as usize, aa_lines: false, edges: Default::default(), bounds: Default::default(), uni, m146: Default::default() });
                continue;
            }
            let verts = m153_collect(draw.vertices.iter().map(|v| GxVertex { x: v.x, y: v.y, rgba: [v.color.r, v.color.g, v.color.b, v.color.a] }));
            let Some(verts) = verts.filter(|_| draws.try_reserve(2).is_ok()) else {
                self.m153_refused(draw.vertices.len() * 12);
                continue;
            };
            // Mission #11: edge-AA lines for solid glyph fills, drawn before the fill.
            if glyph_aa && matches!(kind, DrawKind::Color) {
                let lines = outline_lines(&verts, &draw.indices);
                if !lines.is_empty() && lines.len() <= 65534 {
                    if let (Some(mut vbuf), Some(idx)) = (DmaBuf::new(lines.len() * 12), m153_collect(0..lines.len() as u16)) {
                        vbuf.0.as_mut_slice().copy_from_slice(device::verts_as_bytes(&lines));
                        self.dev.flush(&vbuf.0);
                        self.stats.glyph_aa_edges += (lines.len() / 2) as u64;
                        draws.push(ShapeDraw { kind: DrawKind::Color, vbuf, nverts: lines.len(), idx, mask_idx: 0, aa_lines: true, edges: Default::default(), bounds: Default::default(), uni: None, m146: Default::default() });
                    } else {
                        self.stats.alloc_failures += 1;
                    }
                }
            }
            let bytes = verts.len() * 12;
            let Some(parts) = split_u16(verts, &draw.indices, draw.mask_index_count as usize) else {
                self.m153_refused(bytes);
                continue;
            };
            if parts.len() > 1 {
                self.stats.split_draws += 1;
            }
            for (pv, pi, pm) in parts {
                let Some((vbuf, uni)) = m144_vbuf(pv.len(), |i| (pv[i].x, pv[i].y), |i| pv[i].rgba) else { // Mission 144 (F2)
                    self.stats.alloc_failures += 1;
                    self.m134_fail_bytes += (pv.len() * 12) as u64;
                    self.m138_fail_max = self.m138_fail_max.max(pv.len() * 12);
                    continue;
                };
                if draws.try_reserve(1).is_err() {
                    self.m153_refused(pv.len() * 12);
                    continue;
                }
                self.dev.flush(&vbuf.0);
                m144_vb_census(&mut pv.iter().map(|v| v.rgba), vbuf.0.capacity(), pi.len());
                draws.push(ShapeDraw { kind: kind.clone(), vbuf, nverts: pv.len(), idx: pi, mask_idx: pm, aa_lines: false, edges: Default::default(), bounds: Default::default(), uni, m146: Default::default() });
            }
        }
        draws
    }

    /// Mission 94: the texture of a gradient slot, baked again (same inputs, same texels) if it was evicted.
    fn m94_grad_tex(&mut self, s: &GradSlot) -> Option<Rc<GxTexture>> {
        if let Some(t) = s.tex.borrow().as_ref() {
            return Some(t.clone());
        }
        let t0 = std::time::Instant::now();
        let mut baked = texels::bake_gradient_over(&s.gradient, s.domain);
        // Mission 136 (A5): a refused (re)bake makes in-frame room (M134 B1: previous frame's GPU work drained, only
        // textures not drawn in this frame released) and tries once more, instead of leaving the gradient out.
        if baked.is_none() && m136g::lazy_on() && m134r::ON.load(std::sync::atomic::Ordering::Relaxed) {
            m136g::add(m136g::RETRIES, 1);
            let need = texels::tiled_size(s.w, s.h) as u64;
            let (_, freed) = self.m134_room(need);
            if freed > 0 {
                baked = texels::bake_gradient_over(&s.gradient, s.domain);
            }
            m136g::add(if baked.is_some() { m136g::RETRY_OK } else { m136g::RETRY_FAIL }, 1);
        }
        let Some((BakedGradient { image, .. }, _)) = baked else {
            m94r::add(m94r::REBUILD_FAIL, 1);
            if self.offscreen.is_some() {
                M152_SHAPES_N[3].fetch_add(1, Rlx); // a BitmapData.draw goes on without this fill
            }
            return None;
        };
        let (buf, w, h) = {
            let _cat = TexCat::set(TEXCAT_GRADIENT);
            DmaBuf::from_tex(image)
        };
        self.dev.flush(&buf.0);
        let kib = buf.0.capacity() as u64 / 1024;
        let tex = Rc::new(GxTexture { buf, w, h });
        *s.tex.borrow_mut() = Some(tex.clone());
        if s.rebuilds.get() > 0 {
            m94r::add(m94r::REBUILD_AGAIN, 1);
        }
        s.rebuilds.set(s.rebuilds.get().saturating_add(1));
        let at = s.m136_evict_at.replace(0);
        if at != 0 {
            let d = self.stats.frames.saturating_sub(at);
            s.m136_gap.set(d.min(u32::MAX as u64) as u32);
            m136c::grad_back(d);
        }
        if s.m102_age.replace(false) {
            m102s::add(m102s::REBUILD_AFTER_AGE, 1);
            m102s::add(m102s::REBUILD_AFTER_AGE_US, t0.elapsed().as_micros() as u64);
        }
        m94r::add(m94r::REBUILD_GRAD, 1);
        m94r::add(m94r::REBUILD_KIB, kib);
        let us = t0.elapsed().as_micros() as u64;
        m94r::add(m94r::REBUILD_US, us);
        m92_phase::add_us(m92_phase::REBUILD, us);
        m92_phase::COUNT[m92_phase::REBUILD].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(tex)
    }

    /// Mission 94: make an evicted SWF bitmap texture resident again: decode its source (the same bytes) and register
    /// it through the same path as the first time, then move the new texture into this bitmap. False if that fails
    /// (the draw is skipped, as for a missing bitmap).
    /// Mission 95: a GX texture filled band by band from `rows` (4 rows at a time through a w*16-byte scratch band):
    /// the bytes `upload` makes from the whole RGBA image. A refused texture allocation first releases idle
    /// reconstructible textures (`recover`, only where m94_reclaim finds it safe) and tries once more.
    /// Err(None) = the row decoder gave up (the caller uses the whole-image path); Err(Some) = no texture memory.
    /// Mission 137 (C1): the reserved texture if it has this size, else a new one.
    fn m137_tex_buf(&mut self, need: usize) -> Option<AlignedBuf> {
        match self.m137_pre.take() {
            Some(b) if b.len() == need => Some(b),
            _ => AlignedBuf::new(need),
        }
    }

    fn m95_tex_from_rows(&mut self, rows: &mut dyn ruffle_render::bitmap::WiiflashRows, recover: bool) -> Result<GxTexture, Option<Error>> {
        let (w, h) = (rows.width(), rows.height());
        let need = texels::tiled_size(w, h);
        let data = match self.m137_tex_buf(need) {
            Some(d) => d,
            None if recover => {
                self.m95_recover(need);
                match AlignedBuf::new(need) {
                    Some(d) => {
                        m95d::add(m95d::RETRY_OK, 1);
                        d
                    }
                    None => {
                        m95d::add(m95d::RETRY_FAIL, 1);
                        self.stats.alloc_failures += 1;
                        return Err(Some(Error::Unimplemented("GX texture allocation failed".into())));
                    }
                }
            }
            None => {
                self.stats.alloc_failures += 1;
                return Err(Some(Error::Unimplemented("GX texture allocation failed".into())));
            }
        };
        let mut t = TexImage { w, h, data };
        // Mission 139 (F3): a source that writes GX tiles itself (JPEG rows) skips the RGBA band (one w x h x 4 write and
        // re-read per rebuild); same bytes. The first band decides; None = the band path below for the whole image.
        if h > 0 {
            match rows.wiiflash_next_rows_tiled(0, h.min(4), t.data.as_mut_slice()) {
                Some(Ok(())) => {
                    let mut y0 = 4;
                    while y0 < h {
                        let n = (h - y0).min(4);
                        if rows.wiiflash_next_rows_tiled(y0, n, t.data.as_mut_slice()) != Some(Ok(())) {
                            m95d::add(m95d::ROWS_FAILED, 1);
                            return Err(None);
                        }
                        y0 += 4;
                    }
                    M139_FUSED_TILES.fetch_add(1, Rlx);
                    return Ok(self.finish_upload(t).expect("finish_upload"));
                }
                Some(Err(())) => {
                    m95d::add(m95d::ROWS_FAILED, 1);
                    return Err(None);
                }
                None => {}
            }
        }
        let band_len = w as usize * 16;
        let mut band: Vec<u8> = Vec::new();
        if band.try_reserve_exact(band_len).is_err() {
            return Err(None);
        }
        band.resize(band_len, 0);
        m95d::max(m95d::BAND_MAX, band_len as u64);
        let mut y0 = 0;
        while y0 < h {
            let n = (h - y0).min(4);
            if rows.next_rows(&mut band[..(n * w * 4) as usize]).is_err() {
                m95d::add(m95d::ROWS_FAILED, 1);
                return Err(None); // t (unpublished) is dropped here
            }
            texels::tile_rgba8_band(&band, w, y0, n, t.data.as_mut_slice());
            y0 += 4;
        }
        drop(band);
        Ok(self.finish_upload(t).expect("finish_upload"))
    }

    /// Mission 97: the texture `upload` makes for a w x h RGBA image larger than MAX_TEX_DIM (`downscale_to_fit`, then
    /// tiled), built from `rows` one box of f source rows at a time: scratch = f source rows + one u32 row of sums + 4
    /// output rows, never the w x h image. Allocation, recovery and error rules of `m95_tex_from_rows`.
    /// Mission 144 (C19): writes the rows' pixels into every live tile (texture) and tile code of `g` that the rows'
    /// dirty region touches (whole image if unknown). One 4-row band of a cell's width and, for a cold cell, one
    /// cell-sized scratch texture at a time (fallible). A cold cell whose new code is refused loses its code (it is then
    /// shown from the downscaled texture, which already has the new pixels: counted). false = the source has no random
    /// access or a read failed: the caller marks the tiles stale (pre-M144 behaviour).
    fn m144_tiles_from_rows(&mut self, g: &GxBitmap, rows: &dyn ruffle_render::bitmap::WiiflashRows) -> bool {
        let (w, h) = (g.width, g.height);
        let r = rows.wiiflash_dirty().unwrap_or([0, 0, w, h]);
        let mut tlb = g.m94.m140.borrow_mut();
        let Some(tl) = tlb.as_mut() else { return false };
        let (ts, cols) = (tl.t, tl.cols);
        let mut band: Vec<u8> = Vec::new();
        if band.try_reserve_exact(ts.min(w) as usize * 16).is_err() {
            return false;
        }
        for k in 0..tl.tiles.len() {
            let (i, j) = (k as u32 % cols, k as u32 / cols);
            let c = tl.cell(w, h, i, j);
            if !(r[0] < c[0] + c[2] && c[0] < r[0] + r[2] && r[1] < c[1] + c[3] && c[1] < r[1] + r[3]) {
                continue;
            }
            let hot = tl.tiles[k].is_some();
            if !hot && tl.cold[k].is_none() {
                continue; // a missing tile is the downscaled texture (already updated)
            }
            // a hot tile is written in place (a stand-in texture cannot be: give up, tiles go stale); a cold cell's
            // code is made again from all its rows
            if tl.tiles[k].as_ref().is_some_and(|t| t.buf.0.is_stand_in()) {
                return false;
            }
            let mut scratch = if hot {
                None
            } else {
                match TexImage::zeroed(c[2], c[3]) {
                    Some(t) => Some(t),
                    None => {
                        tl.cold[k] = None;
                        crate::m142tile::add(crate::m142tile::LOST, 1);
                        m144_add(12, 1);
                        continue;
                    }
                }
            };
            // only the dirty rows of a hot tile; every row of a cold cell (its code is made again whole)
            let (ya, yb) = if hot { (r[1].max(c[1]), (r[1] + r[3]).min(c[1] + c[3])) } else { (c[1], c[1] + c[3]) };
            let mut y = ya - (ya - c[1]) % 4;
            while y < yb {
                let n = (yb - y).min(4);
                band.clear();
                band.resize((n * c[2] * 4) as usize, 0);
                match rows.wiiflash_rows_at(c[0], y, c[2], &mut band) {
                    Some(Ok(())) => {}
                    _ => return false,
                }
                let q = [0, y - c[1], c[2], n];
                match (&mut scratch, tl.tiles[k].as_mut()) {
                    (Some(s), _) => texels::tile_rgba8_region(&band, c[2] as usize * 4, c[2], c[3], q, s.data.as_mut_slice()),
                    (None, Some(tex)) => texels::tile_rgba8_region(&band, c[2] as usize * 4, tex.w, tex.h, q, tex.buf.0.as_mut_slice()),
                    (None, None) => {}
                }
                y += n;
            }
            if let Some(s) = scratch {
                let code = crate::m142tile::Cold::encode(s.data.as_slice(), c[2]);
                crate::m142tile::add(if code.is_some() { crate::m142tile::UPDATED } else { crate::m142tile::LOST }, 1);
                if code.is_none() {
                    m144_add(12, 1);
                }
                tl.cold[k] = code;
            } else if let Some(tex) = tl.tiles[k].as_ref() {
                self.dev.flush(&tex.buf.0);
                // a hot tile with an older code too: the code is stale now
                tl.cold[k] = None;
            }
            m144_add(11, 1);
        }
        true
    }

    fn m97_tex_downscaled_from_rows(&mut self, rows: &mut dyn ruffle_render::bitmap::WiiflashRows, recover: bool) -> Result<GxTexture, Option<Error>> {
        let (w, h) = (rows.width(), rows.height());
        let (nw, nh, f) = texels::m97_fit(w, h);
        let need = texels::tiled_size(nw, nh);
        let data = match self.m137_tex_buf(need) {
            Some(d) => d,
            None if recover => {
                self.m95_recover(need);
                match AlignedBuf::new(need) {
                    Some(d) => {
                        m95d::add(m95d::RETRY_OK, 1);
                        d
                    }
                    None => {
                        m95d::add(m95d::RETRY_FAIL, 1);
                        self.stats.alloc_failures += 1;
                        return Err(Some(Error::Unimplemented("GX texture allocation failed".into())));
                    }
                }
            }
            None => {
                self.stats.alloc_failures += 1;
                return Err(Some(Error::Unimplemented("GX texture allocation failed".into())));
            }
        };
        let mut t = TexImage { w: nw, h: nh, data };
        let (src_len, acc_len, out_len) = ((f * w * 4) as usize, (nw * 4) as usize, (nw * 16) as usize);
        let (mut src, mut acc, mut out): (Vec<u8>, Vec<u32>, Vec<u8>) = Default::default();
        if src.try_reserve_exact(src_len).is_err() || acc.try_reserve_exact(acc_len).is_err() || out.try_reserve_exact(out_len).is_err() {
            return Err(None);
        }
        src.resize(src_len, 0);
        acc.resize(acc_len, 0);
        out.resize(out_len, 0);
        m97b::max(m97b::SCRATCH_MAX, (src_len + acc_len * 4 + out_len) as u64);
        let row_bytes = (nw * 4) as usize;
        for oy in 0..nh {
            let n = (h - oy * f).min(f);
            if rows.next_rows(&mut src[..(n * w * 4) as usize]).is_err() {
                m97b::add(m97b::ROWS_FAILED, 1);
                return Err(None); // t (unpublished) is dropped here
            }
            let k = (oy % 4) as usize;
            texels::m97_box_row(&src, w, n, f, nw, &mut acc, &mut out[k * row_bytes..(k + 1) * row_bytes]);
            if k == 3 || oy + 1 == nh {
                texels::tile_rgba8_band(&out, nw, oy - oy % 4, k as u32 + 1, t.data.as_mut_slice());
            }
        }
        drop((src, acc, out));
        Ok(self.finish_upload(t).expect("finish_upload"))
    }

    /// Mission 103: texel rectangle [x0, y0, w, h] of a w x h image that a bitmap fill draw can sample: its vertices'
    /// object box through the fill's texgen, widened by CROP_MARGIN texels, aligned to 4x4 tiles, inside the image.
    /// None: no usable box, or a repeating fill reaching outside the image (the whole image is needed then).
    fn m103_footprint(d: &ShapeDraw, tm: &[f32; 6], w: u32, h: u32, wrap_mode: u8) -> Option<[u32; 4]> {
        if d.nverts == 0 || w == 0 || h == 0 {
            return None;
        }
        let ob = d.obj_bounds()?; // Mission 144 (F2)
        Self::m103_footprint_box(ob, tm, w, h, wrap_mode)
    }

    /// Mission 103: `m103_footprint` for an object-space box [x0, y0, x1, y1].
    fn m103_footprint_box(ob: [f32; 4], tm: &[f32; 6], w: u32, h: u32, wrap_mode: u8) -> Option<[u32; 4]> {
        let t = tm.map(|v| v as f64);
        let (mut u0, mut v0, mut u1, mut v1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (x, y) in [(ob[0], ob[1]), (ob[2], ob[1]), (ob[0], ob[3]), (ob[2], ob[3])] {
            let (x, y) = (x as f64, y as f64);
            let u = (t[0] * x + t[1] * y + t[2]) * w as f64;
            let v = (t[3] * x + t[4] * y + t[5]) * h as f64;
            if !u.is_finite() || !v.is_finite() || u.abs() > 1.0e6 || v.abs() > 1.0e6 {
                return None;
            }
            (u0, v0, u1, v1) = (u0.min(u), v0.min(v), u1.max(u), v1.max(v));
        }
        let m = m103s::CROP_MARGIN;
        let (a0, b0, a1, b1) = ((u0 - m).floor(), (v0 - m).floor(), (u1 + m).ceil(), (v1 + m).ceil());
        if wrap_mode != wrap::CLAMP && (a0 < 0.0 || b0 < 0.0 || a1 > w as f64 || b1 > h as f64) {
            return None;
        }
        let x0 = (a0.max(0.0) as u32).min(w) / 4 * 4;
        let y0 = (b0.max(0.0) as u32).min(h) / 4 * 4;
        let x1 = (a1.max(0.0) as u32).min(w).next_multiple_of(4).min(w);
        let y1 = (b1.max(0.0) as u32).min(h).next_multiple_of(4).min(h);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some([x0, y0, x1 - x0, y1 - y0])
    }

    /// Mission 103: union of two crop rectangles; the whole image ([0, 0, w, h]) when the union is too large a share.
    fn m103_union(a: [u32; 4], b: [u32; 4], w: u32, h: u32) -> [u32; 4] {
        let u = if a[2] == 0 { b } else {
            let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
            let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
            [x0, y0, x1 - x0, y1 - y0]
        };
        if (u[2] as f64 * u[3] as f64) > m103s::CROP_MAX_SHARE * w as f64 * h as f64 { [0, 0, w, h] } else { u }
    }

    /// Mission 103: the crop a bitmap needs after a draw with footprint `fp` (want = previous need, w == 0: none).
    /// Small images: union (+ CROP_GROW_PAD when it grows), whole image above CROP_MAX_SHARE. Images larger than
    /// MAX_TEX_DIM: the union if it fits a GX texture, else the footprint alone (slide), else the whole (downscaled) image.
    fn m103_next_want(want: [u32; 4], fp: [u32; 4], w: u32, h: u32) -> [u32; 4] {
        Self::m103_next_want_n(want, fp, w, h, true)
    }

    /// Mission 106: `m103_next_want` with the slide counted only when `count` (the M106 tile decision only looks).
    fn m103_next_want_n(want: [u32; 4], fp: [u32; 4], w: u32, h: u32, count: bool) -> [u32; 4] {
        let whole = [0, 0, w, h];
        if fp == whole {
            return whole;
        }
        let mut u = Self::m103_union(want, fp, u32::MAX, u32::MAX);
        if want[2] != 0 {
            let p = m103s::CROP_GROW_PAD;
            let (x0, y0) = (u[0].saturating_sub(p) / 4 * 4, u[1].saturating_sub(p) / 4 * 4);
            let (x1, y1) = ((u[0] + u[2] + p).min(w), (u[1] + u[3] + p).min(h));
            u = [x0, y0, x1 - x0, y1 - y0];
        }
        if w <= MAX_TEX_DIM && h <= MAX_TEX_DIM {
            return if (u[2] as f64 * u[3] as f64) > m103s::CROP_MAX_SHARE * w as f64 * h as f64 { whole } else { u };
        }
        if u[2] <= MAX_TEX_DIM && u[3] <= MAX_TEX_DIM {
            u
        } else if fp[2] <= MAX_TEX_DIM && fp[3] <= MAX_TEX_DIM {
            if count {
                m103s::add(m103s::CROP_SLIDE, 1);
            }
            fp
        } else {
            whole
        }
    }

    /// Mission 103: texgen of a whole w x h image rebased to crop `c`: s' = (s * W - x0) / cw (same texel positions).
    fn m103_rebase(tm: &[f32; 6], w: u32, h: u32, c: [u32; 4]) -> [f32; 6] {
        let (fw, fh, cw, ch) = (w as f64, h as f64, c[2] as f64, c[3] as f64);
        let q = tm.map(|v| v as f64);
        [(q[0] * fw / cw) as f32, (q[1] * fw / cw) as f32, ((q[2] * fw - c[0] as f64) / cw) as f32,
         (q[3] * fh / ch) as f32, (q[4] * fh / ch) as f32, ((q[5] * fh - c[1] as f64) / ch) as f32]
    }

    fn m103_contains(a: [u32; 4], b: [u32; 4]) -> bool {
        b[0] >= a[0] && b[1] >= a[1] && b[0] + b[2] <= a[0] + a[2] && b[1] + b[3] <= a[1] + a[3]
    }

    /// Mission 103: the texture of texel rectangle `c` of the image `rows` streams (rows are decoded in order; only the
    /// rectangle is kept). Texels are those of the whole-image texture at the same positions. Err(None) = the decoder
    /// failed (caller falls back), Err(Some) = memory refused.
    fn m103_tex_crop_from_rows(&mut self, rows: &mut dyn ruffle_render::bitmap::WiiflashRows, c: [u32; 4]) -> Result<GxTexture, Option<Error>> {
        let (w, h) = (rows.width(), rows.height());
        let [x0, y0, cw, ch] = c;
        if cw == 0 || ch == 0 || x0 + cw > w || y0 + ch > h || y0 % 4 != 0 || x0 % 4 != 0 {
            return Err(None);
        }
        let Some(data) = self.m137_tex_buf(texels::tiled_size(cw, ch)) else {
            self.stats.alloc_failures += 1;
            return Err(Some(Error::Unimplemented("GX texture allocation failed".into())));
        };
        let mut t = TexImage { w: cw, h: ch, data };
        let (mut band, mut sub) = if m103s::scratch_on() { std::mem::take(&mut self.m103_band) } else { (Vec::new(), Vec::new()) };
        let (bl, sl) = (w as usize * 16, cw as usize * 16);
        if band.len() < bl && band.try_reserve_exact(bl - band.len()).is_err() || sub.len() < sl && sub.try_reserve_exact(sl - sub.len()).is_err() {
            return Err(None);
        }
        if band.len() < bl {
            band.resize(bl, 0);
        }
        if sub.len() < sl {
            sub.resize(sl, 0);
        }
        let mut y = 0;
        let mut ok = true;
        while y < h && y < y0 + ch {
            let n = (h - y).min(4);
            if rows.next_rows(&mut band[..(n * w * 4) as usize]).is_err() {
                m95d::add(m95d::ROWS_FAILED, 1);
                ok = false;
                break;
            }
            if y >= y0 {
                let n = n.min(y0 + ch - y);
                for r in 0..n as usize {
                    let s0 = r * w as usize * 4 + x0 as usize * 4;
                    sub[r * cw as usize * 4..(r + 1) * cw as usize * 4].copy_from_slice(&band[s0..s0 + cw as usize * 4]);
                }
                texels::tile_rgba8_band(&sub, cw, y - y0, n, t.data.as_mut_slice());
            }
            y += 4;
        }
        let sk = ((band.capacity() + sub.capacity()) / 1024) as u32;
        m103s::C[m103s::SCRATCH_MAX_KIB].fetch_max(sk, std::sync::atomic::Ordering::Relaxed);
        if m103s::scratch_on() && band.capacity() <= 16 * MAX_TEX_DIM as usize * 4 && sub.capacity() <= 16 * MAX_TEX_DIM as usize * 4 {
            self.m103_band = (band, sub);
            m103s::C[m103s::SCRATCH_KIB].store(sk, std::sync::atomic::Ordering::Relaxed);
        }
        if !ok {
            return Err(None);
        }
        m103s::add(m103s::CROP_BUILDS, 1);
        m103s::add(m103s::CROP_SAVED_KIB, (texels::tiled_size(w, h) - texels::tiled_size(cw, ch)) as u64 / 1024);
        Ok(self.finish_upload(t).expect("finish_upload"))
    }

    /// Mission 105: counts (and with WIIFLASH_M105_BIGLOG logs) one draw of a big sheet: path (m105b::TILE/CROP/
    /// DOWNSCALED/SKIPPED), footprint, the image rectangle the texture holds and the texture size.
    fn m105_note(&self, g: &GxBitmap, path: usize, fp: Option<[u32; 4]>, rect: [u32; 4], tw: u32, th: u32) {
        let scale = if path == m105b::SKIPPED || rect[2] == 0 { 0 } else { tw.saturating_mul(1000) / rect[2] };
        let path = if path == m105b::CROP && scale != 1000 { m105b::DOWNSCALED } else { path };
        m105b::add(path);
        if scale != 0 {
            let old = g.m94.m105_scale.replace(scale);
            if old != 0 && old != scale {
                m105b::add(m105b::RES_SWITCH);
            }
        }
        if m105b::LOG.load(std::sync::atomic::Ordering::Relaxed) {
            let name = ["tile", "crop", "downscaled", "SKIPPED"][path];
            println!("m105big f={} img={:x} {}x{} path={name} fp={:?} rect={:?} tex={}x{} texel/px={:.3}",
                self.stats.frames, g as *const GxBitmap as usize, g.width, g.height, fp, rect, tw, th, scale as f64 / 1000.0);
        }
    }

    /// Mission 106: whether big image `g` is drawn from tiles. Selective mode: only once the M103 crop could not hold this
    /// draw without sliding, growing again after m106t::GROWS crops, or falling back to the whole (downscaled) image;
    /// then its crop texture is released (earlier draws of this frame may use it: freed after end_frame) and every
    /// later draw uses tiles. Otherwise the M103 path below decides exactly as in M105.
    fn m106_use_tiles(&mut self, g: &GxBitmap, d: &ShapeDraw, tm: &[f32; 6], wrap: u8) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if !m106t::SELECTIVE.load(Relaxed) || g.m94.m106_tiled.get() {
            return true;
        }
        let want = g.m94.m103_want.get();
        if want[2] == 0 || !m103s::crop_on() || !m103s::big_on() {
            return false;
        }
        let Some(fp) = Self::m103_footprint(d, tm, g.width, g.height, wrap) else { return false };
        let Some(why) = Self::m106_decide(want, fp, g.width, g.height, g.m94.m103_grows.get()) else { return false };
        if g.m94.m128_pin.get() {
            return false; // Mission 128 (J): the texture is the pixels
        }
        g.m94.m106_tiled.set(true);
        m106t::SWITCHED[why].fetch_add(1, Relaxed);
        if !g.m94.evicted.get() && !g.tex.borrow().buf.0.is_stand_in() {
            let old = std::mem::replace(&mut g.tex_mut().buf, DmaBuf(AlignedBuf::stand_in(), true, 0));
            self.m103_retired.push(old);
            g.m94.evicted.set(true);
            g.m94.m107_crop.set(true); // Mission 107: rebuild reason
        }
        true
    }

    /// Mission 106: should a big image whose one M103 crop `want` cannot hold footprint `fp` switch to tiles? Some(reason:
    /// 0 the crop would slide, 1 the crop would grow again after `m106t::GROWS` crops, 2 it would fall back to the whole
    /// (downscaled) image), None = keep the M103 crop. Pure (no counters): unit-tested.
    fn m106_decide(want: [u32; 4], fp: [u32; 4], w: u32, h: u32, grows: u8) -> Option<usize> {
        let whole = [0, 0, w, h];
        if want[2] == 0 || Self::m103_contains(want, fp) || fp == whole {
            return None;
        }
        let nw = Self::m103_next_want_n(want, fp, w, h, false);
        let why = if nw == whole { 2 } else if !Self::m103_contains(nw, want) { 0 }
            else if grows.saturating_add(1) >= m106t::GROWS { 1 } else { return None };
        Self::m104_tile_rect(fp, w, h)?;
        Some(why)
    }

    /// Mission 104: grid-aligned tile rectangle of a w x h image that holds footprint `fp`: the TILE-grid cells covering
    /// fp in both dimensions (clipped to the image). None when it would exceed MAX_TEX_DIM.
    fn m104_tile_rect(fp: [u32; 4], w: u32, h: u32) -> Option<[u32; 4]> {
        let t = m104s::TILE;
        let span = |a: u32, n: u32, full: u32| -> Option<(u32, u32)> {
            let a0 = a / t * t;
            let a1 = (a + n).div_ceil(t).saturating_mul(t).min(full);
            (a1 > a0 && a1 - a0 <= MAX_TEX_DIM).then_some((a0, a1 - a0))
        };
        let (x0, cw) = span(fp[0], fp[2], w)?;
        let (y0, ch) = span(fp[1], fp[3], h)?;
        Some([x0, y0, cw, ch])
    }

    /// Mission 104: the tile of big bitmap `g` that holds footprint `fp` (built from the row source when missing):
    /// (texture pointer, texture w, h, tile rectangle). None = not possible (the caller uses the M103 path).
    fn m104_tile(&mut self, g: &GxBitmap, fp: [u32; 4]) -> Option<(*const u8, u32, u32, [u32; 4])> {
        let now = self.stats.frames;
        {
            let mut tiles = g.m94.m104_tiles.borrow_mut();
            if let Some(t) = tiles.iter_mut().filter(|t| Self::m103_contains(t.rect, fp)).min_by_key(|t| t.rect[2] as u64 * t.rect[3] as u64) {
                t.last = now;
                m104s::add(m104s::DRAWS, 1);
                return Some((t.tex.buf.0.as_ptr(), t.tex.w, t.tex.h, t.rect));
            }
        }
        let rect = Self::m104_tile_rect(fp, g.width, g.height)?;
        let rows = g.m94.rows.borrow().as_ref().and_then(|f| f());
        let Some(mut rows) = rows else { return None };
        if (rows.width(), rows.height()) != (g.width, g.height) {
            return None;
        }
        // drop the least recently drawn tile first when the bitmap is at its bound (never one drawn in this frame)
        {
            let mut tiles = g.m94.m104_tiles.borrow_mut();
            if tiles.len() >= m104s::MAX_TILES {
                if let Some(i) = (0..tiles.len()).filter(|&i| tiles[i].last < now).min_by_key(|&i| (tiles[i].last, i)) {
                    let t = tiles.swap_remove(i);
                    let b = t.tex.buf.0.capacity() as u64;
                    // GX may still read it in this frame's display list: freed after end_frame
                    self.m103_retired.push(t.tex.buf);
                    m104s::add(m104s::DROPPED, 1);
                    m104s::sub(m104s::LIVE_KIB, b / 1024);
                } else {
                    return None;
                }
            }
        }
        let t0 = std::time::Instant::now();
        let tex = match self.m103_tex_crop_from_rows(&mut *rows, rect) {
            Ok(t) => t,
            Err(_) => {
                m104s::add(m104s::BUILD_FAILED, 1);
                return None;
            }
        };
        let us = t0.elapsed().as_micros() as u64;
        m104s::add(m104s::BUILDS, 1);
        m104s::add(m104s::BUILD_US, us);
        m104s::C[m104s::BUILD_WORST_US].fetch_max(us.min(u32::MAX as u64) as u32, std::sync::atomic::Ordering::Relaxed);
        m104s::add(m104s::LIVE_KIB, tex.buf.0.capacity() as u64 / 1024);
        let r = (tex.buf.0.as_ptr(), tex.w, tex.h, rect);
        g.m94.m104_tiles.borrow_mut().push(M104Tile { rect, tex, last: now });
        m104s::add(m104s::DRAWS, 1);
        Some(r)
    }

    /// Mission 104: residency: release big-bitmap tiles not drawn for `min_idle` frames (least recently drawn first),
    /// up to `want` bytes. Only between frames with empty GX keep lists (caller's check). Rebuilt exactly when drawn.
    fn m104_release_tiles(&mut self, want: u64, min_idle: u64) -> (u32, u64) {
        if !m104s::tiles_on() {
            return (0, 0);
        }
        let now = self.stats.frames;
        let mut c: Vec<(u64, usize, usize)> = Vec::new();
        let live: Vec<Arc<dyn BitmapHandleImpl>> = self.m94_bitmaps.iter().filter_map(|w| w.upgrade()).collect();
        for (bi, a) in live.iter().enumerate() {
            if let Some(g) = (&**a as &dyn Any).downcast_ref::<GxBitmap>() {
                for (ti, t) in g.m94.m104_tiles.borrow().iter().enumerate() {
                    if now.saturating_sub(t.last) >= min_idle {
                        c.push((t.last, bi, ti));
                    }
                }
            }
        }
        if c.is_empty() {
            return (0, 0);
        }
        c.sort_unstable();
        let (mut n, mut freed) = (0u32, 0u64);
        let mut gone: Vec<(usize, usize)> = Vec::new();
        for &(_, bi, ti) in &c {
            if freed >= want {
                break;
            }
            let g = (&*live[bi] as &dyn Any).downcast_ref::<GxBitmap>().unwrap();
            freed += g.m94.m104_tiles.borrow()[ti].tex.buf.0.capacity() as u64;
            gone.push((bi, ti));
            n += 1;
        }
        // remove highest indices first so earlier indices stay valid
        gone.sort_unstable_by(|a, b| b.cmp(a));
        for (bi, ti) in gone {
            let g = (&*live[bi] as &dyn Any).downcast_ref::<GxBitmap>().unwrap();
            let t = g.m94.m104_tiles.borrow_mut().swap_remove(ti);
            m104s::sub(m104s::LIVE_KIB, t.tex.buf.0.capacity() as u64 / 1024);
            drop(t);
        }
        m104s::add(m104s::RELEASED, n as u64);
        m104s::add(m104s::RELEASED_KIB, freed / 1024);
        (n, freed)
    }

    /// Mission 103: device rectangle [x0, y0, x1, y1] (frame buffer pixels) of a shape's vertices under `m`, or None when
    /// a box is missing or cannot be trusted (non-finite or huge terms).
    fn m103_rect(&self, draws: &Pieces<ShapeDraw>, m: &[f32; 6]) -> Option<[f32; 4]> {
        let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
        for d in draws {
            if d.nverts == 0 {
                continue;
            }
            let ob = d.obj_bounds()?; // Mission 144 (F2)
            for (x, y) in [(ob[0], ob[1]), (ob[2], ob[1]), (ob[0], ob[3]), (ob[2], ob[3])] {
                let (sx, sy) = (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
                if !sx.is_finite() || !sy.is_finite() || sx.abs() > 1.0e5 || sy.abs() > 1.0e5 {
                    return None;
                }
                b = [b[0].min(sx), b[1].min(sy), b[2].max(sx), b[3].max(sy)];
            }
        }
        if b[0] > b[2] {
            return None;
        }
        let (xs, left) = (self.dev.pixel_scale_x(), self.dev.view_left());
        Some([(b[0] - left) * xs, b[1], (b[2] - left) * xs, b[3]])
    }

    /// Mission 103: 0 = may change pixels (draw it); 1 = alpha 0 everywhere under the final colour transform (alpha
    /// multiplier 0, every addition <= 0) with normal blending throughout the blend stack; 2 = all vertices outside the
    /// frame buffer by more than device::AA_CULL_PAD pixels while drawing to it (not into an offscreen/RTT target).
    fn m103_invisible(&self, draws: &Pieces<ShapeDraw>, t: &Transform, m: &[f32; 6]) -> u8 {
        // Two-pass hardware anti-aliasing: not exact (the AA passes' output changed by up to 5/255 in 2 of 124 files
        // when invisible shapes were left out), so nothing is culled there.
        if self.aa_pass.is_some() {
            return 0;
        }
        let ct = &t.color_transform;
        if ct.a_multiply == swf::Fixed8::ZERO && ct.a_add <= 0 && ct.r_add <= 0 && ct.g_add <= 0 && ct.b_add <= 0
            && self.blend_stack.iter().all(|&b| b == blend::NORMAL)
        {
            return 1;
        }
        if self.offscreen.is_some() || self.m60_rtt || self.dev.display_frame().is_some() {
            return 0;
        }
        let Some(r) = self.m103_rect(draws, m) else { return 0 };
        let (dw, dh) = self.dev.dims();
        let (w, h) = (dw as f32 * self.dev.pixel_scale_x(), dh as f32);
        let pad = device::AA_CULL_PAD as f32;
        if r[2] + pad < 0.0 || r[0] - pad > w || r[3] + pad < 0.0 || r[1] - pad > h {
            return 2;
        }
        0
    }

    /// Mission 95: a texture or decoder could not get `need` bytes: release textures idle >= 30 frames (the M94
    /// hard-pressure rule), then, if that was not enough, textures not drawn in the last 2 frames. m94_reclaim only
    /// acts when no GX command can still read them (keep lists empty) and backs off textures that keep coming back.
    fn m95_recover(&mut self, need: usize) -> usize {
        m95d::add(m95d::RECLAIM_CALLS, 1);
        // Mission 138 (A): a refused texture block first gets the cheapest adjacent run of idle textures that makes ONE
        // block of its size (the caller retries the allocation); the passes below run only when that freed nothing.
        if m138w::on() {
            self.m110_pressure_drain();
            m138w::RECOVER_TRIED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if let Some((lo, hi, _)) = self.m138_window(need, 2) {
                self.m138_range = Some((lo, hi));
                let (n, freed) = self.m102_reclaim_mode(hi as u64 - lo as u64, 2, u32::MAX, false, true);
                self.m138_range = None;
                if n > 0 {
                    m138w::RECOVER_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    m138w::RECOVER_KIB.fetch_add((freed >> 10) as u32, std::sync::atomic::Ordering::Relaxed);
                    m95d::add(m95d::RECLAIM_TEX, n as u64);
                    m95d::add(m95d::RECLAIM_KIB, freed / 1024);
                    return freed as usize;
                }
            }
        }
        let want = need as u64 + need as u64 / 2;
        let (n1, f1) = self.m94_reclaim(want, 30);
        let (n2, f2) = if f1 < want { self.m94_reclaim(want - f1, 2) } else { (0, 0) };
        m95d::add(m95d::RECLAIM_TEX, (n1 + n2) as u64);
        m95d::add(m95d::RECLAIM_KIB, (f1 + f2) / 1024);
        (f1 + f2) as usize
    }

    /// Mission 99: m94_bitmap_resident with the failure gate (see m99g): probe before decoding, back off after failures.
    fn m94_bitmap_resident(&mut self, h: &BitmapHandle) -> bool {
        use std::sync::atomic::Ordering::Relaxed as R;
        if self.m94_bitmap_resident_once(h) {
            return true;
        }
        // Mission 134 (B1): refused or failed: make room in this frame and try once more (see m134r).
        let Some(g) = as_gx_bitmap(h) else { return false };
        if !m134r::ON.load(R) || !m94r::ON.load(R) || !g.m94.evicted.get() || g.m94.src.borrow().is_none() {
            return false;
        }
        let (fw, fh, _) = texels::m97_fit(g.width, g.height);
        let cw = g.m94.m103_want.get();
        let tex = if m103s::crop_on() && cw[2] != 0 && cw != [0, 0, g.width, g.height] { texels::tiled_size(cw[2], cw[3]) } else { texels::tiled_size(fw, fh) } as u64;
        let rgba = if g.m94.rows.borrow().is_some() { 0 } else { g.width as u64 * g.height as u64 * 4 };
        // The probe needs tex + decode buffer + headroom contiguous; the M102 margin gate needs the last reading to
        // cover tex + floor + margin: release only what is missing for either (b2 released ~11 textures per rescue).
        let (probe, margin) = if m102s::on() {
            let av = m102s::AVAIL_KIB.load(R);
            let gate = if av == u32::MAX { 0 } else { ((tex >> 10) + m102s::FLOOR_KIB.load(R) as u64 + m102s::MARGIN_KIB as u64).saturating_sub(av as u64) << 10 };
            (tex + rgba + m102s::HEADROOM.load(R) as u64, gate)
        } else {
            (tex + rgba, 0)
        };
        m134r::ASKED.fetch_add(1, R);
        // Mission 138 (A): first the cheapest adjacent run that makes ONE block for the texture (+ the probe's headroom)
        if m138w::on() && margin == 0 {
            let need = tex + if m102s::on() { m102s::HEADROOM.load(R) as u64 } else { 0 };
            if self.m138_window_rescue(h, need) {
                m134r::RESCUED.fetch_add(1, R);
                return true;
            }
        }
        let (_, freed) = self.m134_room(probe.max(margin));
        if freed < tex {
            m134r::STILL_REFUSED.fetch_add(1, R);
            return false;
        }
        // the gates read the last obtainable-memory reading: what was just released is obtainable too
        let _ = m102s::AVAIL_KIB.fetch_update(R, R, |a| Some(if a == u32::MAX { a } else { a.saturating_add((freed >> 10) as u32) }));
        let ok = self.m94_bitmap_resident_once(h);
        if ok { m134r::RESCUED.fetch_add(1, R); } else { m134r::STILL_REFUSED.fetch_add(1, R); }
        ok
    }

    /// Mission 138 (A): the cheapest address range of free blocks + idle reconstructible textures (same eligibility as
    /// the critical pass with `min_idle`) spanning `need` contiguous bytes in the allocator's GX region (see m138w).
    fn m138_window(&mut self, need: usize, min_idle: u64) -> Option<(usize, usize, u64)> {
        let f = crate::device::M138_SPANS.get()?;
        let mut spans = [(0usize, 0usize); m138w::SPANS];
        let n = f(&mut spans);
        // Mission 147 (C2): a region with no free block at all (packed with textures) can still give a window of
        // adjacent idle textures; M138 gave up here, so exactly the fullest region never got one (m147-off.txt = M138)
        if n == 0 && !m147g::WIN_FULL.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let mut segs = std::mem::take(&mut self.m138_segs);
        segs.clear();
        if segs.try_reserve(n + self.m94_bitmaps.len() + self.grad_cache.len()).is_err() {
            self.m138_segs = segs;
            return None;
        }
        segs.extend(spans[..n].iter().map(|&(a, z)| (a, z, 0u64)));
        let now = self.stats.frames;
        let wide = m103s::on();
        let due = |last: u64, rebuilds: u32| (wide || rebuilds >= 1) && now.saturating_sub(last) >= min_idle;
        let hot = |gap: u32, idle: u64| gap != 0 && idle < 2 * gap as u64;
        for (wk, ..) in self.grad_cache.values() {
            let Some(s) = wk.upgrade() else { continue };
            let b = s.tex.borrow();
            let Some(t) = b.as_ref() else { continue };
            if Rc::strong_count(t) == 1 && due(s.last.get(), s.rebuilds.get()) {
                let idle = now.saturating_sub(s.last.get());
                let z = t.buf.0.capacity();
                segs.push((t.buf.0.as_ptr() as usize, z, m138w::cost(z, idle, hot(s.m136_gap.get(), idle))));
            }
        }
        for w in &self.m94_bitmaps {
            let Some(a) = w.upgrade() else { continue };
            let Some(g) = (&*a as &dyn Any).downcast_ref::<GxBitmap>() else { continue };
            let tb = g.tex.borrow();
            if !g.m94.evicted.get() && g.m94.src.borrow().is_some() && g.backing.borrow().is_none() && g.cache_live.is_none()
                && g.pool.is_none() && !tb.buf.0.is_stand_in() && due(g.m94.last.get(), g.m94.rebuilds.get())
            {
                let idle = now.saturating_sub(g.m94.last.get());
                let z = tb.buf.0.capacity();
                segs.push((tb.buf.0.as_ptr() as usize, z, m138w::cost(z, idle, hot(g.m94.m136_gap.get(), idle))));
            }
        }
        segs.sort_unstable_by_key(|s| s.0);
        let r = m138w::pick(&segs, need);
        segs.clear();
        self.m138_segs = segs;
        r
    }

    /// Mission 138 (A): a shape with ONE refused buffer: the cheapest adjacent run for it (window eviction). True = freed.
    fn m138_shape_window(&mut self, s: &GxShape) -> bool {
        use std::sync::atomic::Ordering::Relaxed as R;
        if !m138w::on() || s.m134_short.get() != 1 || s.m138_max.get() == 0 {
            return false;
        }
        self.m110_pressure_drain();
        m138w::SHAPE_TRIED.fetch_add(1, R);
        let Some((lo, hi, _)) = self.m138_window(s.m138_max.get() as usize, 1) else { return false };
        self.m134_in_frame = true;
        self.m138_range = Some((lo, hi));
        let (n, freed) = self.m102_reclaim_mode(hi as u64 - lo as u64, 1, u32::MAX, false, true);
        self.m138_range = None;
        self.m134_in_frame = false;
        if n > 0 {
            m138w::SHAPE_RUNS.fetch_add(1, R);
            m138w::SHAPE_KIB.fetch_add((freed >> 10) as u32, R);
        }
        n > 0
    }

    /// Mission 138 (A): free the cheapest adjacent run for one contiguous block of `need` bytes, then rebuild `h` once.
    fn m138_window_rescue(&mut self, h: &BitmapHandle, need: u64) -> bool {
        use std::sync::atomic::Ordering::Relaxed as R;
        m138w::TRIED.fetch_add(1, R);
        self.m110_pressure_drain();
        let Some((lo, hi, _)) = self.m138_window(need as usize, 1) else {
            m138w::NO_WINDOW.fetch_add(1, R);
            return false;
        };
        m138w::FOUND.fetch_add(1, R);
        self.m134_in_frame = true;
        self.m138_range = Some((lo, hi));
        let (n, freed) = self.m102_reclaim_mode(hi as u64 - lo as u64, 1, u32::MAX, false, true);
        self.m138_range = None;
        self.m134_in_frame = false;
        m138w::EVICTED.fetch_add(n, R);
        m138w::EVICTED_KIB.fetch_add((freed >> 10) as u32, R);
        let _ = m102s::AVAIL_KIB.fetch_update(R, R, |a| Some(if a == u32::MAX { a } else { a.saturating_add((freed >> 10) as u32) }));
        let ok = n > 0 && self.m94_bitmap_resident_once(h);
        (if ok { &m138w::RESCUED } else { &m138w::STILL_REFUSED }).fetch_add(1, R);
        ok
    }

    /// Mission 134 (B1): release reconstructible textures not drawn in this frame (after the previous frame's GPU work
    /// finished) for `want` bytes. Returns (textures, bytes).
    fn m134_room(&mut self, want: u64) -> (u32, u64) {
        use std::sync::atomic::Ordering::Relaxed as R;
        self.m110_pressure_drain();
        self.m134_in_frame = true;
        // longest idle first: textures drawn in the last frames (an animation cycle) are released only when needed
        let mut r = (0u32, 0u64);
        for idle in [16u64, 2, 1] {
            if r.1 >= want {
                break;
            }
            let q = self.m102_reclaim_mode(want - r.1, idle, u32::MAX, false, true);
            r = (r.0 + q.0, r.1 + q.1);
        }
        self.m134_in_frame = false;
        m134r::PASSES.fetch_add(1, R);
        m134r::EVICTED.fetch_add(r.0, R);
        m134r::EVICTED_KIB.fetch_add((r.1 >> 10) as u32, R);
        r
    }

    /// Mission 147 (B1): may this shape's due retry run now? (see m147g). A held retry is counted once and looked at
    /// again HOLD_RECHECK frames later (`Cell` updates: called from the `&self` residency check).
    fn m147_retry_ready(&self, s: &GxShape) -> bool {
        use std::sync::atomic::Ordering::Relaxed as R;
        if !m147g::on() || s.m134_tries.get() < m147g::FREE_TRIES {
            return true;
        }
        let need_kib = ((s.m134_need.get() as u64) >> 10).max(64);
        let freed_kib = crate::device::M99_FREED_KIB.load(R).wrapping_sub(s.m147_freed.get()) as u64;
        let av = m102s::AVAIL_KIB.load(R);
        let fits = av != u32::MAX && (av as u64) >= need_kib + ((m102s::HEADROOM.load(R) as u64) >> 10);
        let waited = self.stats.frames >= s.m147_last.get().saturating_add(m147g::MAX_WAIT);
        if freed_kib >= need_kib || fits || waited {
            return true;
        }
        m147g::HELD.fetch_add(1, R);
        s.m134_retry.set(self.stats.frames + m147g::HOLD_RECHECK);
        false
    }

    fn m94_bitmap_resident_once(&mut self, h: &BitmapHandle) -> bool {
        use std::sync::atomic::Ordering::Relaxed as R;
        let Some(g) = as_gx_bitmap(h) else { return false };
        if !g.m94.evicted.get() {
            return true;
        }
        let on = m99g::ON.load(R);
        let (fw, fh, _) = texels::m97_fit(g.width, g.height);
        // Mission 103: a crop texture needs only its rectangle
        let cw = g.m94.m103_want.get();
        let tex = if m103s::crop_on() && cw[2] != 0 && cw != [0, 0, g.width, g.height] { texels::tiled_size(cw[2], cw[3]) } else { texels::tiled_size(fw, fh) };
        let m103 = m103s::on() && m102s::on();
        if on && m103 && g.m94.m99_fails.get() > 0 {
            // Mission 103: after a failure, nothing new is tried until texture memory was freed (at least this texture's
            // size since the failure) or the obtainable memory reading grew to fit it; at most RETRY_MAX_FRAMES apart.
            let freed = crate::device::M99_FREED_KIB.load(R).wrapping_sub(g.m94.m99_freed.get()) as u64 * 1024;
            let av = m102s::AVAIL_KIB.load(R);
            let fits = av != u32::MAX && (av as u64) << 10 >= tex as u64 + (m102s::HEADROOM.load(R) as u64);
            let waited = self.stats.frames >= g.m94.m99_retry.get().saturating_add(m103s::RETRY_MAX_FRAMES);
            if freed < tex as u64 && !fits && !waited {
                m99g::add(m99g::SKIPPED, 1);
                m103s::add(m103s::GATE_RETRY, 1);
                return false;
            }
            m99g::add(m99g::RETRY_FREED, 1);
        } else if on && g.m94.m99_fails.get() > 0 && self.stats.frames < g.m94.m99_retry.get() {
            let freed = crate::device::M99_FREED_KIB.load(R).wrapping_sub(g.m94.m99_freed.get()) as u64 * 1024;
            if freed < tex as u64 {
                m99g::add(m99g::SKIPPED, 1);
                return false;
            }
            m99g::add(m99g::RETRY_FREED, 1);
        }
        if m103 {
            // Mission 103: no probe allocation when the last obtainable-memory reading (plus texture memory freed since)
            // cannot hold the texture: the attempt could only fail, and every failed large request churns the heap.
            let av = m102s::AVAIL_KIB.load(R);
            if av != u32::MAX {
                let since = crate::device::M99_FREED_KIB.load(R).wrapping_sub(m103s::AVAIL_FREED_BASE.load(R));
                if ((av as u64 + since as u64) << 10) < tex as u64 {
                    m103s::add(m103s::GATE_AVAIL, 1);
                    m102s::add(m102s::HEADROOM_REFUSED, 1);
                    let _ = m102s::DEMAND.fetch_update(R, R, |d| Some(d.saturating_add(tex.min(u32::MAX as usize) as u32)));
                    let n = g.m94.m99_fails.get().saturating_add(1);
                    g.m94.m99_fails.set(n);
                    g.m94.m99_retry.set(self.stats.frames + (1u64 << n.min(6)));
                    g.m94.m99_freed.set(crate::device::M99_FREED_KIB.load(R));
                    return false;
                }
            }
        }
        let t0 = std::time::Instant::now();
        let m102 = m102s::on();
        let head = if m102 { m102s::HEADROOM.load(R) } else { 0 };
        // Mission 102: a texture rebuilt after an eviction must leave FLOOR + MARGIN obtainable (hysteresis with the
        // critical pass); first builds of deferred SWF bitmaps are not held back.
        let tex_kib = (tex >> 10) as u32 + 1;
        let margin_ok = !m102 || g.m94.m102_deferred.get() || {
            let av = m102s::AVAIL_KIB.load(R);
            av == u32::MAX || av >= tex_kib.saturating_add(m102s::FLOOR_KIB.load(R)).saturating_add(m102s::MARGIN_KIB)
        };
        if !margin_ok {
            m102s::add(m102s::CRIT_GATE, 1);
        }
        let probe_ok = margin_ok && (!(on || m102) || {
            let rgba = if g.m94.rows.borrow().is_some() { 0 } else { g.width as usize * g.height as usize * 4 };
            crate::device::m99_probe(tex + head, rgba)
        });
        if !probe_ok && m102 {
            // Mission 102: ask the next safe point to evict idle textures for this one (see m102_demand_pass).
            m102s::add(m102s::HEADROOM_REFUSED, 1);
            let add = (tex + head).min(u32::MAX as usize) as u32;
            let _ = m102s::DEMAND.fetch_update(R, R, |d| Some(d.saturating_add(add)));
        }
        let ok = if probe_ok {
            crate::device::M99_IN_REBUILD.store(true, R);
            m103s::add(m103s::ATTEMPTS, 1);
            let ok = self.m94_bitmap_resident_inner(h);
            crate::device::M99_IN_REBUILD.store(false, R);
            if !ok {
                m103s::add(m103s::ATTEMPT_FAILS, 1);
            }
            // Mission 141 (D1): rebuilds after an eviction (rebuilds > 0 before a successful one = again; a failure counts too)
            if g.m94.rebuilds.get() > ok as u32 || (!ok && g.m94.rebuilds.get() > 0) {
                m141tex::rebuilt(g as *const _ as usize, g.width, g.height, (g.tex.borrow().buf.0.capacity() >> 10) as u32, t0.elapsed().as_micros() as u64, ok);
            }
            #[cfg(not(target_os = "rvl-ios"))]
            if M141_TEXLOG.load(Rlx) {
                eprintln!("TEX {} {} {:p} {}x{} {} us {} reb {} crop {:?}", if ok { "R" } else { "F" }, self.stats.frames, g as *const _, g.width, g.height,
                    g.tex.borrow().buf.0.capacity() >> 10, t0.elapsed().as_micros(), g.m94.rebuilds.get(), g.m94.m103_crop.get());
            }
            ok
        } else {
            m99g::add(m99g::PROBE_REFUSED, 1);
            false
        };
        if ok {
            if m102 {
                let _ = m102s::AVAIL_KIB.fetch_update(R, R, |a| Some(if a == u32::MAX { a } else { a.saturating_sub(tex_kib) }));
            }
            if g.m94.m99_fails.get() > 0 {
                m99g::add(m99g::RECOVERED, 1);
            }
            g.m94.m99_fails.set(0);
            if g.m94.m102_age.replace(false) {
                m102s::add(m102s::REBUILD_AFTER_AGE, 1);
                m102s::add(m102s::REBUILD_AFTER_AGE_US, t0.elapsed().as_micros() as u64);
            }
            if g.m94.m102_deferred.replace(false) {
                m102s::add(m102s::DEFERRED_BUILT, 1);
            }
        } else {
            let n = g.m94.m99_fails.get().saturating_add(1);
            g.m94.m99_fails.set(n);
            g.m94.m99_retry.set(self.stats.frames + (1u64 << n.min(6)));
            g.m94.m99_freed.set(crate::device::M99_FREED_KIB.load(R));
            m99g::add(m99g::FAILS, 1);
            m99g::add(m99g::FAIL_US, t0.elapsed().as_micros() as u64);
        }
        ok
    }

    /// Mission 144 (E3): was the last row source refused for memory? (read and cleared; m144-alphastream-off.txt keeps
    /// the M143 fall-through)
    fn m144_rows_refused() -> bool {
        ruffle_render::utils::WIIFLASH_M144_ALPHA_STREAM.load(Rlx)
            && ruffle_render::utils::WIIFLASH_M144_ROWS_MEM_REFUSED.swap(false, Rlx)
    }

    /// Mission 143 (B2): keeps the exact code of an evicted texture (`old` = its buffer) when that is worth it. Only
    /// textures the CPU wrote (character bitmaps with a decode source, never rendered into by the GPU).
    fn m143_keep_code(g: &GxBitmap, old: &DmaBuf, all: &[std::sync::Weak<dyn BitmapHandleImpl>]) {
        if !crate::m143tex::ON.load(Rlx) || g.m94.m128_gpuw.get() || g.m94.m128_pin.get() || g.m94.src.borrow().is_none() {
            return;
        }
        let (tw, th) = { let t = g.tex.borrow(); (t.w, t.h) };
        let need = texels::tiled_size(tw, th);
        let data = old.0.as_slice();
        if need == 0 || data.len() < need {
            return;
        }
        let t0 = std::time::Instant::now();
        // Mission 144 (G1): the budget follows the obtainable memory (m143tex::budget; fixed 4 MiB when off)
        let budget = crate::m143tex::budget(m144_avail_kib());
        // over the budget: the oldest codes of other bitmaps go first (this bitmap holds none: it was resident)
        let mut room = |bytes: usize| -> bool {
            // Mission 146 (E4): codes of unloaded images go first
            if crate::m143tex::keyed_make_room(bytes, budget) {
                return true;
            }
            let mut olds: Vec<(u32, usize)> = Vec::new();
            if olds.try_reserve_exact(all.len()).is_err() {
                return false;
            }
            for (i, w) in all.iter().enumerate() {
                if let Some(a) = w.upgrade()
                    && let Some(o) = (&*a as &dyn Any).downcast_ref::<GxBitmap>()
                    && let Some(c) = o.m94.m143.borrow().as_ref()
                {
                    olds.push((c.seq, i));
                }
            }
            olds.sort_unstable();
            for (_, i) in olds {
                if crate::m143tex::LIVE.load(Rlx) + bytes <= budget {
                    break;
                }
                if let Some(a) = all[i].upgrade()
                    && let Some(o) = (&*a as &dyn Any).downcast_ref::<GxBitmap>()
                    && o.m94.m143.borrow_mut().take().is_some()
                {
                    crate::m143tex::add(crate::m143tex::REPLACED, 1);
                }
            }
            crate::m143tex::LIVE.load(Rlx) + bytes <= budget
        };
        *g.m94.m143.borrow_mut() = crate::m143tex::keep(&data[..need], tw, th, g.m94.m103_crop.get(), budget, &mut room);
        crate::m143tex::add(crate::m143tex::ENCODE_US, t0.elapsed().as_micros() as u64);
    }

    /// Mission 143 (B4): the texture rebuilt from the kept code, when the code can serve what the draws want now
    /// (whole texture: any draw of a normal-size image, or a whole draw of a big one; a crop: draws inside it). The
    /// buffer is the final texture; nothing is decoded. True = resident now.
    fn m143_restore(&mut self, g: &GxBitmap, want: [u32; 4], big: bool) -> bool {
        let Some(c) = g.m94.m143.borrow_mut().take() else { return false };
        let whole_want = want == [0, 0, g.width, g.height] || want[2] == 0;
        let usable = if c.crop[2] == 0 { !big || whole_want } else { want[2] != 0 && Self::m103_contains(c.crop, want) };
        if !usable || !crate::m143tex::ON.load(Rlx) {
            crate::m143tex::add(crate::m143tex::UNUSABLE, 1);
            return false;
        }
        let t0 = std::time::Instant::now();
        let need = texels::tiled_size(c.tw, c.th);
        let Some(data) = self.m137_tex_buf(need) else {
            crate::m143tex::add(crate::m143tex::RESTORE_REFUSED, 1);
            *g.m94.m143.borrow_mut() = Some(c); // the normal path decides (it needs at least as much)
            return false;
        };
        let mut t = TexImage { w: c.tw, h: c.th, data };
        if !crate::m143tex::decode(&c.code, &mut t.data.as_mut_slice()[..need]) {
            crate::m143tex::add(crate::m143tex::UNUSABLE, 1);
            return false;
        }
        #[cfg(not(target_os = "rvl-ios"))]
        if c.keyed && crate::m143tex::VERIFY.load(Rlx) && !big {
            // Mission 146 (E4): a code from another load must equal what this bitmap's own source builds
            let rows = g.m94.rows.borrow().as_ref().and_then(|f| f());
            if let Some(mut rows) = rows {
                let fresh = if c.crop[2] == 0 { self.m95_tex_from_rows(&mut *rows, false) } else { self.m103_tex_crop_from_rows(&mut *rows, c.crop) };
                if let Ok(f) = fresh {
                    crate::m143tex::kadd(crate::m143tex::K_CHECKED, 1);
                    if (f.w, f.h) != (c.tw, c.th) || f.buf.0.as_slice()[..need] != t.data.as_slice()[..need] {
                        crate::m143tex::kadd(crate::m143tex::K_DIFF, 1);
                    }
                }
            }
        }
        let Some(tex) = self.finish_upload(t) else { return false };
        *g.tex_mut() = tex;
        g.m94.m103_crop.set(c.crop);
        drop(c);
        m136t::rebuilt_bmp(&g.m94, self.stats.frames, g.tex.borrow().buf.0.capacity() as u64);
        g.m94.evicted.set(false);
        g.m94.last.set(self.stats.frames);
        if g.m94.rebuilds.get() > 0 {
            m94r::add(m94r::REBUILD_AGAIN, 1);
        }
        g.m94.rebuilds.set(g.m94.rebuilds.get().saturating_add(1));
        let us = t0.elapsed().as_micros() as u64;
        crate::m143tex::add(crate::m143tex::RESTORED, 1);
        crate::m143tex::add(crate::m143tex::RESTORE_US, us);
        true
    }

    /// Mission 146 (E4): the texture of keyed bitmap `g` from a live bitmap with the same key (an earlier load of the same
    /// SWF content not collected yet): a copy of its resident texture, or the decode of its kept code (the twin keeps
    /// it). Same usability rule as `m143_restore` for the crop the twin's texels hold. True = resident now.
    fn m146_from_twin(&mut self, g: &GxBitmap, want: [u32; 4], big: bool) -> bool {
        let Some(key) = g.m94.m146_key.get() else { return false };
        if !crate::m143tex::KEYED_ON.load(Rlx) || !crate::m143tex::ON.load(Rlx) {
            return false;
        }
        let mut twin: Option<std::sync::Arc<dyn BitmapHandleImpl>> = None;
        for w in &self.m94_bitmaps {
            if let Some(a) = w.upgrade()
                && let Some(o) = (&*a as &dyn Any).downcast_ref::<GxBitmap>()
                && !std::ptr::eq(o, g)
                && o.m94.m146_key.get() == Some(key)
                && (o.m94.m143.borrow().is_some()
                    || (!o.m94.evicted.get() && !o.m94.m102_deferred.get() && !o.m94.m128_gpuw.get() && !o.tex.borrow().buf.0.is_stand_in()))
            {
                twin = Some(a);
                break;
            }
        }
        let Some(a) = twin else { return false };
        let Some(o) = (&*a as &dyn Any).downcast_ref::<GxBitmap>() else { return false };
        let code = o.m94.m143.borrow();
        let (crop, tw, th) = match code.as_ref() {
            Some(c) => (c.crop, c.tw, c.th),
            None => { let t = o.tex.borrow(); (o.m94.m103_crop.get(), t.w, t.h) }
        };
        let whole_want = want == [0, 0, g.width, g.height] || want[2] == 0;
        let usable = if crop[2] == 0 { !big || whole_want } else { want[2] != 0 && Self::m103_contains(crop, want) };
        let need = texels::tiled_size(tw, th);
        if !usable || need == 0 {
            return false;
        }
        let t0 = std::time::Instant::now();
        let Some(data) = self.m137_tex_buf(need) else { return false };
        let mut t = TexImage { w: tw, h: th, data };
        let from_code = match code.as_ref() {
            Some(c) => {
                if !crate::m143tex::decode(&c.code, &mut t.data.as_mut_slice()[..need]) {
                    return false;
                }
                true
            }
            None => {
                let src = o.tex.borrow();
                let s = src.buf.0.as_slice();
                if s.len() < need {
                    return false;
                }
                t.data.as_mut_slice()[..need].copy_from_slice(&s[..need]);
                false
            }
        };
        drop(code);
        drop(a);
        #[cfg(not(target_os = "rvl-ios"))]
        if crate::m143tex::VERIFY.load(Rlx) && !big {
            let rows = g.m94.rows.borrow().as_ref().and_then(|f| f());
            if let Some(mut rows) = rows {
                let fresh = if crop[2] == 0 { self.m95_tex_from_rows(&mut *rows, false) } else { self.m103_tex_crop_from_rows(&mut *rows, crop) };
                if let Ok(f) = fresh {
                    crate::m143tex::kadd(crate::m143tex::K_CHECKED, 1);
                    if (f.w, f.h) != (tw, th) || f.buf.0.as_slice()[..need] != t.data.as_slice()[..need] {
                        crate::m143tex::kadd(crate::m143tex::K_DIFF, 1);
                    }
                }
            }
        }
        let Some(tex) = self.finish_upload(t) else { return false };
        *g.tex_mut() = tex;
        g.m94.m103_crop.set(crop);
        g.m94.evicted.set(false);
        g.m94.last.set(self.stats.frames);
        g.m94.rebuilds.set(g.m94.rebuilds.get().saturating_add(1));
        crate::m143tex::kadd(if from_code { crate::m143tex::K_TWIN_CODE } else { crate::m143tex::K_TWIN_TEX }, 1);
        crate::m143tex::add(crate::m143tex::RESTORE_US, t0.elapsed().as_micros() as u64);
        true
    }

    /// Mission 147 (C2): a movie load needs ONE block of `need` bytes (its decompressed body): free the cheapest adjacent
    /// run of free space + idle reconstructible textures (not drawn in the last frame) spanning it in the allocator's GX
    /// region (M138 window; large refused blocks are held there), else release idle textures for `need` bytes (M134 room:
    /// lets newlib's neighbours coalesce). Safe point only. Returns (textures released, bytes freed, window found).
    pub fn m147_make_contiguous(&mut self, need: usize) -> (u32, u64, bool) {
        self.m110_sync();
        self.m110_pressure_drain();
        if let Some((lo, hi, _)) = self.m138_window(need, 1) {
            self.m134_in_frame = true;
            self.m138_range = Some((lo, hi));
            let (n, freed) = self.m102_reclaim_mode(hi as u64 - lo as u64, 1, u32::MAX, false, true);
            self.m138_range = None;
            self.m134_in_frame = false;
            if n > 0 {
                return (n, freed, true);
            }
        }
        let (n, freed) = self.m134_room(need as u64);
        (n, freed, false)
    }

    /// Mission 143 (B3): hard memory pressure: every kept texture code is freed. Returns the bytes freed.
    pub fn m143_release_codes(&mut self) -> usize {
        let before = crate::m143tex::LIVE.load(Rlx);
        crate::m143tex::keyed_clear(); // Mission 146 (E4)
        for w in &self.m94_bitmaps {
            if let Some(a) = w.upgrade()
                && let Some(g) = (&*a as &dyn Any).downcast_ref::<GxBitmap>()
                && g.m94.m143.borrow_mut().take().is_some()
            {
                crate::m143tex::add(crate::m143tex::RELEASED, 1);
            }
        }
        before.saturating_sub(crate::m143tex::LIVE.load(Rlx))
    }

    fn m94_bitmap_resident_inner(&mut self, h: &BitmapHandle) -> bool {
        let Some(g) = as_gx_bitmap(h) else { return false };
        let t0 = std::time::Instant::now();
        // Mission 107 (O4a): why this texture is being built (for the slowest-rebuild record)
        let m107_why = if g.m94.m102_deferred.get() || g.m94.rebuilds.get() == 0 { m107rb::FIRST }
            else if g.m94.m107_crop.replace(false) { m107rb::CROP }
            else if g.m94.m102_age.get() { m107rb::AGE } else { m107rb::EVICTED };
        // Mission 103: a crop texture (only the texels the draws seen so far can sample).
        let want = g.m94.m103_want.get();
        let big = g.width > MAX_TEX_DIM || g.height > MAX_TEX_DIM;
        // Mission 143 (B4): from the kept exact code first (no decode)
        if g.m94.m143.borrow().is_some() && self.m143_restore(g, want, big) {
            return true;
        }
        // Mission 146 (E4): the same image of an earlier load that is still alive (not collected yet)
        if g.m94.m146_key.get().is_some() && self.m146_from_twin(g, want, big) {
            return true;
        }
        if m103s::crop_on() && want[2] != 0 && (!big || m103s::big_on()) {
            // Mission 137 (C1): the texture first. 1.36 decoded the whole JPEG (planes, alpha) and only then asked for
            // the texture: a refusal (counted as a "row" failure) threw the decode away, and the texture had to find
            // its block in a heap the decode had just split. Refused here = the same outcome without the decode.
            if ruffle_render::utils::WIIFLASH_M137_PRETEX.load(Rlx) && g.m94.rows.borrow().is_some() {
                let whole = want == [0, 0, g.width, g.height];
                let need = if whole && big {
                    let (nw, nh, _) = texels::m97_fit(g.width, g.height);
                    texels::tiled_size(nw, nh)
                } else if whole {
                    texels::tiled_size(g.width, g.height)
                } else {
                    texels::tiled_size(want[2], want[3])
                };
                match AlignedBuf::new(need) {
                    Some(b) => self.m137_pre = Some(b),
                    None => {
                        self.stats.alloc_failures += 1;
                        ruffle_render::utils::m137_stats::PRETEX_REFUSED.fetch_add(1, Rlx);
                        m94r::add(m94r::REBUILD_FAIL, 1);
                        m102s::add(m102s::FAIL_ROWS, 1);
                        return false;
                    }
                }
            }
            ruffle_render::utils::WIIFLASH_M144_ROWS_MEM_REFUSED.store(false, Rlx);
            let rows = g.m94.rows.borrow().as_ref().and_then(|f| f());
            // Mission 144 (E3): the row source was refused for memory (alpha plane / zlib state / row buffers): this
            // rebuild fails and is tried again later (after pressure recovery); the paths below need more memory
            if rows.is_none() && Self::m144_rows_refused() {
                self.m137_pre = None;
                self.stats.alloc_failures += 1;
                m94r::add(m94r::REBUILD_FAIL, 1);
                m102s::add(m102s::FAIL_ROWS, 1);
                return false;
            }
            if let Some(mut rows) = rows && (rows.width(), rows.height()) == (g.width, g.height) {
                let whole = want == [0, 0, g.width, g.height];
                let r = if whole && big {
                    self.m97_tex_downscaled_from_rows(&mut *rows, false)
                } else if whole {
                    self.m95_tex_from_rows(&mut *rows, false)
                } else {
                    let r = self.m103_tex_crop_from_rows(&mut *rows, want);
                    if big && r.is_ok() {
                        m103s::add(m103s::CROP_BIG, 1);
                    }
                    r
                };
                match r {
                    Ok(tex) => {
                        *g.tex_mut() = tex;
                        // Mission 134 (B2): the visible box, measured once on a whole full-resolution texture
                        if whole && !big && m134b::ON.load(std::sync::atomic::Ordering::Relaxed) && g.m94.m134_bbox.get()[2] == 0 {
                            use std::sync::atomic::Ordering::Relaxed as R;
                            let t = g.tex.borrow();
                            if t.w == g.width && t.h == g.height {
                                let b = m134b::alpha_bbox(t.buf.0.as_slice(), g.width, g.height).unwrap_or([0, 0, 1, 1]);
                                g.m94.m134_bbox.set(b);
                                m134b::MEASURED.fetch_add(1, R);
                                let full = texels::tiled_size(g.width, g.height) as u64;
                                let part = texels::tiled_size(b[2], b[3]) as u64;
                                if part < full {
                                    m134b::SMALLER.fetch_add(1, R);
                                    m134b::SAVED_KIB.fetch_add(((full - part) >> 10) as u32, R);
                                }
                            }
                        }
                        g.m94.m103_crop.set(if whole { [0; 4] } else { want });
                        m136t::rebuilt_bmp(&g.m94, self.stats.frames, g.tex.borrow().buf.0.capacity() as u64);
                        g.m94.evicted.set(false);
                        g.m94.last.set(self.stats.frames);
                        if g.m94.rebuilds.get() > 0 {
                            m94r::add(m94r::REBUILD_AGAIN, 1);
                        }
                        g.m94.rebuilds.set(g.m94.rebuilds.get().saturating_add(1));
                        m94r::add(m94r::REBUILD_BMP, 1);
                        m94r::add(m94r::REBUILD_KIB, g.tex.borrow().buf.0.capacity() as u64 / 1024);
                        let us = t0.elapsed().as_micros() as u64;
                        m107rb::note(m107_why, us, g.width, g.height, g.tex.borrow().buf.0.capacity() as u64 / 1024);
                        m94r::add(m94r::REBUILD_US, us);
                        m92_phase::add_us(m92_phase::REBUILD, us);
                        m92_phase::COUNT[m92_phase::REBUILD].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        return true;
                    }
                    Err(Some(_)) => {
                        m94r::add(m94r::REBUILD_FAIL, 1);
                        m102s::add(m102s::FAIL_ROWS, 1);
                        return false;
                    }
                    Err(None) => {} // decoder failed: the paths below decide
                }
            }
        }
        self.m137_pre = None; // Mission 137 (C1): not taken (row source refused): released before the paths below
        // Mission 95: rebuild from rows when the bitmap has a row source (no whole RGBA image at the peak).
        ruffle_render::utils::WIIFLASH_M144_ROWS_MEM_REFUSED.store(false, Rlx);
        let rows = g.m94.rows.borrow().as_ref().and_then(|f| f());
        if rows.is_none() && Self::m144_rows_refused() {
            self.stats.alloc_failures += 1;
            m94r::add(m94r::REBUILD_FAIL, 1);
            m102s::add(m102s::FAIL_ROWS, 1);
            return false;
        }
        if let Some(mut rows) = rows {
            // Only a texture of the image's own size (<= MAX_TEX_DIM, not downscaled): the size register_rows accepts.
            let full = { let t = g.tex.borrow(); (t.w, t.h) == (g.width, g.height) } && g.width <= MAX_TEX_DIM && g.height <= MAX_TEX_DIM;
            // Mission 97: a downscaled texture (larger than MAX_TEX_DIM) is rebuilt from rows with the same box downscale.
            let (fw, fh, _) = texels::m97_fit(g.width, g.height);
            let small = m97b::ON.load(Rlx) && (g.width > MAX_TEX_DIM || g.height > MAX_TEX_DIM)
                && { let t = g.tex.borrow(); (t.w, t.h) == (fw, fh) } && (rows.width(), rows.height()) == (g.width, g.height);
            if small {
                let r = self.m97_tex_downscaled_from_rows(&mut *rows, false);
                if matches!(r, Err(Some(_))) && m102s::on() {
                    // Mission 102: refused for memory: the whole-image decode below needs strictly more (the RGBA
                    // image too), so it is not attempted (M97 tried it and wasted a multi-MB decode per draw).
                    m94r::add(m94r::REBUILD_FAIL, 1);
                    m102s::add(m102s::FAIL_ROWS, 1);
                    return false;
                }
                if let Ok(tex) = r {
                    *g.tex_mut() = tex;
                    m97b::add(m97b::REBUILD, 1);
                    m136t::rebuilt_bmp(&g.m94, self.stats.frames, g.tex.borrow().buf.0.capacity() as u64);
                        g.m94.evicted.set(false);
                    g.m94.last.set(self.stats.frames);
                    if g.m94.rebuilds.get() > 0 {
                        m94r::add(m94r::REBUILD_AGAIN, 1);
                    }
                    g.m94.rebuilds.set(g.m94.rebuilds.get().saturating_add(1));
                    m94r::add(m94r::REBUILD_BMP, 1);
                    m94r::add(m94r::REBUILD_KIB, g.tex.borrow().buf.0.capacity() as u64 / 1024);
                    let us = t0.elapsed().as_micros() as u64;
                    m107rb::note(m107_why, us, g.width, g.height, g.tex.borrow().buf.0.capacity() as u64 / 1024);
                    m94r::add(m94r::REBUILD_US, us);
                    m92_phase::add_us(m92_phase::REBUILD, us);
                    m92_phase::COUNT[m92_phase::REBUILD].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return true;
                }
            } else if full && (rows.width(), rows.height()) == (g.width, g.height) {
                match self.m95_tex_from_rows(&mut *rows, false) {
                    Ok(tex) => {
                        *g.tex_mut() = tex;
                        m95d::add(m95d::REBUILD_ROWS, 1);
                        m136t::rebuilt_bmp(&g.m94, self.stats.frames, g.tex.borrow().buf.0.capacity() as u64);
                        g.m94.evicted.set(false);
                        g.m94.last.set(self.stats.frames);
                        if g.m94.rebuilds.get() > 0 {
                            m94r::add(m94r::REBUILD_AGAIN, 1);
                        }
                        g.m94.rebuilds.set(g.m94.rebuilds.get().saturating_add(1));
                        m94r::add(m94r::REBUILD_BMP, 1);
                        m94r::add(m94r::REBUILD_KIB, g.tex.borrow().buf.0.capacity() as u64 / 1024);
                        let us = t0.elapsed().as_micros() as u64;
                        m107rb::note(m107_why, us, g.width, g.height, g.tex.borrow().buf.0.capacity() as u64 / 1024);
                        m94r::add(m94r::REBUILD_US, us);
                        m92_phase::add_us(m92_phase::REBUILD, us);
                        m92_phase::COUNT[m92_phase::REBUILD].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        return true;
                    }
                    Err(Some(_)) => {
                        m94r::add(m94r::REBUILD_FAIL, 1);
                        m102s::add(m102s::FAIL_ROWS, 1);
                        return false;
                    }
                    Err(None) => {} // the row decoder gave up: the whole-image source below decides
                }
            }
        }
        // Mission 133 (M4): a whole-image decode allocates with plain Vec (the JPEG decoder's planes and output, then the
        // RGBA image): when that much memory is not obtainable, release textures nobody drew in the last frames first,
        // and when it still is not, keep this bitmap out for this frame (rebuilt on a later draw) instead of stopping
        // the game in the decoder (JFC: 501,600 B JPEG output refused with 16 MB of idle menu textures resident).
        if m133d::ON.load(Rlx) && g.m94.src.borrow().is_some() && !self.m133_decode_room(g.width, g.height) {
            m94r::add(m94r::REBUILD_FAIL, 1);
            m102s::add(m102s::FAIL_DECODE, 1);
            return false;
        }
        let decoded = match g.m94.src.borrow().as_ref() {
            Some(f) => f(),
            None => None,
        };
        let Some(decoded) = decoded else {
            m94r::add(m94r::REBUILD_FAIL, 1);
            m102s::add(m102s::FAIL_DECODE, 1);
            return false;
        };
        let reg = (self.stats.bitmaps_registered, self.stats.backing_refused);
        let fresh = self.register_bitmap(decoded);
        (self.stats.bitmaps_registered, self.stats.backing_refused) = reg;
        let Ok(fresh) = fresh else {
            m94r::add(m94r::REBUILD_FAIL, 1);
            m102s::add(m102s::FAIL_REGISTER, 1);
            return false;
        };
        let Some(ng) = as_gx_bitmap(&fresh) else { return false };
        if (ng.width, ng.height) != (g.width, g.height) {
            m94r::add(m94r::REBUILD_FAIL, 1);
            return false;
        }
        std::mem::swap(&mut *g.tex_mut(), &mut *ng.tex_mut());
        drop(fresh); // holds the stand-in now (and any CPU backing the new registration made)
        m136t::rebuilt_bmp(&g.m94, self.stats.frames, g.tex.borrow().buf.0.capacity() as u64);
                        g.m94.evicted.set(false);
        g.m94.last.set(self.stats.frames);
        if g.m94.rebuilds.get() > 0 {
            m94r::add(m94r::REBUILD_AGAIN, 1);
        }
        g.m94.rebuilds.set(g.m94.rebuilds.get().saturating_add(1));
        m94r::add(m94r::REBUILD_BMP, 1);
        m94r::add(m94r::REBUILD_KIB, g.tex.borrow().buf.0.capacity() as u64 / 1024);
        let us = t0.elapsed().as_micros() as u64;
        m107rb::note(m107_why, us, g.width, g.height, g.tex.borrow().buf.0.capacity() as u64 / 1024);
        m94r::add(m94r::REBUILD_US, us);
        m92_phase::add_us(m92_phase::REBUILD, us);
        m92_phase::COUNT[m92_phase::REBUILD].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        true
    }

    /// Mission 133 (M4): can a whole-image decode of w x h get its working memory? Two probes of w*h*4 bytes each (held
    /// together, then freed: the decoder's output + planes, and the RGBA image). On refusal: release textures idle for
    /// at least m133d::MIN_IDLE rendered frames (never one drawn in the current frame), then probe once more.
    fn m133_decode_room(&mut self, w: u32, h: u32) -> bool {
        let need = (w as usize).saturating_mul(h as usize).saturating_mul(4);
        let probe = |n: usize| -> bool {
            let mut a: Vec<u8> = Vec::new();
            let mut b: Vec<u8> = Vec::new();
            a.try_reserve_exact(n).is_ok() && b.try_reserve_exact(n).is_ok()
        };
        if probe(need) {
            return true;
        }
        m133d::REFUSED.fetch_add(1, Rlx);
        // Mission 134 (B1): in a frame the M94 pass refused to run (keep lists non-empty); the in-frame pass may.
        let (n, bytes) = if m134r::ON.load(Rlx) { self.m134_room(2 * need as u64 + (1 << 20)) } else { self.m94_reclaim(2 * need as u64 + (1 << 20), m133d::MIN_IDLE) };
        m133d::EVICTED.fetch_add(n, Rlx);
        m133d::EVICTED_KIB.fetch_add((bytes >> 10) as u32, Rlx);
        let ok = probe(need);
        if !ok {
            m133d::SKIPPED.fetch_add(1, Rlx);
        }
        ok
    }

    /// Mission 102: wrap a new GX bitmap in its handle and remember it (weak) for the residency census.
    fn m102_new(&mut self, g: GxBitmap) -> BitmapHandle {
        let h = BitmapHandle(Arc::new(g));
        if self.m102_all.len() >= 256 && self.m102_all.len().is_power_of_two() {
            self.m102_all.retain(|w| w.strong_count() > 0);
        }
        self.m102_all.push(Arc::downgrade(&h.0));
        h
    }

    /// Mission 102: classify every resident texture (bitmaps and gradients): bytes per reason, using `age` rendered
    /// frames as the idle threshold. `detail` also returns one row per texture (PC reports). No allocation unless
    /// `detail`; bounded by the number of live bitmaps and gradient slots.
    pub fn m102_census(&mut self, age: u64, detail: bool) -> (m102c::Census, Vec<m102c::Row>) {
        let now = self.stats.frames;
        let mut c = m102c::Census::default();
        let mut rows = Vec::new();
        self.m102_all.retain(|w| w.strong_count() > 0);
        for w in &self.m102_all {
            let Some(a) = w.upgrade() else { continue };
            let Some(g) = (&*a as &dyn Any).downcast_ref::<GxBitmap>() else { continue };
            let t = g.tex.borrow();
            let bytes = if t.buf.0.is_stand_in() { 0 } else { t.buf.0.capacity() as u64 };
            let idle = now.saturating_sub(g.m94.last.get());
            let kind = if g.cache_live.is_some() || g.pool.is_some() {
                m102c::K_CACHE
            } else if g.m94.src.borrow().is_some() {
                m102c::K_SWF
            } else {
                m102c::K_OTHER
            };
            let reason = if g.m94.evicted.get() {
                m102c::R_EVICTED
            } else if t.buf.0.is_stand_in() {
                m102c::R_STAND_IN
            } else if kind == m102c::K_CACHE {
                m102c::R_CACHE
            } else if g.backing.borrow().is_some() {
                m102c::R_BACKING
            } else if kind == m102c::K_OTHER {
                m102c::R_NO_SOURCE
            } else if idle < age {
                m102c::R_RECENT
            } else {
                m102c::R_ELIGIBLE
            };
            c.add(reason, bytes);
            if idle >= age && reason != m102c::R_EVICTED {
                c.idle_bytes += bytes;
            }
            if detail {
                rows.push(m102c::Row { kind, w: t.w, h: t.h, bytes, idle, rebuilds: g.m94.rebuilds.get(), reason, strong: Arc::strong_count(&a) as u32 });
            }
        }
        for (wk, ..) in self.grad_cache.values() {
            let Some(sl) = wk.upgrade() else { continue };
            let tex = sl.tex.borrow();
            let idle = now.saturating_sub(sl.last.get());
            let (bytes, reason, tw, th) = match tex.as_ref() {
                None => (0, m102c::R_EVICTED, sl.w, sl.h),
                Some(t) if Rc::strong_count(t) > 1 => (t.buf.0.capacity() as u64, m102c::R_SHARED, t.w, t.h),
                Some(t) if idle < age => (t.buf.0.capacity() as u64, m102c::R_RECENT, t.w, t.h),
                Some(t) => (t.buf.0.capacity() as u64, m102c::R_ELIGIBLE, t.w, t.h),
            };
            c.add(reason, bytes);
            if idle >= age && reason != m102c::R_EVICTED {
                c.idle_bytes += bytes;
            }
            if detail {
                rows.push(m102c::Row { kind: m102c::K_GRAD, w: tw, h: th, bytes, idle, rebuilds: sl.rebuilds.get(), reason, strong: Rc::strong_count(&sl) as u32 });
            }
        }
        (c, rows)
    }

    /// Mission 156 (H1/I1): memory is getting short: gradient textures not drawn in the last frame are dropped, least
    /// recently drawn first, until all of them together take at most `keep` bytes (each is baked again, byte for byte the
    /// same, at its next draw). An animation whose pictures each have their own radial gradient (64 KiB) drew every one of
    /// them within 100 frames, so no idle rule (30, 120, 300 frames) ever applied: the owner's Wii, beta 1.55.2, Super
    /// Mario 63 Bob-omb Battlefield, heap 29 -> 49 MiB in 100 loops, then a refused 64 KiB bake whose hard pass threw away
    /// all shape geometry, the decoded ActionScript and the lookup cache, again and again. Between frames only, as
    /// `m94_reclaim`. (textures, bytes)
    pub fn m156_gradient_trim(&mut self, keep: u64) -> (u32, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        if !m156g::ON.load(Relaxed) || !m94r::ON.load(Relaxed) {
            return (0, 0);
        }
        let size = |s: &GradSlot| s.tex.borrow().as_ref().map_or(0, |t| t.buf.0.capacity() as u64);
        let total: u64 = self.grad_cache.values().filter_map(|v| v.0.upgrade()).map(|s| size(&s)).sum();
        m156g::MOST_KIB.fetch_max((total >> 10) as u32, Relaxed);
        if total <= keep {
            return (0, 0);
        }
        self.m110_pressure_drain();
        if !self.keep_shapes.is_empty() || !self.keep_bitmaps.is_empty() {
            m94r::add(m94r::UNSAFE_SKIP, 1);
            return (0, 0);
        }
        let now = self.stats.frames;
        let mut slots = std::mem::take(&mut self.m103_slots);
        slots.clear();
        if slots.try_reserve(self.grad_cache.len()).is_err() {
            return (0, 0);
        }
        slots.extend(self.grad_cache.values().filter_map(|v| v.0.upgrade()).filter(|s| {
            now.saturating_sub(s.last.get()) >= 2 && s.tex.borrow().as_ref().is_some_and(|t| Rc::strong_count(t) == 1)
        }));
        slots.sort_unstable_by(|a, b| (a.last.get(), &a.key).cmp(&(b.last.get(), &b.key)));
        let (mut n, mut freed) = (0u32, 0u64);
        for s in &slots {
            if total - freed <= keep {
                break;
            }
            freed += size(s);
            n += 1;
            s.tex.borrow_mut().take();
            s.m136_evict_at.set(now.max(1));
        }
        slots.clear();
        self.m103_slots = slots;
        if n > 0 {
            m156g::N[0].fetch_add(1, Relaxed);
            m156g::N[1].fetch_add(n, Relaxed);
            m156g::N[2].fetch_add((freed >> 10) as u32, Relaxed);
        }
        (n, freed)
    }

    /// Mission 94: drop reconstructible textures nobody has drawn with for `min_idle` frames (gradients, SWF bitmap
    /// fills), oldest first, until `want` bytes are freed. Only between frames: after end_frame waited for the GPU and
    /// cleared the keep lists (checked), so no GX command can still read a freed texture. Textures rebuilt before need
    /// longer idle times (doubling per rebuild, up to 16x), so a texture that keeps coming back is not thrashed.
    /// Returns (textures evicted, bytes freed).
    pub fn m94_reclaim(&mut self, want: u64, min_idle: u64) -> (u32, u64) {
        self.m113_scratch = Default::default(); // Mission 113: glyph-coverage build scratch (rebuilt on the next build)
        self.m114.release(); // Mission 114: moving-text frame sets (bounded; rebuilt as text is drawn)
        // Mission 114: the glyph cache back to the Mission 113 bound (moving text then rebuilds phases as needed)
        let kib=(self.m114_release_glyphs()/1024) as u32; crate::m114::count(&crate::m114::RELEASED_KIB,kib);
        self.m94_reclaim_ex(want, min_idle, u32::MAX, false)
    }

    /// Mission 102: one age pass (between frames): release up to AGE_MAX_TEX reconstructible textures, AGE_MAX_BYTES in
    /// all, that nobody has drawn for AGE_FRAMES rendered frames (doubled per earlier rebuild, as for pressure).
    pub fn m102_age_pass(&mut self) -> (u32, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        if !m102s::age_on() {
            return (0, 0);
        }
        let t0 = std::time::Instant::now();
        let r = self.m94_reclaim_ex(m102s::AGE_MAX_BYTES, (m102s::AGE_FRAMES.load(Relaxed) as u64).max(2), m102s::AGE_MAX_TEX, true);
        m102s::add(m102s::AGE_PASSES, 1);
        m102s::add(m102s::AGE_US, t0.elapsed().as_micros() as u64);
        r
    }

    /// Mission 102: between frames, evict idle textures (not drawn for `min_idle` frames) for the bytes that refused
    /// draws asked for since the last pass.
    /// Mission 142 (D, PC tests only: WIIFLASH_M142_EVICT_STRESS): every sourced texture idle for `min_idle` frames
    /// evicted, every loop (the normal M94/M102 eviction, unbounded), so rebuild paths run on the PC.
    pub fn m142_evict_stress(&mut self, min_idle: u64) -> (u32, u64) {
        self.m94_reclaim_ex(u64::MAX, min_idle.max(1), u32::MAX, false)
    }

    pub fn m102_demand_pass(&mut self, min_idle: u64) -> (u32, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        let want = m102s::DEMAND.swap(0, Relaxed) as u64;
        if want == 0 || !m102s::on() {
            return (0, 0);
        }
        let r = self.m94_reclaim_ex(want, min_idle.max(2), u32::MAX, false);
        m102s::add(m102s::DEMAND_PASSES, 1);
        m102s::add(m102s::DEMAND_EVICT_KIB, r.1 / 1024);
        r
    }

    /// Mission 94 eviction with Mission 102's options: at most `max_n` textures; `age` = an age eviction (counted apart).
    /// With M102 on, victims are ordered least recently drawn first, then larger first (M94: then kind and index).
    fn m94_reclaim_ex(&mut self, want: u64, min_idle: u64, max_n: u32, age: bool) -> (u32, u64) {
        self.m102_reclaim_mode(want, min_idle, max_n, age, false)
    }

    /// Mission 102: below the critical floor (see m102s::FLOOR_KIB), release textures that were rebuilt after an
    /// eviction (rebuilds >= 1) and are not being drawn now (idle >= 1: the frame is finished and GX released them),
    /// least recently drawn first, then larger first, until `want` bytes. Never: first builds, unsourced textures, or
    /// while the GX keep lists hold textures.
    pub fn m102_critical_pass(&mut self, want: u64) -> (u32, u64) {
        if !m102s::on() || want == 0 {
            return (0, 0);
        }
        let r = self.m102_reclaim_mode(want, 1, u32::MAX, false, true);
        m102s::add(m102s::CRIT_PASSES, 1);
        m102s::add(m102s::CRIT_EVICT, r.0 as u64);
        m102s::add(m102s::CRIT_EVICT_KIB, r.1 / 1024);
        r
    }

    fn m102_reclaim_mode(&mut self, want: u64, min_idle: u64, max_n: u32, age: bool, crit: bool) -> (u32, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        if !m94r::ON.load(Relaxed) || want == 0 {
            return (0, 0);
        }
        self.m110_pressure_drain(); // Mission 110: an eviction pass never runs while a frame is in flight
        if !self.m134_in_frame && (!self.keep_shapes.is_empty() || !self.keep_bitmaps.is_empty()) {
            m94r::add(m94r::UNSAFE_SKIP, 1);
            return (0, 0);
        }
        let t0 = std::time::Instant::now();
        let now = self.stats.frames;
        // Mission 102: the protection after rebuilds is capped at 4x (M94: 16x, up to 1,920 frames for a hard pass, which
        // kept the select-screen portraits resident well into the match).
        let cap = if m102s::on() { 2 } else { 4 };
        // Mission 103: the critical pass may release any rebuildable texture not drawn in this frame (counted as WIDE when
        // M102 would have kept it).
        let wide = crit && m103s::on();
        let due = |last: u64, rebuilds: u32| if crit {
            (wide || rebuilds >= 1) && now.saturating_sub(last) >= min_idle
        } else {
            now.saturating_sub(last) >= min_idle.saturating_mul(1 << rebuilds.min(cap))
        };
        // (last drawn, size key, kind 0 gradient / 1 bitmap, index); deterministic order: oldest first, then (M102) larger
        // first, then kind and index. Without M102 the size key is 0 (M94 order).
        let m102 = m102s::on();
        // Mission 108 (m108-evict-off.txt): an AGE pass keeps small textures that already came back after an eviction
        // while memory is ample (last reading >= m108e::AMPLE_KIB), at most m108e::KEEP_MAX bytes per pass. Pressure,
        // demand and critical passes are unchanged (age == false).
        let mut m108_kept = 0u64;
        let m108_ample = age && !crit && m108e::on() && m102s::AVAIL_KIB.load(std::sync::atomic::Ordering::Relaxed) >= m108e::AMPLE_KIB;
        let mut m108_keep = |rebuilds: u32, bytes: u64| -> bool {
            if m108_ample && m108e::keep(rebuilds, bytes, m108_kept) {
                m108_kept += bytes;
                m108e::KEPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                true
            } else {
                false
            }
        };
        let scratch = m103s::scratch_on();
        let (mut cands, mut slots, mut bmps) = if scratch {
            (std::mem::take(&mut self.m103_cands), std::mem::take(&mut self.m103_slots), std::mem::take(&mut self.m103_bmps))
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        let range = self.m138_range; // Mission 138 (A): a window pass frees only textures inside its address range
        let inside = |p: *const u8| range.is_none_or(|(lo, hi)| (p as usize) >= lo && (p as usize) < hi);
        for (wk, ..) in self.grad_cache.values() {
            let Some(s) = wk.upgrade() else { continue };
            let resident = s.tex.borrow().as_ref().is_some_and(|t| Rc::strong_count(t) == 1 && inside(t.buf.0.as_ptr()));
            if resident && due(s.last.get(), s.rebuilds.get())
                && !m108_keep(s.rebuilds.get(), s.tex.borrow().as_ref().map_or(0, |t| t.buf.0.capacity() as u64)) {
                slots.push(s);
            }
        }
        // HashMap order is not deterministic: sort the slots by their key first
        slots.sort_by(|a, b| a.key.cmp(&b.key));
        for (i, s) in slots.iter().enumerate() {
            let b = if m102 { s.tex.borrow().as_ref().map_or(0, |t| t.buf.0.capacity() as u64) } else { 0 };
            // Mission 136 (C1/A4): a gradient that came back soon after its last eviction sorts after every cold candidate
            let last = s.last.get();
            let key = if m136c::hot(s.m136_gap.get(), now.saturating_sub(last)) {
                m136c::GRAD_HOT_SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                last + m136c::HOT_KEY
            } else {
                last
            };
            cands.push((key, std::cmp::Reverse(b), 0, i));
        }
        self.m94_bitmaps.retain(|w| w.strong_count() > 0);
        for w in &self.m94_bitmaps {
            let Some(a) = w.upgrade() else { continue };
            let ok = (&*a as &dyn Any).downcast_ref::<GxBitmap>().is_some_and(|g| {
                !g.m94.evicted.get() && g.m94.src.borrow().is_some() && g.backing.borrow().is_none() && g.cache_live.is_none()
                    && g.pool.is_none() && !g.tex.borrow().buf.0.is_stand_in() && due(g.m94.last.get(), g.m94.rebuilds.get())
                    && inside(g.tex.borrow().buf.0.as_ptr())
                    && !m108_keep(g.m94.rebuilds.get(), g.tex.borrow().buf.0.capacity() as u64)
            });
            if ok {
                let g = (&*a as &dyn Any).downcast_ref::<GxBitmap>().unwrap();
                let b = if m102 { g.tex.borrow().buf.0.capacity() as u64 } else { 0 };
                let last = g.m94.last.get();
                // Mission 136 (C1): hot bitmaps sort after every other candidate (still oldest first among themselves)
                let key = if m136c::hot(g.m94.m136_gap.get(), now.saturating_sub(last)) {
                    m136c::HOT_SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    last + m136c::HOT_KEY
                } else {
                    last
                };
                cands.push((key, std::cmp::Reverse(b), 1, bmps.len()));
                bmps.push(a);
            }
        }
        cands.sort_unstable();
        // Mission 104: idle big-bitmap tiles first (cheap to rebuild one at a time, exact)
        let (mut n, mut freed) = if m104s::tiles_on() && range.is_none() { self.m104_release_tiles(want, min_idle.max(1)) } else { (0u32, 0u64) };
        for &(key, _, kind, i) in &cands {
            if freed >= want || n >= max_n {
                break;
            }
            if kind == 0 {
                let s = &slots[i];
                let old = s.tex.borrow_mut().take();
                if let Some(t) = old {
                    let b = t.buf.0.capacity() as u64;
                    drop(t);
                    freed += b;
                    n += 1;
                    m94r::add(m94r::EVICT_GRAD, 1);
                    s.m136_evict_at.set(now.max(1));
                    if key >= m136c::HOT_KEY {
                        m136c::GRAD_HOT_EVICTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    m94r::add(m94r::EVICT_GRAD_KIB, b / 1024);
                    s.m102_age.set(age);
                    if !crit {
                        m102s::add(if age { m102s::AGE_EVICT } else { m102s::PRESS_EVICT }, 1);
                        m102s::add(if age { m102s::AGE_EVICT_KIB } else { m102s::PRESS_EVICT_KIB }, b / 1024);
                    }
                }
            } else {
                let g = (&*bmps[i] as &dyn Any).downcast_ref::<GxBitmap>().unwrap();
                let old = std::mem::replace(&mut g.tex_mut().buf, DmaBuf(AlignedBuf::stand_in(), true, 0));
                let b = old.0.capacity() as u64;
                // Mission 143 (B2): bytes the kept code holds (the pass frees only the difference: it keeps evicting
                // until the memory it was asked for is really free)
                let mut code_b = 0u64;
                if !crit {
                    Self::m143_keep_code(g, &old, &self.m94_bitmaps); // Mission 143 (B2)
                    code_b = g.m94.m143.borrow().as_ref().map_or(0, |c| c.code.capacity() as u64);
                }
                drop(old);
                g.m94.evicted.set(true);
                g.m94.m136_evict_at.set(now);
                m141tex::evicted(g as *const _ as usize, g.width, g.height, (b >> 10) as u32); // Mission 141 (D1)
                #[cfg(not(target_os = "rvl-ios"))]
                if M141_TEXLOG.load(Rlx) {
                    eprintln!("TEX E {now} {:p} {}x{} {} {} reb {} idle {}", g as *const _, g.width, g.height, b >> 10,
                        if range.is_some() { "window" } else if crit { "crit" } else if age { "age" } else { "press" }, g.m94.rebuilds.get(), now.saturating_sub(g.m94.last.get()));
                }
                if key >= m136c::HOT_KEY {
                    m136c::HOT_EVICTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                freed += b.saturating_sub(code_b);
                n += 1;
                m94r::add(m94r::EVICT_BMP, 1);
                m94r::add(m94r::EVICT_BMP_KIB, b / 1024);
                g.m94.m102_age.set(age);
                if !crit {
                    m102s::add(if age { m102s::AGE_EVICT } else { m102s::PRESS_EVICT }, 1);
                    m102s::add(if age { m102s::AGE_EVICT_KIB } else { m102s::PRESS_EVICT_KIB }, b / 1024);
                } else if wide && g.m94.rebuilds.get() == 0 {
                    m103s::add(m103s::WIDE_EVICT, 1);
                    m103s::add(m103s::WIDE_EVICT_KIB, b / 1024);
                }
            }
        }
        if scratch {
            // Mission 103: keep the lists' memory for the next pass (bounded by the number of live textures).
            cands.clear();
            slots.clear();
            bmps.clear();
            (self.m103_cands, self.m103_slots, self.m103_bmps) = (cands, slots, bmps);
        }
        m94r::add(m94r::PASSES, 1);
        let us = t0.elapsed().as_micros() as u64;
        m94r::add(m94r::PASS_US, us);
        m92_phase::add_us(m92_phase::RECLAIM, us);
        m92_phase::COUNT[m92_phase::RECLAIM].fetch_add(1, Relaxed);
        (n, freed)
    }

    /// Mission 94 (investigation, PC report): resident gradient textures by size and how many have exactly the same
    /// texels as another one baked under a different key: [(w, h, count, KiB)], duplicates n, duplicate KiB.
    pub fn m94_gradient_census(&self) -> (Vec<(u32, u32, u32, u64)>, u32, u64) {
        use std::collections::HashMap;
        let mut by_size: HashMap<(u32, u32), (u32, u64)> = HashMap::new();
        let mut seen: HashMap<(u32, u32, u64, u64), u32> = HashMap::new();
        let (mut dups, mut dup_kib) = (0u32, 0u64);
        for (wk, ..) in self.grad_cache.values() {
            let Some(s) = wk.upgrade() else { continue };
            let Some(t) = s.tex.borrow().as_ref().cloned() else { continue };
            let kib = t.buf.0.capacity() as u64 / 1024;
            let e = by_size.entry((t.w, t.h)).or_default();
            e.0 += 1;
            e.1 += kib;
            let bytes = t.buf.0.as_slice();
            let (mut h1, mut h2) = (0xcbf2_9ce4_8422_2325u64, 0x8422_2325u64);
            for &b in bytes {
                h1 = (h1 ^ b as u64).wrapping_mul(0x100_0000_01b3);
                h2 = h2.wrapping_mul(31).wrapping_add(b as u64);
            }
            let c = seen.entry((t.w, t.h, h1, h2)).or_insert(0);
            if *c > 0 {
                dups += 1;
                dup_kib += kib;
            }
            *c += 1;
        }
        let mut v: Vec<(u32, u32, u32, u64)> = by_size.into_iter().map(|((w, h), (n, k))| (w, h, n, k)).collect();
        v.sort_by(|a, b| b.3.cmp(&a.3));
        (v, dups, dup_kib)
    }

    /// Mission 94: resident reconstructible textures now: [gradients n, KiB; gradients evicted n; SWF bitmaps with a
    /// source resident n, KiB; evicted n; other bitmaps (no source: BitmapData, caches, copied bytes) are not listed].
    pub fn m94_census(&self) -> [u64; 6] {
        let mut r = [0u64; 6];
        for (wk, ..) in self.grad_cache.values() {
            let Some(s) = wk.upgrade() else { continue };
            match s.tex.borrow().as_ref() {
                Some(t) => {
                    r[0] += 1;
                    r[1] += t.buf.0.capacity() as u64 / 1024;
                }
                None => r[2] += 1,
            }
        }
        for w in &self.m94_bitmaps {
            let Some(a) = w.upgrade() else { continue };
            let Some(g) = (&*a as &dyn Any).downcast_ref::<GxBitmap>() else { continue };
            if g.m94.evicted.get() {
                r[5] += 1;
            } else if g.m94.src.borrow().is_some() {
                r[3] += 1;
                r[4] += g.tex.borrow().buf.0.capacity() as u64 / 1024;
            }
        }
        r
    }

    /// Mission 53 census (registered shapes still alive, idle times) + Mission 54 census by origin and the idle
    /// eviction. Runs at the end of a frame after end_frame waited for the GPU and the keep lists were cleared, so no
    /// GX command still reads a freed buffer.
    fn m53_census(&mut self) {
        self.m110_sync(); // Mission 110: the census may evict geometry (M54)
        use std::sync::atomic::Ordering::Relaxed;
        self.m54_census_with(
            M54_EVICT.load(Relaxed),
            [M54_BUDGET.load(Relaxed) as u64, M54_MORPH_BUDGET.load(Relaxed) as u64],
            [M54_MIN_IDLE.load(Relaxed) as u64, M54_MORPH_MIN_IDLE.load(Relaxed) as u64],
        );
    }

    /// Mission 54: the census and eviction pass with an explicit policy (the unit tests pass their own).
    fn m54_census_with(&mut self, evict: bool, budget: [u64; 2], min_idle: [u64; 2]) {
        use std::sync::atomic::Ordering::Relaxed;
        let now = self.stats.frames;
        let m148 = self.m148_test.unwrap_or_else(|| m148s::ON.load(Relaxed));
        let mut protected = 0u32;
        let (mut live, mut vb, mut ib, mut i60, mut i600) = (0u64, 0u64, 0u64, [0u64; 2], [0u64; 2]);
        let (mut by, mut gone, mut oldest, mut res) = ([[0u64; 2]; 6], [0u64; 2], 0u64, [0u64; 2]);
        let mut blocks = [[0u64; 2]; 6];
        let mut block = |n: usize| {
            if n > 0 {
                let k = [1 << 10, 4 << 10, 16 << 10, 64 << 10, 256 << 10].iter().position(|&l| n < l).unwrap_or(5);
                blocks[k][0] += 1;
                blocks[k][1] += n as u64;
            }
        };
        let mut cands = std::mem::take(&mut self.m54_cands);
        cands.clear();
        let mut idx = 0u32;
        self.shape_reg.retain(|w| {
            let Some(s) = w.upgrade() else { return false };
            let i = idx;
            idx += 1;
            live += 1;
            if s.evicted.get() {
                gone[0] += 1;
                gone[1] += s.m54_bytes.get() as u64;
                return true;
            }
            let draws = s.draws.borrow();
            let v: usize = draws.iter().map(|d| d.vbuf.0.capacity()).sum();
            let ix: usize = draws.iter().map(|d| d.idx.capacity() * 2).sum();
            let (_, ie) = m54_draw_bytes(&draws);
            for d in draws.iter() {
                block(d.vbuf.0.capacity());
                block(d.idx.capacity() * 2);
            }
            let b = (v + ix) as u64;
            vb += v as u64;
            ib += ix as u64;
            let idle = now.saturating_sub(s.last_drawn.get());
            if idle >= 60 { i60[0] += 1; i60[1] += b; }
            if idle >= 600 { i600[0] += 1; i600[1] += b; }
            oldest = oldest.max(idle);
            let o = (s.origin as usize).min(5);
            by[o][0] += 1;
            by[o][1] += (v + ie) as u64;
            if let Some(c) = s.m54_class() {
                res[c] += (v + ie) as u64;
                // Mission 148 (C2): a shape that came back after an eviction must be idle longer (x2 per rebuild, x8 max)
                // (bounded: protected shapes are candidates after the others, freed only while the class is above
                // m148s::CAP x its budget, so the protection never holds more than that much geometry)
                let need = if m148 && m148s::PROTECT.load(Relaxed) { min_idle[c] << s.m148_rebuilds.get().min(3) } else { min_idle[c] };
                if idle >= need {
                    let key = if m148 { m148s::key(idle, (v + ie) as u64, s.m148_cost_us.get()) >> 1 } else { s.last_drawn.get() };
                    cands.push((key, i, c as u8));
                } else if idle >= min_idle[c] {
                    protected += 1;
                    // shapes that come back repeatedly (animation cycles larger than the cap): the most recently drawn
                    // go first, so a stable part of the cycle stays resident instead of evicting the next one needed
                    cands.push(((1u64 << 63) | idle.min(1 << 62), i, c as u8 | 0x80));
                }
            }
            true
        });
        if m148 && evict && (res[0] > budget[0] || res[1] > budget[1]) {
            m148s::PROTECTED.fetch_add(protected, Relaxed);
        }
        if evict && (res[0] > budget[0] || res[1] > budget[1]) {
            self.stats.m54_over_budget_passes += 1;
            // Oldest first (Mission 148: highest idle x bytes / rebuild cost first); ties by registration order, so the
            // choice is deterministic.
            cands.sort_unstable();
            let verify = M54_VERIFY.load(Relaxed);
            for &(_, i, c) in cands.iter() {
                let prot = c & 0x80 != 0;
                let c = (c & 0x7f) as usize;
                if res[c] <= budget[c] || (prot && res[c] <= budget[c].saturating_mul(m148s::CAP)) {
                    continue;
                }
                if prot {
                    m148s::CAPPED.fetch_add(1, Relaxed);
                }
                let Some(s) = self.shape_reg.get(i as usize).and_then(|w| w.upgrade()) else { continue };
                let old = std::mem::take(&mut *s.draws.borrow_mut());
                let (v, ie) = m54_draw_bytes(&old);
                s.m54_mask0.set(old.get(0).map_or(0, |d| d.mask_idx as u32));
                if old.len() > 1 {
                    s.m54_masks.borrow_mut().extend(old.iter().skip(1).map(|d| d.mask_idx as u32));
                }
                if verify {
                    s.m54_sig.set(m54_signature(&old));
                    #[cfg(not(target_os = "rvl-ios"))]
                    m54_dbg::store(&*s as *const GxShape as usize, s.origin, &old);
                }
                drop(old);
                let b = (v + ie) as u64;
                s.m54_bytes.set(b.min(u32::MAX as u64) as u32);
                s.evicted.set(true);
                s.m148_evicted_at.set(now);
                res[c] -= b;
                self.stats.m54_evictions_by_class[c] += 1;
                by[s.origin as usize][0] -= 1;
                by[s.origin as usize][1] -= b;
                gone[0] += 1;
                gone[1] += b;
                self.stats.m54_evictions += 1;
                self.stats.m54_evicted_bytes += b;
            }
        }
        self.m54_cands = cands;
        let st = &mut self.stats;
        (st.m53_census_frame, st.m53_shapes_live, st.m53_shape_vbuf_bytes, st.m53_shape_idx_bytes, st.m53_idle60, st.m53_idle600) =
            (now, live, vb, ib, i60, i600);
        (st.m54_by_origin, st.m54_evicted_now, st.m54_oldest_idle, st.m54_blocks) = (by, gone, oldest, blocks);
    }

    /// Mission 148 (C2): memory pressure (an allocation was refused): frees the geometry of evictable shapes not drawn in
    /// the last rendered frame, highest idle x bytes / rebuild cost first, until `want` bytes are freed, below the
    /// budget and regardless of the reuse protection (each is rebuilt exactly at its next draw, as after an idle
    /// eviction). Call only at a safe point (after end_frame waited for the GPU, keep lists empty). (shapes, bytes)
    pub fn m148_pressure_evict(&mut self, want: u64) -> (u32, u64) {
        self.m152_evict_shapes(want, 0)
    }

    /// Mission 152 (B4): room for a shape a BitmapData.draw needs now, from everything the renderer can make again: full
    /// tiles not shown this frame become their exact code, then the geometry of shapes this draw does not use is freed
    /// (rebuilt at their next use). Between frames: the GPU is drained first.
    fn m152_broad_room(&mut self, want: u64) -> u64 {
        self.m110_pressure_drain();
        let (_, tiles) = self.m142_tile_pass(0, u32::MAX);
        let (_, shapes) = self.m152_evict_shapes(want.max(1 << 20), ruffle_render::backend::WIIFLASH_M152_DRAW.load(Rlx));
        M152_ROOM[0].fetch_add(1, Rlx);
        M152_ROOM[1].fetch_add((tiles >> 10) as u32, Rlx);
        M152_ROOM[2].fetch_add((shapes >> 10) as u32, Rlx);
        tiles + shapes
    }

    /// `draw` = 0: M148 (shapes idle for PRESSURE_IDLE frames); else the number of the BitmapData.draw being collected:
    /// every evictable shape it has not asked for, however recently drawn (the frame counter stands still in a load).
    fn m152_evict_shapes(&mut self, want: u64, draw: u32) -> (u32, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        if !self.m148_test.unwrap_or_else(|| m148s::ON.load(Relaxed)) || !M54_EVICT.load(Relaxed) || want == 0 {
            return (0, 0);
        }
        self.m110_sync(); // Mission 110: frees GPU-visible memory
        let now = self.stats.frames;
        let mut cands: Vec<(u64, u32)> = Vec::new();
        // for a draw: no list (memory is short now, 16 bytes per shape are up to 128 KiB), oldest registration first
        let direct = draw != 0;
        if !direct && cands.try_reserve(self.shape_reg.len()).is_err() {
            return (0, 0);
        }
        for (i, w) in self.shape_reg.iter().enumerate() {
            if direct {
                break;
            }
            let Some(s) = w.upgrade() else { continue };
            if s.evicted.get() || s.m54_class().is_none() || s.m147_wait.get() || s.m134_short.get() > 0 {
                continue;
            }
            let idle = now.saturating_sub(s.last_drawn.get());
            if idle < m148s::PRESSURE_IDLE {
                continue;
            }
            let (v, ie) = m54_draw_bytes(&s.draws.borrow());
            if v + ie == 0 {
                continue;
            }
            cands.push((m148s::key(idle, (v + ie) as u64, s.m148_cost_us.get()), i as u32));
        }
        cands.sort_unstable();
        let verify = M54_VERIFY.load(Relaxed);
        let (mut n, mut freed) = (0u32, 0u64);
        for k in 0..if direct { self.shape_reg.len() } else { cands.len() } {
            if freed >= want {
                break;
            }
            let i = if direct { k } else { cands[k].1 as usize };
            let Some(s) = self.shape_reg.get(i).and_then(|w| w.upgrade()) else { continue };
            let Some(c) = s.m54_class() else { continue };
            if direct && (s.m152_seen.get() == draw || s.evicted.get() || s.m147_wait.get() || s.m134_short.get() > 0
                || s.draws.borrow().is_empty()) {
                continue;
            }
            let old = std::mem::take(&mut *s.draws.borrow_mut());
            let (v, ie) = m54_draw_bytes(&old);
            s.m54_mask0.set(old.get(0).map_or(0, |d| d.mask_idx as u32));
            if old.len() > 1 {
                s.m54_masks.borrow_mut().extend(old.iter().skip(1).map(|d| d.mask_idx as u32));
            }
            if verify {
                s.m54_sig.set(m54_signature(&old));
                #[cfg(not(target_os = "rvl-ios"))]
                m54_dbg::store(&*s as *const GxShape as usize, s.origin, &old);
            }
            drop(old);
            let b = (v + ie) as u64;
            s.m54_bytes.set(b.min(u32::MAX as u64) as u32);
            s.evicted.set(true);
            s.m148_evicted_at.set(now);
            self.stats.m54_evictions_by_class[c] += 1;
            self.stats.m54_evictions += 1;
            self.stats.m54_evicted_bytes += b;
            n += 1;
            freed += b;
        }
        if n > 0 {
            m148s::PRESSURE[0].fetch_add(1, Relaxed);
            m148s::PRESSURE[1].fetch_add(n, Relaxed);
            m148s::PRESSURE[2].fetch_add((freed >> 10) as u32, Relaxed);
        }
        (n, freed)
    }

    /// Mission 144 (I3, development diagnostics, m144-textdump.txt only): a cache texture's current texels as text art
    /// (one char per pixel, at most 64x40: ' ' alpha < 32, '#' light, '.' dark, '+' other) with its size, the number of
    /// cache renders into it and the frame of the last one. None for anything but a GX texture.
    pub fn m144_cache_art(&self, h: &BitmapHandle) -> Option<Vec<String>> {
        let g = as_gx_bitmap(h)?;
        let t = g.tex.borrow();
        let (w, hh) = (t.w, t.h);
        let mut out = vec![format!("cache texture {}x{} (bitmap {}x{}) | renders {} | last render frame {} (now {}) | stand-in {}",
            w, hh, g.width, g.height, g.m94.m144_renders.get(), g.m94.m144_last.get().saturating_sub(1), self.stats.frames, t.buf.0.is_stand_in())];
        if t.buf.0.is_stand_in() || t.buf.0.len() < texels::tiled_size(w, hh) { return Some(out); }
        let tiles = t.buf.0.as_slice();
        let tw = w.div_ceil(4) as usize;
        for y in 0..hh.min(40) as usize {
            let mut line = String::with_capacity(66);
            line.push('|');
            for x in 0..w.min(64) as usize {
                // GX RGBA8 tile: 4x4 block of 64 bytes, AR pairs (32 bytes) then GB pairs
                let b = ((y / 4) * tw + x / 4) * 64;
                let i = ((y & 3) * 4 + (x & 3)) * 2;
                let (a, r, gg, bb) = (tiles[b + i], tiles[b + i + 1], tiles[b + 32 + i], tiles[b + 32 + i + 1]);
                let l = (r as u32 * 3 + gg as u32 * 6 + bb as u32) / 10;
                line.push(if a < 32 { ' ' } else if l > 180 { '#' } else if l < 70 { '.' } else { '+' });
            }
            line.push('|');
            out.push(line);
        }
        Some(out)
    }

    /// Mission 53: frees the cache-texture buffers nobody took during this render, and stops pooling.
    fn m53_close_pool(&mut self) {
        let mut pool = self.cache_pool.borrow_mut();
        pool.open = false;
        self.stats.m53_pool_freed += pool.bufs.len() as u64;
        pool.bufs.clear();
    }

    /// Mission 53: renders a cacheAsBitmap/filter cache entry: inside the cache texture's own buffer when possible
    /// (M53_IN_PLACE), else with the M52 path. True if the cache was drawn.
    fn render_cache_entry(&mut self, handle: &BitmapHandle, clear: Color, commands: CommandList, filt: &[Filter]) -> bool
    where
        D: 'static,
    {
        let commands = match self.cache_render_in_place(handle, clear, commands, filt) {
            Ok(()) => return true,
            Err(c) => c,
        };
        match self.cpu_render(handle, Some(clear), commands, filt, CACHE_MAX_PIXELS) {
            Some((out, ..)) => { self.m52_keep(out); true }
            None => false,
        }
    }

    /// Mission 53: the cache texture's tiled buffer (at least w*h*4 bytes) is lent to the CPU target, which starts
    /// from the clear colour as a row-major RGBA image in its first w*h*4 bytes; the commands are drawn there, the
    /// filters run there, and the image is re-tiled in place (texels::tile_rgba8_in_place). Exactly the texture bytes
    /// of cpu_render, without its w*h*4 image, w*h*3 colour and w*h alpha buffers. Returns the commands unused (Err)
    /// when this path does not apply; cpu_render then handles the entry (including its refusals and their counters).
    fn cache_render_in_place(&mut self, handle: &BitmapHandle, clear: Color, commands: CommandList, filt: &[Filter]) -> Result<(), CommandList>
    where
        D: 'static,
    {
        if !M53_IN_PLACE.load(Rlx) || self.offscreen.is_some() {
            return Err(commands);
        }
        let Some(g) = as_gx_bitmap(handle) else { return Err(commands) };
        let (w, h) = (g.width, g.height);
        let n4 = (w as usize) * (h as usize) * 4;
        {
            let t = g.tex.borrow();
            if t.w != w || t.h != h || g.backing.borrow().is_some() || (w as u64) * (h as u64) > CACHE_MAX_PIXELS
                || t.buf.0.is_stand_in() || t.buf.0.len() < texels::tiled_size(w, h) {
                return Err(commands);
            }
        }
        // Mission 60: the GX draws the cache when it fits the EFB target and every command is supported.
        let a = clear.a as u32;
        let px = [(clear.r as u32 * a / 255) as u8, (clear.g as u32 * a / 255) as u8, (clear.b as u32 * a / 255) as u8, clear.a];
        let mut commands = commands;
        if M60_GX_CACHE.load(Rlx) {
            let (mw, mh) = self.dev.rtt_max();
            if mw != 0 {
                if w.div_ceil(mw) * h.div_ceil(mh) > M60_MAX_REGIONS {
                    self.stats.m60_fallback_size += 1;
                } else if !m60_gx_supported(&commands) {
                    self.stats.m60_fallback_cmd += 1;
                } else {
                    match self.m60_gx_render(g, w, h, px, (mw, mh), commands, filt) {
                        Ok(()) => return Ok(()),
                        Err(c) => commands = c,
                    }
                }
            }
        }
        let m60_t0 = std::time::Instant::now();
        let _memtag = crate::memtag::scope(crate::memtag::OFFSCREEN);
        self.scratch.last_used_frame = self.stats.frames;
        #[cfg(not(target_os = "rvl-ios"))]
        let mut m56t = std::time::Instant::now();
        #[cfg(not(target_os = "rvl-ios"))]
        let mut m56_lap = |i: usize| { M56_LAPS[i].store(m56t.elapsed().as_micros() as u64, Rlx); m56t = std::time::Instant::now(); };
        let mut buf = std::mem::replace(&mut g.tex_mut().buf.0, AlignedBuf::stand_in());
        for p in buf.as_mut_slice()[..n4].chunks_exact_mut(4) {
            p.copy_from_slice(&px);
        }
        let saved = (self.mask_state, self.num_masks, std::mem::take(&mut self.blend_stack));
        self.mask_state = MaskState::NoMask;
        self.num_masks = 0;
        #[cfg(not(target_os = "rvl-ios"))]
        m56_lap(0);
        self.offscreen = Some(SoftDevice::over_rgba_buf(w, h, buf, std::mem::take(&mut self.scratch.z)));
        let (d0, t0r) = (self.stats.draws_last_frame, self.stats.tris_last_frame);
        commands.execute(self);
        (self.stats.draws_last_frame, self.stats.tris_last_frame) = (d0, t0r);
        let dev = self.offscreen.take().expect("offscreen target");
        (self.mask_state, self.num_masks, self.blend_stack) = saved;
        let (mut buf, z) = dev.into_rgba_buf();
        #[cfg(not(target_os = "rvl-ios"))]
        m56_lap(1);
        self.scratch.z = z;
        if !filt.is_empty() {
            let tf = std::time::Instant::now();
            let _memtag = crate::memtag::scope(crate::memtag::FILTER);
            for f in filt {
                if filters::apply_m61(&mut buf.as_mut_slice()[..n4], w, h, f) {
                    self.stats.filters_applied += 1;
                } else {
                    self.stats.filters_unsupported += 1;
                }
            }
            { let m92u = tf.elapsed().as_micros() as u64; self.stats.filters_us += m92u; m92_phase::add_us(m92_phase::FILTER, m92u); }
        }
        #[cfg(not(target_os = "rvl-ios"))]
        m56_lap(2);
        texels::tile_in_place_sw(buf.as_mut_slice(), w, h, &mut self.scratch.band);
        #[cfg(not(target_os = "rvl-ios"))]
        m56_lap(3);
        self.dev.flush(&buf);
        g.tex_mut().buf.0 = buf;
        g.m94.m144_renders.set(g.m94.m144_renders.get().wrapping_add(1)); g.m94.m144_last.set(self.stats.frames + 1);
        self.stats.m53_in_place_renders += 1;
        self.stats.m60_cpu_renders += 1;
        self.stats.m60_cpu_us += m60_t0.elapsed().as_micros() as u64;
        Ok(())
    }

    /// Mission 60: the cache's commands drawn by the device's render-to-texture target, region by region (one region
    /// when the cache fits the EFB), each copied straight into its place in the cache texture's tiled buffer; the device
    /// waits for the GPU at the end of every region. Filters then run on the CPU exactly as on the M53 path: the
    /// texels are untiled in place, filtered, re-tiled and flushed. Err(commands) = the device refused the first
    /// region (nothing drawn; the caller uses the CPU path) or a later one (the CPU path redraws the whole cache).
    #[allow(clippy::too_many_arguments)]
    fn m60_gx_render(&mut self, g: &GxBitmap, w: u32, h: u32, px: [u8; 4], (mw, mh): (u32, u32), commands: CommandList, filt: &[Filter])
        -> Result<(), CommandList> {
        let t0 = std::time::Instant::now();
        let _memtag = crate::memtag::scope(crate::memtag::OFFSCREEN);
        let n4 = (w as usize) * (h as usize) * 4;
        let mut regions = [[0u32; 4]; M60_MAX_REGIONS as usize];
        let mut n = 0;
        for y0 in (0..h).step_by(mh as usize) {
            for x0 in (0..w).step_by(mw as usize) {
                regions[n] = [x0, y0, (w - x0).min(mw), (h - y0).min(mh)];
                n += 1;
            }
        }
        let mut buf = std::mem::replace(&mut g.tex_mut().buf.0, AlignedBuf::stand_in());
        let saved = (self.mask_state, self.num_masks, std::mem::take(&mut self.blend_stack), self.aa_pass.take());
        let (d0, t0r) = (self.stats.draws_last_frame, self.stats.tris_last_frame);
        let m95_masks0 = self.stats.m95_rtt_mask_draws;
        let mut wait = 0;
        // One region: the list itself is drawn. Several: each region draws a copy, the original stays for a fallback.
        let mut commands = Some(commands);
        let mut refused = false;
        crate::s3d::gxrtt_end_open(); // Mission 126 (B): the EFB is needed here
        for &[x0, y0, rw, rh] in &regions[..n] {
            if !self.dev.rtt_begin(x0, y0, rw, rh, px) {
                refused = true;
                break;
            }
            self.mask_state = MaskState::NoMask;
            self.num_masks = 0;
            self.blend_stack.clear();
            let list = if n > 1 { commands.as_ref().map(|c| c.clone()) } else { commands.take() };
            self.m60_rtt = true;
            if let Some(list) = list {
                list.execute(self);
            }
            self.m60_rtt = false;
            let tw = std::time::Instant::now();
            self.dev.rtt_end(&mut buf, w, h, x0, y0, rw, rh);
            wait += tw.elapsed().as_micros() as u64;
        }
        (self.stats.draws_last_frame, self.stats.tris_last_frame) = (d0, t0r);
        if self.stats.m95_rtt_mask_draws != m95_masks0 {
            self.stats.m95_rtt_masked_caches += 1;
            #[cfg(not(target_os = "rvl-ios"))]
            if std::env::var_os("M50_CACHE_LOG").is_some() {
                println!("m95mask frame {} cache {}x{} mask stencils {} filters {}", self.stats.frames, w, h, self.stats.m95_rtt_mask_draws - m95_masks0, filt.len());
            }
        }
        (self.mask_state, self.num_masks, self.blend_stack, self.aa_pass) = saved;
        self.stats.m60_gx_wait_us += wait;
        m92_phase::add_us(m92_phase::CACHE_GPU, wait);
        if refused {
            g.tex_mut().buf.0 = buf;
            self.stats.m60_fallback_refused += 1;
            return Err(commands.expect("M60: a refused region always leaves the list"));
        }
        self.stats.m60_gx_split += (n > 1) as u64;
        if !filt.is_empty() {
            self.scratch.last_used_frame = self.stats.frames;
            #[cfg(not(target_os = "rvl-ios"))]
            m61_dump(buf.as_slice(), w, h, filt, self.stats.frames);
            let _memtag = crate::memtag::scope(crate::memtag::FILTER);
            // Mission 61: a lone BlurFilter is untiled, blurred and re-tiled band by band (same bytes); every other
            // filter list (and any case the fused code declines) takes the three whole-image steps below.
            let tf = std::time::Instant::now();
            // Mission 93: glow / drop-shadow lists (and lists of unsupported filters only) in tile order, same bytes
            let m93 = filters::m93_filters_tiled(buf.as_mut_slice(), w, h, filt);
            let fused = match filt {
                _ if m93.is_some() => None,
                [Filter::BlurFilter(b)] => filters::m61_blur_tiled(buf.as_mut_slice(), w, h, b, &mut self.scratch.band),
                _ => None,
            };
            if let Some((applied, unsupported)) = m93 {
                self.stats.filters_applied += applied as u64;
                self.stats.filters_unsupported += unsupported as u64;
                let us = tf.elapsed().as_micros() as u64;
                { let m92u = us; self.stats.filters_us += m92u; m92_phase::add_us(m92_phase::FILTER, m92u); }
                filters::m61_add(filters::m61c::FILTER_US, us);
            } else if fused.is_some() {
                self.stats.filters_applied += 1;
                filters::m61_add(filters::m61c::BLUR_OPT, 1);
                filters::m61_add(filters::m61c::FUSED, 1);
                // includes the texel conversions done inside the fused call (see the M61 report line)
                let us = tf.elapsed().as_micros() as u64;
                { let m92u = us; self.stats.filters_us += m92u; m92_phase::add_us(m92_phase::FILTER, m92u); }
                filters::m61_add(filters::m61c::FILTER_US, us);
            } else {
                let tu = std::time::Instant::now();
                texels::untile_in_place_sw(buf.as_mut_slice(), w, h, &mut self.scratch.band);
                filters::m61_add(filters::m61c::UNTILE_US, tu.elapsed().as_micros() as u64); m92_phase::add_us(m92_phase::TEXCONV, tu.elapsed().as_micros() as u64);
                let tf = std::time::Instant::now();
                for f in filt {
                    if filters::apply_m61(&mut buf.as_mut_slice()[..n4], w, h, f) {
                        self.stats.filters_applied += 1;
                    } else {
                        self.stats.filters_unsupported += 1;
                    }
                }
                { let m92u = tf.elapsed().as_micros() as u64; self.stats.filters_us += m92u; m92_phase::add_us(m92_phase::FILTER, m92u); }
                let tt = std::time::Instant::now();
                texels::tile_in_place_sw(buf.as_mut_slice(), w, h, &mut self.scratch.band);
                filters::m61_add(filters::m61c::TILE_US, tt.elapsed().as_micros() as u64); m92_phase::add_us(m92_phase::TEXCONV, tt.elapsed().as_micros() as u64);
            }
            self.dev.flush(&buf);
            self.stats.m60_gx_filtered += 1;
        }
        g.tex_mut().buf.0 = buf;
        g.m94.m144_renders.set(g.m94.m144_renders.get().wrapping_add(1)); g.m94.m144_last.set(self.stats.frames + 1);
        self.stats.m53_in_place_renders += 1;
        self.stats.m60_gx_renders += 1;
        let us = t0.elapsed().as_micros() as u64;
        self.stats.m60_gx_us += us;
        self.stats.m60_gx_worst_us = self.stats.m60_gx_worst_us.max(us);
        Ok(())
    }
}

impl<D: GxDevice + 'static> RenderBackend for GxRenderBackend<D> {
    fn viewport_dimensions(&self) -> ViewportDimensions {
        self.dims
    }
    fn set_viewport_dimensions(&mut self, dimensions: ViewportDimensions) {
        self.m110_sync(); // Mission 110: frees, rewrites or reads GPU-visible memory
        // The GX embedded framebuffer has a fixed size; Ruffle lays out the
        // stage for whatever it asks, and we keep the projection at EFB size.
        self.dims = dimensions;
    }

    fn register_shape(&mut self, shape: DistilledShape, bitmap_source: &dyn BitmapSource) -> ShapeHandle {
        let _memtag = crate::memtag::scope(crate::memtag::SHAPE_BUFFERS);
        self.stats.shapes_registered += 1;
        let glyph_aa = shape.id == GLYPH_SHAPE_ID;
        let glyph_id=if glyph_aa {self.glyph_serial+=1;self.glyph_serial} else {0};
        let origin = if glyph_aa {
            ruffle_render::backend::WIIFLASH_ORIGIN_GLYPH
        } else {
            ruffle_render::backend::WIIFLASH_SHAPE_ORIGIN.swap(0, std::sync::atomic::Ordering::Relaxed)
        };
        let tp = std::time::Instant::now();
        // Mission 97 (PC only): WIIFLASH_M97_SHAPE_TRACE=1 prints one line per registered shape (cost of transitions)
        #[cfg(not(target_os = "rvl-ios"))]
        let m97_info = m97_shape_trace().then(|| {
            let cmds: usize = shape.paths.iter().map(|p| match p {
                ruffle_render::shape_utils::DrawPath::Fill { commands, .. } | ruffle_render::shape_utils::DrawPath::Stroke { commands, .. } => commands.len(),
            }).sum();
            let strokes = shape.paths.iter().filter(|p| matches!(p, ruffle_render::shape_utils::DrawPath::Stroke { .. })).count();
            let b = &shape.shape_bounds;
            // fills: [solid, gradient, bitmap]; strokes with a gradient/bitmap fill count as gradient/bitmap too
            let mut kinds = [0u32; 3];
            for p in &shape.paths {
                let st = match p {
                    ruffle_render::shape_utils::DrawPath::Fill { style, .. } => Some(*style),
                    ruffle_render::shape_utils::DrawPath::Stroke { style, .. } => Some(style.fill_style()),
                };
                if let Some(st) = st {
                    kinds[match st { swf::FillStyle::Color(_) => 0, swf::FillStyle::Bitmap { .. } => 2, _ => 1 }] += 1;
                }
            }
            (shape.id, shape.paths.len(), strokes, cmds, (b.x_max - b.x_min).to_pixels().round() as i32, (b.y_max - b.y_min).to_pixels().round() as i32, kinds)
        });
        let (f0, b0) = (self.stats.alloc_failures, self.m134_fail_bytes);
        self.m138_fail_max = 0;
        let draws = self.m54_build_draws(shape, bitmap_source, glyph_aa);
        let m138_max = self.m138_fail_max.min(u32::MAX as usize) as u32;
        let m134_short = (self.stats.alloc_failures - f0).min(u32::MAX as u64) as u32;
        let m134_need = (self.m134_fail_bytes - b0).min(u32::MAX as u64) as u32;
        if m134_short > 0 {
            m134e::INCOMPLETE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        m92_phase::add(m92_phase::SHAPE, tp);
        #[cfg(not(target_os = "rvl-ios"))]
        if let Some((id, np, ns, nc, w, h, k)) = m97_info {
            let (vb, ib) = m54_draw_bytes(&draws);
            println!("m97shape f{} id {id} origin {origin} paths {np} strokes {ns} commands {nc} size {w}x{h} fills solid {} gradient {} bitmap {} | {} us | draws {} vertex {} B index {} B",
                self.stats.frames, k[0], k[1], k[2], tp.elapsed().as_micros(), draws.len(), vb, ib);
        }
        let shape = Arc::new(GxShape {
            draws: RefCell::new(draws),
            glyph_id,
            last_drawn: std::cell::Cell::new(self.stats.frames),
            origin,
            evicted: std::cell::Cell::new(false),
            m54_sig: std::cell::Cell::new(0),
            m54_bytes: std::cell::Cell::new(0),
            m54_mask0: std::cell::Cell::new(0),
            m54_masks: RefCell::new(Vec::new()),
            m134_short: std::cell::Cell::new(m134_short),
            m134_need: std::cell::Cell::new(m134_need),
            m138_max: std::cell::Cell::new(m138_max),
            m134_retry: std::cell::Cell::new(self.stats.frames + 1),
            m134_tries: std::cell::Cell::new(0),
            m152_try: std::cell::Cell::new((0, 0)),
            m152_gain: std::cell::Cell::new(false),
            m152_seen: std::cell::Cell::new(ruffle_render::backend::WIIFLASH_M152_DRAW.load(Rlx)),
            m147_freed: std::cell::Cell::new(crate::device::M99_FREED_KIB.load(std::sync::atomic::Ordering::Relaxed)),
            m147_last: std::cell::Cell::new(self.stats.frames),
            m147_wait: std::cell::Cell::new(false),
            m148_evicted_at: std::cell::Cell::new(0),
            m148_rebuilds: std::cell::Cell::new(0),
            m148_cost_us: std::cell::Cell::new(0),
        });
        self.shape_reg.push(Arc::downgrade(&shape));
        ShapeHandle(shape)
    }

    /// BitmapData.draw: the command list is rasterised on the CPU (the same
    /// SoftDevice GX emulation used for PC verification, with destination
    /// alpha) over the bitmap's current pixels; the texture is re-tiled and
    /// the dirty region is returned for Ruffle's CPU-side copy.
    fn render_offscreen(
        &mut self,
        handle: BitmapHandle,
        commands: CommandList,
        quality: StageQuality,
        bounds: PixelRegion,
    ) -> Option<Box<dyn SyncHandle>> {
        // Mission 154 (A2): what a slow draw did (see m154.rs)
        let r = self.m121_own.unwrap_or(bounds);
        let p = crate::m154::begin(as_gx_bitmap(&handle).map(|g| (g.width, g.height)), [r.x_min, r.y_min, r.x_max, r.y_max], &commands);
        let s = self.m154_render_offscreen(handle, commands, quality, bounds);
        crate::m154::end(p);
        s
    }
    fn is_offscreen_supported(&self) -> bool {
        self.offscreen_enabled
    }

    fn is_filter_supported(&self, filter: &Filter) -> bool {
        filters::supported(filter)
    }

    /// BitmapData.applyFilter: source region -> filter (CPU) -> destination at dest_point.
    fn apply_filter(
        &mut self,
        source: BitmapHandle,
        source_point: (u32, u32),
        source_size: (u32, u32),
        destination: BitmapHandle,
        dest_point: (i32, i32),
        filter: Filter,
    ) -> Option<Box<dyn SyncHandle>> {
        self.m110_sync(); // Mission 110: frees, rewrites or reads GPU-visible memory
        let _memtag = crate::memtag::scope(crate::memtag::FILTER);
        // Mission 151R (B2): filters know only the single texture
        if !self.m151_need_ds(&source) || !self.m151_need_ds(&destination) {
            return None;
        }
        let src = as_gx_bitmap(&source)?;
        let dst = as_gx_bitmap(&destination)?;
        let (sw, sh) = (src.width, src.height);
        let (dw, dh) = (dst.width, dst.height);
        let full = |g: &GxBitmap| {
            let t = g.tex.borrow();
            t.w == g.width && t.h == g.height
        };
        if !filters::supported(&filter) {
            self.stats.filters_unsupported += 1;
            return None;
        }
        if !full(src) || !full(dst) || (dw as u64) * (dh as u64) > OFFSCREEN_MAX_PIXELS {
            self.stats.offscreen_too_large += 1;
            return None;
        }
        let t0 = std::time::Instant::now();
        let mut s = vec![0u8; (sw * sh * 4) as usize];
        texels::untile_rgba8(src.tex.borrow().buf.0.as_slice(), sw, sh, &mut s);
        let rw = source_size.0.min(sw.saturating_sub(source_point.0));
        let rh = source_size.1.min(sh.saturating_sub(source_point.1));
        let mut region = vec![0u8; (rw * rh * 4) as usize];
        for y in 0..rh {
            let a = (((source_point.1 + y) * sw + source_point.0) * 4) as usize;
            region[(y * rw * 4) as usize..((y + 1) * rw * 4) as usize].copy_from_slice(&s[a..a + (rw * 4) as usize]);
        }
        filters::apply_m61(&mut region, rw, rh, &filter);
        let mut d = vec![0u8; (dw * dh * 4) as usize];
        texels::untile_rgba8(dst.tex.borrow().buf.0.as_slice(), dw, dh, &mut d);
        let mut bounds = PixelRegion { x_min: dw, y_min: dh, x_max: 0, y_max: 0 };
        for y in 0..rh as i32 {
            for x in 0..rw as i32 {
                let (tx, ty) = (dest_point.0 + x, dest_point.1 + y);
                if tx < 0 || ty < 0 || tx >= dw as i32 || ty >= dh as i32 {
                    continue;
                }
                let si = ((y as u32 * rw + x as u32) * 4) as usize;
                let di = ((ty as u32 * dw + tx as u32) * 4) as usize;
                d[di..di + 4].copy_from_slice(&region[si..si + 4]);
                bounds.x_min = bounds.x_min.min(tx as u32);
                bounds.y_min = bounds.y_min.min(ty as u32);
                bounds.x_max = bounds.x_max.max(tx as u32 + 1);
                bounds.y_max = bounds.y_max.max(ty as u32 + 1);
            }
        }
        if bounds.x_max <= bounds.x_min {
            bounds = PixelRegion { x_min: 0, y_min: 0, x_max: 0, y_max: 0 };
        }
        {
            let mut t = dst.tex_mut();
            texels::tile_rgba8(&d, dw, dh, dw as usize * 4, t.buf.0.as_mut_slice());
            self.dev.flush(&t.buf.0);
        }
        self.stats.filters_applied += 1;
        { let m92u = t0.elapsed().as_micros() as u64; self.stats.filters_us += m92u; m92_phase::add_us(m92_phase::FILTER, m92u); }
        // Mission 144 (C20): the core marks the WHOLE target GPU-dirty for an applyFilter (operations.rs apply_filter)
        // and copies the read-back rows as whole-bitmap rows: a sync of only the written bounds (M143) put the filtered
        // rectangle at the target's top-left corner of the CPU copy (getPixel / CPU ops then read stale or misplaced
        // pixels). The read-back is now the whole target (`d`, already made; no copy). m144-filtersync-off.txt = M143.
        if M144_FILTER_SYNC.load(Rlx) {
            let _ = bounds;
            return Some(Box::new(GxSync { rgba: d, stride: dw * 4, recycle: false, lazy: None, m139_scaled: false, m140_tiled: false }));
        }
        Some(Box::new(region_sync(&d, dw, bounds)))
    }

    fn wiiflash_filter_needs_cpu(&self, sw: u32, sh: u32, dw: u32, dh: u32) -> bool {
        sw > MAX_TEX_DIM || sh > MAX_TEX_DIM || dw > MAX_TEX_DIM || dh > MAX_TEX_DIM || (dw as u64) * (dh as u64) > OFFSCREEN_MAX_PIXELS
    }

    fn wiiflash_filter_cpu(&mut self, rgba: &mut [u8], w: u32, h: u32, filter: &Filter) -> Option<bool> {
        if !filters::supported(filter) || rgba.len() < (w as usize) * (h as usize) * 4 {
            return Some(false);
        }
        let _memtag = crate::memtag::scope(crate::memtag::FILTER);
        let t0 = std::time::Instant::now();
        let ok = filters::apply_m61(&mut rgba[..(w as usize) * (h as usize) * 4], w, h, filter);
        if ok {
            self.stats.filters_applied += 1;
        }
        { let m92u = t0.elapsed().as_micros() as u64; self.stats.filters_us += m92u; m92_phase::add_us(m92_phase::FILTER, m92u); }
        Some(ok)
    }

    fn wiiflash_scale_independent_shapes(&self) -> bool {
        M54_SHARE.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn wiiflash_shape_resident(&self, handle: &ShapeHandle) -> bool {
        (&*handle.0 as &dyn Any).downcast_ref::<GxShape>().map_or(true, |s| {
            let m152_draw = ruffle_render::backend::WIIFLASH_M152_DRAW.load(Rlx);
            if m152_draw != 0 {
                s.m152_seen.set(m152_draw);
            }
            if s.m152_missing() {
                match s.m152_due() {
                    Some(true) => return false,
                    Some(false) => {
                        M152_SHAPES_N[2].fetch_add(1, Rlx);
                        return true; // tried enough in this draw
                    }
                    None => {}
                }
            }
            if s.evicted.get() {
                // Mission 147 (A3b/B1): an evicted shape whose rebuild was refused waits for its (gated) retry frame
                return s.m147_wait.get() && !(self.stats.frames >= s.m134_retry.get() && self.m147_retry_ready(s));
            }
            // Mission 134 (E1): an incomplete shape is "not resident" at its retry frame, so its owner rebuilds it
            // (Mission 147 B1: when the progress gate lets it)
            !(s.m134_short.get() > 0 && m134e::ON.load(std::sync::atomic::Ordering::Relaxed)
                && s.m54_class().is_some() && self.stats.frames >= s.m134_retry.get() && self.m147_retry_ready(s))
        })
    }

    fn wiiflash_shape_build_refused(&mut self, handle: &ShapeHandle, bytes: usize) {
        use std::sync::atomic::Ordering::Relaxed as R;
        let Some(s) = (&*handle.0 as &dyn Any).downcast_ref::<GxShape>() else { return };
        m147g::BUILD_REFUSED.fetch_add(1, R);
        if s.m152_due() == Some(true) {
            s.m152_note();
            let need = (bytes as u64).max(64 << 10) * 4;
            let mut freed = self.m134_room(need).1;
            if freed < need {
                freed += self.m152_broad_room(need);
            }
            s.m152_gain.set(freed > 0);
            m152_trace(|| format!("conversion refused {bytes} B, try {}, room {} KiB", s.m152_try.get().1, freed >> 10));
        }
        let tries = s.m134_tries.get().saturating_add(1);
        s.m134_tries.set(tries);
        s.m134_retry.set(self.stats.frames + (1u64 << tries.min(6)));
        s.m134_need.set(s.m134_need.get().max(bytes.min(u32::MAX as usize) as u32));
        s.m147_freed.set(crate::device::M99_FREED_KIB.load(R));
        s.m147_last.set(self.stats.frames);
        if s.evicted.get() {
            s.m147_wait.set(true);
        } else if s.m134_short.get() == 0 {
            s.m134_short.set(1);
            m134e::INCOMPLETE.fetch_add(1, R);
        }
    }

    fn wiiflash_regenerate_shape(&mut self, handle: &ShapeHandle, shape: DistilledShape, bitmap_source: &dyn BitmapSource) {
        self.m110_sync(); // Mission 110: frees, rewrites or reads GPU-visible memory
        let Some(s) = (&*handle.0 as &dyn Any).downcast_ref::<GxShape>() else { return };
        if !s.evicted.get() {
            // Mission 134 (E1): retry an incomplete shape (see m134e): make room in this frame, tessellate again, keep
            // the result if it has fewer missing draws (the old buffers are retired: this frame may have drawn them).
            use std::sync::atomic::Ordering::Relaxed as R;
            if !(s.m134_short.get() > 0 && m134e::ON.load(R) && s.m54_class().is_some() && (self.stats.frames >= s.m134_retry.get() || s.m152_due() == Some(true))) {
                return;
            }
            let _memtag = crate::memtag::scope(crate::memtag::SHAPE_BUFFERS);
            m134e::RETRIES.fetch_add(1, R);
            m147g::RUN.fetch_add(1, R);
            s.m147_freed.set(crate::device::M99_FREED_KIB.load(R));
            s.m147_last.set(self.stats.frames);
            let m152 = s.m152_due() == Some(true);
            s.m152_note();
            let tries = s.m134_tries.get().saturating_add(1);
            s.m134_tries.set(tries);
            s.m134_retry.set(self.stats.frames + (1u64 << tries.min(6)));
            // Mission 138 (A): one refused vertex buffer needs ONE block: first the cheapest adjacent run for the largest
            // one refused (window eviction); the M134 pass only when that freed nothing
            let last = m152 && s.m152_try.get().1 >= 2; // Mission 152: the last try of a draw takes the broad pass
            let windowed = !last && self.m138_shape_window(s);
            if last {
                // Mission 154 (G3): the incomplete geometry goes first. Kept until now, it held as many blocks as the rebuild
                // needs (PC MODEL: 1 missing became 2). Same safe point as m152_evict_shapes: the GPU has finished.
                self.m110_pressure_drain();
                drop(std::mem::take(&mut *s.draws.borrow_mut()));
            }
            if m134r::ON.load(R) && !windowed {
                let need = s.m134_need.get() as u64 + (64 << 10) * s.m134_short.get() as u64;
                let (_, freed) = self.m134_room(if last { need * 4 } else { need });
                let mut freed = freed;
                if m152 && (last || freed < need) {
                    freed += self.m152_broad_room(need * 4);
                }
                s.m152_gain.set(freed > 0);
            }
            self.m138_fail_max = 0;
            let (f0, b0) = (self.stats.alloc_failures, self.m134_fail_bytes);
            let _small = ruffle_render::tessellator::WiiflashM152Small::rebuild(last); // Mission 152 (B4): small pieces; M154: the last try 4 KiB
            let draws = self.m54_build_draws(shape, bitmap_source, false);
            let short = (self.stats.alloc_failures - f0).min(u32::MAX as u64) as u32;
            s.m138_max.set(self.m138_fail_max.min(u32::MAX as usize) as u32);
            if windowed || short < s.m134_short.get() {
                s.m152_gain.set(true);
            }
            if m152 {
                m152_trace(|| format!("rebuild try {}: missing {} -> {short}, largest refused {} B, windowed {windowed}",
                    s.m152_try.get().1, s.m134_short.get(), s.m138_max.get()));
            }
            if last || short < s.m134_short.get() {
                let old = std::mem::replace(&mut *s.draws.borrow_mut(), draws);
                // Mission 146 (G): a display list goes with its vertex buffer (the GPU may still read both).
                for d in old {
                    let ShapeDraw { vbuf, m146, .. } = d;
                    self.m103_retired.push(vbuf);
                    if let Some(Some(l)) = m146.list.into_inner() {
                        self.m103_retired.push(Self::m146_unlist(l));
                    }
                }
                s.m134_short.set(short);
                s.m134_need.set((self.m134_fail_bytes - b0).min(u32::MAX as u64) as u32);
                if short == 0 { m134e::COMPLETED.fetch_add(1, R); } else { m134e::STILL_SHORT.fetch_add(1, R); }
                if m152 && short == 0 { M152_SHAPES_N[1].fetch_add(1, R); }
            } else {
                m134e::STILL_SHORT.fetch_add(1, R);
                drop(draws);
            }
            return;
        }
        let _memtag = crate::memtag::scope(crate::memtag::SHAPE_BUFFERS);
        if s.m152_due() == Some(true) && s.m147_wait.get() {
            s.m152_note();
        }
        let t0 = std::time::Instant::now();
        let (f0, b0) = (self.stats.alloc_failures, self.m134_fail_bytes);
        self.m138_fail_max = 0;
        let _small = ruffle_render::tessellator::WiiflashM152Small::when(s.m147_wait.get()); // Mission 152 (B4)
        let mut draws = self.m54_build_draws(shape, bitmap_source, false);
        s.m138_max.set(self.m138_fail_max.min(u32::MAX as usize) as u32);
        // Mission 134 (E1): an evicted shape rebuilt short of memory is retried later as well
        s.m134_short.set((self.stats.alloc_failures - f0).min(u32::MAX as u64) as u32);
        s.m134_need.set((self.m134_fail_bytes - b0).min(u32::MAX as u64) as u32);
        if s.m152_due().is_some() && s.m134_short.get() > 0 {
            s.m152_gain.set(true); // no room was made for it yet: the next try does
            m152_trace(|| format!("evicted shape rebuilt with {} missing, largest refused {} B", s.m134_short.get(), s.m138_max.get()));
        }
        s.m134_retry.set(self.stats.frames + 1);
        {
            let mut rest = s.m54_masks.borrow_mut();
            if draws.len() == rest.len() + 1 {
                let old = std::iter::once(s.m54_mask0.get()).chain(rest.iter().copied());
                for (d, m) in draws.iter_mut().zip(old) {
                    if d.mask_idx != m as usize {
                        self.stats.m54_mask_restored += 1;
                        d.mask_idx = (m as usize).min(d.idx.len());
                    }
                }
            }
            *rest = Vec::new();
        }
        let us = t0.elapsed().as_micros() as u64;
        m92_phase::add_us(m92_phase::REGEN, us);
        m92_phase::COUNT[m92_phase::REGEN].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if M54_VERIFY.load(std::sync::atomic::Ordering::Relaxed) && m54_signature(&draws) != s.m54_sig.get() {
            self.stats.m54_regen_mismatch += 1;
            #[cfg(not(target_os = "rvl-ios"))]
            m54_dbg::report(s as *const GxShape as usize, &draws);
        }
        let (v, ie) = m54_draw_bytes(&draws);
        *s.draws.borrow_mut() = draws;
        s.evicted.set(false);
        s.m147_wait.set(false);
        if s.m134_short.get() > 0 {
            s.m147_freed.set(crate::device::M99_FREED_KIB.load(std::sync::atomic::Ordering::Relaxed));
            s.m147_last.set(self.stats.frames);
        }
        // Mission 148 (C2): how soon the evicted shape came back, its rebuild cost, protection for its next eviction
        {
            use std::sync::atomic::Ordering::Relaxed;
            let since = self.stats.frames.saturating_sub(s.m148_evicted_at.get());
            m148s::REUSE[[60u64, 300, 1800].iter().position(|&l| since < l).unwrap_or(3)].fetch_add(1, Relaxed);
            s.m148_rebuilds.set(s.m148_rebuilds.get().saturating_add(1));
            s.m148_cost_us.set(us.min(u32::MAX as u64) as u32);
        }
        self.stats.m54_regens += 1;
        self.stats.m54_regen_bytes += (v + ie) as u64;
        self.stats.m54_regen_us += us;
        self.stats.m54_regen_worst_us = self.stats.m54_regen_worst_us.max(us);
    }

    fn wiiflash_begin_render(&mut self) {
        // Mission 53: open the cache-texture pool for this frame's preparation (closed and emptied by submit_frame).
        if M53_POOL.load(Rlx) {
            self.cache_pool.borrow_mut().open = true;
        }
    }

    fn submit_frame(&mut self, clear: Color, commands: CommandList, cache_entries: Vec<BitmapCacheEntry>) {
        let _t_submit = m92_phase::Guard(m92_phase::SUBMIT, std::time::Instant::now());
        // Mission 110: the previous frame must have finished before this one renders caches, frees or rewrites anything.
        self.m110_sync();
        // cacheAsBitmap / filtered objects: render each cache on the CPU first.
        for e in cache_entries {
            // Mission 50 (PC only, opt-in with M50_CACHE_LOG): one line per cache render with its size, filters and time.
            #[cfg(not(target_os = "rvl-ios"))]
            if std::env::var_os("M50_CACHE_LOG").is_some() {
                let (w, h) = as_gx_bitmap(&e.handle).map(|g| (g.width, g.height)).unwrap_or((0, 0));
                let fs: Vec<String> = e.filters.iter().map(|f| match f {
                    Filter::BlurFilter(b) => format!("blur {}x{} q{}", b.blur_x.to_f32(), b.blur_y.to_f32(), b.num_passes()),
                    Filter::GlowFilter(g) => format!("glow {}x{} q{} inner {} ko {}", g.blur_x.to_f32(), g.blur_y.to_f32(), g.num_passes(), g.is_inner(), g.is_knockout()),
                    Filter::DropShadowFilter(d) => format!("shadow {}x{} q{} dist {}", d.blur_x.to_f32(), d.blur_y.to_f32(), d.num_passes(), d.distance.to_f32()),
                    Filter::ColorMatrixFilter(_) => "colormatrix".to_string(),
                    _ => "other".to_string(),
                }).collect();
                let f0 = self.stats.filters_us;
                for l in &M56_LAPS { l.store(0, Rlx); }
                let px0: Vec<u64> = crate::soft::M50_PIXELS.iter().chain(crate::soft::M56_RASTER.iter()).map(|a| a.load(Rlx)).collect();
                let t = std::time::Instant::now();
                let ok = self.render_cache_entry(&e.handle, e.clear, e.commands, &e.filters);
                let total = t.elapsed().as_micros() as u64;
                let fu = self.stats.filters_us - f0;
                println!("m50cache frame {} {}x{} ok {} total {} us filters {} us other {} us | {}", self.stats.frames, w, h, ok, total, fu, total - fu, fs.join(", "));
                let px1: Vec<u64> = crate::soft::M50_PIXELS.iter().chain(crate::soft::M56_RASTER.iter()).map(|a| a.load(Rlx)).collect();
                let l: Vec<u64> = M56_LAPS.iter().map(|a| a.load(Rlx)).collect();
                println!("m56cache frame {} {}x{} laps clear {} draw {} filt {} tile {} | tris {} bbox {} rejected {} shaded {} textured {}", self.stats.frames, w, h, l[0], l[1], l[2], l[3],
                    px1[2] - px0[2], px1[0] - px0[0], px1[1] - px0[1], px1[3] - px0[3], px1[4] - px0[4]);
                if ok { self.stats.cache_renders += 1; } else { self.stats.bitmap_cache_entries_skipped += 1; m104s::add(m104s::CACHE_SKIPPED, 1); }
                continue;
            }
            let tc = std::time::Instant::now();
            // PC verification only: a simulated failure (the texture keeps its old texels, as after a real refusal)
            let sim = {
                let n = m104s::SIM_FAIL_EVERY.load(Rlx);
                n != 0 && (m104s::SIM_FAIL_COUNT.fetch_add(1, Rlx) + 1) % n == 0
            };
            let ok = !sim && self.render_cache_entry(&e.handle, e.clear, e.commands, &e.filters);
            if ok {
                self.stats.cache_renders += 1;
            } else {
                self.stats.bitmap_cache_entries_skipped += 1;
                m104s::add(m104s::CACHE_SKIPPED, 1);
            }
            if let Some(g) = as_gx_bitmap(&e.handle) {
                let mark = !ok && m104s::retry_on();
                if mark {
                    m104s::add(m104s::CACHE_RETRY_MARKED, 1);
                }
                g.m94.m104_failed.set(mark);
            }
            m92_phase::add(m92_phase::CACHE, tc);
        }
        // Mission 53: this render's cache textures all exist now.
        self.m53_close_pool();
        // Mission 52: free the kept CPU-render buffers once no CPU render has needed them for a few frames.
        if self.scratch.bytes() != 0 && self.stats.frames.saturating_sub(self.scratch.last_used_frame) >= M52_SCRATCH_IDLE_FRAMES {
            self.scratch = OffscreenScratch::default();
            self.stats.m52_scratch_releases += 1;
        }
        // Mission 116 (R15): a recycled windowed-draw buffer is freed under the same idle rule.
        if self.stats.frames.saturating_sub(self.scratch.last_used_frame) >= M52_SCRATCH_IDLE_FRAMES {
            let mut slot = M116_RECYCLE.lock().unwrap_or_else(|e| e.into_inner());
            if slot.capacity() != 0 {
                *slot = Vec::new();
            }
        }
        self.stats.draws_last_frame = 0;
        self.stats.tris_last_frame = 0;
        // Mission 126 (B): a Stage3D render-to-texture session still open on the GPU (render target left bound across
        // ticks) is copied into its target before the frame uses the EFB
        crate::s3d::gxrtt_end_open();
        // Mission 25: the last frame has finished on the GPU, so the pixel format may change here.
        self.dev.set_aa_preset(AA_PRESET.load(std::sync::atomic::Ordering::Relaxed));
        self.dev.set_hardware_aa(HARDWARE_AA.load(std::sync::atomic::Ordering::Relaxed));
        let passes = self.dev.frame_passes();
        self.stats.frame_passes = passes;
        let clear = [clear.r, clear.g, clear.b, clear.a];
        self.dev.begin_frame(clear);
        // One list per frame, replayed for the second pass: Ruffle's display list is not walked again.
        let mut commands = Some(commands);
        for pass in 0..passes {
            if pass > 0 {
                self.dev.next_pass(clear);
            }
            self.aa_pass = (passes == 2).then_some(pass as usize);
            self.mask_state = MaskState::NoMask;
            self.num_masks = 0;
            self.blend_stack.clear();
            #[cfg(not(target_os = "rvl-ios"))]
            let timer = std::time::Instant::now();
            // Mission 96: the first of two anti-aliasing passes replays the list by reference (CommandList::execute_ref:
            // same calls, handles reference-counted) instead of a deep copy of every command each frame (the M95 SM63
            // FATAL request was this copy: 9,632 B Vec<Command>). m96-submit-off.txt = the copy (M95).
            let by_ref = pass + 1 < passes && M96_SUBMIT_REF.load(std::sync::atomic::Ordering::Relaxed);
            let list = if by_ref { None } else if pass + 1 < passes { commands.clone() } else { commands.take() };
            #[cfg(not(target_os = "rvl-ios"))]
            let timer = { if pass + 1 < passes { self.test.clone_ns += timer.elapsed().as_nanos() as u64; } std::time::Instant::now() };
            let tl = std::time::Instant::now();
            if by_ref {
                if let Some(list) = commands.as_ref() {
                    list.execute_ref(self);
                }
                M96_SUBMIT_REF_PASSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            } else if let Some(list) = list {
                list.execute(self);
            }
            m92_phase::add(m92_phase::LIST, tl);
            #[cfg(not(target_os = "rvl-ios"))]
            if passes == 2 { self.test.pass_ns[pass as usize] += timer.elapsed().as_nanos() as u64; }
            self.aa_pass = None;
            if let Some((x, y)) = self.cursor {
                self.draw_cursor(x, y);
            }
            let xs = self.dev.pixel_scale_x();
            let left = self.dev.view_left();
            if let Some(v) = self.overlay.vertices(xs) {
                let mut p = DrawParams::new([1.0, 0.0, 0.0, 1.0, left, 0.0]);
                p.blend = blend::NORMAL;
                self.dev.draw(&p, Verts::Direct(v));
            }
        }
        let te = std::time::Instant::now();
        self.dev.end_frame();
        // Mission 144 (I1): the Difference backdrop buffer is freed after 120 frames without a Difference group (the
        // next frame's m110_sync waits for the GPU before anything frees; here end_frame has submitted the frame)
        if self.m144_diff_live && self.m144_diff_frame + 120 < self.stats.frames {
            self.m110_sync();
            self.dev.m144_diff_release();
            self.m144_diff_live = false;
        }
        m92_phase::add(m92_phase::END_FRAME, te);
        // Mission 155.2: pieces of cells that ended during this frame
        M1552_RETIRED.with(|r| {
            let mut r = r.borrow_mut();
            if !r.is_empty() && self.m103_retired.try_reserve(r.len()).is_ok() {
                self.m103_retired.append(&mut r);
            }
        });
        if self.dev.gpu_busy() {
            // Mission 110: the frame is in flight: what it drew stays alive until m110_sync (the lists were emptied by
            // the sync at the start of this frame; swapping moves them without allocating).
            std::mem::swap(&mut self.keep_shapes, &mut self.m110_shapes);
            std::mem::swap(&mut self.keep_bitmaps, &mut self.m110_bitmaps);
            std::mem::swap(&mut self.keep_s3d, &mut self.m110_s3d);
            std::mem::swap(&mut self.m103_retired, &mut self.m110_retired);
            crate::m110::FRAMES_IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let kib = self.m110_retired.iter().map(|b| b.0.capacity() as u64).sum::<u64>() >> 10;
            crate::m110::note_held(self.m110_shapes.len() + self.m110_bitmaps.len() + self.m110_retired.len(), kib);
            if crate::m110::checking() {
                crate::m110::frame_submitted(true);
            }
        } else if crate::m110::checking() {
            crate::m110::frame_submitted(false);
        }
        // GPU finished (end_frame waited), or the lists moved above: buffers used this frame may now be freed.
        self.keep_shapes.clear();
        self.keep_bitmaps.clear();
        self.keep_s3d.clear();
        self.m103_retired.clear();
        self.stats.frames += 1;
        m103s::frame_done();
        #[cfg(not(target_os = "rvl-ios"))]
        m103v::frame_done(self.stats.frames - 1);
        #[cfg(not(target_os = "rvl-ios"))]
        m101tex::frame_done(self.stats.frames);
        if self.stats.frames % (M54_EVERY.load(std::sync::atomic::Ordering::Relaxed).max(1) as u64) == 0 {
            self.m53_census();
        }
        // Mission 94 (PC verification only): evict everything idle for FORCE_IDLE frames, every frame.
        let force = m94r::FORCE_IDLE.load(std::sync::atomic::Ordering::Relaxed);
        if force != 0 {
            self.m94_reclaim(u64::MAX, force as u64);
        }
    }

    fn create_empty_texture(&mut self, width: NonZeroU32, height: NonZeroU32) -> Result<BitmapHandle, Error> {
        let _memtag = crate::memtag::scope(crate::memtag::TEXTURE);
        let _cat = TexCat::set(TEXCAT_CACHE);
        let (w, h) = (width.get(), height.get());
        if (w as u64) * (h as u64) > CACHE_MAX_PIXELS {
            self.stats.cache_too_large += 1;
            // Mission 144 (I4, PC only): WIIFLASH_M144_CACHELOG prints the size of every cache refused by the limit
            #[cfg(not(target_os = "rvl-ios"))]
            if std::env::var_os("WIIFLASH_M144_CACHELOG").is_some() {
                println!("m144 cache over limit: {w}x{h} ({} px, limit {CACHE_MAX_PIXELS}) frame {}", w as u64 * h as u64, self.stats.frames);
            }
            return Err(Error::Unimplemented("texture larger than the WiiFlash cache limit".into()));
        }
        if (w > MAX_TEX_DIM || h > MAX_TEX_DIM) && m104s::bigcache_on()
            && !ruffle_render::backend::WIIFLASH_M104_CACHE_FILTERED.load(std::sync::atomic::Ordering::Relaxed) {
            m104s::add(m104s::CACHE_UNCACHED, 1);
            return Err(Error::Unimplemented("cache larger than the GX texture limit (drawn without the cache)".into()));
        }
        let bytes = (w as u64) * (h as u64) * 4;
        if self.cache_live.load(std::sync::atomic::Ordering::Relaxed) as u64 + bytes > CACHE_BUDGET_BYTES {
            self.stats.cache_over_budget += 1;
            return Err(Error::Unimplemented("WiiFlash cache memory budget reached".into()));
        }
        let tex = self
            .m53_cache_texture(w, h)
            .ok_or_else(|| Error::Unimplemented("GX texture allocation failed".into()))?;
        self.cache_live.fetch_add(bytes as usize, std::sync::atomic::Ordering::Relaxed);
        self.stats.cache_peak_bytes = self.stats.cache_peak_bytes.max(self.cache_live.load(std::sync::atomic::Ordering::Relaxed) as u64);
        Ok(self.m102_new(GxBitmap {
            tex: RefCell::new(tex),
            width: w,
            height: h,
            cache_bytes: bytes,
            cache_live: Some(self.cache_live.clone()),
            backing:RefCell::new(None),backing_live:None,
            pool: Some(self.cache_pool.clone()),
            m94: M94Bmp::default(),
        }))
    }

    fn wiiflash_cache_failed(&self, handle: &BitmapHandle) -> bool {
        as_gx_bitmap(handle).is_some_and(|g| g.m94.m104_failed.get())
    }

    fn wiiflash_set_bitmap_source(&mut self, handle: &BitmapHandle, source: Box<dyn Fn() -> Option<Bitmap<'static>>>) {
        // Mission 94: only plain registered bitmaps (no CPU backing, not a cache texture) can be rebuilt this way.
        let Some(g) = as_gx_bitmap(handle) else { return };
        if g.cache_live.is_some() || g.pool.is_some() || g.backing.borrow().is_some() || g.m94.src.borrow().is_some() {
            return;
        }
        *g.m94.src.borrow_mut() = Some(source);
        g.m94.last.set(self.stats.frames);
        if self.m94_bitmaps.len() >= 1024 && self.m94_bitmaps.len().is_power_of_two() {
            self.m94_bitmaps.retain(|w| w.strong_count() > 0);
        }
        self.m94_bitmaps.push(Arc::downgrade(&handle.0));
        m94r::add(m94r::SOURCES, 1);
    }

    fn wiiflash_register_rows(&mut self, rows: &mut dyn ruffle_render::bitmap::WiiflashRows) -> Option<Result<BitmapHandle, Error>> {
        self.m137_register_rows(rows, false)
    }

    /// Mission 137 (A1): a SWF character bitmap keeps no CPU backing (never a draw target, never updated, never read
    /// back), so the backing rule does not send it to the whole-image path (switch m137-charback-off.txt).
    // Mission 155.2 (F1): see M151R_SMALL_CELLS; reached by every size and pixel source once the texture stayed refused
    // (FPAW2, physical beta 1.55.1: a 1204 x 208 bitmap was refused at 4,908 draws and never tried as cells: wider
    // than one texture, and small enough for a CPU backing, it took the whole-image path).
    fn wiiflash_register_cells(&mut self, rows: &mut dyn ruffle_render::bitmap::WiiflashRows) -> Option<BitmapHandle> {
        let (w, h) = (rows.width(), rows.height());
        if !M151R_SMALL_CELLS.load(Rlx) || w == 0 || h == 0 {
            return None;
        }
        let _memtag = crate::memtag::scope(crate::memtag::TEXTURE);
        let r = self.m151r_small_cells(rows, w, h);
        m151r_add(if r.is_some() { SMALL_CELLS } else { SMALL_CELLS_REFUSED }, 1);
        r
    }

    fn wiiflash_register_rows_immutable(&mut self, rows: &mut dyn ruffle_render::bitmap::WiiflashRows) -> Option<Result<BitmapHandle, Error>> {
        self.m137_register_rows(rows, ruffle_render::utils::WIIFLASH_M137_CHARBACK.load(Rlx))
    }
    /// Mission 115 (O1): `update_texture` with the whole image, from rows (a never-written BitmapData: one colour), for
    /// textures without a CPU backing, cache or pool. Same size: re-tiled in place band by band (no allocation). A
    /// downscaled texture (> MAX_TEX_DIM): rebuilt from the rows (the M97 box downscale, as `upload` makes it) and
    /// swapped. Evicted textures and anything else: None (the caller takes `update_texture`).
    fn wiiflash_update_rows(&mut self, handle: &BitmapHandle, rows: &mut dyn ruffle_render::bitmap::WiiflashRows) -> Option<Result<(), Error>> {
        let g = as_gx_bitmap(handle)?;
        // Mission 151R (B2): a tiles-only bitmap: its cells from the rows (transactional), else the update_texture path
        if g.m94.m151_nd.get() {
            return self.m151_rows_into_cells(g, rows, false);
        }
        let (w, h) = (rows.width(), rows.height());
        if (w, h) != (g.width, g.height) || g.cache_live.is_some() || g.pool.is_some() || g.backing.borrow().is_some() || g.m94.evicted.get() {
            return None;
        }
        let big = w > MAX_TEX_DIM || h > MAX_TEX_DIM;
        if big {
            let (fw, fh, _) = texels::m97_fit(w, h);
            if !m97b::ON.load(Rlx) || { let t = g.tex.borrow(); (t.w, t.h) != (fw, fh) } {
                return None;
            }
        } else if { let t = g.tex.borrow(); (t.w, t.h) != (w, h) } {
            return None;
        }
        self.m110_sync(); // Mission 110: frees, rewrites or reads GPU-visible memory
        let _memtag = crate::memtag::scope(crate::memtag::TEXTURE);
        let _cat = TexCat::set(TEXCAT_BITMAP);
        self.stats.texture_updates += 1;
        *g.m94.src.borrow_mut() = None;
        *g.m94.rows.borrow_mut() = None;
        if big {
            let live = g.m94.m140.borrow().is_some() && !g.m94.m140_stale.get();
            return match self.m97_tex_downscaled_from_rows(rows, true) {
                Ok(t) => {
                    *g.tex_mut() = t;
                    m115u::add(m115u::BIG, 1);
                    // Mission 144 (C19): the live tiles the write touched get the new pixels (rows read again by
                    // random access), so they stay current; else they go stale as before (display falls to the downscale)
                    if live {
                        if M144_ROW_TILES.load(Rlx) && self.m144_tiles_from_rows(g, &*rows) {
                            g.m94.m140_stale.set(false);
                            m144_add(10, 1);
                        } else {
                            m144_add(8, 1); // Mission 144 (C19 evidence): this write makes the live tiles stale
                        }
                    }
                    Some(Ok(()))
                }
                Err(Some(e)) => Some(Err(e)),
                Err(None) => None,
            };
        }
        let band_len = w as usize * 16;
        let mut band: Vec<u8> = Vec::new();
        if band.try_reserve_exact(band_len).is_err() {
            return None;
        }
        band.resize(band_len, 0);
        let mut t = g.tex_mut();
        let mut y0 = 0;
        while y0 < h {
            let n = (h - y0).min(4);
            if rows.next_rows(&mut band[..(n * w * 4) as usize]).is_err() {
                return Some(Err(Error::Unimplemented("update rows failed".into())));
            }
            texels::tile_rgba8_band(&band, w, y0, n, t.buf.0.as_mut_slice());
            y0 += 4;
        }
        self.dev.flush(&t.buf.0);
        m115u::add(m115u::SAME, 1);
        Some(Ok(()))
    }

    fn wiiflash_set_bitmap_rows_source(&mut self, handle: &BitmapHandle, source: Box<dyn Fn() -> Option<Box<dyn ruffle_render::bitmap::WiiflashRows>>>) {
        let Some(g) = as_gx_bitmap(handle) else { return };
        if g.cache_live.is_some() || g.pool.is_some() || g.backing.borrow().is_some() || g.m94.rows.borrow().is_some() {
            return;
        }
        // Mission 95: downscaled textures (> MAX_TEX_DIM) are rebuilt only by the whole-image source (it downscales).
        // Mission 97: with m97b on, from rows too (same box downscale) when the texture has the downscaled size.
        let big = g.width > MAX_TEX_DIM || g.height > MAX_TEX_DIM;
        let (fw, fh, _) = texels::m97_fit(g.width, g.height);
        let want = if big { (fw, fh) } else { (g.width, g.height) };
        if (big && !m97b::ON.load(Rlx)) || { let t = g.tex.borrow(); (t.w, t.h) != want } {
            return;
        }
        *g.m94.rows.borrow_mut() = Some(source);
    }

    fn wiiflash_set_bitmap_content_key(&mut self, handle: &BitmapHandle, key: [u8; 36]) {
        let Some(g) = as_gx_bitmap(handle) else { return };
        if g.cache_live.is_some() || g.pool.is_some() || g.backing.borrow().is_some() || g.m94.src.borrow().is_none() {
            return;
        }
        g.m94.m146_key.set(Some(key));
        crate::m143tex::kadd(crate::m143tex::K_KEYS, 1);
        // a texture not built yet (deferred handle) starts from the earlier load's exact code
        if g.m94.m102_deferred.get() && g.m94.m143.borrow().is_none() && crate::m143tex::KEYED_ON.load(Rlx)
            && crate::m143tex::ON.load(Rlx)
            && let Some(c) = crate::m143tex::keyed_take(&key)
        {
            *g.m94.m143.borrow_mut() = Some(c);
        }
    }

    fn wiiflash_reclaim(&mut self, bytes: usize) -> usize {
        self.m110_sync(); // Mission 110: frees, rewrites or reads GPU-visible memory
        // Mission 142 (B2): hot tiles not used in the last frame become their exact code first
        let c = self.m142_tile_pass(1, u32::MAX).1 as usize;
        c + self.m95_recover(bytes.saturating_sub(c))
    }

    fn wiiflash_register_deferred(&mut self, w: u32, h: u32) -> Option<BitmapHandle> {
        // Mission 102: only where the normal registration keeps no CPU backing (that copy cannot be made later from the
        // texture source); the texture gets the size the normal registration gives it (downscaled above MAX_TEX_DIM).
        // Mission 137 (A1): only SWF character bitmaps are registered deferred (they keep no CPU backing then).
        let backing = self.backing_would_fit(w, h);
        if !m102s::on() || w == 0 || h == 0 || (backing && !ruffle_render::utils::WIIFLASH_M137_CHARBACK.load(Rlx)) {
            return None;
        }
        if backing {
            // Mission 137 (A1): a character 1.36 would have decoded whole and kept a CPU copy of (counted with the rows path)
            ruffle_render::utils::m137_stats::CHAR_ROWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let (tw, th) = if w > MAX_TEX_DIM || h > MAX_TEX_DIM { let (a, b, _) = texels::m97_fit(w, h); (a, b) } else { (w, h) };
        let tex = GxTexture { buf: DmaBuf(AlignedBuf::stand_in(), true, 0), w: tw, h: th };
        let handle = self.m102_new(GxBitmap { tex: RefCell::new(tex), width: w, height: h, cache_bytes: 0, cache_live: None, backing: RefCell::new(None), backing_live: None, pool: None, m94: M94Bmp::default() });
        let g = as_gx_bitmap(&handle)?;
        g.m94.evicted.set(true);
        g.m94.m102_deferred.set(true);
        m102s::add(m102s::DEFERRED, 1);
        Some(handle)
    }

    fn register_bitmap(&mut self, bitmap: Bitmap<'_>) -> Result<BitmapHandle, Error> {
        let _memtag = crate::memtag::scope(crate::memtag::TEXTURE);
        let _m92 = m92_phase::Guard(m92_phase::BITMAP, std::time::Instant::now());
        let _cat = TexCat::set(TEXCAT_BITMAP);
        self.stats.bitmaps_registered += 1;
        if bitmap.format() == ruffle_render::bitmap::BitmapFormat::Rgb
            && M49_RGB_DIRECT.load(Rlx)
            && M45_LOW_PEAK.load(Rlx)
        {
            if let Some(r) = self.register_rgb(bitmap.data(), bitmap.width(), bitmap.height()) {
                return r;
            }
        }
        let b = bitmap.to_rgba();
        let (w, h) = (b.width(), b.height());
        let tex = self
            .upload(b.data(), w, h)
            .ok_or_else(|| Error::Unimplemented("GX texture allocation failed".into()))?;
        let backing=self.logical_backing(b.data(),w,h);
        let backing_live=backing.as_ref().map(|_|self.backing_live.clone());
        Ok(self.m102_new(GxBitmap { tex: RefCell::new(tex), width: w, height: h, cache_bytes: 0, cache_live: None,backing:RefCell::new(backing),backing_live, pool: None, m94: M94Bmp::default() }))
    }

    fn update_texture(&mut self, handle: &BitmapHandle, bitmap: Bitmap<'_>, region: PixelRegion) -> Result<(), Error> {
        self.m110_sync(); // Mission 110: frees, rewrites or reads GPU-visible memory
        let _memtag = crate::memtag::scope(crate::memtag::TEXTURE);
        let _cat = TexCat::set(TEXCAT_BITMAP);
        self.stats.texture_updates += 1;
        // Mission 151R (B2): the whole-texture update path of a tiles-only bitmap needs its downscaled texture
        if !self.m151_need_ds(handle) {
            return Err(Error::Unimplemented("update_texture: tiles-only bitmap, downscaled texture refused".into()));
        }
        let Some(g) = as_gx_bitmap(handle) else {
            return Err(Error::Unimplemented("update_texture: foreign bitmap handle".into()));
        };
        let b = bitmap.to_rgba();
        let (w, h) = (b.width(), b.height());
        if (w,h)!=(g.width,g.height){return Err(Error::Unimplemented("update_texture: bitmap dimensions changed".into()));}
        // Mission 94: written pixels are not the source's any more: never evict or rebuild this texture again.
        if g.m94.evicted.get() {
            let _ = self.m94_bitmap_resident_inner(handle); // Mission 99: a write always tries (no backoff)
        }
        *g.m94.src.borrow_mut() = None;
        *g.m94.rows.borrow_mut() = None;
        let m140_live = g.m94.m140.borrow().is_some() && !g.m94.m140_stale.get();
        if let Some(p)=g.backing.borrow_mut().as_mut(){p.copy_from_slice(b.data());}
        // Mission 143 (D): only the dirty region the core passes (its pixels outside it equal the texture's, as for the
        // wgpu backend's partial upload) is written into a same-size texture and into the tiles / tile codes it
        // touches. None = the whole bitmap (switch m143-region-off.txt, or an empty / out-of-range region).
        let rg = (crate::m143tex::REGION.load(Rlx)
            && region.x_min < region.x_max.min(w)
            && region.y_min < region.y_max.min(h))
        .then(|| [region.x_min, region.y_min, region.x_max.min(w) - region.x_min, region.y_max.min(h) - region.y_min]);
        crate::m143tex::REGION_STATS[if rg.is_some() { 0 } else { 1 }].fetch_add(1, Rlx);
        // Whole-texture re-tile (simple and correct; region-only upload is a later optimization).
        let same = {
            let t = g.tex.borrow();
            t.w == w && t.h == h
        };
        if same {
            let mut t = g.tex_mut();
            match rg {
                Some(r) => {
                    let o = ((r[1] * w + r[0]) * 4) as usize;
                    texels::tile_rgba8_region(&b.data()[o..], w as usize * 4, w, h, r, t.buf.0.as_mut_slice());
                    crate::m143tex::REGION_STATS[2].fetch_add((r[2] * r[3]) as u32 / 1024, Rlx);
                }
                None => texels::tile_rgba8(b.data(), w, h, w as usize * 4, t.buf.0.as_mut_slice()),
            }
            #[cfg(not(target_os = "rvl-ios"))]
            if crate::m143tex::VERIFY.load(Rlx) && rg.is_some() {
                let mut whole = vec![0u8; t.buf.0.as_slice().len()];
                texels::tile_rgba8(b.data(), w, h, w as usize * 4, &mut whole);
                for y in 0..h {
                    for x in 0..w {
                        assert_eq!(texels::tiled_texel(&whole, w, x, y), texels::tiled_texel(t.buf.0.as_slice(), w, x, y), "m143 region update ({x},{y})");
                    }
                }
            }
            self.dev.flush(&t.buf.0);
        } else {
            let tex = self
                .upload(b.data(), w, h)
                .ok_or_else(|| Error::Unimplemented("GX texture allocation failed".into()))?;
            *g.tex_mut() = tex;
        }
        if m140_live {
            // Mission 140 (C): the CPU pixels are complete: existing tiles get them exactly (missing tiles are the new
            // downscaled texture, as in M139); the tiles are then current again
            if let Some(tl) = g.m94.m140.borrow_mut().as_mut() {
                let ts = tl.t;
                let cols = tl.cols;
                // Mission 142 (B2): a cold tile's code is made again from the new pixels (lost if refused: that part
                // is then the downscaled texture, as a missing tile always was)
                // Mission 143 (D): only cells the dirty region touches (rg; None = all)
                let touches = |c: [u32; 4]| rg.is_none_or(|r| r[0] < c[0] + c[2] && c[0] < r[0] + r[2] && r[1] < c[1] + c[3] && c[1] < r[1] + r[3]);
                for k in 0..tl.cold.len() {
                    if tl.cold[k].is_none() {
                        continue;
                    }
                    let (i, j) = (k as u32 % cols, k as u32 / cols);
                    let c = tl.cell(w, h, i, j);
                    if !touches(c) {
                        continue;
                    }
                    let o = ((c[1] * w + c[0]) * 4) as usize;
                    let code = TexImage::zeroed(c[2], c[3]).and_then(|mut img| {
                        texels::tile_rgba8_region(&b.data()[o..], w as usize * 4, c[2], c[3], [0, 0, c[2], c[3]], img.data.as_mut_slice());
                        crate::m142tile::Cold::encode(img.data.as_slice(), c[2])
                    });
                    crate::m142tile::add(if code.is_some() { crate::m142tile::UPDATED } else { crate::m142tile::LOST }, 1);
                    tl.cold[k] = code;
                }
                for (k, slot) in tl.tiles.iter_mut().enumerate() {
                    let Some(tex) = slot.as_mut() else { continue };
                    let (i, j) = (k as u32 % cols, k as u32 / cols);
                    let (x0, y0) = (i * ts, j * ts);
                    if !touches([x0, y0, tex.w, tex.h]) {
                        continue;
                    }
                    // the region's part of this tile (tile coordinates), or the whole tile
                    let q = match rg {
                        Some(r) => {
                            let (qx0, qy0) = (r[0].max(x0), r[1].max(y0));
                            let (qx1, qy1) = ((r[0] + r[2]).min(x0 + tex.w), (r[1] + r[3]).min(y0 + tex.h));
                            [qx0 - x0, qy0 - y0, qx1 - qx0, qy1 - qy0]
                        }
                        None => [0, 0, tex.w, tex.h],
                    };
                    let o = (((y0 + q[1]) * w + x0 + q[0]) * 4) as usize;
                    texels::tile_rgba8_region(&b.data()[o..], w as usize * 4, tex.w, tex.h, q, tex.buf.0.as_mut_slice());
                    self.dev.flush(&tex.buf.0);
                }
            }
            g.m94.m140_stale.set(false);
            m140_count(T_UPDATE, 1);
            m144_add(9, 1); // Mission 144 (C19 evidence)
        }
        Ok(())
    }

    fn create_context3d(&mut self, profile: Context3DProfile) -> Result<Box<dyn Context3D>, Error> {
        // Mission 114 (O3): CPU Context3D (crate::s3d); m114-stage3d-off.txt = Mission 113 (not supported).
        if crate::s3d::ON.load(Rlx) {
            return Ok(Box::new(crate::s3d::S3dContext::new(profile)));
        }
        Err(Error::Unimplemented("Stage3D (createContext3D) is not supported by the Wii GX backend".into()))
    }
    fn debug_info(&self) -> Cow<'static, str> {
        Cow::Owned(format!("Renderer: WiiFlash GX ({}x{})", self.dims.width, self.dims.height))
    }
    fn name(&self) -> &'static str {
        "wiiflash-gx"
    }
    fn set_quality(&mut self, quality: StageQuality) {
        self.quality = quality;
    }
    fn compile_pixelbender_shader(&mut self, _shader: PixelBenderShader) -> Result<PixelBenderShaderHandle, Error> {
        Err(Error::Unimplemented("Pixel Bender shaders are not supported by the Wii GX backend".into()))
    }
    fn run_pixelbender_shader(
        &mut self,
        _handle: PixelBenderShaderHandle,
        _arguments: &[PixelBenderShaderArgument],
        _target: &PixelBenderTarget,
    ) -> Result<PixelBenderOutput, Error> {
        Err(Error::Unimplemented("Pixel Bender shaders are not supported by the Wii GX backend".into()))
    }
    fn wiiflash_m121_draw_region(&mut self, own: PixelRegion) {
        self.m121_own = Some(own);
    }

    fn wiiflash_offscreen_lost(&mut self) -> bool {
        M151R_LAST_LOST.swap(false, Rlx)
    }

    fn wiiflash_m128_adopt(&mut self, handle: &BitmapHandle, width: u32, height: u32) -> bool {
        let Some(g) = as_gx_bitmap(handle) else { return false };
        if g.m94.m128_pin.get() {
            return true;
        }
        let ok = m128_plain(g, width, height);
        if ok {
            g.m94.m128_pin.set(true);
        }
        ok
    }

    fn wiiflash_resolve_rows(
        &mut self,
        handle: Box<dyn SyncHandle>,
        rows: &mut dyn FnMut(u32, &[u8]),
    ) -> Result<(), (Error, Option<Box<dyn SyncHandle>>)> {
        // Mission 139 (A): a lazy (M121) read-back untiles one row at a time into a stack row (<= MAX_TEX_DIM texels)
        // instead of M121's region-sized Vec (an 800x600 region = 1.9 MB in ONE block on the Wii heap). Same bytes.
        self.m110_sync(); // Mission 110: reads GPU-visible memory
        let s = match (handle as Box<dyn Any>).downcast::<GxSync>() {
            Ok(s) => s,
            Err(_) => return Err((Error::Unimplemented("resolve_sync_handle: foreign sync handle".into()), None)),
        };
        let Some((h, r)) = s.lazy.as_ref() else {
            let stride = s.stride as usize;
            if stride > 0 {
                for (i, row) in s.rgba.chunks(stride).enumerate() {
                    rows(i as u32, row);
                }
            }
            return Ok(());
        };
        let Some(g) = as_gx_bitmap(h) else {
            return Err((Error::Unimplemented("m121 lazy sync: foreign bitmap".into()), Some(s as Box<dyn SyncHandle>)));
        };
        if s.m140_tiled {
            // Mission 140 (C): logical rows from the tiles (a missing tile: the downscaled texture, nearest; stale
            // tiles: the texture alone, which another path wrote after the tiled draw)
            let (rw, rh) = (r.width(), r.height());
            let mut out: Vec<u8> = Vec::new();
            if out.try_reserve_exact(rw as usize * 4).is_err() {
                return Err((Error::Unimplemented("m140 tiled sync: row refused".into()), Some(s as Box<dyn SyncHandle>)));
            }
            out.resize(rw as usize * 4, 0);
            let f = g.width.max(g.height).div_ceil(MAX_TEX_DIM).max(1);
            let b = g.m94.m140.borrow();
            let sc = g.tex.borrow();
            let tl = b.as_ref().filter(|_| !g.m94.m140_stale.get());
            if tl.is_none() {
                m140_count(T_ROWS_STALE, 1);
            }
            // Mission 146 (J3): code (cold) tiles decoded once per 4-row block row into a small per-column buffer
            // (exactly M140Tiles::px per texel), instead of one code search per texel (a 2880 x 1501 read-back: 4.3 M
            // searches). Fallible scratch; refused = the per-texel loop below.
            let mut fast = false;
            if let Some(tl) = tl.filter(|_| M146_TILE_ROWS.load(Rlx)) {
                let (ts, cols) = (tl.t, tl.cols);
                let (c0, c1) = (r.x_min / ts, (r.x_max - 1) / ts);
                let per = (ts.next_multiple_of(4) / 4 * 16) as usize;
                let ncol = (c1 - c0 + 1) as usize;
                let mut buf: Vec<[u8; 4]> = Vec::new();
                let mut key: Vec<u32> = Vec::new();
                if buf.try_reserve_exact(per * ncol).is_ok() && key.try_reserve_exact(ncol).is_ok() {
                    buf.resize(per * ncol, [0; 4]);
                    key.resize(ncol, u32::MAX);
                    fast = true;
                    for y in 0..rh {
                        let ly = r.y_min + y;
                        let j = ly / ts;
                        let ty = ly - j * ts;
                        let bkey = j * (ts / 4 + 1) + ty / 4;
                        for x in 0..rw {
                            let lx = r.x_min + x;
                            let i = lx / ts;
                            let k = (j * cols + i) as usize;
                            let tx = lx - i * ts;
                            let p = if let Some(t) = tl.tiles[k].as_ref() {
                                texels::tiled_texel(t.buf.0.as_slice(), t.w, tx, ty)
                            } else if let Some(cd) = tl.cold[k].as_ref() {
                                let ci = (i - c0) as usize;
                                let b = &mut buf[ci * per..(ci + 1) * per];
                                if key[ci] != bkey {
                                    cd.block_row(ty / 4, b);
                                    key[ci] = bkey;
                                }
                                b[((tx / 4) * 16 + (ty % 4) * 4 + tx % 4) as usize]
                            } else {
                                m140_tex_px(&sc, f, lx, ly)
                            };
                            out[x as usize * 4..x as usize * 4 + 4].copy_from_slice(&p);
                        }
                        rows(y, &out);
                    }
                    M146_TILE_ROWS_N.fetch_add(1, Rlx);
                }
            }
            if !fast {
            for y in 0..rh {
                for x in 0..rw {
                    let (lx, ly) = (r.x_min + x, r.y_min + y);
                    let p = tl.and_then(|tl| tl.px(lx, ly)).unwrap_or_else(|| m140_tex_px(&sc, f, lx, ly));
                    out[x as usize * 4..x as usize * 4 + 4].copy_from_slice(&p);
                }
                rows(y, &out);
            }
            }
            m140_count(T_ROWS, 1);
            return Ok(());
        }
        if s.m139_scaled {
            // Mission 139 (E): logical rows from the downscaled texture, nearest texel (one texture row untiled at a time)
            let t = g.tex.borrow();
            let (tw, th) = (t.w, t.h);
            if g.backing.borrow().is_some() || tw > MAX_TEX_DIM || tw == 0 || th == 0 {
                drop(t);
                return Err((Error::Unimplemented("m139 scaled sync: the texture changed".into()), Some(s as Box<dyn SyncHandle>)));
            }
            let (rw, rh) = (r.width(), r.height());
            let mut trow = [0u8; MAX_TEX_DIM as usize * 4];
            let mut out: Vec<u8> = Vec::new();
            if out.try_reserve_exact(rw as usize * 4).is_err() {
                drop(t);
                return Err((Error::Unimplemented("m139 scaled sync: row refused".into()), Some(s as Box<dyn SyncHandle>)));
            }
            out.resize(rw as usize * 4, 0);
            let mut last = u32::MAX;
            for y in 0..rh {
                let ty = (((r.y_min + y) as u64 * th as u64) / g.height as u64).min(th as u64 - 1) as u32;
                if ty != last {
                    texels::untile_rgba8_region(t.buf.0.as_slice(), tw, [0, ty, tw, 1], &mut trow[..tw as usize * 4]);
                    for x in 0..rw {
                        let tx = (((r.x_min + x) as u64 * tw as u64) / g.width as u64).min(tw as u64 - 1) as usize;
                        out[x as usize * 4..x as usize * 4 + 4].copy_from_slice(&trow[tx * 4..tx * 4 + 4]);
                    }
                    last = ty;
                }
                rows(y, &out);
            }
            M139_SCALED[2].fetch_add(1, Rlx);
            return Ok(());
        }
        let ok = {
            let t = g.tex.borrow();
            t.w == g.width && t.h == g.height && g.backing.borrow().is_none() && g.width <= MAX_TEX_DIM
        };
        if !ok {
            return Err((Error::Unimplemented("m121 lazy sync: the texture is not the plain bitmap any more".into()), Some(s as Box<dyn SyncHandle>)));
        }
        let (rw, rh) = (r.width(), r.height());
        let mut row = [0u8; MAX_TEX_DIM as usize * 4];
        let t = g.tex.borrow();
        for y in 0..rh {
            texels::untile_rgba8_region(t.buf.0.as_slice(), g.width, [r.x_min, r.y_min + y, rw, 1], &mut row[..rw as usize * 4]);
            rows(y, &row[..rw as usize * 4]);
        }
        M121_STATS[3].fetch_add(1, Rlx);
        M121_STATS[4].fetch_add((rw * rh) as u64, Rlx);
        Ok(())
    }

    fn resolve_sync_handle(&mut self, handle: Box<dyn SyncHandle>, with_rgba: RgbaBufRead) -> Result<(), Error> {
        self.m110_sync(); // Mission 110: frees, rewrites or reads GPU-visible memory
        match (handle as Box<dyn Any>).downcast::<GxSync>() {
            Ok(s) if s.m139_scaled || s.m140_tiled => {
                // Mission 139 (E): the whole region assembled from the row reader
                let (rw, rh) = s.lazy.as_ref().map(|(_, r)| (r.width(), r.height())).unwrap_or((0, 0));
                let mut v: Vec<u8> = Vec::new();
                if v.try_reserve_exact((rw * rh * 4) as usize).is_err() {
                    return Err(Error::Unimplemented("m139 scaled sync: region refused".into()));
                }
                let mut fill = |_y: u32, row: &[u8]| v.extend_from_slice(row);
                self.wiiflash_resolve_rows(s, &mut fill).map_err(|e| e.0)?;
                with_rgba(&v, rw * 4);
                Ok(())
            }
            Ok(s) => {
                if let Some((h, r)) = s.lazy.as_ref() {
                    // Mission 121 (C): the region from the texture (made only for plain, unbacked, unsourced bitmaps,
                    // which nothing replaces while Ruffle holds this sync)
                    let g = as_gx_bitmap(h).ok_or_else(|| Error::Unimplemented("m121 lazy sync: foreign bitmap".into()))?;
                    let t = g.tex.borrow();
                    if t.w != g.width || t.h != g.height || g.backing.borrow().is_some() {
                        return Err(Error::Unimplemented("m121 lazy sync: the texture is not the plain bitmap any more".into()));
                    }
                    let (rw, rh) = (r.width(), r.height());
                    // Mission 152 (B3): fallible (a whole 720 x 480 read-back is 1.4 MB in one block)
                    let mut v: Vec<u8> = Vec::new();
                    if v.try_reserve_exact((rw * rh * 4) as usize).is_err() {
                        return Err(Error::Unimplemented("m121 lazy sync: region refused".into()));
                    }
                    v.resize((rw * rh * 4) as usize, 0);
                    if rw > 0 && rh > 0 {
                        texels::untile_rgba8_region(t.buf.0.as_slice(), g.width, [r.x_min, r.y_min, rw, rh], &mut v);
                    }
                    M121_STATS[3].fetch_add(1, Rlx);
                    M121_STATS[4].fetch_add((rw * rh) as u64, Rlx);
                    with_rgba(&v, rw * 4);
                    return Ok(());
                }
                with_rgba(&s.rgba, s.stride);
                Ok(())
            }
            Err(_) => Err(Error::Unimplemented("resolve_sync_handle: foreign sync handle".into())),
        }
    }
}

impl<D: GxDevice + 'static> CommandHandler for GxRenderBackend<D> {
    fn render_bitmap(
        &mut self,
        bitmap: BitmapHandle,
        transform: Transform,
        smoothing: bool,
        pixel_snapping: PixelSnapping,
        region: PixelRegion,
    ) {
        self.note_command(0);
        let Some(g) = as_gx_bitmap(&bitmap) else { return };
        if g.width > texels::MAX_TEX_DIM || g.height > texels::MAX_TEX_DIM {
            M140_OVERSIZED_USE[0].fetch_add(1, Rlx); // Mission 140 (C): oversized bitmap shown as a Bitmap
        }
        let mut matrix = transform.matrix;
        pixel_snapping.apply(&mut matrix);
        if !self.drawing_mask() && g.m94.m140.borrow().is_some() && self.m140_render_bitmap_tiled(&bitmap, g, &matrix, &transform, smoothing, region) {
            return; // Mission 140 (C)
        }
        // Mission 151R (B2): a tiles-only bitmap drawn another way (a mask) needs its downscaled texture
        if g.m94.m151_nd.get() && !self.m151_materialize(g) {
            return;
        }
        let (rw, rh) = (region.width() as f32, region.height() as f32);
        let (bw, bh) = (g.width as f32, g.height as f32);
        let c = [255; 4];
        let v = |x: f32, y: f32| GxVertex { x, y, rgba: c };
        let verts = [v(0., 0.), v(rw, 0.), v(rw, rh), v(0., 0.), v(rw, rh), v(0., rh)];
        let mut p = DrawParams::new(matrix6(&matrix));
        self.apply_mask_state(&mut p);
        if m103s::on() && !self.drawing_mask() && (g.m94.m103_crop.get()[2] != 0 || g.m94.evicted.get()) {
            // Mission 103: a whole-bitmap draw needs the whole image: a crop texture is replaced (freed after end_frame),
            // and a deferred / evicted one is built now (lazy registration defers SWF bitmaps until their first draw).
            if g.m94.m103_crop.get()[2] != 0 {
                let old = std::mem::replace(&mut g.tex_mut().buf, DmaBuf(AlignedBuf::stand_in(), true, 0));
                self.m103_retired.push(old);
                g.m94.evicted.set(true);
                g.m94.m107_crop.set(true); // Mission 107: rebuild reason
                m103s::add(m103s::CROP_GROW, 1);
            }
            g.m94.m103_want.set([0, 0, g.width, g.height]);
            if !self.m94_bitmap_resident(&bitmap) {
                m103s::add(m103s::CROP_SKIP, 1);
                return;
            }
        }
        if !self.drawing_mask() {
            let t = g.tex.borrow();
            #[cfg(not(target_os = "rvl-ios"))]
            if m105b::LOG.load(std::sync::atomic::Ordering::Relaxed) {
                println!("m105bmp f={} img={:x} {}x{} region=[{},{},{},{}] tex={}x{} stand_in={} crop={:?} evicted={}", self.stats.frames,
                    g as *const GxBitmap as usize, g.width, g.height, region.x_min, region.y_min, region.width(), region.height(),
                    t.w, t.h, t.buf.0.is_stand_in(), g.m94.m103_crop.get(), g.m94.evicted.get());
            }
            if t.buf.0.is_stand_in() {
                self.stats.m53_busy_texture_draws += 1;
                return;
            }
            p.tex = t.buf.0.as_ptr();
            p.tex_w = t.w as u16;
            p.tex_h = t.h as u16;
            p.linear = smoothing as u8;
            p.tm = [1.0 / bw, 0.0, region.x_min as f32 / bw, 0.0, 1.0 / bh, region.y_min as f32 / bh];
        }
        self.set_color_transform(&mut p, &transform);
        p.blend = self.current_blend(true);
        self.premultiplied_texture_ct(&mut p);
        self.keep_bitmaps.push(bitmap.clone());
        self.submit(&p, Verts::Direct(&verts), 2);
    }

    fn render_stage3d(&mut self, bitmap: BitmapHandle, transform: Transform) {
        // Mission 114 (O3): the presented Stage3D frame (crate::s3d::S3dFront) drawn as a bitmap; its GX texture is
        // re-made / updated when a new frame was presented.
        let Some(front) = (&*bitmap.0 as &dyn Any).downcast_ref::<crate::s3d::S3dFront>() else {
            self.stats.stage3d_unsupported += 1;
            return;
        };
        let (w, h) = front.size.get();
        if w == 0 || h == 0 {
            return;
        }
        let key = Arc::as_ptr(&bitmap.0) as *const () as usize;
        // Mission 118: a frame for the GPU (s3dgx.rs): replayed in this pass, kept until the GPU has finished
        let gx_frame = front.gx.borrow().clone();
        if let Some(fr) = gx_frame {
            if self.drawing_mask() {
                return;
            }
            let fno = front.frame_no.get();
            if self.s3d_gx_flushed != (key, fno) {
                for (b, dirty) in &fr.keep {
                    if *dirty {
                        self.dev.flush(b);
                    }
                }
                self.s3d_gx_flushed = (key, fno);
            }
            let m = matrix6(&transform.matrix);
            self.dev.s3d_begin(&m, fr.w, fr.h);
            for op in &fr.ops {
                match op {
                    crate::s3dgx::Op::Clear { rgba, color, depth } => self.dev.s3d_clear(*rgba, *color, *depth),
                    crate::s3dgx::Op::Draw { p, seg, first, n } => {
                        let mut p = *p;
                        p.m = m;
                        if let Some(v) = fr.verts.slice(*seg, *first, *n) {
                            self.dev.s3d_draw(&p, v);
                        }
                    }
                }
            }
            self.dev.s3d_end();
            crate::s3dgx::cnt(crate::s3dgx::c::REPLAYS, 1);
            self.keep_s3d.push(fr);
            return;
        }
        let fno = front.frame_no.get();
        let stale = !matches!(&self.s3d_front, Some((k, g, _, sz)) if *k == key && *g == fno && *sz == (w, h));
        if stale {
            let same = matches!(&self.s3d_front, Some((k, _, _, sz)) if *k == key && *sz == (w, h));
            let img = front.img.borrow();
            if same {
                let handle = self.s3d_front.as_ref().map(|f| f.2.clone()).expect("stage3d texture");
                let _ = self.update_texture(&handle, Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgba, img.as_slice()), PixelRegion::for_whole_size(w, h));
                if let Some(f) = &mut self.s3d_front {
                    f.1 = fno;
                }
            } else {
                match self.register_bitmap(Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgba, img.as_slice())) {
                    Ok(handle) => self.s3d_front = Some((key, fno, handle, (w, h))),
                    Err(_) => {
                        self.stats.stage3d_unsupported += 1;
                        return;
                    }
                }
            }
        }
        let Some(handle) = self.s3d_front.as_ref().map(|f| f.2.clone()) else { return };
        self.render_bitmap(handle, transform, false, PixelSnapping::Never, PixelRegion::for_whole_size(w, h));
    }

    fn render_shape(&mut self, shape: ShapeHandle, transform: Transform) {
        self.note_command(1);
        let Some(s) = (&*shape.0 as &dyn Any).downcast_ref::<GxShape>() else { return };
        s.last_drawn.set(self.stats.frames);
        if s.m54_evictable() {
            self.stats.m54_static_draws += 1;
        }
        if s.evicted.get() {
            // Mission 54: not expected (Graphic rebuilds before drawing); counted and visible in the report.
            self.stats.m54_evicted_draws += 1;
            return;
        }
        let draws = s.draws.borrow();
        let m = matrix6(&transform.matrix);
        let mut base = DrawParams::new(m);
        self.apply_mask_state(&mut base);
        self.set_color_transform(&mut base, &transform);
        let masking = self.drawing_mask();
        #[cfg(not(target_os = "rvl-ios"))]
        let vis_census = m103v::wanted(self.stats.frames);
        // Mission 103: a shape that cannot change any pixel is not drawn, and its textures are neither rebuilt nor marked
        // as drawn (see m103s).
        if !masking && m103s::cull_on() {
            let class = self.m103_invisible(&draws, &transform, &m);
            if class != 0 {
                m103s::add(if class == 1 { m103s::CULL_ALPHA } else { m103s::CULL_OFF }, 1);
                let frame = self.stats.frames;
                for d in draws.iter() {
                    if let DrawKind::Bitmap { handle, .. } = &d.kind {
                        let Some(g) = as_gx_bitmap(handle) else { continue };
                        let ev = g.m94.evicted.get();
                        if ev {
                            m103s::add(m103s::CULL_EVICTED, 1);
                        }
                        if g.m94.m103_cull.replace(frame) != frame {
                            let b = if ev { 0 } else { g.tex.borrow().buf.0.capacity() };
                            m103s::ACC[1].fetch_add(b.min(u32::MAX as usize) as u32, std::sync::atomic::Ordering::Relaxed);
                            m103s::ACC[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            #[cfg(not(target_os = "rvl-ios"))]
                            if vis_census {
                                let (fw, fh, _) = texels::m97_fit(g.width, g.height);
                                m103v::note(Arc::as_ptr(&handle.0) as *const u8 as usize, class, g.width, g.height,
                                            texels::tiled_size(fw, fh) as u64, !ev, 0.0, self.m103_rect(&draws, &m).unwrap_or([0.0; 4]));
                            }
                        }
                    }
                }
                return;
            }
        }
        for (draw_index,d) in draws.iter().enumerate() {
            // Coverage replaces both edge lines and fill, only when enabled.
            // A failed/unsupported bounded build retains the Mission 11 path.
            if s.glyph_id!=0 && glyph_coverage_enabled() && !masking && self.offscreen.is_none() && !self.m60_rtt &&
                GLYPH_AA.load(std::sync::atomic::Ordering::Relaxed)!=0 && matches!(d.kind,DrawKind::Color) {
                if d.aa_lines {continue;}
                let mut gp=base; gp.blend=self.current_blend(false);
                if self.draw_glyph_coverage(s.glyph_id,draw_index,d,&gp) {continue;}
                // Coverage fallback still draws the original outline pass below.
                for edge in draws.get(draw_index.wrapping_sub(1)).filter(|v| v.aa_lines) {
                    let mut ep=gp; ep.prim=prim::LINES;
                    let a=GLYPH_AA.load(std::sync::atomic::Ordering::Relaxed) as i32;
                    ep.mul[3]=(ep.mul[3] as i32*a/255) as i16;
                    ep.add[3]=(ep.add[3] as i32*a/255) as i16;
                    self.dev_draw_cached(&ep,edge.dverts(&edge.idx),Some(&edge.bounds));
                }
            }
            let n = if masking { d.mask_idx } else { d.idx.len() };
            if n == 0 {
                continue;
            }
            let mut p = base;
            p.blend = self.current_blend(false);
            if !masking {
                match &d.kind {
                    DrawKind::Color => {}
                    DrawKind::Gradient { slot, wrap_s, wrap_t, tm } => {
                        // Mission 94: bake again if the texture was evicted (same inputs, same texels)
                        let Some(tex) = self.m94_grad_tex(slot) else { continue };
                        slot.last.set(self.stats.frames);
                        p.tex = tex.buf.0.as_ptr();
                        p.tex_w = tex.w as u16;
                        p.tex_h = tex.h as u16;
                        p.wrap_s = *wrap_s;
                        p.wrap_t = *wrap_t;
                        p.tm = *tm;
                        p.linear = 1;
                    }
                    DrawKind::Bitmap { handle, tm, linear, wrap } => {
                        let Some(g) = as_gx_bitmap(handle) else { continue };
                        // Mission 151R (B2): a tiles-only BitmapData as a fill: its downscaled texture first
                        if g.m94.m151_nd.get() && !self.m151_materialize(g) {
                            continue;
                        }
                        if (g.width > MAX_TEX_DIM || g.height > MAX_TEX_DIM) && g.m94.rows.borrow().is_none() {
                            M140_OVERSIZED_USE[1].fetch_add(1, Rlx); // Mission 140 (C): oversized BitmapData as a fill
                        }
                        // Mission 104: an image larger than MAX_TEX_DIM is drawn from the full-resolution tile that holds
                        // this draw's footprint (built once when missing; no growth, no downscale).
                        let m104t = if (g.width > MAX_TEX_DIM || g.height > MAX_TEX_DIM) && m104s::tiles_on()
                            && g.m94.rows.borrow().is_some() && g.backing.borrow().is_none()
                            && self.m106_use_tiles(g, d, tm, *wrap)
                        {
                            let t = Self::m103_footprint(d, tm, g.width, g.height, *wrap).and_then(|fp| self.m104_tile(g, fp));
                            if t.is_none() {
                                m104s::add(m104s::FALLBACK, 1);
                            }
                            t
                        } else {
                            None
                        };
                        if let Some((ptr, tw, th, rect)) = m104t {
                            self.m105_note(g, m105b::TILE, Self::m103_footprint(d, tm, g.width, g.height, *wrap), rect, tw, th);
                            #[cfg(not(target_os = "rvl-ios"))]
                            if m105b::LOG.load(std::sync::atomic::Ordering::Relaxed) {
                                let vs = d.verts(); // Mission 144 (F2)
                                let used: Vec<GxVertex> = d.idx[..n].iter().map(|&i| vs[i as usize]).collect();
                                println!("m105tile f={} tm={:?} wrap={} linear={} nverts={} bounds={:?} used_bounds={:?} idx_max={} masking={}",
                                    self.stats.frames, tm, wrap, linear, d.nverts, d.bounds.get(), device::object_bounds(&used),
                                    d.idx[..n].iter().max().copied().unwrap_or(0), masking);
                            }
                            g.m94.last.set(self.stats.frames);
                            p.tex = ptr;
                            p.tex_w = tw as u16;
                            p.tex_h = th as u16;
                            p.wrap_s = *wrap;
                            p.wrap_t = *wrap;
                            p.tm = Self::m103_rebase(tm, g.width, g.height, rect);
                            p.linear = *linear as u8;
                            p.blend = self.current_blend(true);
                            self.premultiplied_texture_ct(&mut p);
                        } else {
                        // Mission 103: the texels this draw can sample; a crop texture that lacks them is rebuilt larger.
                        let big = g.width > MAX_TEX_DIM || g.height > MAX_TEX_DIM;
                        if m103s::crop_on() && (!big || m103s::big_on()) && g.m94.rows.borrow().is_some() && g.backing.borrow().is_none()
                            && (g.m94.evicted.get() || g.m94.m103_crop.get()[2] != 0 || (big && g.m94.m103_want.get()[2] == 0))
                        {
                            let fp = Self::m103_footprint(d, tm, g.width, g.height, *wrap).unwrap_or([0, 0, g.width, g.height]);
                            // Mission 134 (B2): only the visible box of a non-repeating fill (see m134b)
                            let fp = if *wrap == wrap::CLAMP && m134b::ON.load(std::sync::atomic::Ordering::Relaxed) {
                                let n = m134b::narrow(fp, g.m94.m134_bbox.get());
                                if n != fp { m134b::NARROWED.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
                                n
                            } else { fp };
                            let mut want = g.m94.m103_want.get();
                            let mut m142_box = false;
                            if *wrap == wrap::CLAMP && g.m94.evicted.get() && g.m94.m134_bbox.get()[2] != 0 && want == [0, 0, g.width, g.height]
                                && fp != want && m134b::ON.load(std::sync::atomic::Ordering::Relaxed)
                            {
                                want = [0; 4]; // Mission 134 (B2): an evicted whole texture comes back as its visible box
                                m142_box = true;
                            }
                            if want[2] == 0 || !Self::m103_contains(want, fp) {
                                let mut nw = Self::m103_next_want(want, fp, g.width, g.height);
                                // Mission 142 (D): that box itself (on the 4-texel grid), not the footprint under the 60 %
                                // limit of growing crops: every non-repeating fill of this image is narrowed to the box, so a
                                // box crop never has to grow. Used when it saves >= 10 % (JFC fighter frames: boxes 63-92 %).
                                if m142_box && M142_BOX_CROP.load(std::sync::atomic::Ordering::Relaxed) && !big {
                                    let bb = g.m94.m134_bbox.get();
                                    let (x0, y0) = (bb[0] / 4 * 4, bb[1] / 4 * 4);
                                    let (x1, y1) = ((bb[0] + bb[2]).div_ceil(4).saturating_mul(4).min(g.width),
                                                    (bb[1] + bb[3]).div_ceil(4).saturating_mul(4).min(g.height));
                                    let c = [x0, y0, x1 - x0, y1 - y0];
                                    if c[2] != 0 && c[3] != 0 && Self::m103_contains(c, fp)
                                        && texels::tiled_size(c[2], c[3]) * 10 <= texels::tiled_size(g.width, g.height) * 9
                                    {
                                        if nw != c {
                                            M142_BOX_CROPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                        }
                                        nw = c;
                                    }
                                }
                                if want[2] != 0 && want != [0, 0, g.width, g.height] {
                                    let n = g.m94.m103_grows.get().saturating_add(1);
                                    g.m94.m103_grows.set(n);
                                    if n >= m103s::CROP_MAX_GROWS {
                                        if n == m103s::CROP_MAX_GROWS {
                                            m103s::add(m103s::CROP_CAPPED, 1);
                                        }
                                        nw = [0, 0, g.width, g.height];
                                    }
                                }
                                g.m94.m103_want.set(nw);
                                if big && want[2] == 0 && !g.m94.evicted.get() && g.m94.m103_crop.get()[2] == 0 && nw != [0, 0, g.width, g.height] && !g.m94.m128_pin.get() {
                                    // first draw of a resident downscaled texture: replaced by a full-resolution crop
                                    // (earlier draws of this frame may use it: freed after end_frame)
                                    let old = std::mem::replace(&mut g.tex_mut().buf, DmaBuf(AlignedBuf::stand_in(), true, 0));
                                    self.m103_retired.push(old);
                                    g.m94.evicted.set(true);
                                    g.m94.m107_crop.set(true); // Mission 107: rebuild reason
                                }
                            }
                            let cur = g.m94.m103_crop.get();
                            if !g.m94.evicted.get() && cur[2] != 0 && !Self::m103_contains(cur, fp) {
                                // earlier draws of this frame may use the old texture: it is freed after end_frame
                                let old = std::mem::replace(&mut g.tex_mut().buf, DmaBuf(AlignedBuf::stand_in(), true, 0));
                                self.m103_retired.push(old);
                                g.m94.evicted.set(true);
                                g.m94.m107_crop.set(true); // Mission 107: rebuild reason
                                m103s::add(m103s::CROP_GROW, 1);
                                if !self.m94_bitmap_resident(handle) {
                                    m103s::add(m103s::CROP_SKIP, 1);
                                    if big { self.m105_note(g, m105b::SKIPPED, Some(fp), [0; 4], 0, 0); }
                                    continue;
                                }
                            }
                        }
                        // Mission 94: rebuild an evicted SWF bitmap texture from its source before drawing with it
                        if g.m94.evicted.get() && !self.m94_bitmap_resident(handle) {
                            if big { self.m105_note(g, m105b::SKIPPED, None, [0; 4], 0, 0); }
                            #[cfg(not(target_os = "rvl-ios"))]
                            if vis_census {
                                let (fw, fh, _) = texels::m97_fit(g.width, g.height);
                                m103v::note(Arc::as_ptr(&handle.0) as *const u8 as usize, 3, g.width, g.height,
                                            texels::tiled_size(fw, fh) as u64, false, 0.0, self.m103_rect(&draws, &m).unwrap_or([0.0; 4]));
                            }
                            continue;
                        }
                        g.m94.last.set(self.stats.frames);
                        if g.m94.m103_vis.replace(self.stats.frames) != self.stats.frames {
                            let b = g.tex.borrow().buf.0.capacity();
                            m103s::ACC[0].fetch_add(b.min(u32::MAX as usize) as u32, std::sync::atomic::Ordering::Relaxed);
                            m103s::ACC[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        let t = g.tex.borrow();
                        if t.buf.0.is_stand_in() {
                            self.stats.m53_busy_texture_draws += 1;
                            if big { drop(t); self.m105_note(g, m105b::SKIPPED, None, [0; 4], 0, 0); }
                            continue;
                        }
                        if big {
                            let c = g.m94.m103_crop.get();
                            let rect = if c[2] != 0 { c } else { [0, 0, g.width, g.height] };
                            let (tw, th) = (t.w, t.h);
                            drop(t);
                            self.m105_note(g, m105b::CROP, Self::m103_footprint(d, tm, g.width, g.height, *wrap), rect, tw, th);
                        }
                        let t = g.tex.borrow();
                        p.tex = t.buf.0.as_ptr();
                        p.tex_w = t.w as u16;
                        p.tex_h = t.h as u16;
                        p.wrap_s = *wrap;
                        p.wrap_t = *wrap;
                        p.tm = *tm;
                        let c = g.m94.m103_crop.get();
                        if c[2] != 0 && (t.w, t.h) == (c[2], c[3]) {
                            p.tm = Self::m103_rebase(tm, g.width, g.height, c);
                        }
                        p.linear = *linear as u8;
                        p.blend = self.current_blend(true);
                        #[cfg(not(target_os = "rvl-ios"))]
                        if vis_census {
                            let mag = m101tex::magnification(&p) * self.dev.pixel_scale_x() as f64;
                            m103v::note(Arc::as_ptr(&handle.0) as *const u8 as usize, 0, g.width, g.height,
                                        t.buf.0.capacity() as u64, true, mag, self.m103_rect(&draws, &m).unwrap_or([0.0; 4]));
                        }
                        drop(t);
                        self.premultiplied_texture_ct(&mut p);
                        }
                    }
                }
            }
            if d.aa_lines {
                let a = GLYPH_AA.load(std::sync::atomic::Ordering::Relaxed);
                if a == 0 {
                    continue;
                }
                p.prim = prim::LINES;
                p.mul[3] = (p.mul[3] as i32 * a as i32 / 255) as i16;
                p.add[3] = (p.add[3] as i32 * a as i32 / 255) as i16;
            }
            let idx = &d.idx[..n];
            self.stats.draws_last_frame += 1;
            self.stats.tris_last_frame += (n / 3) as u32;
            // Mission 146 (G): a full draw of a hot shape draw goes through its display list.
            let list = if n == d.idx.len() && self.offscreen.is_none() { d.m146_list(p.prim, &mut self.dev) } else { None };
            self.dev_draw_cached_dl(&p, d.dverts(idx), Some(&d.bounds), list);
            let edge_alpha = EDGE_AA.load(std::sync::atomic::Ordering::Relaxed);
            if edge_alpha != 0 && s.glyph_id == 0 && !masking && !d.aa_lines && self.offscreen.is_none() && !self.m60_rtt && !matches!(d.kind, DrawKind::Bitmap { .. }) {
                let edges = d.edges.get_or_init(|| boundary_edges(&d.idx));
                if !edges.is_empty() {
                    let mut ep = p;
                    ep.prim = prim::LINES;
                    ep.mul[3] = (ep.mul[3] as i32 * edge_alpha as i32 / 255) as i16;
                    ep.add[3] = (ep.add[3] as i32 * edge_alpha as i32 / 255) as i16;
                    self.stats.edge_lines += (edges.len() / 2) as u64;
                    self.stats.edge_draws += 1;
                    self.dev_draw_cached(&ep, d.dverts(edges), Some(&d.bounds));
                }
            }
        }
        drop(draws);
        self.keep_shapes.push(shape);
    }

    fn render_alpha_mask(&mut self, maskee_commands: CommandList, _mask_commands: CommandList) {
        // Same fallback as Ruffle's WebGL backend: content drawn without the alpha mask.
        self.stats.alpha_mask_unclipped += 1;
        maskee_commands.execute(self);
    }

    fn draw_rect(&mut self, color: Color, matrix: Matrix) {
        self.draw_unit_quad(color, matrix, prim::TRIANGLES);
    }
    fn draw_line(&mut self, color: Color, mut matrix: Matrix) {
        matrix.tx += Twips::HALF_PX;
        matrix.ty += Twips::HALF_PX;
        self.draw_unit_quad(color, matrix, prim::LINES);
    }
    fn draw_line_rect(&mut self, color: Color, mut matrix: Matrix) {
        matrix.tx += Twips::HALF_PX;
        matrix.ty += Twips::HALF_PX;
        self.draw_unit_quad(color, matrix, prim::LINESTRIP);
    }

    fn push_mask(&mut self) {
        self.note_command(3);
        self.stats.masks_pushed += 1;
        if self.m60_rtt {
            self.stats.m95_rtt_mask_draws += 1;
        }
        self.num_masks += 1;
        if self.num_masks >= 2 {
            self.stats.mask_nested_approx += 1;
        }
        self.mask_state = MaskState::DrawMaskStencil;
    }
    fn activate_mask(&mut self) {
        self.note_command(3);
        self.mask_state = MaskState::DrawMaskedContent;
    }
    fn deactivate_mask(&mut self) {
        self.note_command(3);
        self.mask_state = MaskState::ClearMaskStencil;
    }
    fn pop_mask(&mut self) {
        self.note_command(3);
        self.num_masks = self.num_masks.saturating_sub(1);
        self.mask_state = if self.num_masks == 0 { MaskState::NoMask } else { MaskState::DrawMaskedContent };
    }

    fn blend(&mut self, commands: CommandList, blend_mode: RenderBlendMode) {
        self.note_command(4);
        // Mission 51 (PC investigation only): which blend modes the content asks for.
        #[cfg(not(target_os = "rvl-ios"))]
        if std::env::var_os("M51_BLEND_LOG").is_some() {
            eprintln!("m51blend {:?} frame {}", blend_mode, self.stats.frames);
        }
        let b = match blend_mode {
            RenderBlendMode::Builtin(m) => match m {
                BlendMode::Normal => blend::NORMAL,
                BlendMode::Layer => {
                    self.stats.blend_layer_as_normal += 1;
                    M142_BLEND_AS_NORMAL[BlendMode::Layer as usize & 15].fetch_add(1, Rlx);
                    blend::NORMAL
                }
                BlendMode::Add => blend::ADD,
                BlendMode::Multiply => blend::MULTIPLY,
                BlendMode::Screen => blend::SCREEN,
                BlendMode::Subtract => blend::SUBTRACT,
                // Mission 143 (E1): each draw of the layer inverts what is below it (like the other modes here, per
                // draw, not on a composited layer: overlapping children of one Invert layer invert twice)
                BlendMode::Invert if crate::m143tex::INVERT.load(Rlx) => blend::INVERT,
                // Mission 144 (I1): the destination is a copy of the frame drawn so far (one per Difference group; its
                // draws are each differenced against it, per draw as the other modes here); refused (hardware AA,
                // render-to-texture, memory) = Normal, counted as before
                BlendMode::Difference if {
                    // Mission 144 (I1): how often content asks for Difference inside an offscreen render (cacheAsBitmap,
                    // filters, BitmapData.draw): the Wii backdrop is refused there (render-to-texture), PC SoftDevice not
                    if self.offscreen.is_some() {
                        M144_DIFF_OFFSCREEN.fetch_add(1, Rlx);
                    }
                    M144_DIFFERENCE.load(Rlx)
                } && self.dev.m144_diff_backdrop() => {
                    self.m144_diff_frame = self.stats.frames;
                    self.m144_diff_live = true;
                    blend::DIFFERENCE
                }
                m => {
                    self.stats.blend_unsupported += 1;
                    M142_BLEND_AS_NORMAL[m as usize & 15].fetch_add(1, Rlx); // Mission 142 (F)
                    blend::NORMAL
                }
            },
            RenderBlendMode::Shader(_) => {
                self.stats.blend_unsupported += 1;
                blend::NORMAL
            }
        };
        self.blend_stack.push(b);
        commands.execute(self);
        self.blend_stack.pop();
    }
}

#[cfg(test)]
mod gx_safety_tests {
    use super::*;
    /// Mission 54: eviction frees only idle static shapes; the rebuild has the same signature and size.
    #[test]
    fn m54_evicted_static_shape_rebuilds_identically() {
        use ruffle_render::backend::null::NullBitmapSource;
        use ruffle_render::shape_utils::{DrawCommand, DrawPath, FillRule};
        let pt = |x: f64, y: f64| swf::Point::new(Twips::from_pixels(x), Twips::from_pixels(y));
        let cmds = || vec![
            DrawCommand::MoveTo(pt(1.0, 1.0)),
            DrawCommand::LineTo(pt(40.0, 3.0)),
            DrawCommand::QuadraticCurveTo { control: pt(60.0, 30.0), anchor: pt(30.0, 50.0) },
            DrawCommand::CubicCurveTo { control_a: pt(10.0, 60.0), control_b: pt(-5.0, 20.0), anchor: pt(1.0, 1.0) },
        ];
        let red = swf::FillStyle::Color(Color::from_rgba(0xff2040c0));
        let grad = swf::FillStyle::LinearGradient(swf::Gradient {
            matrix: swf::Matrix::IDENTITY,
            spread: swf::GradientSpread::Reflect,
            interpolation: swf::GradientInterpolation::Rgb,
            records: vec![
                swf::GradientRecord { ratio: 0, color: Color::from_rgba(0x00ff00ff) },
                swf::GradientRecord { ratio: 255, color: Color::from_rgba(0x0000ff80) },
            ],
        });
        let shape = || DistilledShape {
            paths: vec![
                DrawPath::Fill { style: &red, commands: cmds().into(), winding_rule: FillRule::EvenOdd },
                DrawPath::Fill { style: &grad, commands: cmds().into(), winding_rule: FillRule::NonZero },
            ],
            shape_bounds: Default::default(),
            edge_bounds: Default::default(),
            id: 7,
        };
        let mut b = GxRenderBackend::new(SoftDevice::new(64, 64));
        let gx = |h: &ShapeHandle| -> *const GxShape { (&*h.0 as &dyn Any).downcast_ref::<GxShape>().unwrap() };
        // Mission 97: the shape origin is a process-wide value that another test's register_shape (tests run in
        // parallel) can take between the store and our registration; retry until our registration got it.
        let reg = |b: &mut GxRenderBackend<SoftDevice>, origin: u8, evictable: bool| -> ShapeHandle {
            for _ in 0..1000 {
                ruffle_render::backend::wiiflash_set_shape_origin(origin);
                let h = b.register_shape(shape(), &NullBitmapSource);
                if unsafe { &*gx(&h) }.m54_evictable() == evictable {
                    return h;
                }
            }
            panic!("shape origin always taken by another test");
        };
        b.m148_test = Some(false); // the M54 policy itself (Mission 148's protection: m148_residency test)
        let h = reg(&mut b, ruffle_render::backend::WIIFLASH_ORIGIN_STATIC, true);
        // A text glyph shape and a drawing are never evicted.
        let other = reg(&mut b, ruffle_render::backend::WIIFLASH_ORIGIN_DRAWING, false);
        let (s, o) = unsafe { (&*gx(&h), &*gx(&other)) };
        assert!(s.m54_evictable() && !o.m54_evictable());
        assert!(b.wiiflash_scale_independent_shapes() || !M54_SHARE.load(std::sync::atomic::Ordering::Relaxed));
        let before = m54_signature(&s.draws.borrow());
        let (v0, i0) = m54_draw_bytes(&s.draws.borrow());
        assert!(v0 > 0 && i0 > 0 && s.draws.borrow().len() >= 2);
        for round in 0..3 {
            b.stats.frames += 10;
            // Not idle long enough: kept.
            b.m54_census_with(true, [0, 0], [11, 11]);
            assert!(b.wiiflash_shape_resident(&h), "round {round}");
            b.m54_census_with(true, [0, 0], [10, 10]);
            assert!(!b.wiiflash_shape_resident(&h) && b.wiiflash_shape_resident(&other));
            assert!(s.draws.borrow().is_empty());
            assert_eq!(b.stats.m54_evicted_now, [1, (v0 + i0) as u64]);
            // A draw of a still-freed shape is refused and counted.
            b.render_shape(h.clone(), Transform::default());
            assert_eq!(b.stats.m54_evicted_draws, round + 1);
            b.wiiflash_regenerate_shape(&h, shape(), &NullBitmapSource);
            assert!(b.wiiflash_shape_resident(&h));
            assert_eq!(m54_signature(&s.draws.borrow()), before);
            assert_eq!(m54_draw_bytes(&s.draws.borrow()), (v0, i0));
            assert_eq!(b.stats.m54_regen_mismatch, 0);
            b.render_shape(h.clone(), Transform::default());
            b.keep_shapes.clear();
        }
        assert_eq!((b.stats.m54_evictions, b.stats.m54_regens), (3, 3));
        // Within the budget: nothing is freed.
        b.stats.frames += 100;
        b.m54_census_with(true, [1 << 30, 1 << 30], [0, 0]);
        assert!(b.wiiflash_shape_resident(&h));
        // A different shape gives a different signature (the check can fail).
        ruffle_render::backend::wiiflash_set_shape_origin(ruffle_render::backend::WIIFLASH_ORIGIN_STATIC);
        let blue = swf::FillStyle::Color(Color::from_rgba(0x2040ffff));
        let h2 = b.register_shape(DistilledShape { paths: vec![DrawPath::Fill { style: &blue, commands: cmds().into(), winding_rule: FillRule::EvenOdd }],
            shape_bounds: Default::default(), edge_bounds: Default::default(), id: 8 }, &NullBitmapSource);
        assert_ne!(m54_signature(&unsafe { &*gx(&h2) }.draws.borrow()), before);
        // Morph ratio frames are their own class with their own budget and idle time.
        ruffle_render::backend::wiiflash_set_shape_origin(ruffle_render::backend::WIIFLASH_ORIGIN_MORPH);
        let hm = b.register_shape(shape(), &NullBitmapSource);
        let m = unsafe { &*gx(&hm) };
        assert_eq!((m.m54_class(), s.m54_class(), o.m54_class()), (Some(1), Some(0), None));
        b.render_shape(h.clone(), Transform::default());
        b.render_shape(h2.clone(), Transform::default());
        b.keep_shapes.clear();
        b.stats.frames += 5;
        // Statics within their budget, morphs over theirs: only the idle morph frame is freed.
        b.m54_census_with(true, [1 << 30, 0], [0, 5]);
        assert!(!b.wiiflash_shape_resident(&hm) && b.wiiflash_shape_resident(&h) && b.wiiflash_shape_resident(&h2));
        assert_eq!(b.stats.m54_evictions_by_class, [3, 1]);
        b.wiiflash_regenerate_shape(&hm, shape(), &NullBitmapSource);
        assert_eq!(m54_signature(&m.draws.borrow()), before);
        assert_eq!(b.stats.m54_regen_mismatch, 0);
    }

    /// Mission 148 (C2): reuse protection, pressure eviction below the budget, order by idle x bytes / cost; the rebuilt
    /// geometry is the first tessellation's (signature) every time.
    #[test]
    fn m148_residency() {
        // Mission 149: the protection is off by default; this test checks the mechanism itself (m149-protect-on.txt)
        m148s::PROTECT.store(true, std::sync::atomic::Ordering::Relaxed);
        use ruffle_render::backend::null::NullBitmapSource;
        use ruffle_render::shape_utils::{DrawCommand, DrawPath, FillRule};
        let pt = |x: f64, y: f64| swf::Point::new(Twips::from_pixels(x), Twips::from_pixels(y));
        let cmds = |n: usize| {
            let mut v = vec![DrawCommand::MoveTo(pt(1.0, 1.0))];
            for k in 0..n {
                let a = k as f64 * 0.37;
                v.push(DrawCommand::LineTo(pt(30.0 + 25.0 * a.cos(), 30.0 + 25.0 * a.sin())));
            }
            v.push(DrawCommand::LineTo(pt(1.0, 1.0)));
            v
        };
        let red = swf::FillStyle::Color(Color::from_rgba(0xff2040c0));
        let shape = |n: usize| DistilledShape {
            paths: vec![DrawPath::Fill { style: &red, commands: cmds(n).into(), winding_rule: FillRule::NonZero }],
            shape_bounds: Default::default(), edge_bounds: Default::default(), id: 9,
        };
        let mut b = GxRenderBackend::new(SoftDevice::new(64, 64));
        b.m148_test = Some(true);
        let gx = |h: &ShapeHandle| (&*h.0 as &dyn Any).downcast_ref::<GxShape>().unwrap() as *const GxShape;
        let reg = |b: &mut GxRenderBackend<SoftDevice>, n: usize| -> ShapeHandle {
            for _ in 0..1000 {
                ruffle_render::backend::wiiflash_set_shape_origin(ruffle_render::backend::WIIFLASH_ORIGIN_STATIC);
                let h = b.register_shape(shape(n), &NullBitmapSource);
                if unsafe { &*gx(&h) }.m54_class() == Some(0) {
                    return h;
                }
            }
            panic!("shape origin always taken by another test");
        };
        let h = reg(&mut b, 6);
        let s = unsafe { &*gx(&h) };
        let sig = m54_signature(&s.draws.borrow());
        // first eviction at the class idle time
        b.stats.frames += 10;
        b.m54_census_with(true, [0, 0], [10, 10]);
        assert!(!b.wiiflash_shape_resident(&h));
        b.wiiflash_regenerate_shape(&h, shape(6), &NullBitmapSource);
        assert_eq!(m54_signature(&s.draws.borrow()), sig);
        assert_eq!(s.m148_rebuilds.get(), 1);
        b.render_shape(h.clone(), Transform::default()); // the draw that asked for the rebuild
        b.keep_shapes.clear();
        // it came back: the next eviction needs 2x the idle time, while the class stays within CAP x its budget
        let (vh, ih) = m54_draw_bytes(&s.draws.borrow());
        let half = (vh + ih) as u64 / 2 + 1; // over this budget, within 2x it
        b.stats.frames += 10;
        b.m54_census_with(true, [half, 1 << 30], [10, 10]);
        assert!(b.wiiflash_shape_resident(&h), "protected at 10 idle frames after one rebuild");
        // above CAP x budget the protection gives way
        b.m54_census_with(true, [half / 4, 1 << 30], [10, 10]);
        assert!(!b.wiiflash_shape_resident(&h), "freed above the cap");
        b.wiiflash_regenerate_shape(&h, shape(6), &NullBitmapSource);
        assert_eq!(m54_signature(&s.draws.borrow()), sig);
        b.render_shape(h.clone(), Transform::default());
        b.keep_shapes.clear();
        // two rebuilds: 4x the idle time
        b.stats.frames += 39;
        b.m54_census_with(true, [half, 1 << 30], [10, 10]);
        assert!(b.wiiflash_shape_resident(&h), "protected at 39 idle frames after two rebuilds");
        b.stats.frames += 1;
        b.m54_census_with(true, [half, 1 << 30], [10, 10]);
        assert!(!b.wiiflash_shape_resident(&h), "evicted at 40 idle frames");
        b.wiiflash_regenerate_shape(&h, shape(6), &NullBitmapSource);
        assert_eq!(m54_signature(&s.draws.borrow()), sig);
        b.stats.frames += 1;
        // pressure: never a shape drawn in the last rendered frame; then freed regardless of budget and protection
        b.render_shape(h.clone(), Transform::default());
        b.keep_shapes.clear();
        assert_eq!(b.m148_pressure_evict(1), (0, 0));
        b.stats.frames += 2;
        let (n, freed) = b.m148_pressure_evict(1);
        assert!(n == 1 && freed > 0 && !b.wiiflash_shape_resident(&h));
        b.wiiflash_regenerate_shape(&h, shape(6), &NullBitmapSource);
        assert_eq!(m54_signature(&s.draws.borrow()), sig);
        assert_eq!(b.stats.m54_regen_mismatch, 0);
        // order: equally idle, never rebuilt: the larger one goes first and the pass stops within the budget
        let small = reg(&mut b, 4);
        let big = reg(&mut b, 120);
        let (vs, is) = m54_draw_bytes(&unsafe { &*gx(&small) }.draws.borrow());
        let (vb, ib) = m54_draw_bytes(&unsafe { &*gx(&big) }.draws.borrow());
        assert!(vb + ib > 4 * (vs + is));
        b.render_shape(h.clone(), Transform::default());
        b.keep_shapes.clear();
        b.stats.frames += 50;
        let (vh, ih) = m54_draw_bytes(&s.draws.borrow());
        b.m54_census_with(true, [(vs + is + vh + ih) as u64, 1 << 30], [40, 40]);
        assert!(!b.wiiflash_shape_resident(&big) && b.wiiflash_shape_resident(&small), "the larger shape first, then within budget");
    }

    /// Mission 54: a shape starting with a stroke gets its mask index count from the tessellator state left by the
    /// previous shape; the rebuild restores the first tessellation's count.
    #[test]
    fn m54_rebuild_restores_order_dependent_mask_count() {
        use ruffle_render::backend::null::NullBitmapSource;
        use ruffle_render::shape_utils::{DrawCommand, DrawPath, FillRule};
        let pt = |x: f64, y: f64| swf::Point::new(Twips::from_pixels(x), Twips::from_pixels(y));
        let cmds = || vec![DrawCommand::MoveTo(pt(2.0, 2.0)), DrawCommand::LineTo(pt(40.0, 4.0)), DrawCommand::LineTo(pt(20.0, 30.0)), DrawCommand::LineTo(pt(2.0, 2.0))];
        let red = swf::FillStyle::Color(Color::from_rgba(0xff2040c0));
        let line = swf::LineStyle::new().with_width(Twips::from_pixels(3.0)).with_color(Color::from_rgba(0xff00ff00));
        let fill_shape = || DistilledShape {
            paths: vec![DrawPath::Fill { style: &red, commands: cmds().into(), winding_rule: FillRule::EvenOdd }],
            shape_bounds: Default::default(), edge_bounds: Default::default(), id: 1,
        };
        let stroke_shape = || DistilledShape {
            paths: vec![DrawPath::Stroke { style: &line, is_closed: true, commands: cmds().into() }],
            shape_bounds: Default::default(), edge_bounds: Default::default(), id: 2,
        };
        let mut b = GxRenderBackend::new(SoftDevice::new(64, 64));
        let gx = |h: &ShapeHandle| (&*h.0 as &dyn Any).downcast_ref::<GxShape>().unwrap() as *const GxShape;
        let masks = |h: &ShapeHandle| unsafe { &*gx(h) }.draws.borrow().iter().map(|d| (d.mask_idx, d.idx.len())).collect::<Vec<_>>();
        // After a fill, the stroke shape's mask count is 0 (strokes are left out of masks).
        let _f = b.register_shape(fill_shape(), &NullBitmapSource);
        ruffle_render::backend::wiiflash_set_shape_origin(ruffle_render::backend::WIIFLASH_ORIGIN_STATIC);
        let h = b.register_shape(stroke_shape(), &NullBitmapSource);
        let first = masks(&h);
        assert!(!first.is_empty() && first[0].0 == 0, "{first:?}");
        // After a stroke, the same shape would get the full count: the order dependence the rebuild must not change.
        let other = b.register_shape(stroke_shape(), &NullBitmapSource);
        let again = masks(&other);
        assert_eq!(again[0].0, again[0].1, "{again:?}");
        b.stats.frames += 3;
        b.m54_census_with(true, [0, 0], [1, 1]);
        assert!(!b.wiiflash_shape_resident(&h));
        b.wiiflash_regenerate_shape(&h, stroke_shape(), &NullBitmapSource);
        assert_eq!(masks(&h), first);
        assert_eq!((b.stats.m54_mask_restored, b.stats.m54_regen_mismatch), (1, 0));
    }

    /// Mission 41: the startup default is hardware AA with the "Sharper" preset the user tested (M30 values).
    #[test]
    fn startup_default_is_hardware_aa_sharper() {
        assert_eq!(AA_PRESETS[STARTUP_AA_PRESET as usize], ("Sharper", [0, 2, 16, 28, 16, 2, 0]));
        assert_eq!(AA_PRESETS.len(), 3, "Balanced and Smooth stay selectable");
        assert_eq!(AA_PRESETS[0].0, "Balanced");
        assert_eq!(AA_PRESETS[2].0, "Smooth");
    }
    fn v(x:f32,y:f32)->GxVertex {GxVertex{x,y,rgba:[255;4]}}
    #[test]
    fn hardware_aa_pass_skips_only_what_is_provably_outside() {
        let mut b = GxRenderBackend::new(SoftDevice::new(640, 480));
        b.test.cull = true;
        b.test.pad = device::AA_CULL_PAD;
        b.test.cull_masks = false;
        let tri = |y: f32| [v(0., y), v(9., y), v(9., y + 3.)];
        let plain = DrawParams::new([1., 0., 0., 1., 0., 0.]);
        // Pass 1 keeps lines 0..242, pass 2 keeps 238..480, each with the margin.
        assert!(b.aa_skips(0, &plain, Verts::Direct(&tri(300.)), None));
        assert!(!b.aa_skips(1, &plain, Verts::Direct(&tri(300.)), None));
        assert!(b.aa_skips(1, &plain, Verts::Direct(&tri(100.)), None));
        assert!(!b.aa_skips(0, &plain, Verts::Direct(&tri(100.)), None));
        // Across the join: both passes.
        assert!(!b.aa_skips(0, &plain, Verts::Direct(&tri(239.)), None));
        assert!(!b.aa_skips(1, &plain, Verts::Direct(&tri(239.)), None));
        // A transform can move it into the pass.
        let moved = DrawParams::new([1., 0., 0., 1., 0., -200.]);
        assert!(!b.aa_skips(0, &moved, Verts::Direct(&tri(300.)), None));
        assert!(b.aa_skips(1, &moved, Verts::Direct(&tri(300.)), None));
        // Masked content is an ordinary draw; a mask write stays, however far outside it is.
        let mut p = plain;
        p.zmode = zmode::TEST_EQUAL;
        assert!(b.aa_skips(0, &p, Verts::Direct(&tri(300.)), None));
        p.zmode = zmode::WRITE;
        assert!(!b.aa_skips(0, &p, Verts::Direct(&tri(300.)), None));
        assert_eq!(b.stats.aa_mask_kept, [1, 0]);
        // Unknown bounds stay.
        let bad = [v(0., f32::NAN), v(9., 300.), v(9., 303.)];
        assert!(!b.aa_skips(0, &plain, Verts::Direct(&bad), None));
        let bad_m = DrawParams::new([1., 0., 0., 1., 0., f32::NAN]);
        assert!(!b.aa_skips(0, &bad_m, Verts::Direct(&tri(300.)), None));
    }

    #[test]
    fn without_hardware_aa_nothing_is_skipped_or_counted() {
        let mut b = GxRenderBackend::new(SoftDevice::new(640, 480));
        let p = DrawParams::new([1., 0., 0., 1., 0., 0.]);
        let c = [255, 0, 0, 255];
        let q = [GxVertex { x: 100., y: 300., rgba: c }, GxVertex { x: 120., y: 300., rgba: c }, GxVertex { x: 120., y: 320., rgba: c }];
        b.dev_draw(&p, Verts::Direct(&q));
        assert_eq!(b.stats.aa_draws, [0, 0]);
        assert_eq!(b.stats.aa_culled_draws, [0, 0]);
        assert_eq!(b.device().pixel(115, 305), [255, 0, 0]);
    }

    /// Mission 49: an RGB bitmap registered through the RGB-direct path has exactly the texture bytes, size and
    /// statistics of the M47 path (`upload` of `to_rgba()`), for small, padded and downscaled sizes.
    #[test]
    fn m49_rgb_register_matches_m47_upload() {
        let mut seed = 0x1234_5678u32;
        for &(w, h) in &[(1, 1), (3, 5), (4, 4), (17, 9), (1024, 3), (1025, 2), (2049, 7), (3906, 9), (5, 1030), (2300, 1100)] {
            let rgb: Vec<u8> = (0..w * h * 3).map(|_| { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 24) as u8 }).collect();
            let bm = Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgb, rgb.clone());
            let mut a = GxRenderBackend::new(SoftDevice::new(1, 1));
            let ha = a.register_bitmap(bm).unwrap();
            let mut b = GxRenderBackend::new(SoftDevice::new(1, 1));
            let rgba = Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgb, rgb).to_rgba();
            let tb = b.upload(rgba.data(), w, h).unwrap();
            let ga = as_gx_bitmap(&ha).unwrap();
            let ta = ga.tex.borrow();
            assert_eq!((ta.w, ta.h), (tb.w, tb.h), "{w}x{h}");
            assert_eq!(ta.buf.0.as_slice(), tb.buf.0.as_slice(), "{w}x{h}");
            assert_eq!((ga.width, ga.height), (w, h));
            assert_eq!(a.stats.bitmap_downscaled, b.stats.bitmap_downscaled, "{w}x{h}");
            assert!(ga.backing.borrow().is_none() || a.backing_would_fit(w, h));
        }
    }

    /// Mission 56: an over-1024 zero texture made directly has exactly the bytes, size and statistics of the M45 path
    /// (`upload` of a w*h*4 zero image), including the Stick Madness 2 sizes seen in the M54 Wii crash history.
    #[test]
    fn m56_big_zero_matches_m45_upload() {
        for &(w, h) in &[(1025u32, 1u32), (1191, 148), (1567, 183), (5, 1030), (2049, 7), (2300, 1100), (3073, 2), (1024, 1025)] {
            let mut a = GxRenderBackend::new(SoftDevice::new(1, 1));
            let ta = a.upload_zeroed(w, h).unwrap();
            let mut b = GxRenderBackend::new(SoftDevice::new(1, 1));
            let tb = b.upload(&vec![0u8; (w * h * 4) as usize], w, h).unwrap();
            assert_eq!((ta.w, ta.h), (tb.w, tb.h), "{w}x{h}");
            assert_eq!(ta.buf.0.len(), tb.buf.0.len(), "{w}x{h}");
            assert_eq!(ta.buf.0.as_slice(), tb.buf.0.as_slice(), "{w}x{h}");
            assert_eq!(a.stats.bitmap_downscaled, b.stats.bitmap_downscaled, "{w}x{h}");
            assert_eq!(a.stats.alloc_failures, b.stats.alloc_failures, "{w}x{h}");
            assert_eq!(a.stats.m56_big_zero, 1);
        }
    }

    /// Mission 49: the RGB helpers are exactly the RGBA ones applied to the opaque RGBA image.
    #[test]
    fn m49_rgb_texel_helpers_match_rgba() {
        for &(w, h) in &[(1, 1), (2, 3), (7, 13), (1030, 5), (4100, 3), (2049, 2049)] {
            let rgb: Vec<u8> = (0..(w * h * 3) as usize).map(|i| (i * 7 + i / 3) as u8).collect();
            let rgba: Vec<u8> = rgb.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect();
            let mut t1 = vec![0u8; texels::tiled_size(w, h)];
            let mut t2 = vec![0u8; texels::tiled_size(w, h)];
            texels::tile_rgb8(&rgb, w, h, &mut t1);
            texels::tile_rgba8(&rgba, w, h, w as usize * 4, &mut t2);
            assert_eq!(t1, t2, "tile {w}x{h}");
            if w > MAX_TEX_DIM || h > MAX_TEX_DIM {
                assert_eq!(texels::downscale_rgb_to_fit(&rgb, w, h), texels::downscale_to_fit(&rgba, w, h), "down {w}x{h}");
            }
        }
    }

    #[test] #[cfg(feature="bitmap-backing")]
    fn logical_backing_roundtrip_updates_budget_and_release() {
        let mut r=GxRenderBackend::new(SoftDevice::new(1,1));
        let make=|w,h,value|Bitmap::new(w,h,ruffle_render::bitmap::BitmapFormat::Rgba,vec![value;(w*h*4)as usize]);
        let h=r.register_bitmap(make(2304,64,31)).unwrap();assert_eq!(r.backing_live.load(Rlx),589824);
        let mut commands=CommandList::new();commands.draw_rect(Color{r:0,g:255,b:0,a:255},Matrix{a:1.,d:1.,tx:Twips::from_pixels(1153.),ty:Twips::from_pixels(8.),..Matrix::IDENTITY});
        let sync=r.render_offscreen(h.clone(),commands,StageQuality::High,PixelRegion{x_min:1153,y_min:8,x_max:1154,y_max:9}).unwrap();
        r.resolve_sync_handle(sync,Box::new(|data,stride|{assert_eq!(stride,4);assert_eq!(data,[0,255,0,255]);})).unwrap();
        r.update_texture(&h,make(2304,64,63),PixelRegion{x_min:0,y_min:0,x_max:2304,y_max:64}).unwrap();
        assert!(as_gx_bitmap(&h).unwrap().backing.borrow().as_ref().unwrap().iter().all(|v|*v==63));
        drop(h);assert_eq!(r.backing_live.load(Rlx),0);
        let a=r.register_bitmap(make(2048,256,0)).unwrap();assert_eq!(r.backing_live.load(Rlx),BITMAP_BACKING_BUDGET_BYTES);
        let b=r.register_bitmap(make(2304,64,0)).unwrap();assert!(as_gx_bitmap(&b).unwrap().backing.borrow().is_none());
        // Mission 141 (C2): with Automatic tiles (default; the PC has no obtainable-memory reading) the draw is served
        // at full resolution by the tile path; without tiles it is refused as before.
        let tiles=M141_TILES_AUTO.load(Rlx)||M140_TILES_ON.load(Rlx);
        assert_eq!(r.render_offscreen(b.clone(),CommandList::new(),StageQuality::High,PixelRegion{x_min:0,y_min:0,x_max:1,y_max:1}).is_some(),tiles);
        drop(a);drop(b);assert_eq!(r.backing_live.load(Rlx),0);
        let huge=r.register_bitmap(make(2048,1024,0)).unwrap();assert!(as_gx_bitmap(&huge).unwrap().backing.borrow().is_none());
    }
    #[test] #[cfg(feature="offscreen-fast")]
    fn software_direct_stream_does_not_truncate_at_u16_length() {
        let tri=[v(0.,0.),v(2.,0.),v(0.,2.)];let mut vs=Vec::new();for _ in 0..21846{vs.extend_from_slice(&tri);}
        assert_eq!(vs.len(),65538);let mut d=SoftDevice::new(2,2);d.draw(&DrawParams::new([1.,0.,0.,1.,0.,0.]),Verts::Direct(&vs));assert_eq!(d.pixel(0,0),[255;3]);
    }
    #[test]
    fn split_preserves_large_mesh_order_mask_and_u16_boundary() {
        let verts:Vec<_>=(0..70002).map(|i|v(i as f32,(i%7) as f32)).collect();
        let idx:Vec<_>=(0..70002).collect();
        let parts=split_u16(verts.to_vec(),&idx,66000).unwrap();
        assert!(parts.len()>1);
        let mut order=Vec::new();let mut mask=0;
        for (vs,is,ms) in parts {assert!(vs.len()<=65536);assert_eq!(is.len()%3,0);mask+=ms;
            order.extend(is.iter().map(|&i|vs[i as usize].x as u32));}
        assert_eq!(order,idx);assert_eq!(mask,66000);
        let boundary=split_u16(verts[..65536].to_vec(),&[65535,0,1],3).unwrap();
        assert_eq!(boundary[0].1,[65535,0,1]);
    }
    #[test]
    fn malformed_geometry_is_rejected_before_narrowing_indices() {
        let vs=[v(0.,0.),v(1.,0.),v(0.,1.)];
        for (idx,mask) in [(vec![0,1,65536],0),(vec![0,1],0),(vec![0,1,2],4),(vec![0,1,2],1)] {
            assert!(split_u16(vs.to_vec(),&idx,mask).unwrap().is_empty());
        }
        assert!(split_u16(vec![v(f32::NAN,0.)],&[0,0,0],0).unwrap().is_empty());
    }
    fn thin()->ShapeDraw {
        let vs=[v(0.1,1.),v(0.35,1.),v(0.35,7.),v(0.1,7.)];
        let mut b=DmaBuf::new(vs.len()*12).unwrap();b.0.as_mut_slice().copy_from_slice(device::verts_as_bytes(&vs));
        ShapeDraw{kind:DrawKind::Color,vbuf:b,nverts:4,idx:vec![0,1,2,0,2,3],mask_idx:6,aa_lines:false,edges:Default::default(),bounds:Default::default(),uni:None,m146:Default::default()}
    }
    /// Mission 144 (F2): a one-colour draw in the compact layout reads back the same vertices and bounds and rasterizes
    /// the same pixels as the 12-byte layout; a two-colour draw stays 12-byte.
    #[test]
    fn m144_compact_vertices_same_pixels() {
        let c=[200u8,40,90,255];
        let vs=[GxVertex{x:0.5,y:0.5,rgba:c},GxVertex{x:7.25,y:1.,rgba:c},GxVertex{x:3.,y:7.5,rgba:c},GxVertex{x:6.,y:6.,rgba:c}];
        let idx=vec![0u16,1,2,1,3,2];
        let (cb,uni)=m144_vbuf(vs.len(),|i|(vs[i].x,vs[i].y),|i|vs[i].rgba).unwrap();
        assert_eq!(uni,Some(c));
        assert_eq!(cb.0.len()>=vs.len()*8+4,true);
        let mut wb=DmaBuf::new(vs.len()*12).unwrap();wb.0.as_mut_slice().copy_from_slice(device::verts_as_bytes(&vs));
        let compact=ShapeDraw{kind:DrawKind::Color,vbuf:cb,nverts:4,idx:idx.clone(),mask_idx:6,aa_lines:false,edges:Default::default(),bounds:Default::default(),uni,m146:Default::default()};
        let wide=ShapeDraw{kind:DrawKind::Color,vbuf:wb,nverts:4,idx:idx.clone(),mask_idx:6,aa_lines:false,edges:Default::default(),bounds:Default::default(),uni:None,m146:Default::default()};
        assert_eq!(&*compact.verts(),&vs[..]);
        assert_eq!(compact.obj_bounds(),wide.obj_bounds());
        assert_eq!(compact.vbytes(),4*8+4);
        let mut a=SoftDevice::new(8,8); a.draw(&DrawParams::new([1.,0.,0.,1.,0.,0.]),compact.dverts(&compact.idx));
        let mut b=SoftDevice::new(8,8); b.draw(&DrawParams::new([1.,0.,0.,1.,0.,0.]),wide.dverts(&wide.idx));
        assert!(a.rgb.iter().any(|p|*p!=[0;3]));
        assert_eq!(a.rgb,b.rgb);
        let two=[GxVertex{x:0.,y:0.,rgba:c},GxVertex{x:1.,y:0.,rgba:[0,0,0,255]}];
        let (_,u2)=m144_vbuf(2,|i|(two[i].x,two[i].y),|i|two[i].rgba).unwrap();
        assert_eq!(u2,None);
    }
    /// Mission 144 (I1): Difference on the soft device = |C*a - a*D| + (1-a)*D over an opaque destination.
    #[test]
    fn m144_difference_blend_soft() {
        let quad = |c: [u8; 4]| {
            let vs = [GxVertex { x: 0., y: 0., rgba: c }, GxVertex { x: 8., y: 0., rgba: c }, GxVertex { x: 8., y: 8., rgba: c }, GxVertex { x: 0., y: 8., rgba: c }];
            let mut b = DmaBuf::new(vs.len() * 12).unwrap();
            b.0.as_mut_slice().copy_from_slice(device::verts_as_bytes(&vs));
            ShapeDraw { kind: DrawKind::Color, vbuf: b, nverts: 4, idx: vec![0, 1, 2, 0, 2, 3], mask_idx: 6, aa_lines: false, edges: Default::default(), bounds: Default::default(), uni: None, m146: Default::default() }
        };
        for (src, want) in [([200u8, 40, 90, 255], [140u8, 60, 90]), ([200, 40, 90, 128], [99, 79, 134])] {
            let mut d = SoftDevice::new(8, 8);
            let bg = quad([60, 100, 180, 255]);
            d.draw(&DrawParams::new([1., 0., 0., 1., 0., 0.]), bg.dverts(&bg.idx));
            let fg = quad(src);
            let mut p = DrawParams::new([1., 0., 0., 1., 0., 0.]);
            p.blend = blend::DIFFERENCE;
            d.draw(&p, fg.dverts(&fg.idx));
            let got = d.rgb[3 * 8 + 3];
            for k in 0..3 {
                assert!((got[k] as i32 - want[k] as i32).abs() <= 1, "src {src:?}: got {got:?} want {want:?}");
            }
        }
    }
    /// Mission 144 (C20): the CPU filter entry gives the bytes the GX apply_filter path writes (same source region,
    /// written at the destination point of a same-size destination).
    #[test]
    fn m144_cpu_filter_same_bytes_as_gx_apply_filter() {
        let (w, h) = (96u32, 64u32);
        let mut img = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h { for x in 0..w { let v = (x * 7 + y * 13) as u8; img.extend_from_slice(&[v, v.wrapping_mul(3), 255 - v, 255]); } }
        let mut r = GxRenderBackend::new(SoftDevice::new(16, 16));
        let src = r.register_bitmap(Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgba, img.clone())).unwrap();
        let dst = r.register_bitmap(Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgba, vec![0u8; (w * h * 4) as usize])).unwrap();
        let f = Filter::BlurFilter(swf::BlurFilter { blur_x: swf::Fixed16::from_f32(6.0), blur_y: swf::Fixed16::from_f32(6.0), flags: swf::BlurFilterFlags::from_passes(2) });
        let (sp, ss, dp) = ((10u32, 5u32), (60u32, 40u32), (10i32, 5i32));
        assert!(r.apply_filter(src.clone(), sp, ss, dst.clone(), dp, f.clone()).is_some());
        let mut gpu = vec![0u8; (w * h * 4) as usize];
        texels::untile_rgba8(as_gx_bitmap(&dst).unwrap().tex.borrow().buf.0.as_slice(), w, h, &mut gpu);
        let mut region = Vec::new();
        for y in 0..ss.1 { region.extend_from_slice(&img[(((sp.1 + y) * w + sp.0) * 4) as usize..][..(ss.0 * 4) as usize]); }
        assert_eq!(r.wiiflash_filter_cpu(&mut region, ss.0, ss.1, &f), Some(true));
        for y in 0..ss.1 {
            let g = &gpu[((((dp.1 as u32) + y) * w + dp.0 as u32) * 4) as usize..][..(ss.0 * 4) as usize];
            assert_eq!(g, &region[(y * ss.0 * 4) as usize..][..(ss.0 * 4) as usize], "row {y}");
        }
        assert!(r.wiiflash_filter_needs_cpu(2048, 512, 2048, 512) && !r.wiiflash_filter_needs_cpu(w, h, w, h));
    }
    /// Mission 144 (C19): a CPU write by rows into a tiled bitmap refreshes its hot tiles in place and makes its cold
    /// codes again (dirty region only); untouched and missing tiles stay as they were; every live tile texel then equals
    /// the new image. With the switch off the tiles go stale (M144 w4).
    #[test]
    fn m144_row_write_refreshes_tiles() {
        struct Rows { img: Vec<u8>, w: u32, h: u32, y: u32, dirty: Option<[u32; 4]> }
        impl ruffle_render::bitmap::WiiflashRows for Rows {
            fn width(&self) -> u32 { self.w }
            fn height(&self) -> u32 { self.h }
            fn next_rows(&mut self, out: &mut [u8]) -> Result<(), ()> {
                let rb = self.w as usize * 4;
                for c in out.chunks_exact_mut(rb) {
                    if self.y >= self.h { return Err(()); }
                    c.copy_from_slice(&self.img[self.y as usize * rb..][..rb]);
                    self.y += 1;
                }
                Ok(())
            }
            fn wiiflash_rows_at(&self, x0: u32, y0: u32, w: u32, out: &mut [u8]) -> Option<Result<(), ()>> {
                let rb = self.w as usize * 4;
                for (k, c) in out.chunks_exact_mut(w as usize * 4).enumerate() {
                    let y = y0 as usize + k;
                    c.copy_from_slice(&self.img[y * rb + x0 as usize * 4..][..w as usize * 4]);
                }
                Some(Ok(()))
            }
            fn wiiflash_dirty(&self) -> Option<[u32; 4]> { self.dirty }
        }
        let (w, h, ts) = (1100u32, 40u32, 256u32);
        let px = |x: u32, y: u32, salt: u32| -> [u8; 4] { let v = x.wrapping_mul(31) ^ y.wrapping_mul(17) ^ salt; [v as u8, (v >> 3) as u8, (v >> 6) as u8 | 1, 255] };
        let image = |salt: u32, r: [u32; 4]| -> Vec<u8> {
            let mut v = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h { for x in 0..w {
                let inside = x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3];
                // cell 2 (x 512..768) is one colour before the write
                let p = if !inside && (512..768).contains(&x) { [9, 8, 7, 255] } else if inside { px(x, y, salt) } else { px(x, y, 0) };
                v.extend_from_slice(&p);
            }}
            v
        };
        let dirty = [200u32, 5, 600, 25];
        let old = image(0, [0, 0, 0, 0]);
        let new = image(0x5a5a, dirty);
        for on in [true, false] {
            let mut r = GxRenderBackend::new(SoftDevice::new(16, 16));
            let hd = r.register_bitmap(Bitmap::new(w, h, ruffle_render::bitmap::BitmapFormat::Rgba, old.clone())).unwrap();
            let g = as_gx_bitmap(&hd).unwrap();
            // a large BitmapData has no backend CPU copy (its pixels are the core's row bands)
            *g.backing.borrow_mut() = None;
            assert_eq!({ let t = g.tex.borrow(); (t.w, t.h) }, { let f = texels::m97_fit(w, h); (f.0, f.1) });
            let cols = w.div_ceil(ts);
            let cell = |i: u32| [i * ts, 0, (w - i * ts).min(ts), h];
            let tiled = |i: u32| { let c = cell(i); let mut sub = Vec::new(); for y in 0..h { sub.extend_from_slice(&old[((y * w + c[0]) * 4) as usize..][..(c[2] * 4) as usize]); } TexImage::from_rgba(&sub, c[2], c[3]).unwrap() };
            let mut tiles: Vec<Option<GxTexture>> = (0..cols).map(|_| None).collect();
            let mut cold: Vec<Option<crate::m142tile::Cold>> = (0..cols).map(|_| None).collect();
            tiles[0] = r.finish_upload(tiled(0));
            tiles[4] = r.finish_upload(tiled(4));
            cold[1] = crate::m142tile::Cold::encode(tiled(1).data.as_slice(), cell(1)[2]);
            cold[2] = crate::m142tile::Cold::encode(tiled(2).data.as_slice(), cell(2)[2]);
            assert!(cold[2].as_ref().unwrap().uniform().is_some());
            *g.m94.m140.borrow_mut() = Some(M140Tiles { t: ts, f: texels::m97_fit(w, h).2, cols, tiles, bytes: 0, cold, used: (0..cols).map(|_| std::cell::Cell::new(0)).collect(), low: Vec::new() });
            g.m94.m140_stale.set(false);
            M144_ROW_TILES.store(on, Rlx);
            let mut rows = Rows { img: new.clone(), w, h, y: 0, dirty: Some(dirty) };
            assert!(matches!(r.wiiflash_update_rows(&hd, &mut rows), Some(Ok(()))));
            M144_ROW_TILES.store(true, Rlx);
            assert_eq!(g.m94.m140_stale.get(), !on);
            let tl = g.m94.m140.borrow();
            let tl = tl.as_ref().unwrap();
            assert!(tl.tiles[3].is_none() && tl.cold[3].is_none(), "a missing tile stays missing");
            if !on { continue; }
            assert!(tl.tiles[0].is_some() && tl.tiles[4].is_some() && tl.cold[1].is_some() && tl.cold[2].is_some());
            assert!(tl.cold[2].as_ref().unwrap().uniform().is_none(), "the uniform cell got the written pixels");
            for y in 0..h { for x in 0..w {
                if (768..1024).contains(&x) { continue; }
                let o = ((y * w + x) * 4) as usize;
                assert_eq!(tl.px(x, y).unwrap(), [new[o], new[o + 1], new[o + 2], new[o + 3]], "texel ({x},{y})");
            }}
        }
    }
    /// Mission 155.2 (F/G): a bitmap of any size whose texture was refused is registered as cells from rows and shows
    /// every source texel. 1204x208 = the ground beneath the cannon in the third level of Fancy Pants 2.
    #[test]
    fn m1552_cells_of_every_size_hold_the_source() {
        struct Rows { img: Vec<u8>, w: u32, h: u32, y: u32 }
        impl ruffle_render::bitmap::WiiflashRows for Rows {
            fn width(&self) -> u32 { self.w }
            fn height(&self) -> u32 { self.h }
            fn next_rows(&mut self, out: &mut [u8]) -> Result<(), ()> {
                let o = self.y as usize * self.w as usize * 4;
                out.copy_from_slice(self.img.get(o..o + out.len()).ok_or(())?);
                self.y += (out.len() / (self.w as usize * 4)) as u32;
                Ok(())
            }
            fn wiiflash_rows_at(&self, x0: u32, y0: u32, w: u32, out: &mut [u8]) -> Option<Result<(), ()>> {
                for (k, c) in out.chunks_exact_mut(w as usize * 4).enumerate() {
                    c.copy_from_slice(&self.img[((y0 as usize + k) * self.w as usize + x0 as usize) * 4..][..w as usize * 4]);
                }
                Some(Ok(()))
            }
        }
        for (w, h) in [(1204u32, 208u32), (208, 1204), (300, 200), (2880, 60)] {
            let img: Vec<u8> = (0..w * h).flat_map(|i| { let v = i.wrapping_mul(2654435761) >> 9; [v as u8, (v >> 8) as u8, i as u8, 255] }).collect();
            let mut r = GxRenderBackend::new(SoftDevice::new(16, 16));
            let hd = r.wiiflash_register_cells(&mut Rows { img: img.clone(), w, h, y: 0 }).expect("cells");
            let g = as_gx_bitmap(&hd).unwrap();
            assert_eq!((g.width, g.height), (w, h));
            let tl = g.m94.m140.borrow();
            let tl = tl.as_ref().expect("tiles");
            for y in 0..h { for x in 0..w {
                let o = ((y * w + x) * 4) as usize;
                assert_eq!(tl.px(x, y), Some([img[o], img[o + 1], img[o + 2], img[o + 3]]), "{w}x{h} texel ({x},{y})");
            }}
        }
    }
    #[test]
    fn coverage_preserves_thin_vertical_stem_at_subpixel_phases() {
        let d=thin();
        for xs in [1.,640./854.,0.5,1.25] {for phase in [0.,0.125,0.25,0.375,0.5,0.625,0.75,0.875] {
            let (image,_) =coverage_image(&d,[1.,0.,0.,1.,phase,0.],xs).unwrap();
            let mut out=vec![0;(image.w*image.h*4) as usize];
            texels::untile_rgba8(image.data.as_slice(),image.w,image.h,&mut out);
            assert!(out.chunks_exact(4).any(|p|p[3]>0),"scale {xs} phase {phase}");
        }}
        let mut dev=SoftDevice::new(8,8);
        dev.draw(&DrawParams::new([1.,0.,0.,1.,0.,0.]),d.dverts(&d.idx));
        assert!(dev.rgb.iter().all(|p|*p==[0;3]),"single sample misses this stem");
    }
    #[test]
    fn overlay_and_view_stay_inside_an_adaptive_frame() {
        let mut d=SoftDevice::new(640,480);d.x_scale=640.0/854.0;
        let mut r=GxRenderBackend::new(d);
        assert_eq!(r.device_mut().dims(),(854,480));
        let f=crate::device::adaptive_frame(107.0,640.0).unwrap();
        assert!(r.device_mut().set_display_frame(Some(f)));
        // Ruffle's viewport does not change with the frame.
        assert_eq!(r.device_mut().dims(),(854,480));assert_eq!(r.device_mut().w,528);
        r.overlay.set("REC",[255,0,0,255]);
        r.submit_frame(Color::BLACK,CommandList::new(),Vec::new());
        let red=r.device_mut().rgb.iter().filter(|p|p[0]>200&&p[1]<60&&p[2]<60).count();
        assert!(red>0,"overlay left the frame");
        // Whatever was set, the normal frame comes back whole.
        assert!(r.device_mut().set_display_frame(None));
        assert_eq!(r.device_mut().w,640);assert_eq!(r.device_mut().pixel_scale_x(),640.0/854.0);assert_eq!(r.device_mut().view_left(),0.0);
        assert_eq!(r.device_mut().dims(),(854,480));
    }
    /// Mission 156 (A1): a fan of 900 triangles (the owner's crash needed more than 256) with every list of the builder
    /// refused at different sizes: either the same bytes, or "no" (the caller then draws the triangles). Never fatal.
    #[test]
    fn m156_refused_glyph_lists_keep_the_picture() {
        use std::sync::atomic::Ordering::Relaxed;
        let n=901usize;
        let mut v=vec![GxVertex{x:20.,y:20.,rgba:[255,255,255,200]}];
        for i in 0..n {let a=i as f32*std::f32::consts::TAU/900.;let r=12.+5.*(a*9.).sin();v.push(GxVertex{x:20.+r*a.cos(),y:20.+r*a.sin(),rgba:[255,255,255,200]});}
        let idx:Vec<u16>=(1..n as u16).flat_map(|i|[0,i,i+1]).collect();
        let mut d=thin();let mut b=DmaBuf::new(v.len()*12).unwrap();b.0.as_mut_slice().copy_from_slice(device::verts_as_bytes(&v));
        d.vbuf=b;d.nverts=v.len();d.mask_idx=idx.len();d.idx=idx;
        let m=[1.,0.,0.,1.,0.25,0.5];
        let want=coverage_image_m113(&d,m,1.,&mut Default::default()).unwrap();
        let old=coverage_image(&d,m,1.).unwrap();
        assert!(want.0.data.as_slice()==old.0.data.as_slice(),"same bytes as Mission 12");
        let (mut same,mut no)=(0,0);
        for limit in [70_000u32,40_000,20_000,12_000,8_000,7_000,4_000,1_000] {
            crate::m113::TEST_REFUSE.store(limit,Relaxed);
            let got=coverage_image_m113(&d,m,1.,&mut Default::default());
            crate::m113::TEST_REFUSE.store(0,Relaxed);
            match got {Some(g)=>{same+=1;assert!(g.0.data.as_slice()==want.0.data.as_slice(),"limit {limit}");} None=>no+=1}
        }
        assert!(same>=3 && no>=1,"same {same} no {no}");
    }
    #[test]
    fn coverage_cache_is_bounded_and_evicts_only_past_frames() {
        let d=thin();let mut dev=GxRenderBackend::new(SoftDevice::new(16,16));
        let p=DrawParams::new([1.,0.,0.,1.,0.,0.]);
        let (cap,capb)=(dev.m114_entries,dev.m114_bytes);
        assert!(cap>=GLYPH_CACHE_ENTRIES && capb>=GLYPH_CACHE_BYTES);
        for id in 1..=cap+10 {let _=dev.draw_glyph_coverage(id as u64,0,&d,&p);}
        assert!(dev.glyph_cache.len()<=cap && dev.glyph_cache.len()>=GLYPH_CACHE_ENTRIES);
        assert!(dev.glyph_cache_bytes<=capb);
        assert!(dev.stats.glyph_coverage_fallbacks>=10);
        let n=dev.stats.glyph_coverage_hits;
        assert!(dev.draw_glyph_coverage(1,0,&d,&p));assert_eq!(dev.stats.glyph_coverage_hits,n+1);
        // A prior-frame mask may be evicted, but one used by the current
        // command stream must remain alive until end_frame has returned.
        dev.stats.frames+=1;
        let full=dev.glyph_cache.len();
        assert!(dev.draw_glyph_coverage(9999,0,&d,&p));
        assert_eq!(dev.glyph_cache.len(),full);
        // Mission 114: memory pressure shrinks the cache back to the Mission 113 bound (past frames only)
        dev.stats.frames+=1;
        assert!(dev.m114_release_glyphs()>0 || full<=GLYPH_CACHE_ENTRIES);
        assert!(dev.glyph_cache.len()<=GLYPH_CACHE_ENTRIES && dev.glyph_cache_bytes<=GLYPH_CACHE_BYTES);
        for (i,e) in dev.glyph_cache.iter().enumerate() {assert_eq!(dev.m113_index.get(&e.key),Some(&i));}
        assert!(coverage_image(&d,[10000.,0.,0.,10000.,0.,0.],1.).is_none());
        // Owned masks are dropped with the backend; no global glyph cache exists.
    }
}

/// Mission 61 (PC only): WIIFLASH_M61_DUMP=<dir> writes the tiled cache texture handed to the CPU filters on the GX
/// path (NNNN.bin, tiled_size(w, h) bytes) and one line per dump in <dir>/index.txt: "NNNN frame w h <filters>", with
/// each filter as "blur <blur_x bits> <blur_y bits> <flags>" or "glow <r> <g> <b> <a> <blur_x bits> <blur_y bits>
/// <strength bits> <flags>" or "drop ..." (Debug) or "other". WIIFLASH_M61_DUMP_MAX (default 400) limits the count;
/// WIIFLASH_M61_DUMP_EVERY (default 1) keeps every k-th call. Benchmark input only; never on the Wii.
#[cfg(not(target_os = "rvl-ios"))]
fn m61_dump(tiled: &[u8], w: u32, h: u32, filt: &[Filter], frame: u64) {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static DUMPED: AtomicU64 = AtomicU64::new(0);
    let Some(dir) = std::env::var_os("WIIFLASH_M61_DUMP") else { return };
    let max: u64 = std::env::var("WIIFLASH_M61_DUMP_MAX").ok().and_then(|v| v.parse().ok()).unwrap_or(400);
    let every: u64 = std::env::var("WIIFLASH_M61_DUMP_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    let c = CALLS.fetch_add(1, Ordering::Relaxed);
    if c % every != 0 || DUMPED.load(Ordering::Relaxed) >= max {
        return;
    }
    let k = DUMPED.fetch_add(1, Ordering::Relaxed);
    let dir = std::path::PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(format!("{k:04}.bin")), &tiled[..texels::tiled_size(w, h)]);
    let desc: Vec<String> = filt.iter().map(|f| match f {
        Filter::BlurFilter(b) => format!("blur {} {} {}", b.blur_x.get(), b.blur_y.get(), b.flags.bits()),
        Filter::GlowFilter(g) => format!("glow {} {} {} {} {} {} {} {}", g.color.r, g.color.g, g.color.b, g.color.a, g.blur_x.get(), g.blur_y.get(), g.strength.get(), g.flags.bits()),
        Filter::DropShadowFilter(d) => format!("drop {d:?}"),
        _ => "other".to_string(),
    }).collect();
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("index.txt")) {
        let _ = writeln!(f, "{k:04} {frame} {w} {h} {}", desc.join(";"));
    }
}

#[cfg(test)]
#[path = "m97_tests.rs"]
mod m97_tests;

#[cfg(test)]
#[path = "m98_tests.rs"]
mod m98_tests;

#[cfg(test)]
#[path = "m102_tests.rs"]
mod m102_tests;
#[cfg(test)]
#[path = "m103_tests.rs"]
mod m103_tests;
#[cfg(test)]
#[path = "m104_tests.rs"]
mod m104_tests;
#[cfg(test)]
#[path = "m106_tests.rs"]
mod m106_tests;
#[cfg(test)]
#[path = "m136_tests.rs"]
mod m136_tests;
#[cfg(test)]
#[path = "m147_tests.rs"]
mod m147_tests;

/// Mission 136 (B5/C): reuse distance of bitmap textures rebuilt after an eviction (frames between the eviction and the
/// rebuild), in buckets <= 2, <= 8, <= 30, <= 120, <= 600, > 600 frames, with KiB rebuilt per bucket. A texture evicted and
/// needed again within a few frames is churn (the eviction bought nothing). Bounded counters, no allocation.
/// Mission 136 (C1, switch m136-residency-off.txt / WIIFLASH_M136_RESIDENCY_OFF): reuse-aware eviction order. A bitmap
/// that came back after its last eviction and has been idle for less than twice that reuse distance ("hot": it is
/// probably part of an animation cycle or a scene still in use) is evicted only after every other candidate of the pass
/// (oldest first among the hot ones too). Nothing is excluded: a pass that needs more memory still reaches the hot
/// textures, so pressure recovery and the critical pass free exactly as much as before.
pub mod m136c {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(false); // M136.1: opt-in (m136-residency-on.txt)
    /// hot candidates seen / hot candidates evicted anyway (the pass needed them)
    pub static HOT_SEEN: AtomicU32 = AtomicU32::new(0);
    pub static HOT_EVICTED: AtomicU32 = AtomicU32::new(0);
    /// gradients: hot candidates seen / evicted anyway; re-bakes after an eviction within 30 frames / later
    pub static GRAD_HOT_SEEN: AtomicU32 = AtomicU32::new(0);
    pub static GRAD_HOT_EVICTED: AtomicU32 = AtomicU32::new(0);
    pub static GRAD_BACK_SOON: AtomicU32 = AtomicU32::new(0);
    pub static GRAD_BACK_LATE: AtomicU32 = AtomicU32::new(0);
    pub fn grad_back(frames: u64) {
        (if frames <= 30 { &GRAD_BACK_SOON } else { &GRAD_BACK_LATE }).fetch_add(1, Relaxed);
    }
    pub const HOT_KEY: u64 = 1 << 48;
    #[inline]
    pub fn hot(gap: u32, idle: u64) -> bool {
        ON.load(Relaxed) && gap != 0 && idle < 2 * gap as u64
    }
    pub fn line() -> String {
        format!("reuse-aware eviction {} (bitmaps: hot candidates kept for last {}, evicted anyway {}; gradients: hot {}, evicted anyway {}, re-baked within 30 frames of eviction {}, later {})",
            ON.load(Relaxed) as u8, HOT_SEEN.load(Relaxed), HOT_EVICTED.load(Relaxed), GRAD_HOT_SEEN.load(Relaxed), GRAD_HOT_EVICTED.load(Relaxed),
            GRAD_BACK_SOON.load(Relaxed), GRAD_BACK_LATE.load(Relaxed))
    }
}

/// Mission 138 (A, switch m138-window-off.txt / WIIFLASH_M138_WINDOW_OFF): contiguity-aware texture eviction. A texture
/// rebuild refused in a frame needs ONE block of its size in the allocator's GX region; the M134 rescue freed idle textures
/// oldest first wherever they lay, so with the region split into pieces it often freed several MiB before a hole of the
/// right size appeared (Dolphin JFC, b1: 63 rescues released 99 MiB; physical JFC exports: rebuilds after pressure
/// eviction dominate the frame time). The window step looks at the region's free blocks and the idle reconstructible
/// textures as one address-ordered row and frees the cheapest run of ADJACENT idle textures that, with the free gaps
/// between them, spans the size needed (cost = KiB, x8 if drawn within 2 frames, x2 within 16, x4 if it came back soon
/// after its last eviction). Textures drawn in this frame and every other block are barriers: nothing in use is freed.
/// No run found or the rebuild still refused = the M134 pass runs as before.
pub mod m138w {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub static ON: AtomicBool = AtomicBool::new(true);
    pub static TRIED: AtomicU32 = AtomicU32::new(0);
    pub static NO_WINDOW: AtomicU32 = AtomicU32::new(0);
    pub static FOUND: AtomicU32 = AtomicU32::new(0);
    pub static EVICTED: AtomicU32 = AtomicU32::new(0);
    pub static EVICTED_KIB: AtomicU32 = AtomicU32::new(0);
    pub static RESCUED: AtomicU32 = AtomicU32::new(0);
    pub static STILL_REFUSED: AtomicU32 = AtomicU32::new(0);
    /// m95_recover (a refused texture block at upload/registration): attempts, runs freed, KiB freed by them
    pub static RECOVER_TRIED: AtomicU32 = AtomicU32::new(0);
    pub static RECOVER_RUNS: AtomicU32 = AtomicU32::new(0);
    pub static RECOVER_KIB: AtomicU32 = AtomicU32::new(0);
    /// shape retries with one refused vertex buffer: attempts, runs freed, KiB
    pub static SHAPE_TRIED: AtomicU32 = AtomicU32::new(0);
    pub static SHAPE_RUNS: AtomicU32 = AtomicU32::new(0);
    pub static SHAPE_KIB: AtomicU32 = AtomicU32::new(0);
    /// Free-table entries read per attempt (the allocator's table holds at most 512).
    pub const SPANS: usize = 512;
    pub fn on() -> bool {
        ON.load(Relaxed)
    }
    /// Eviction cost of a candidate texture of `bytes` idle for `idle` frames; `hot` = came back soon after an eviction.
    pub fn cost(bytes: usize, idle: u64, hot: bool) -> u64 {
        let k = (bytes as u64 >> 10) + 1;
        let w = if idle <= 2 { 8 } else if idle <= 16 { 2 } else { 1 };
        k * w * if hot { 4 } else { 1 }
    }
    /// `segs`: address-sorted (start, size, cost); cost 0 = free space, cost > 0 = an evictable texture. Returns the
    /// address range (start, end) and cost of the cheapest run of address-adjacent segments that spans at least `need`
    /// bytes and contains at least one texture (ties: the smaller span). Pure: no allocation.
    pub fn pick(segs: &[(usize, usize, u64)], need: usize) -> Option<(usize, usize, u64)> {
        let mut best: Option<(usize, usize, u64)> = None;
        let (mut l, mut span, mut cost, mut texs) = (0usize, 0usize, 0u64, 0usize);
        for r in 0..segs.len() {
            let (s, z, c) = segs[r];
            if z == 0 {
                continue;
            }
            if r > l && segs[r - 1].0 + segs[r - 1].1 != s {
                (l, span, cost, texs) = (r, 0, 0, 0); // a gap = a block in use: the run restarts here
            }
            span += z;
            cost += c;
            texs += (c > 0) as usize;
            // drop leading segments while the run still spans `need` (costs are >= 0: shorter is never dearer)
            while l < r && span - segs[l].1 >= need {
                span -= segs[l].1;
                cost -= segs[l].2;
                texs -= (segs[l].2 > 0) as usize;
                l += 1;
            }
            if span >= need && texs > 0 {
                let better = match best {
                    None => true,
                    Some((bs, be, bc)) => cost < bc || (cost == bc && span < be - bs),
                };
                if better {
                    best = Some((segs[l].0, s + z, cost));
                }
            }
        }
        best
    }
    pub fn line() -> String {
        format!("window eviction {} (rebuilds refused for one block {}, no run {}, runs freed {} = {} textures {} KiB, rebuilt then {}, still refused {}; refused uploads {}, runs freed {} = {} KiB; shape retries {}, runs freed {} = {} KiB)",
            ON.load(Relaxed) as u8, TRIED.load(Relaxed), NO_WINDOW.load(Relaxed), FOUND.load(Relaxed), EVICTED.load(Relaxed),
            EVICTED_KIB.load(Relaxed), RESCUED.load(Relaxed), STILL_REFUSED.load(Relaxed), RECOVER_TRIED.load(Relaxed),
            RECOVER_RUNS.load(Relaxed), RECOVER_KIB.load(Relaxed), SHAPE_TRIED.load(Relaxed), SHAPE_RUNS.load(Relaxed),
            SHAPE_KIB.load(Relaxed))
    }
    #[cfg(test)]
    mod tests {
        use super::pick;
        #[test]
        fn window_spans_free_gaps_and_one_texture() {
            // free 100 | texture 50 (cost 5) | free 100: 220 bytes need the whole run, only the texture is freed
            let s = [(1000, 100, 0), (1100, 50, 5), (1150, 100, 0)];
            assert_eq!(pick(&s, 220), Some((1000, 1250, 5)));
        }
        #[test]
        fn a_block_in_use_is_a_barrier() {
            // free 100, then a gap (a live block at 1100..1200), then a texture of 200: only the texture run fits 150
            let s = [(1000, 100, 0), (1200, 200, 1)];
            assert_eq!(pick(&s, 150), Some((1200, 1400, 1)));
            assert_eq!(pick(&s, 250), None); // the gap is never bridged
        }
        #[test]
        fn cheapest_run_wins() {
            let s = [(0, 60, 0), (60, 40, 10), (500, 100, 3)];
            assert_eq!(pick(&s, 100), Some((500, 600, 3)));
        }
        #[test]
        fn free_space_alone_is_not_a_window() {
            assert_eq!(pick(&[(0, 4096, 0)], 1024), None);
        }
        #[test]
        fn expensive_leading_texture_is_trimmed() {
            // texture 100 (cost 50) | free 100 | texture 10 (cost 1): 110 bytes = free + small texture only
            let s = [(0, 100, 50), (100, 100, 0), (200, 10, 1)];
            assert_eq!(pick(&s, 110), Some((100, 210, 1)));
        }
        #[test]
        fn nothing_fits() {
            assert_eq!(pick(&[(0, 10, 1), (10, 10, 0)], 100), None);
            assert_eq!(pick(&[], 1), None);
        }
    }
}

/// Mission 141 (D1): per-texture rebuild table for exports (Wii and PC; no allocation). 32 slots keyed by the bitmap's
/// address; when full, the slot with the least rebuild time is replaced (space-saving: the heavy textures stay). Answers
/// "do a few textures cause most of the rebuild time?" on the Wii/Dolphin memory layout, where JFC's cycle happens.
pub mod m141tex {
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed as R};
    const N: usize = 32;
    static KEY: [AtomicUsize; N] = [const { AtomicUsize::new(0) }; N];
    static DIM: [AtomicU32; N] = [const { AtomicU32::new(0) }; N]; // w << 16 | h
    static KIB: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    static EVICT: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    static REB: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    static FAIL: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    static US: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    static TOTAL_US: AtomicU32 = AtomicU32::new(0);
    static TOTAL_REB: AtomicU32 = AtomicU32::new(0);
    fn slot(key: usize, w: u32, h: u32) -> usize {
        if let Some(i) = (0..N).find(|&i| KEY[i].load(R) == key) {
            return i;
        }
        let i = (0..N).find(|&i| KEY[i].load(R) == 0).unwrap_or_else(|| (0..N).min_by_key(|&i| US[i].load(R)).unwrap_or(0));
        KEY[i].store(key, R);
        DIM[i].store((w.min(0xFFFF) << 16) | h.min(0xFFFF), R);
        for a in [&KIB[i], &EVICT[i], &REB[i], &FAIL[i], &US[i]] {
            a.store(0, R);
        }
        i
    }
    /// A texture of this bitmap was evicted.
    pub fn evicted(key: usize, w: u32, h: u32, kib: u32) {
        let i = slot(key, w, h);
        EVICT[i].fetch_add(1, R);
        KIB[i].store(kib, R);
    }
    /// A rebuild AFTER an eviction (first builds are not counted): ok or failed, its time.
    pub fn rebuilt(key: usize, w: u32, h: u32, kib: u32, us: u64, ok: bool) {
        let i = slot(key, w, h);
        let us = us.min(u32::MAX as u64) as u32;
        (if ok { &REB[i] } else { &FAIL[i] }).fetch_add(1, R);
        US[i].fetch_add(us, R);
        if kib != 0 {
            KIB[i].store(kib, R);
        }
        TOTAL_US.fetch_add(us, R);
        TOTAL_REB.fetch_add(1, R);
    }
    pub fn line() -> String {
        let mut v: Vec<usize> = (0..N).filter(|&i| KEY[i].load(R) != 0 && (REB[i].load(R) | FAIL[i].load(R)) != 0).collect();
        v.sort_by_key(|&i| std::cmp::Reverse(US[i].load(R)));
        let tot = TOTAL_US.load(R).max(1) as u64;
        let top: u64 = v.iter().take(8).map(|&i| US[i].load(R) as u64).sum();
        let parts: Vec<String> = v.iter().take(8).map(|&i| {
            let d = DIM[i].load(R);
            format!("{}x{} {} KiB ev {} reb {} fail {} {} ms", d >> 16, d & 0xFFFF, KIB[i].load(R), EVICT[i].load(R), REB[i].load(R), FAIL[i].load(R), US[i].load(R) / 1000)
        }).collect();
        format!("rebuild attempts after eviction {} ({} ms); top 8 textures = {} % of that time: {}", TOTAL_REB.load(R), tot / 1000,
            top * 100 / tot, if parts.is_empty() { "none".to_string() } else { parts.join("; ") })
    }
}

pub mod m136t {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    const LIM: [u64; 5] = [2, 8, 30, 120, 600];
    static N: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
    static KIB: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
    #[inline]
    pub fn rebuilt(evicted_at: u64, now: u64, bytes: u64) {
        if evicted_at == 0 {
            return; // first build or a crop/tile switch (no eviction recorded)
        }
        let d = now.saturating_sub(evicted_at);
        let i = LIM.iter().position(|&l| d <= l).unwrap_or(5);
        N[i].fetch_add(1, Relaxed);
        KIB[i].fetch_add((bytes >> 10) as u32, Relaxed);
    }
    /// Bitmap rebuild: histogram, and the bitmap's last reuse distance for the C1 eviction order.
    #[inline]
    pub(super) fn rebuilt_bmp(m: &super::M94Bmp, now: u64, bytes: u64) {
        let at = m.m136_evict_at.get();
        rebuilt(at, now, bytes);
        if at != 0 {
            m.m136_gap.set(now.saturating_sub(at).min(u32::MAX as u64) as u32);
            m.m136_evict_at.set(0); // counted once (a later crop/tile rebuild is not an eviction return)
        }
    }
    pub fn snapshot() -> [(u32, u32); 6] {
        std::array::from_fn(|i| (N[i].load(Relaxed), KIB[i].load(Relaxed)))
    }
    pub fn line() -> String {
        let s = snapshot();
        let names = ["<=2", "<=8", "<=30", "<=120", "<=600", ">600"];
        let parts: Vec<String> = s.iter().zip(names).map(|((n, k), nm)| format!("{nm} {n} ({k} KiB)")).collect();
        format!("bitmap rebuilds by frames since eviction: {}", parts.join(", "))
    }
}

/// Mission 136 (A1/A5) gradient counters (bounded u32, wrapping). DIRECT = bakes written straight into the tiled texture;
/// TEMP_* = bakes through the old linear RGBA image (switch off) and its KiB; TEMP_REFUSED = linear images refused;
/// LAZY_SLOTS = gradient draws registered without a texture after a refused first bake; RETRIES / RETRY_OK /
/// RETRY_FAIL = refused (re)bakes that made in-frame room and tried again.
pub mod m136g {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    pub const DIRECT: usize = 0;
    pub const TEMP_BAKES: usize = 1;
    pub const TEMP_KIB: usize = 2;
    pub const TEMP_REFUSED: usize = 3;
    pub const LAZY_SLOTS: usize = 4;
    pub const RETRIES: usize = 5;
    pub const RETRY_OK: usize = 6;
    pub const RETRY_FAIL: usize = 7;
    pub const N: usize = 8;
    static C: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
    /// A5 (lazy registration + retry); off with m136-gradient-off.txt together with A1.
    pub static LAZY: AtomicBool = AtomicBool::new(true);
    #[inline]
    pub fn lazy_on() -> bool {
        LAZY.load(Relaxed)
    }
    #[inline]
    pub fn add(i: usize, v: u32) {
        C[i].fetch_add(v, Relaxed);
    }
    pub fn snapshot() -> [u32; N] {
        std::array::from_fn(|i| C[i].load(Relaxed))
    }
    pub fn line() -> String {
        let c = snapshot();
        format!("gradient direct {} (bakes direct {}, linear-image bakes {} {} KiB, refused {}) | lazy {} (slots {}, retries {} ok {} fail {})",
            super::texels::M136_GRAD_DIRECT.load(Relaxed) as u8, c[DIRECT], c[TEMP_BAKES], c[TEMP_KIB], c[TEMP_REFUSED],
            lazy_on() as u8, c[LAZY_SLOTS], c[RETRIES], c[RETRY_OK], c[RETRY_FAIL])
    }
}

/// Mission 97: gradient bake counters (bounded u32, wrapping): bakes, bakes with the stop table built once, bake time.
pub mod m97g {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    pub const BAKES: usize = 0;
    pub const BAKES_FAST: usize = 1;
    pub const BAKE_US: usize = 2;
    pub const N: usize = 3;
    static C: [AtomicU32; N] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
    #[inline]
    pub fn add(i: usize, v: u32) {
        C[i].fetch_add(v, Relaxed);
    }
    pub fn snapshot() -> [u32; N] {
        [0, 1, 2].map(|i| C[i].load(Relaxed))
    }
}


/// Mission 101 A4 (PC harness only, never compiled for the Wii): texture census. Off unless
/// WIIFLASH_M101_TEX_AT="r1,r2,..." (render counts) is set; then every live GX texture is listed after those renders
/// with its size, kind, bytes and the largest on-screen magnification (screen pixels per texel = largest singular
/// value of position matrix x inverse texel matrix) of its draws in the last WIIFLASH_M101_TEX_WINDOW renders
/// (default 120), appended to WIIFLASH_M101_TEX_OUT (default m101_tex.txt). Report only: rendering is unchanged.
#[cfg(not(target_os = "rvl-ios"))]
pub mod m101tex {
    use super::DrawParams;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
    struct Ent {
        cat: usize,
        bytes: usize,
        dw: u32,
        dh: u32,
        draws: u64,
        scale: f64,
        last: u64,
    }
    struct St {
        at: Vec<u64>,
        window: u64,
        out: String,
        live: HashMap<usize, Ent>,
    }
    static ON: AtomicU8 = AtomicU8::new(0); // 0 unknown, 1 off, 2 on
    static S: Mutex<Option<St>> = Mutex::new(None);
    fn on() -> bool {
        match ON.load(Relaxed) {
            1 => false,
            2 => true,
            _ => {
                let at: Vec<u64> = std::env::var("WIIFLASH_M101_TEX_AT")
                    .ok()
                    .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect())
                    .unwrap_or_default();
                if at.is_empty() {
                    ON.store(1, Relaxed);
                    return false;
                }
                let window = std::env::var("WIIFLASH_M101_TEX_WINDOW").ok().and_then(|v| v.parse().ok()).unwrap_or(120);
                let out = std::env::var("WIIFLASH_M101_TEX_OUT").unwrap_or_else(|_| "m101_tex.txt".into());
                *S.lock().unwrap() = Some(St { at, window, out, live: HashMap::new() });
                ON.store(2, Relaxed);
                true
            }
        }
    }
    pub fn reg(ptr: usize, w: u32, h: u32, cat: usize, bytes: usize) {
        if !on() {
            return;
        }
        if let Some(s) = S.lock().unwrap().as_mut() {
            s.live.insert(ptr, Ent { cat, bytes, dw: w, dh: h, draws: 0, scale: 0.0, last: 0 });
        }
    }
    pub fn unreg(ptr: usize) {
        if !on() {
            return;
        }
        if let Some(s) = S.lock().unwrap().as_mut() {
            s.live.remove(&ptr);
        }
    }
    /// Largest singular value of the 2x2 linear map texel -> screen pixel.
    pub fn magnification(p: &DrawParams) -> f64 {
        let (m, t) = (p.m.map(|x| x as f64), p.tm.map(|x| x as f64));
        let (tw, th) = (p.tex_w as f64, p.tex_h as f64);
        let (b00, b01, b10, b11) = (tw * t[0], tw * t[1], th * t[3], th * t[4]);
        let det = b00 * b11 - b01 * b10;
        if det.abs() < 1e-12 {
            return 0.0;
        }
        let (i00, i01, i10, i11) = (b11 / det, -b01 / det, -b10 / det, b00 / det);
        let (m00, m01, m10, m11) = (m[0], m[2], m[1], m[3]);
        let a00 = m00 * i00 + m01 * i10;
        let a01 = m00 * i01 + m01 * i11;
        let a10 = m10 * i00 + m11 * i10;
        let a11 = m10 * i01 + m11 * i11;
        let e = (a00 * a00 + a01 * a01 + a10 * a10 + a11 * a11) / 2.0;
        let d = a00 * a11 - a01 * a10;
        (e + (e * e - d * d).max(0.0).sqrt()).sqrt()
    }
    pub fn draw(p: &DrawParams, frame: u64) {
        if !on() {
            return;
        }
        if let Some(s) = S.lock().unwrap().as_mut() {
            let Some(next) = s.at.iter().copied().filter(|&a| a > frame).min() else { return };
            if frame + s.window < next {
                return;
            }
            if let Some(e) = s.live.get_mut(&(p.tex as usize)) {
                if e.last + s.window < next {
                    e.scale = 0.0;
                    e.draws = 0;
                }
                e.last = frame + 1;
                e.draws += 1;
                e.dw = p.tex_w as u32;
                e.dh = p.tex_h as u32;
                e.scale = e.scale.max(magnification(p));
            }
        }
    }
    pub fn frame_done(frame: u64) {
        if !on() {
            return;
        }
        let mut g = S.lock().unwrap();
        let Some(s) = g.as_mut() else { return };
        if !s.at.contains(&frame) {
            return;
        }
        let kinds = ["bitmap", "cache", "gradient", "other"];
        let mut rows: Vec<(&usize, &Ent)> = s.live.iter().collect();
        rows.sort_by(|a, b| b.1.bytes.cmp(&a.1.bytes).then(a.0.cmp(b.0)));
        let mut txt = format!(
            "== M101 A4 texture census after render {frame} (draws counted over the last {} renders; all GX_TF_RGBA8)\n",
            s.window
        );
        txt += "kind      tex WxH         bytes    draws  max-mag   needed WxH       bytes-if-bounded    saving\n";
        let (mut tot, mut tot_b, mut drawn_b, mut undrawn_b) = ([0usize; 4], [0usize; 4], 0usize, 0usize);
        for (_, e) in &rows {
            let active = e.last + s.window >= frame && e.draws > 0;
            let (nw, nh, nb) = if active && e.scale > 0.0 && e.scale < 1.0 {
                let nw = ((e.dw as f64 * e.scale).ceil() as u32).clamp(1, e.dw);
                let nh = ((e.dh as f64 * e.scale).ceil() as u32).clamp(1, e.dh);
                // GX RGBA8: 4x4 texel tiles of 64 bytes
                (nw, nh, (nw as usize).div_ceil(4) * (nh as usize).div_ceil(4) * 64)
            } else {
                (e.dw, e.dh, e.bytes)
            };
            let nb = if active { nb.min(e.bytes) } else { e.bytes };
            tot[e.cat & 3] += e.bytes;
            tot_b[e.cat & 3] += nb;
            if active {
                drawn_b += e.bytes
            } else {
                undrawn_b += e.bytes
            }
            txt += &format!(
                "{:8} {:5}x{:<5} {:>10} {:>8} {:>8.3} {:>6}x{:<6} {:>17} {:>9}\n",
                kinds[e.cat & 3],
                e.dw,
                e.dh,
                e.bytes,
                if active { e.draws.to_string() } else { "-".into() },
                if active { e.scale } else { 0.0 },
                nw,
                nh,
                nb,
                e.bytes - nb
            );
        }
        txt += &format!(
            "textures {}, bytes {} (drawn in the window {}, not drawn {})\n",
            rows.len(),
            tot.iter().sum::<usize>(),
            drawn_b,
            undrawn_b
        );
        for k in 0..4 {
            txt += &format!(
                "  {:8} bytes {:>10}  if bounded to the largest on-screen size {:>10}  saving {:>10}\n",
                kinds[k],
                tot[k],
                tot_b[k],
                tot[k] - tot_b[k]
            );
        }
        txt += &format!(
            "  total saving if every drawn texture were stored at its largest on-screen size: {} bytes\n\n",
            tot.iter().sum::<usize>() - tot_b.iter().sum::<usize>()
        );
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&s.out) {
            let _ = f.write_all(txt.as_bytes());
        }
    }
}

/// Mission 110: overlap safety (retire queue, token ordering, read-set checker, poisoning). One test function: the
/// checker state is process-wide and the other tests run in parallel, so everything is measured as differences.
#[cfg(test)]
mod m110_tests {
    use super::*;
    use crate::m110;
    use std::sync::atomic::Ordering::Relaxed;

    fn bitmap_frame(b: &mut GxRenderBackend<SoftDevice>, h: &BitmapHandle) {
        let mut c = CommandList::new();
        c.render_bitmap(h.clone(), Default::default(), false, ruffle_render::bitmap::PixelSnapping::Never,
                        ruffle_render::bitmap::PixelRegion::for_whole_size(8, 8));
        b.submit_frame(Color::from_rgba(0x000000ff), c, Vec::new());
    }

    #[test]
    fn m110_overlap_safety() {
        m110::CHECK.store(true, Relaxed);
        // 1. Checker alone: a free of memory the in-flight frame reads is a violation; after completion it is not.
        {
            let buf = AlignedBuf::new(4096).unwrap();
            let (p, n) = (buf.as_ptr() as usize, buf.len());
            m110::frame_submitted(false);
            m110::note_read(p + 64, 128);
            m110::frame_submitted(true);
            assert!(m110::in_flight_overlaps(p, n) && m110::in_flight_overlaps(p + 100, 1));
            assert!(!m110::in_flight_overlaps(p, 64) && !m110::in_flight_overlaps(p + 192, 64));
            let v0 = m110::VIOLATIONS.load(Relaxed);
            let poisoned0 = m110::POISONED_KIB.load(Relaxed);
            drop(buf); // deliberate use-after-retire: freed while the in-flight frame still reads it
            assert!(m110::VIOLATIONS.load(Relaxed) > v0, "the tracker must catch the deliberate free");
            assert!(m110::POISONED_KIB.load(Relaxed) >= poisoned0 + 4, "freed GPU memory is poisoned first");
            m110::frame_completed();
            let b2 = AlignedBuf::new(4096).unwrap();
            let v1 = m110::VIOLATIONS.load(Relaxed);
            m110::check(b2.as_ptr() as usize, 4096, 0);
            assert_eq!(m110::VIOLATIONS.load(Relaxed), v1, "nothing is in flight after completion");
        }
        // 2. Bounded read set: past CAP ranges a frame overflows (counted), it never grows.
        {
            m110::frame_submitted(false);
            let o0 = m110::READ_OVERFLOW.load(Relaxed);
            for i in 0..m110::CAP + 10 {
                m110::note_read(0x1000_0000 + i * 64, 32);
            }
            assert!(m110::READ_OVERFLOW.load(Relaxed) >= o0 + 10);
            m110::frame_submitted(false);
        }
        // 3. Retire queue + token ordering with the simulated GPU (at most one frame in flight).
        {
            let mut dev = SoftDevice::new(64, 64);
            dev.m110_sim = Some(Box::new((Vec::new(), false)));
            let mut b = GxRenderBackend::new(dev);
            let h = b.register_bitmap(Bitmap::new(8, 8, ruffle_render::bitmap::BitmapFormat::Rgba, vec![0x80; 256])).unwrap();
            bitmap_frame(&mut b, &h);
            assert!(b.device().gpu_busy(), "frame 1 is in flight after submit");
            assert!(!b.m110_bitmaps.is_empty(), "the in-flight frame's bitmap is held in the retire list");
            let weak = std::sync::Arc::downgrade(&h.0);
            drop(h); // the game drops its handle while the GPU may still read the texture
            assert!(weak.upgrade().is_some(), "texture freed while its frame was in flight");
            // Frame 2 starts: the token of frame 1 must have passed first, then frame 1's handles are released.
            bitmap_frame(&mut b, &BitmapHandle(weak.upgrade().unwrap()));
            assert!(b.device().gpu_busy(), "frame 2 in flight");
            b.m110_sync();
            assert!(!b.device().gpu_busy() && b.m110_bitmaps.is_empty() && b.keep_bitmaps.is_empty());
            assert!(weak.upgrade().is_none(), "released after the token passed");
            // A memory-pressure pass drains first.
            let h2 = b.register_bitmap(Bitmap::new(8, 8, ruffle_render::bitmap::BitmapFormat::Rgba, vec![0x40; 256])).unwrap();
            bitmap_frame(&mut b, &h2);
            let d0 = m110::PRESSURE_DRAINS.load(Relaxed);
            b.m110_pressure_drain();
            assert!(m110::PRESSURE_DRAINS.load(Relaxed) == d0 + 1 && !b.m110_in_flight());
            // Overlap off: the device must stay synchronous (M109).
            m110::OVERLAP.store(false, Relaxed);
            let mut b3 = GxRenderBackend::new(SoftDevice::new(64, 64));
            let h3 = b3.register_bitmap(Bitmap::new(8, 8, ruffle_render::bitmap::BitmapFormat::Rgba, vec![0; 256])).unwrap();
            bitmap_frame(&mut b3, &h3);
            assert!(!b3.m110_in_flight());
            m110::OVERLAP.store(true, Relaxed);
        }
        m110::CHECK.store(false, Relaxed);
    }
}

/// Mission 150 (C1): cumulative microseconds of the streamed tiled draw (m144_stream_draw) by stage: [tile pixels in
/// (code decode / from the downscaled texture), window setup (untile + device), execute (the draw's commands), read back +
/// re-tile, encode (tile code), pass 2 (downscale into the shown texture)].
pub static M150_STREAM_US: [C64; 6] = [const { C64::new(0) }; 6];
/// Mission 150: a 64-bit counter from two 32-bit atomics (the Wii target has no 64-bit atomics). Written by one thread
/// at a time (the player thread); a reader on another thread may see a torn value (diagnostics only). Same method names
/// as the std atomics, so the call sites read the same.
pub struct C64 {
    lo: std::sync::atomic::AtomicU32,
    hi: std::sync::atomic::AtomicU32,
}
impl C64 {
    pub const fn new(v: u64) -> Self {
        Self { lo: std::sync::atomic::AtomicU32::new(v as u32), hi: std::sync::atomic::AtomicU32::new((v >> 32) as u32) }
    }
    pub fn load(&self, _: std::sync::atomic::Ordering) -> u64 {
        use std::sync::atomic::Ordering::Relaxed;
        ((self.hi.load(Relaxed) as u64) << 32) | self.lo.load(Relaxed) as u64
    }
    pub fn store(&self, v: u64, _: std::sync::atomic::Ordering) {
        use std::sync::atomic::Ordering::Relaxed;
        self.lo.store(v as u32, Relaxed);
        self.hi.store((v >> 32) as u32, Relaxed);
    }
    pub fn fetch_add(&self, v: u64, o: std::sync::atomic::Ordering) -> u64 {
        let old = self.load(o);
        self.store(old.wrapping_add(v), o);
        old
    }
    pub fn fetch_max(&self, v: u64, o: std::sync::atomic::Ordering) -> u64 {
        let old = self.load(o);
        if v > old {
            self.store(v, o);
        }
        old
    }
}

#[inline]
fn m150_stream_t(k: usize, t: std::time::Instant) {
    M150_STREAM_US[k].fetch_add(t.elapsed().as_micros() as u64, Rlx);
}
pub fn m150_stream_line() -> String {
    let g = |k: usize| M150_STREAM_US[k].load(Rlx) / 1000;
    format!("streamed tiled draws ms: tile in {} setup {} execute {} read back+retile {} encode {} downscale {}", g(0), g(1).saturating_sub(g(0)), g(2), g(3), g(4), g(5))
}

impl<D: GxDevice + 'static> GxRenderBackend<D> {
    fn m154_render_offscreen(&mut self, handle: BitmapHandle, commands: CommandList, _quality: StageQuality, bounds: PixelRegion) -> Option<Box<dyn SyncHandle>> {
        // Mission 121 (C): only the draw that announced it (never a later render_offscreen of another kind)
        let own = self.m121_own.take();
        M151R_LAST_LOST.store(false, Rlx); // Mission 151R (C1): set again only by this call
        self.m110_sync(); // Mission 110: frees, rewrites or reads GPU-visible memory
        if let Some(g) = as_gx_bitmap(&handle) {
            g.m94.m128_gpuw.set(true); // Mission 128 (J): rendered into: never the only copy
        }
        if !self.offscreen_enabled {
            return None;
        }
        let _m92 = m92_phase::Guard(m92_phase::OFFSCREEN, std::time::Instant::now());
        let t0 = std::time::Instant::now();
        // Mission 139 (E): a bitmap larger than GX's 1024 limit (texture downscaled) without a full-size backing (budget):
        // before M139 the draw was refused and the bitmap stayed EMPTY (FPA World 2 terrain pre-rendered into 2653x584
        // bitmaps: missing on the Wii and the PC alike). Now the commands are drawn straight into the downscaled texture
        // (same picture at the resolution the Wii can show it); CPU reads get it upscaled (nearest), lazily.
        // Mission 140 (C): the same bitmaps at full resolution in tiles when switched on (None = the M139 path)
        // Mission 146 (J2): a tiled bitmap renders only the draw's own region (as M121 (C) does for windowed draws):
        // the core widens `bounds` with the area of the previous, not yet read GPU draw (after a whole-level draw, the
        // whole 2880 x 1501 bitmap: every later small draw re-rendered every tile). The tiles outside the own region
        // already hold their pixels and the sync stays lazy over the whole union (read from the tiles when needed).
        let mut tb = bounds;
        let mut union = None;
        if let Some(mut o) = own
            && M146_TILE_OWN.load(Rlx)
            && M121_DRAW_WINDOW.load(Rlx)
        {
            let mut u = bounds;
            if let Some(g) = as_gx_bitmap(&handle) {
                u.clamp(g.width, g.height);
                o.clamp(g.width, g.height);
            }
            let i = PixelRegion {
                x_min: o.x_min.max(u.x_min),
                y_min: o.y_min.max(u.y_min),
                x_max: o.x_max.min(u.x_max),
                y_max: o.y_max.min(u.y_max),
            };
            if i.x_max > i.x_min && i.y_max > i.y_min && (i.width() as u64 * i.height() as u64) < (u.width() as u64 * u.height() as u64) {
                tb = i;
                union = Some(u);
            }
        }
        // Mission 151R (B2): a tiles-only target the tiled path cannot take (nested offscreen render) needs its texture
        if self.offscreen.is_some() && !self.m151_need_ds(&handle) {
            return None;
        }
        if let Some(mut sync) = self.m140_tiled_render(&handle, &commands, tb) {
            if let (Some(u), Some(lz)) = (union, sync.lazy.as_mut()) {
                lz.1 = u;
                M146_TILE_OWN_N.fetch_add(1, Rlx);
            }
            self.stats.offscreen_draws += 1;
            self.stats.offscreen_us += t0.elapsed().as_micros() as u64;
            return Some(Box::new(sync));
        }
        // Mission 151R (B2): a tiles-only target the tiled path refused as ineligible: the other paths need its texture
        if !self.m151_need_ds(&handle) {
            return None;
        }
        if let Some(sync) = self.m139_scaled_render(&handle, &commands, bounds) {
            self.stats.offscreen_draws += 1;
            self.stats.offscreen_us += t0.elapsed().as_micros() as u64;
            return Some(Box::new(sync));
        }
        // Mission 152 (B3): a large draw goes into the texture window by window (no whole-bitmap planes)
        if let Some((sync, px)) = self.m152_band_render(&handle, &commands, bounds, own, false) {
            self.stats.offscreen_draws += 1;
            self.stats.offscreen_pixels += px;
            self.stats.offscreen_us += t0.elapsed().as_micros() as u64;
            return Some(Box::new(sync));
        }
        // Mission 90: the dirty rectangle alone when that is safe (see M90_WINDOW); else the whole bitmap as before.
        if M90_WINDOW.load(Rlx) {
            let verify = M90_VERIFY.load(Rlx);
            let before = if verify { as_gx_bitmap(&handle).map(|g| g.tex.borrow().buf.0.as_slice().to_vec()) } else { None };
            let own = if verify { None } else { own };
            if let Some((sync, px)) = self.m90_window_render(&handle, &commands, bounds, own) {
                if !verify {
                    self.stats.offscreen_draws += 1;
                    self.stats.offscreen_pixels += px;
                    self.stats.offscreen_us += t0.elapsed().as_micros() as u64;
                    return Some(Box::new(sync));
                }
                // PC verification: put the texture back, render the M89 way, compare everything, keep M89's result.
                let g = as_gx_bitmap(&handle)?;
                let windowed_tex = g.tex.borrow().buf.0.as_slice().to_vec();
                if let Some(b) = before.as_ref() {
                    let mut t = g.tex_mut();
                    t.buf.0.as_mut_slice().copy_from_slice(b);
                }
                let (out, w, h) = self.cpu_render(&handle, None, commands, &[], OFFSCREEN_MAX_PIXELS)?;
                let mut r = bounds;
                r.clamp(w, h);
                let full = region_sync(&out, w, r);
                self.m52_keep(out);
                let same = full.rgba == sync.rgba && full.stride == sync.stride && *g.tex.borrow().buf.0.as_slice() == windowed_tex[..];
                self.stats.m90_verify_checked += 1;
                if !same {
                    self.stats.m90_verify_mismatch += 1;
                    #[cfg(not(target_os = "rvl-ios"))]
                    if self.stats.m90_verify_mismatch <= 8 {
                        println!("m90-verify: MISMATCH bitmap {}x{} region {:?}", w, h, (r.x_min, r.y_min, r.x_max, r.y_max));
                    }
                }
                self.stats.offscreen_draws += 1;
                self.stats.offscreen_pixels += (w * h) as u64;
                self.stats.offscreen_us += t0.elapsed().as_micros() as u64;
                return Some(Box::new(full));
            }
        }
        // Mission 152 (B3): refused, or it reaches past its region: window by window before the whole-bitmap planes
        if let Some((sync, px)) = self.m152_band_render(&handle, &commands, bounds, own, true) {
            self.stats.offscreen_draws += 1;
            self.stats.offscreen_pixels += px;
            self.stats.offscreen_us += t0.elapsed().as_micros() as u64;
            return Some(Box::new(sync));
        }
        let (out, w, h) = self.cpu_render(&handle, None, commands, &[], OFFSCREEN_MAX_PIXELS)?;
        let mut r = bounds;
        r.clamp(w, h);
        self.stats.offscreen_draws += 1;
        self.stats.offscreen_pixels += (w * h) as u64;
        self.stats.offscreen_us += t0.elapsed().as_micros() as u64;
        let sync = region_sync(&out, w, r);
        self.m52_keep(out);
        Some(Box::new(sync))
    }
}
