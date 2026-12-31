pub mod null;

use crate::bitmap::{Bitmap, BitmapHandle, BitmapSource, PixelRegion, RgbaBufRead, SyncHandle};
use crate::commands::CommandList;
use crate::error::Error;
use crate::filters::Filter;
use crate::pixel_bender::{PixelBenderShader, PixelBenderShaderHandle};
use crate::pixel_bender_support::PixelBenderShaderArgument;
use crate::quality::StageQuality;
use crate::shape_utils::DistilledShape;
use ruffle_wstr::{FromWStr, WStr};
use std::any::Any;
use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt::Debug;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use swf::{Color, Rectangle, Twips};

pub struct BitmapCacheEntry {
    pub handle: BitmapHandle,
    pub commands: CommandList,
    pub clear: Color,
    pub filters: Vec<Filter>,
}

/// WiiFlash Mission 152 (B4, switch m152-shapes-off.txt; PC WIIFLASH_M152_SHAPES_OFF): a BitmapData.draw keeps its result
/// for ever, but a shape whose geometry was refused (memory) was only completed one or more frames later: the draw left it
/// out of the level picture (PC memory model, FPAW2 level 1: grass missing). While a draw's source is collected this
/// holds the draw's number (0 = none) and the backend reports such a shape as due at once (at most M152_TRIES per draw).
pub static WIIFLASH_M152_SHAPES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 154 (A2): the BitmapData.draw being done: [kind 1 clip / 2 bitmap | blend << 8 | clip rect 1<<16 | colour
/// transform 1<<17 | smoothing 1<<18, character id, matrix a b c d tx ty as f32 bits]. Diagnostics only.
pub static WIIFLASH_M154_SRC: [std::sync::atomic::AtomicU32; 8] = [const { std::sync::atomic::AtomicU32::new(0) }; 8];
pub static WIIFLASH_M152_DRAW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static WIIFLASH_M152_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub const WIIFLASH_M152_TRIES: u32 = 2;
/// Marks "a BitmapData.draw collects its source" until dropped (restores the outer draw's number: draws can nest).
pub struct WiiflashM152Draw(u32);
impl WiiflashM152Draw {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        use std::sync::atomic::Ordering::Relaxed;
        let n = if WIIFLASH_M152_SHAPES.load(Relaxed) { WIIFLASH_M152_SEQ.fetch_add(1, Relaxed).wrapping_add(1).max(1) } else { 0 };
        WiiflashM152Draw(WIIFLASH_M152_DRAW.swap(n, Relaxed))
    }
}
impl Drop for WiiflashM152Draw {
    fn drop(&mut self) {
        WIIFLASH_M152_DRAW.store(self.0, std::sync::atomic::Ordering::Relaxed);
    }
}
pub fn wiiflash_m152_in_draw() -> bool {
    WIIFLASH_M152_DRAW.load(std::sync::atomic::Ordering::Relaxed) != 0
}

pub trait RenderBackend: Any {
    fn viewport_dimensions(&self) -> ViewportDimensions;
    // Do not call this method directly - use `player.set_viewport_dimensions`,
    // which will ensure that the stage is properly updated as well.
    fn set_viewport_dimensions(&mut self, dimensions: ViewportDimensions);
    fn register_shape(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
    ) -> ShapeHandle;

    fn register_shape_with_scale(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
        _scale: f32,
    ) -> ShapeHandle {
        // Default implementation ignores scale
        self.register_shape(shape, bitmap_source)
    }

    fn render_offscreen(
        &mut self,
        handle: BitmapHandle,
        commands: CommandList,
        quality: StageQuality,
        bounds: PixelRegion,
    ) -> Option<Box<dyn SyncHandle>>;

    /// Applies the given filter with a `BitmapHandle` source onto a destination `BitmapHandle`.
    /// The `destination_rect` must be calculated by the caller and is assumed to be correct.
    /// Both `source_rect` and `destination_rect` must be valid (`BoundingBox::valid`).
    /// `source` may equal `destination`, in which case a temporary buffer is used internally.
    ///
    /// Returns None if the backend does not support this filter.
    fn apply_filter(
        &mut self,
        _source: BitmapHandle,
        _source_point: (u32, u32),
        _source_size: (u32, u32),
        _destination: BitmapHandle,
        _dest_point: (i32, i32),
        _filter: Filter,
    ) -> Option<Box<dyn SyncHandle>> {
        None
    }

    fn is_filter_supported(&self, _filter: &Filter) -> bool {
        false
    }

    fn is_offscreen_supported(&self) -> bool {
        false
    }

    /// WiiFlash Mission 53: called by the player right before it prepares a frame's command list (cache textures are
    /// resized then), followed by `submit_frame`. Default: nothing.
    fn wiiflash_begin_render(&mut self) {}

    /// WiiFlash Mission 121 (C): called by BitmapData.draw right before `render_offscreen` with the region this draw
    /// itself can change (`bounds` of render_offscreen may be larger: it also holds the target's earlier pending area,
    /// whose pixels the returned sync handle must provide). Default: nothing.
    fn wiiflash_m121_draw_region(&mut self, _own: PixelRegion) {}

    /// WiiFlash Mission 54: true when this backend's tessellation does not depend on the scale passed to
    /// `register_shape_with_scale` (so every scale variant would be an identical copy). Default: false.
    fn wiiflash_scale_independent_shapes(&self) -> bool {
        false
    }

    /// WiiFlash Mission 54: false when the backend freed this shape's GPU geometry (idle eviction); the owner must then
    /// call `wiiflash_regenerate_shape` with the same source before drawing it. Default: always resident.
    fn wiiflash_shape_resident(&self, _handle: &ShapeHandle) -> bool {
        true
    }

    /// WiiFlash Mission 54: rebuilds an evicted shape's geometry from the same source into the same handle.
    fn wiiflash_regenerate_shape(&mut self, _handle: &ShapeHandle, _shape: DistilledShape, _bitmap_source: &dyn BitmapSource) {}

    /// WiiFlash Mission 147 (A3b): the owner could not build this shape's paths (memory refused while converting it):
    /// the backend keeps what it has and schedules the next try (no rebuild before then). `bytes`: the refused request.
    fn wiiflash_shape_build_refused(&mut self, _handle: &ShapeHandle, _bytes: usize) {}

    /// WiiFlash Mission 94: `source` decodes, again, exactly the pixels `handle` was registered with (an SWF bitmap
    /// character whose compressed bytes live in the movie data). A backend may then drop the texture while it is not
    /// used and rebuild it from the source. Backends that keep every texture ignore it.
    fn wiiflash_set_bitmap_source(&mut self, _handle: &BitmapHandle, _source: Box<dyn Fn() -> Option<Bitmap<'static>>>) {}
    /// WiiFlash Mission 104: see WIIFLASH_M104_CACHE_FILTERED (module level).
    /// WiiFlash Mission 104: true when the last render into this cacheAsBitmap/filter cache texture failed (its texels
    /// are stale or blank): the core then renders it again although the object did not change.
    fn wiiflash_cache_failed(&self, _handle: &BitmapHandle) -> bool {
        false
    }

    /// WiiFlash Mission 95: register a bitmap from a row source, without its whole RGBA image. `None` = this backend
    /// (or this size) cannot: the caller decodes the whole image and calls `register_bitmap` (same texture either way).
    fn wiiflash_register_rows(&mut self, _rows: &mut dyn crate::bitmap::WiiflashRows) -> Option<Result<BitmapHandle, Error>> {
        None
    }

    /// WiiFlash Mission 155.2 (F1): the last resort for a mutable bitmap whose texture stayed refused: register it as
    /// small cells made from random-access rows. None = this backend cannot, or even the cells were refused.
    fn wiiflash_register_cells(&mut self, _rows: &mut dyn crate::bitmap::WiiflashRows) -> Option<BitmapHandle> {
        None
    }

    /// WiiFlash Mission 146 (E4): `key` names the exact image content of this immutable character bitmap (its SWF's
    /// SHA-256 + character id): the backend may keep the image's exact texture code beyond the handle's life and give
    /// it to the next handle with the same key. Default: ignored.
    fn wiiflash_set_bitmap_content_key(&mut self, _handle: &BitmapHandle, _key: [u8; 36]) {}

    /// WiiFlash Mission 137: `wiiflash_register_rows` for an immutable SWF character bitmap (never a draw target, never
    /// updated, never read back): a backend may then skip what only mutable bitmaps need (a CPU backing copy).
    fn wiiflash_register_rows_immutable(&mut self, rows: &mut dyn crate::bitmap::WiiflashRows) -> Option<Result<BitmapHandle, Error>> {
        self.wiiflash_register_rows(rows)
    }

    /// WiiFlash Mission 144 (C20): true when `apply_filter` cannot filter between bitmaps of these sizes (larger than a
    /// texture): the caller then filters the CPU pixels with `wiiflash_filter_cpu`.
    fn wiiflash_filter_needs_cpu(&self, _sw: u32, _sh: u32, _dw: u32, _dh: u32) -> bool {
        false
    }

    /// WiiFlash Mission 144 (C20): applies `filter` in place to premultiplied RGBA pixels (`w` x `h`), the same arithmetic
    /// as this backend's `apply_filter`. None = not available; Some(false) = refused (memory or unsupported filter).
    fn wiiflash_filter_cpu(&mut self, _rgba: &mut [u8], _w: u32, _h: u32, _filter: &Filter) -> Option<bool> {
        None
    }

    /// WiiFlash Mission 115: rewrite a registered bitmap's whole texture from a row source (same texels as
    /// `update_texture` with the whole image). `None` = not supported for this handle: the caller uses `update_texture`.
    fn wiiflash_update_rows(
        &mut self,
        _handle: &BitmapHandle,
        _rows: &mut dyn crate::bitmap::WiiflashRows,
    ) -> Option<Result<(), Error>> {
        None
    }

    /// WiiFlash Mission 95: like `wiiflash_set_bitmap_source`, a source that makes a row source of the same pixels, so
    /// a released texture can be rebuilt without the whole RGBA image. Backends that keep every texture ignore it.
    fn wiiflash_set_bitmap_rows_source(
        &mut self,
        _handle: &BitmapHandle,
        _source: Box<dyn Fn() -> Option<Box<dyn crate::bitmap::WiiflashRows>>>,
    ) {
    }

    /// WiiFlash Mission 95: a decoder could not reserve `bytes`: release reconstructible textures that are not in use
    /// (only where the backend can do so safely at this point) before the caller tries once more. Returns bytes freed.
    fn wiiflash_reclaim(&mut self, _bytes: usize) -> usize {
        0
    }

    /// WiiFlash Mission 151R (C1): true once after a `render_offscreen` whose draw could not be done for want of memory
    /// although it returned a sync handle (the target keeps exactly its pixels from before that draw, and the handle
    /// keeps its earlier GPU results readable); the caller reports the draw as not done. Cleared by the call.
    fn wiiflash_offscreen_lost(&mut self) -> bool {
        false
    }

    /// WiiFlash Mission 102: a handle for a `width` x `height` SWF bitmap whose texture could not be allocated now (memory
    /// refused), created without texture memory and marked evicted, so a shape that uses it as a fill keeps the fill and the
    /// backend builds the texture from the bitmap's source (set next with `wiiflash_set_bitmap_source`) at a later draw,
    /// exactly as after an eviction. `None` = not supported here (the caller reports the error as before).
    /// WiiFlash Mission 128 (J): asks the backend to hold the only copy of this bitmap's pixels (width x height, RGBA,
    /// exactly as last uploaded) from now on. true = the texture holds every pixel losslessly, is never evicted,
    /// cropped or re-tiled while the core relies on it, and `wiiflash_m128_readback` can give them back.
    fn wiiflash_m128_adopt(&mut self, _handle: &BitmapHandle, _width: u32, _height: u32) -> bool {
        false
    }
    fn wiiflash_register_deferred(&mut self, _width: u32, _height: u32) -> Option<BitmapHandle> {
        None
    }

    /// WiiFlash Mission 139 (A): `resolve_sync_handle` row by row: `rows(i, bytes)` gets row i (0 = the synced region's
    /// top) as RGBA bytes, top to bottom, every row exactly once. A backend may read the rows without a buffer of the
    /// whole region. Err = no row was delivered; the handle is given back when it can be resolved later (the caller
    /// keeps its GPU-dirty state). Default: the whole-buffer resolve, split into rows.
    fn wiiflash_resolve_rows(
        &mut self,
        handle: Box<dyn SyncHandle>,
        rows: &mut dyn FnMut(u32, &[u8]),
    ) -> Result<(), (Error, Option<Box<dyn SyncHandle>>)> {
        self.resolve_sync_handle(
            handle,
            Box::new(move |buf: &[u8], stride: u32| {
                if stride > 0 {
                    for (i, r) in buf.chunks(stride as usize).enumerate() {
                        rows(i as u32, r);
                    }
                }
            }),
        )
        .map_err(|e| (e, None))
    }

    fn submit_frame(
        &mut self,
        clear: swf::Color,
        commands: CommandList,
        cache_entries: Vec<BitmapCacheEntry>,
    );

    fn create_empty_texture(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
    ) -> Result<BitmapHandle, Error>;

    fn register_bitmap(&mut self, bitmap: Bitmap<'_>) -> Result<BitmapHandle, Error>;
    fn update_texture(
        &mut self,
        handle: &BitmapHandle,
        bitmap: Bitmap<'_>,
        region: PixelRegion,
    ) -> Result<(), Error>;

    fn create_context3d(&mut self, profile: Context3DProfile) -> Result<Box<dyn Context3D>, Error>;

    fn debug_info(&self) -> Cow<'static, str>;
    /// An internal name that is used to identify the render-backend.
    fn name(&self) -> &'static str;

    fn set_quality(&mut self, quality: StageQuality);

    fn compile_pixelbender_shader(
        &mut self,
        shader: PixelBenderShader,
    ) -> Result<PixelBenderShaderHandle, Error>;

    fn run_pixelbender_shader(
        &mut self,
        handle: PixelBenderShaderHandle,
        arguments: &[PixelBenderShaderArgument],
        target: &PixelBenderTarget,
    ) -> Result<PixelBenderOutput, Error>;

    fn resolve_sync_handle(
        &mut self,
        handle: Box<dyn SyncHandle>,
        with_rgba: RgbaBufRead,
    ) -> Result<(), Error>;
}

pub enum PixelBenderTarget {
    // The shader will write to the provided bitmap texture,
    // producing a `PixelBenderOutput::Bitmap` with the corresponding
    // `SyncHandle`
    Bitmap(BitmapHandle),
    // The shader will write to a temporary texture, which will then
    // be immediately read back as bytes (in `PixelBenderOutput::Bytes`)
    Bytes { width: u32, height: u32 },
}

pub enum PixelBenderOutput {
    Bitmap(Box<dyn SyncHandle>),
    Bytes(Vec<u8>),
}

pub trait IndexBuffer: Any {}
pub trait VertexBuffer: Any {}

pub trait ShaderModule: Any {}

pub trait Texture: Any + Debug {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
}

pub trait RawTexture: Any + Debug {
    fn equals(&self, other: &dyn RawTexture) -> bool;
}

#[cfg(feature = "wgpu")]
impl RawTexture for wgpu::Texture {
    fn equals(&self, other: &dyn RawTexture) -> bool {
        if let Some(other_texture) = (other as &dyn Any).downcast_ref::<wgpu::Texture>() {
            std::ptr::eq(self, other_texture)
        } else {
            false
        }
    }
}

#[derive(Debug, Copy, Clone)]
pub enum Context3DTextureFormat {
    Bgra,
    BgraPacked,
    BgrPacked,
    Compressed,
    CompressedAlpha,
    RgbaHalfFloat,
}

impl FromWStr for Context3DTextureFormat {
    type Err = ();

    fn from_wstr(s: &WStr) -> Result<Self, Self::Err> {
        if s == b"bgra" {
            Ok(Context3DTextureFormat::Bgra)
        } else if s == b"bgraPacked4444" {
            Ok(Context3DTextureFormat::BgraPacked)
        } else if s == b"bgrPacked565" {
            Ok(Context3DTextureFormat::BgrPacked)
        } else if s == b"compressed" {
            Ok(Context3DTextureFormat::Compressed)
        } else if s == b"compressedAlpha" {
            Ok(Context3DTextureFormat::CompressedAlpha)
        } else if s == b"rgbaHalfFloat" {
            Ok(Context3DTextureFormat::RgbaHalfFloat)
        } else {
            Err(())
        }
    }
}

#[derive(Debug, Copy, Clone)]
pub enum Context3DBlendFactor {
    DestinationAlpha,
    DestinationColor,
    One,
    OneMinusDestinationAlpha,
    OneMinusDestinationColor,
    OneMinusSourceAlpha,
    OneMinusSourceColor,
    SourceAlpha,
    SourceColor,
    Zero,
}

impl FromWStr for Context3DBlendFactor {
    type Err = ();

    fn from_wstr(s: &WStr) -> Result<Self, Self::Err> {
        if s == b"destinationAlpha" {
            Ok(Context3DBlendFactor::DestinationAlpha)
        } else if s == b"destinationColor" {
            Ok(Context3DBlendFactor::DestinationColor)
        } else if s == b"one" {
            Ok(Context3DBlendFactor::One)
        } else if s == b"oneMinusDestinationAlpha" {
            Ok(Context3DBlendFactor::OneMinusDestinationAlpha)
        } else if s == b"oneMinusDestinationColor" {
            Ok(Context3DBlendFactor::OneMinusDestinationColor)
        } else if s == b"oneMinusSourceAlpha" {
            Ok(Context3DBlendFactor::OneMinusSourceAlpha)
        } else if s == b"oneMinusSourceColor" {
            Ok(Context3DBlendFactor::OneMinusSourceColor)
        } else if s == b"sourceAlpha" {
            Ok(Context3DBlendFactor::SourceAlpha)
        } else if s == b"sourceColor" {
            Ok(Context3DBlendFactor::SourceColor)
        } else if s == b"zero" {
            Ok(Context3DBlendFactor::Zero)
        } else {
            Err(())
        }
    }
}

pub enum BufferUsage {
    DynamicDraw,
    StaticDraw,
}

pub enum ProgramType {
    Vertex,
    Fragment,
}

impl FromWStr for ProgramType {
    type Err = ();

    fn from_wstr(s: &WStr) -> Result<Self, Self::Err> {
        if s == b"vertex" {
            Ok(ProgramType::Vertex)
        } else if s == b"fragment" {
            Ok(ProgramType::Fragment)
        } else {
            Err(())
        }
    }
}

pub trait Context3D: Any {
    /// WiiFlash Mission 155.2 (G): the texture has no texels because its memory was refused.
    fn wiiflash_texture_refused(&self, _texture: &Rc<dyn Texture>) -> bool {
        false
    }
    /// WiiFlash Mission 155.2 (H): `CopyBitmapToTexture` (layer 0) from random-access rows, for a source whose
    /// whole-image block was refused. false = not supported here, or the texture's own memory was refused.
    fn wiiflash_copy_rows_to_texture(&mut self, _rows: &dyn crate::bitmap::WiiflashRows, _dest: Rc<dyn Texture>) -> bool {
        false
    }
    fn profile(&self) -> Context3DProfile;
    // The BitmapHandle for the texture we're rendering to
    fn bitmap_handle(&self) -> BitmapHandle;
    // The BitmapHandle for the current back buffer texture, or `None` if the back
    // buffer hasn't been configured yet. Unlike `bitmap_handle` (which is the front
    // buffer, shown after `present`), this holds the content rendered since the
    // last `present`.
    fn back_buffer_handle(&self) -> Option<BitmapHandle>;
    // The (width, height) of the back buffer, or `None` before it is configured.
    fn back_buffer_size(&self) -> Option<(u32, u32)>;
    // Whether every buffer has been cleared since the last `present` (or since
    // the context was created). Flash requires a clear each frame before
    // drawing, so `Context3D.drawToBitmapData` throws Error #3692 when false.
    fn buffers_cleared(&self) -> bool;
    // Whether or not we should actually render the texture
    // as part of stage rendering
    fn should_render(&self) -> bool;

    // Get a 'disposed' handle - this is what we store in all IndexBuffer3D
    // objects after dispose() has been called.
    fn disposed_index_buffer_handle(&self) -> Rc<dyn IndexBuffer>;

    // Get a 'disposed' handle - this is what we store in all VertexBuffer3D
    // objects after dispose() has been called.
    fn disposed_vertex_buffer_handle(&self) -> Rc<dyn VertexBuffer>;

    fn create_index_buffer(&mut self, usage: BufferUsage, num_indices: u32)
    -> Box<dyn IndexBuffer>;
    fn create_vertex_buffer(
        &mut self,
        usage: BufferUsage,
        num_vertices: u32,
        data_32_per_vertex: u8,
    ) -> Rc<dyn VertexBuffer>;

    fn create_texture(
        &mut self,
        width: u32,
        height: u32,
        format: Context3DTextureFormat,
        optimize_for_render_to_texture: bool,
        streaming_levels: u32,
    ) -> Result<Rc<dyn Texture>, Error>;
    fn create_cube_texture(
        &mut self,
        size: u32,
        format: Context3DTextureFormat,
        optimize_for_render_to_texture: bool,
        streaming_levels: u32,
    ) -> Result<Rc<dyn Texture>, Error>;

    fn upload_shaders(
        &mut self,
        module: &RefCell<Option<Rc<dyn ShaderModule>>>,
        vertex_shader_agal: Vec<u8>,
        fragment_shader_agal: Vec<u8>,
    ) -> Result<(), naga_agal::AgalError>;

    fn process_command(&mut self, command: Context3DCommand<'_>);

    fn present(&mut self);
}

#[derive(Copy, Clone, Debug)]
pub enum Context3DVertexBufferFormat {
    Float1,
    Float2,
    Float3,
    Float4,
    Bytes4,
}

impl FromWStr for Context3DVertexBufferFormat {
    type Err = ();

    fn from_wstr(s: &WStr) -> Result<Self, Self::Err> {
        if s == b"float1" {
            Ok(Context3DVertexBufferFormat::Float1)
        } else if s == b"float2" {
            Ok(Context3DVertexBufferFormat::Float2)
        } else if s == b"float3" {
            Ok(Context3DVertexBufferFormat::Float3)
        } else if s == b"float4" {
            Ok(Context3DVertexBufferFormat::Float4)
        } else if s == b"bytes4" {
            Ok(Context3DVertexBufferFormat::Bytes4)
        } else {
            Err(())
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub enum Context3DTriangleFace {
    None,
    Back,
    Front,
    FrontAndBack,
}

impl FromWStr for Context3DTriangleFace {
    type Err = ();

    fn from_wstr(s: &WStr) -> Result<Self, Self::Err> {
        if s == b"none" {
            Ok(Context3DTriangleFace::None)
        } else if s == b"back" {
            Ok(Context3DTriangleFace::Back)
        } else if s == b"front" {
            Ok(Context3DTriangleFace::Front)
        } else if s == b"frontAndBack" {
            Ok(Context3DTriangleFace::FrontAndBack)
        } else {
            Err(())
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub enum Context3DProfile {
    Baseline,
    BaselineConstrained,
    BaselineExtended,
    Standard,
    StandardConstrained,
    StandardExtended,
}

#[derive(Copy, Clone, Debug)]
pub enum Context3DCompareMode {
    Never,
    Less,
    Equal,
    LessEqual,
    Greater,
    NotEqual,
    GreaterEqual,
    Always,
}

impl FromWStr for Context3DCompareMode {
    type Err = ();

    fn from_wstr(s: &WStr) -> Result<Self, Self::Err> {
        if s == b"never" {
            Ok(Context3DCompareMode::Never)
        } else if s == b"less" {
            Ok(Context3DCompareMode::Less)
        } else if s == b"equal" {
            Ok(Context3DCompareMode::Equal)
        } else if s == b"lessEqual" {
            Ok(Context3DCompareMode::LessEqual)
        } else if s == b"greater" {
            Ok(Context3DCompareMode::Greater)
        } else if s == b"notEqual" {
            Ok(Context3DCompareMode::NotEqual)
        } else if s == b"greaterEqual" {
            Ok(Context3DCompareMode::GreaterEqual)
        } else if s == b"always" {
            Ok(Context3DCompareMode::Always)
        } else {
            Err(())
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub enum Context3DStencilAction {
    DecrementSaturate,
    DecrementWrap,
    IncrementSaturate,
    IncrementWrap,
    Invert,
    Keep,
    Set,
    Zero,
}

impl FromWStr for Context3DStencilAction {
    type Err = ();

    fn from_wstr(s: &WStr) -> Result<Self, Self::Err> {
        if s == b"decrementSaturate" {
            Ok(Context3DStencilAction::DecrementSaturate)
        } else if s == b"decrementWrap" {
            Ok(Context3DStencilAction::DecrementWrap)
        } else if s == b"incrementSaturate" {
            Ok(Context3DStencilAction::IncrementSaturate)
        } else if s == b"incrementWrap" {
            Ok(Context3DStencilAction::IncrementWrap)
        } else if s == b"invert" {
            Ok(Context3DStencilAction::Invert)
        } else if s == b"keep" {
            Ok(Context3DStencilAction::Keep)
        } else if s == b"set" {
            Ok(Context3DStencilAction::Set)
        } else if s == b"zero" {
            Ok(Context3DStencilAction::Zero)
        } else {
            Err(())
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub enum Context3DWrapMode {
    Clamp,
    ClampURepeatV,
    Repeat,
    RepeatUClampV,
}

impl FromWStr for Context3DWrapMode {
    type Err = ();

    fn from_wstr(s: &WStr) -> Result<Self, Self::Err> {
        if s == b"clamp" {
            Ok(Context3DWrapMode::Clamp)
        } else if s == b"clamp_u_repeat_v" {
            Ok(Context3DWrapMode::ClampURepeatV)
        } else if s == b"repeat" {
            Ok(Context3DWrapMode::Repeat)
        } else if s == b"repeat_u_clamp_v" {
            Ok(Context3DWrapMode::RepeatUClampV)
        } else {
            Err(())
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub enum Context3DTextureFilter {
    Anisotropic16X,
    Anisotropic2X,
    Anisotropic4X,
    Anisotropic8X,
    Linear,
    Nearest,
}

impl FromWStr for Context3DTextureFilter {
    type Err = ();

    fn from_wstr(s: &WStr) -> Result<Self, Self::Err> {
        if s == b"anisotropic16x" {
            Ok(Context3DTextureFilter::Anisotropic16X)
        } else if s == b"anisotropic2x" {
            Ok(Context3DTextureFilter::Anisotropic2X)
        } else if s == b"anisotropic4x" {
            Ok(Context3DTextureFilter::Anisotropic4X)
        } else if s == b"anisotropic8x" {
            Ok(Context3DTextureFilter::Anisotropic8X)
        } else if s == b"linear" {
            Ok(Context3DTextureFilter::Linear)
        } else if s == b"nearest" {
            Ok(Context3DTextureFilter::Nearest)
        } else {
            Err(())
        }
    }
}
pub enum Context3DCommand<'a> {
    Clear {
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
        depth: f64,
        stencil: u32,
        mask: u32,
    },
    ConfigureBackBuffer {
        width: u32,
        height: u32,
        anti_alias: u32,
        depth_and_stencil: bool,
        wants_best_resolution: bool,
        wants_best_resolution_on_browser_zoom: bool,
    },
    SetRenderToTexture {
        texture: Rc<dyn Texture>,
        enable_depth_and_stencil: bool,
        anti_alias: u32,
        surface_selector: u32,
    },
    SetRenderToBackBuffer,

    UploadToIndexBuffer {
        buffer: &'a mut dyn IndexBuffer,
        start_offset: usize,
        data: &'a [u8],
    },

    UploadToVertexBuffer {
        buffer: Rc<dyn VertexBuffer>,
        start_vertex: usize,
        data32_per_vertex: u8,
        data: &'a [u8],
    },

    DrawTriangles {
        index_buffer: &'a dyn IndexBuffer,
        first_index: usize,
        num_triangles: isize,
    },

    SetVertexBufferAt {
        index: u32,
        buffer: Option<(Rc<dyn VertexBuffer>, Context3DVertexBufferFormat)>,
        buffer_offset: u32,
    },

    SetShaders {
        module: Option<Rc<dyn ShaderModule>>,
    },
    SetProgramConstants {
        program_type: ProgramType,
        first_register: u32,
        matrix_raw_data_column_major: &'a [[u8; 4]],
    },
    SetCulling {
        face: Context3DTriangleFace,
    },
    CopyBitmapToTexture {
        source: &'a [u8],
        source_width: u32,
        source_height: u32,
        dest: Rc<dyn Texture>,
        layer: u32,
    },
    SetTextureAt {
        sampler: u32,
        texture: Option<Rc<dyn Texture>>,
        cube: bool,
    },
    SetColorMask {
        red: bool,
        green: bool,
        blue: bool,
        alpha: bool,
    },
    SetDepthTest {
        depth_mask: bool,
        pass_compare_mode: Context3DCompareMode,
    },
    SetBlendFactors {
        source_factor: Context3DBlendFactor,
        destination_factor: Context3DBlendFactor,
    },
    SetSamplerStateAt {
        sampler: u32,
        wrap: Context3DWrapMode,
        filter: Context3DTextureFilter,
    },
    SetScissorRectangle {
        rect: Option<Rectangle<Twips>>,
    },
    SetStencilActions {
        triangle_face: Context3DTriangleFace,
        compare_mode: Context3DCompareMode,
        on_both_pass: Context3DStencilAction,
        on_depth_fail: Context3DStencilAction,
        on_depth_pass_stencil_fail: Context3DStencilAction,
    },
    SetStencilReferenceValue {
        reference_value: u32,
        read_mask: u32,
        write_mask: u32,
    },
}

#[derive(Clone, Debug)]
pub struct ShapeHandle(pub Arc<dyn ShapeHandleImpl>);

/// WiiFlash Mission 54: who is registering the next shape (read and cleared by the backend's register_shape).
pub static WIIFLASH_SHAPE_ORIGIN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
pub const WIIFLASH_ORIGIN_OTHER: u8 = 0;
pub const WIIFLASH_ORIGIN_STATIC: u8 = 1;
pub const WIIFLASH_ORIGIN_STATIC_VARIANT: u8 = 2;
pub const WIIFLASH_ORIGIN_MORPH: u8 = 3;
pub const WIIFLASH_ORIGIN_DRAWING: u8 = 4;
pub const WIIFLASH_ORIGIN_GLYPH: u8 = 5;
/// WiiFlash Mission 54: draws of a static shape served by its cached handle at a scale that M53 would have
/// re-tessellated (scale-independent backend only).
pub static WIIFLASH_M54_SCALE_SHARES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// WiiFlash Mission 111: shapes registered per origin since boot (counted where the origin is set).
pub static WIIFLASH_M111_ORIGINS: [std::sync::atomic::AtomicU32; 6] = [const { std::sync::atomic::AtomicU32::new(0) }; 6];
pub fn wiiflash_set_shape_origin(origin: u8) {
    WIIFLASH_SHAPE_ORIGIN.store(origin, std::sync::atomic::Ordering::Relaxed);
    if let Some(c) = WIIFLASH_M111_ORIGINS.get(origin as usize) {
        c.store(c.load(std::sync::atomic::Ordering::Relaxed).wrapping_add(1), std::sync::atomic::Ordering::Relaxed);
    }
}

pub trait ShapeHandleImpl: Any + Debug {}

#[derive(Copy, Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct ViewportDimensions {
    /// The dimensions of the stage's containing viewport.
    pub width: u32,
    pub height: u32,

    /// The scale factor of the containing viewport from standard-size pixels
    /// to device-scale pixels.
    pub scale_factor: f64,
}

/// WiiFlash Mission 104: set by the core just before it asks for a cache texture (`create_empty_texture`): true when the
/// cache has filters. The renderer refuses an over-size texture (object drawn without the cache) only for a cache without
/// filters, where that draw is the same picture.
pub static WIIFLASH_M104_CACHE_FILTERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// WiiFlash Mission 128 (J): reads an adopted bitmap's pixels (RGBA, width x height) back from the backend's texture.
/// Registered once by the backend that adopts bitmaps (`wiiflash_m128_adopt`); false = not possible (never expected
/// for an adopted bitmap).
pub static WIIFLASH_M128_READBACK: std::sync::OnceLock<fn(&BitmapHandle, u32, u32, &mut [u8]) -> bool> = std::sync::OnceLock::new();
pub fn wiiflash_m128_readback(handle: &BitmapHandle, width: u32, height: u32, out: &mut [u8]) -> bool {
    WIIFLASH_M128_READBACK.get().is_some_and(|f| f(handle, width, height, out))
}
