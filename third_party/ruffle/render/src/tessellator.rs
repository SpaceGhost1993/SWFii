use crate::bitmap::BitmapSource;
use crate::shape_utils::{DistilledShape, DrawCommand, DrawPath, GradientType};
use indexmap::IndexSet;
use lyon::path::Path;
use lyon::tessellation::{
    self, FillTessellator, FillVertex, StrokeTessellator, StrokeVertex, StrokeVertexConstructor,
    geometry_builder::{BuffersBuilder, FillVertexConstructor, VertexBuffers},
};
use lyon::tessellation::{FillOptions, StrokeOptions};
use swf::GradientRecord;
use tracing::instrument;

/// WiiFlash Mission 58: buffer reuse switch (true = on). Off = Ruffle's original behaviour (a new, empty
/// `VertexBuffers` for every shape and draw, grown by doubling, moved into the Draw).
pub static WIIFLASH_M58_REUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 139 (B4): the per-draw vertex/index copies and the draw list are allocated fallibly; a refused
/// draw is left out and counted (`wiiflash_m139_take`): the backend treats the shape as incomplete and retries it (M134
/// E1) instead of a fatal out-of-memory (M138 sweep: Bloons TD 5, 52,128 B). Off = infallible as before.
pub static WIIFLASH_M139_TESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
use crate::wiiflash_pieces::Pieces;
/// Mission 114 (O2): split long solid-colour batches into draws of about this many bytes (see `tessellate_shape`).
pub static WIIFLASH_M114_SPLIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub const WIIFLASH_M114_SPLIT_BYTES: usize = 128 << 10;
/// Mission 152 (B4): the piece size while a shape is rebuilt that was refused memory before: same triangles, same order, but
/// no request above it (the largest free block was 24-127 KiB when a level's grass and a tree trunk went missing).
pub const WIIFLASH_M152_SMALL_BYTES: usize = 16 << 10;
/// Mission 154 (G3): the same for the last try inside a BitmapData.draw. A broken-up heap had 15 KiB blocks and refused 16.
pub const WIIFLASH_M154_LAST_BYTES: usize = 4 << 10;
static M152_LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(WIIFLASH_M114_SPLIT_BYTES);
/// Small pieces until dropped.
pub struct WiiflashM152Small(());
impl WiiflashM152Small {
    pub fn when(on: bool) -> Option<Self> {
        (on && crate::backend::WIIFLASH_M152_SHAPES.load(std::sync::atomic::Ordering::Relaxed)).then(|| {
            M152_LIMIT.store(WIIFLASH_M152_SMALL_BYTES, std::sync::atomic::Ordering::Relaxed);
            WiiflashM152Small(())
        })
    }
}
impl WiiflashM152Small {
    /// Mission 154: the smallest pieces (last = true) or M152's.
    pub fn rebuild(last: bool) -> Option<Self> {
        let s = Self::when(true);
        if s.is_some() && last {
            M152_LIMIT.store(WIIFLASH_M154_LAST_BYTES, std::sync::atomic::Ordering::Relaxed);
        }
        s
    }
}
impl Drop for WiiflashM152Small {
    fn drop(&mut self) {
        M152_LIMIT.store(WIIFLASH_M114_SPLIT_BYTES, std::sync::atomic::Ordering::Relaxed);
    }
}
fn split_bytes() -> usize {
    M152_LIMIT.load(std::sync::atomic::Ordering::Relaxed)
}
pub mod m114_split_stats {
    /// Draws started early because the pending solid-colour batch reached WIIFLASH_M114_SPLIT_BYTES.
    pub static SPLITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
}
/// Mission 58: the working vertex or index Vec is kept for the next draw only while its capacity is at most this many
/// bytes (bounds retention to 2 x this; a larger one is freed after its draw, as before).
pub const M58_KEEP_MAX_BYTES: usize = 256 << 10;
/// Mission 58 counters (diagnostics only, never allocate): draws flushed with reuse on, draws whose working vertex or
/// index Vec had to grow, working buffers freed for being over the keep limit, largest draw (vertex + index bytes),
/// bytes kept for reuse now, and the most ever kept.
pub mod m58_stats {
    // AtomicUsize: the Wii (32-bit PowerPC) has no 64-bit atomics
    use std::sync::atomic::AtomicUsize;
    pub static DRAWS: AtomicUsize = AtomicUsize::new(0);
    pub static GREW: AtomicUsize = AtomicUsize::new(0);
    pub static DROPPED: AtomicUsize = AtomicUsize::new(0);
    pub static MAX_DRAW_BYTES: AtomicUsize = AtomicUsize::new(0);
    pub static KEPT_BYTES: AtomicUsize = AtomicUsize::new(0);
    pub static KEPT_PEAK: AtomicUsize = AtomicUsize::new(0);
}

pub struct ShapeTessellator {
    /// Mission 58: capacities of the working buffers when the current draw started (growth counter).
    m58_start_cap: (usize, usize),
    fill_tess: FillTessellator,
    stroke_tess: StrokeTessellator,
    mesh: Pieces<Draw>, // Mission 155.2 (G)
    gradients: IndexSet<Gradient>,
    lyon_mesh: VertexBuffers<Vertex, u32>,
    mask_index_count: Option<u32>,
    is_stroke: bool,
    /// Mission 139 (B4): draws left out of the last tessellation for want of memory: (count, bytes, largest)
    m139: (u32, usize, usize),
    /// Mission 147 (A3): state of a path whose output is split into pieces
    m147: M147Split,
}

const TESSELLATION_EPSILON: f32 = 0.0000001;

impl ShapeTessellator {
    pub fn new() -> Self {
        Self {
            m58_start_cap: (0, 0),
            fill_tess: FillTessellator::new(),
            stroke_tess: StrokeTessellator::new(),
            mesh: Pieces::new(),
            gradients: IndexSet::new(),
            lyon_mesh: empty_buffers(),
            mask_index_count: None,
            is_stroke: false,
            m139: (0, 0, 0),
            m147: M147Split::default(),
        }
    }

    /// Mission 139 (B4): (draws left out, their bytes, the largest refused request) of the last tessellation; reset.
    pub fn wiiflash_m139_take(&mut self) -> (u32, usize, usize) {
        std::mem::take(&mut self.m139)
    }

    #[instrument(level = "debug", skip_all)]
    pub fn tessellate_shape(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
    ) -> Mesh {
        self.tessellate_shape_with_scale(shape, bitmap_source, 1.0)
    }

    #[instrument(level = "debug", skip_all)]
    pub fn tessellate_shape_with_scale(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
        scale: f32,
    ) -> Mesh {
        self.mesh = Pieces::new();
        self.gradients = IndexSet::new();
        self.m58_reset_working();
        // WiiFlash Mission 147 (A3b): a shape whose conversion was refused arrives empty with its refused bytes: one
        // left-out draw, so the backend keeps it incomplete and retries it (never a silent empty shape)
        let pre = WIIFLASH_M147_PRE_REFUSED.swap(0, std::sync::atomic::Ordering::Relaxed);
        self.m139 = if pre > 0 { (1, pre, pre) } else { (0, 0, 0) };

        for path in shape.paths {
            // WiiFlash Mission 142 (E5): the lyon path's point/verb arrays checked fallibly first (fault injection:
            // FATAL 16-32 KiB in lyon_path BuilderImpl::line_to); refused = this path left out and counted, exactly
            // as an E1 refusal (the shape is marked incomplete and rebuilt later)
            // WiiFlash Mission 147 (A3): on = no lyon Path (the tessellators read the path events made on the fly from
            // the commands: `M147Events`, the same events) and no admission copy; off = M142 as before
            let m147 = crate::shape_utils::WIIFLASH_M147_SHAPE.load(std::sync::atomic::Ordering::Relaxed);
            let m147_cmds = match &path {
                DrawPath::Fill { commands, .. } | DrawPath::Stroke { commands, .. } => commands,
            };
            let m147_count = m147_cmds.len();
            let m147_list;
            let m147_slice: &[DrawCommand] = if m147 {
                &[]
            } else if let Some(sl) = m147_cmds.as_slice() {
                sl
            } else {
                m147_list = m147_cmds.to_vec();
                &m147_list
            };
            if !m147 && crate::wiiflash_m142::TESS_ON.load(std::sync::atomic::Ordering::Relaxed) {
                if let Err(bytes) = m142_path_admit(m147_slice) {
                    self.m139 = (self.m139.0 + 1, self.m139.1 + bytes, self.m139.2.max(bytes));
                    crate::wiiflash_m142::refused(bytes);
                    continue;
                }
            }
            let (fill_style, lyon_path, next_is_stroke) = match &path {
                DrawPath::Fill {
                    style,
                    commands: _,
                    winding_rule: _,
                } => (*style, (!m147).then(|| ruffle_path_to_lyon_path(m147_slice, true)), false),
                DrawPath::Stroke {
                    style,
                    commands: _,
                    is_closed,
                } => (
                    style.fill_style(),
                    (!m147).then(|| ruffle_path_to_lyon_path(m147_slice, *is_closed)),
                    true,
                ),
            };

            let (draw, color, needs_flush) = match fill_style {
                swf::FillStyle::Color(color) => (DrawType::Color, *color, false),
                swf::FillStyle::LinearGradient(gradient) => {
                    let uniform =
                        swf_gradient_to_uniforms(GradientType::Linear, gradient, swf::Fixed8::ZERO);
                    let (gradient_index, _) = self.gradients.insert_full(uniform);

                    (
                        DrawType::Gradient {
                            matrix: swf_to_gl_matrix(gradient.matrix.into()),
                            gradient: gradient_index,
                        },
                        swf::Color::WHITE,
                        true,
                    )
                }
                swf::FillStyle::RadialGradient(gradient) => {
                    let uniform =
                        swf_gradient_to_uniforms(GradientType::Radial, gradient, swf::Fixed8::ZERO);
                    let (gradient_index, _) = self.gradients.insert_full(uniform);
                    (
                        DrawType::Gradient {
                            matrix: swf_to_gl_matrix(gradient.matrix.into()),
                            gradient: gradient_index,
                        },
                        swf::Color::WHITE,
                        true,
                    )
                }
                swf::FillStyle::FocalGradient {
                    gradient,
                    focal_point,
                } => {
                    let uniform =
                        swf_gradient_to_uniforms(GradientType::Focal, gradient, *focal_point);
                    let (gradient_index, _) = self.gradients.insert_full(uniform);
                    (
                        DrawType::Gradient {
                            matrix: swf_to_gl_matrix(gradient.matrix.into()),
                            gradient: gradient_index,
                        },
                        swf::Color::WHITE,
                        true,
                    )
                }
                swf::FillStyle::Bitmap {
                    id,
                    matrix,
                    is_smoothed,
                    is_repeating,
                } => {
                    if let Some(bitmap) = bitmap_source.bitmap_size(*id) {
                        (
                            DrawType::Bitmap(Bitmap {
                                matrix: swf_bitmap_to_gl_matrix(
                                    (*matrix).into(),
                                    bitmap.width,
                                    bitmap.height,
                                ),
                                bitmap_id: *id,
                                is_smoothed: *is_smoothed,
                                is_repeating: *is_repeating,
                            }),
                            swf::Color::WHITE,
                            true,
                        )
                    } else {
                        // Missing bitmap -- incorrect character ID in SWF?
                        continue;
                    }
                }
            };

            if needs_flush || (self.is_stroke && !next_is_stroke) {
                // We flush separate draw calls in these cases:
                // * Non-solid color fills which require their own shader.
                // * Strokes followed by fills, because strokes need to be omitted
                //   when using this shape as a mask.
                self.flush_draw(DrawType::Color);
            } else if !self.is_stroke && next_is_stroke {
                // Bake solid color fills followed by strokes into a single draw call, and adjust
                // the index count to omit the strokes when rendering this shape as a mask.
                assert!(self.mask_index_count.is_none());
                self.mask_index_count = Some(self.lyon_mesh.indices.len() as u32);
            }
            self.is_stroke = next_is_stroke;

            // Mission 114 (O2): a long run of solid-colour paths (batched into one draw) is split into several draws
            // once the pending batch reaches WIIFLASH_M114_SPLIT_BYTES of vertices or indices, so dense vector art
            // never grows one working buffer by doubling to megabytes (Wii FATAL: 768 KiB -> 1 MiB index realloc).
            // Same triangles, same order, same colours: the draws render exactly what the single draw rendered. A
            // split inside the stroke part keeps the strokes out of masks (mask index count 0 for the new draw).
            if !needs_flush && WIIFLASH_M114_SPLIT.load(std::sync::atomic::Ordering::Relaxed) {
                let lim = split_bytes();
                if self.lyon_mesh.indices.len() * 4 >= lim || self.lyon_mesh.vertices.len() * std::mem::size_of::<Vertex>() >= lim {
                    self.flush_draw(DrawType::Color);
                    if self.is_stroke {
                        // the new pending draw holds strokes only
                        self.mask_index_count = Some(0);
                    }
                    m114_split_stats::SPLITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }

            // WiiFlash Mission 142 (E1): fallible output buffers + lyon's fallible event queue (lyon_tessellation-m142);
            // a refused growth leaves this path out (rolled back) and marks the shape incomplete (M139/M134 retry)
            let m142_on = crate::wiiflash_m142::TESS_ON.load(std::sync::atomic::Ordering::Relaxed);
            lyon::tessellation::WIIFLASH_FALLIBLE.store(m142_on, std::sync::atomic::Ordering::Relaxed);
            let m142_start = (self.lyon_mesh.vertices.len(), self.lyon_mesh.indices.len());
            // Mission 147 (A3): with M147 and M114 on, the pending buffers never pass WIIFLASH_M114_SPLIT_BYTES, inside
            // a path too (the path's output continues in a new piece, see M147Split)
            self.m147.begin_path(m147 && m142_on && WIIFLASH_M114_SPLIT.load(std::sync::atomic::Ordering::Relaxed));
            let mut m142_builder = M142Builder::new(&mut self.lyon_mesh, color, &mut self.m147);
            let mut buffers_builder_m141;
            let buffers_builder: &mut dyn M142Out = if m142_on {
                &mut m142_builder
            } else {
                buffers_builder_m141 = BuffersBuilder::new(&mut *m142_builder.buffers, RuffleVertexCtor { color });
                &mut buffers_builder_m141
            };
            let result = match &path {
                DrawPath::Fill { winding_rule, commands, .. } => {
                    // Larger scales require more precise tessellation to avoid artifacts
                    let tolerance = FillOptions::DEFAULT_TOLERANCE / scale;
                    let options = FillOptions::default()
                        .with_fill_rule((*winding_rule).into())
                        .with_tolerance(tolerance);
                    match &lyon_path {
                        Some(lyon_path) => self.fill_tess.tessellate_path(lyon_path, &options, buffers_builder.as_fill()),
                        // Mission 147 (A3): what tessellate_path does for a path without attributes, on the same events
                        None => self.fill_tess.tessellate(M147Events::new(commands.iter(), true), &options, buffers_builder.as_fill()),
                    }
                }
                DrawPath::Stroke { style, commands, is_closed } => {
                    // This calculation ensures that hairline strokes are rendered with
                    // a minimum width of 1 pixel, while still allowing for proper scaling
                    let width = style.width().to_pixels() as f32;
                    let min_screen_width = if f32::abs(scale) > TESSELLATION_EPSILON {
                        1.0 / scale
                    } else {
                        1.0
                    };
                    let width = width.max(min_screen_width);

                    // Larger scales require more precise tessellation to avoid artifacts
                    let tolerance = StrokeOptions::DEFAULT_TOLERANCE / scale;
                    let mut stroke_options = StrokeOptions::default()
                        .with_line_width(width)
                        .with_tolerance(tolerance)
                        .with_start_cap(match style.start_cap() {
                            swf::LineCapStyle::None => tessellation::LineCap::Butt,
                            swf::LineCapStyle::Round => tessellation::LineCap::Round,
                            swf::LineCapStyle::Square => tessellation::LineCap::Square,
                        })
                        .with_end_cap(match style.end_cap() {
                            swf::LineCapStyle::None => tessellation::LineCap::Butt,
                            swf::LineCapStyle::Round => tessellation::LineCap::Round,
                            swf::LineCapStyle::Square => tessellation::LineCap::Square,
                        });

                    let line_join = match style.join_style() {
                        swf::LineJoinStyle::Round => tessellation::LineJoin::Round,
                        swf::LineJoinStyle::Bevel => tessellation::LineJoin::Bevel,
                        swf::LineJoinStyle::Miter(limit) => {
                            // Avoid lyon assert with small miter limits.
                            let limit = limit.to_f32();
                            if limit >= StrokeOptions::MINIMUM_MITER_LIMIT {
                                stroke_options = stroke_options.with_miter_limit(limit);
                                tessellation::LineJoin::MiterClip
                            } else {
                                tessellation::LineJoin::Bevel
                            }
                        }
                    };
                    stroke_options = stroke_options.with_line_join(line_join);
                    match &lyon_path {
                        Some(lyon_path) => self.stroke_tess.tessellate_path(lyon_path, &stroke_options, buffers_builder.as_stroke()),
                        // Mission 147 (A3): see the fill case
                        None => self.stroke_tess.tessellate(
                            M147Events::new(commands.iter(), *is_closed),
                            &stroke_options,
                            buffers_builder.as_stroke(),
                        ),
                    }
                }
            };
            // WiiFlash Mission 142 (E1): refused memory (event queue or output buffers): roll this path back, count it
            let m142_refused = buffers_builder.refused() | (m142_on && self.fill_tess.wiiflash_take_refused());
            drop(m142_builder);
            // Mission 147 (A3): a split path: refused or failed = rolled back exactly (the first piece goes back to the
            // pending buffers without this path's part, later pieces are dropped); else every piece becomes a draw now,
            // in order, before the rest of the path (still pending)
            if self.m147.split {
                if m142_refused || result.is_err() {
                    if let Some(mut first) = (!self.m147.pieces.is_empty()).then(|| self.m147.pieces.remove(0)) {
                        first.vertices.truncate(self.m147.start.0);
                        first.indices.truncate(self.m147.start.1);
                        self.lyon_mesh = first;
                    }
                    self.m147.end_path();
                    if !m142_refused {
                        if let Err(e) = result {
                            tracing::error!("Tessellation failure: {:?}", e);
                        }
                        continue;
                    }
                    let bytes = m147_count * 64;
                    // Mission 152: the largest single request of a split path is one piece, not the whole path
                    self.m139 = (self.m139.0 + 1, self.m139.1 + bytes, self.m139.2.max(bytes.min(split_bytes())));
                    crate::wiiflash_m142::refused(bytes);
                    continue;
                }
                let pieces = std::mem::take(&mut self.m147.pieces);
                self.m147.end_path();
                m147_stats::SPLIT_PATHS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                for (n, piece) in pieces.into_iter().enumerate() {
                    let mask = if n == 0 { self.mask_index_count } else if self.is_stroke { Some(0) } else { None };
                    let dt = if needs_flush { draw.clone() } else { DrawType::Color };
                    self.m147_push_piece(dt, mask, piece);
                }
                // the rest of the path (pending) holds this path only: strokes stay out of masks as in M114
                self.mask_index_count = if self.is_stroke { Some(0) } else { None };
            } else {
                self.m147.end_path();
            }
            if m142_refused {
                self.lyon_mesh.vertices.truncate(m142_start.0);
                self.lyon_mesh.indices.truncate(m142_start.1);
                let bytes = match &lyon_path { Some(p) => p.iter().count() * 64, None => m147_count * 64 };
                let one = if m147 { bytes.min(split_bytes()) } else { bytes }; // Mission 152: as above
                self.m139 = (self.m139.0 + 1, self.m139.1 + bytes, self.m139.2.max(one));
                crate::wiiflash_m142::refused(bytes);
                continue;
            }
            match result {
                Ok(_) => {
                    if needs_flush {
                        // Non-solid color fills are isolated draw calls; flush immediately.
                        self.flush_draw(draw);
                    }
                }
                Err(e) => {
                    // This may simply be a degenerate path.
                    tracing::error!("Tessellation failure: {:?}", e);
                }
            }
        }

        // Flush the final pending draw.
        self.flush_draw(DrawType::Color);

        self.m58_reset_working();
        Mesh {
            draws: std::mem::take(&mut self.mesh),
            gradients: std::mem::take(&mut self.gradients).into_iter().collect(),
        }
    }

    fn flush_draw(&mut self, draw: DrawType) {
        if self.lyon_mesh.vertices.is_empty() || self.lyon_mesh.indices.len() < 3 {
            // Ignore degenerate fills
            self.m58_reset_working();
            self.mask_index_count = None;
            return;
        }
        let draw_mesh = if Self::m58_on() {
            // Mission 58: exact-size copies for the draw; the working buffers keep their capacity (same contents).
            self.m58_count_draw();
            if WIIFLASH_M139_TESS.load(std::sync::atomic::Ordering::Relaxed) {
                // Mission 139 (B4): fallible copies and draw-list slot; refused = this draw left out (counted)
                let (nv, ni) = (self.lyon_mesh.vertices.len(), self.lyon_mesh.indices.len());
                let (bv, bi) = (nv * std::mem::size_of::<Vertex>(), ni * 4);
                let mut v: Vec<Vertex> = Vec::new();
                let mut i: Vec<u32> = Vec::new();
                let refused = if v.try_reserve_exact(nv).is_err() {
                    Some(bv)
                } else if i.try_reserve_exact(ni).is_err() {
                    Some(bi)
                } else if self.mesh.try_reserve(1).is_err() {
                    Some((self.mesh.len() + 1) * std::mem::size_of::<Draw>())
                } else {
                    None
                };
                if let Some(max) = refused {
                    self.m139 = (self.m139.0 + 1, self.m139.1 + bv + bi, self.m139.2.max(max));
                    self.m58_reset_working();
                    self.mask_index_count = None;
                    return;
                }
                v.extend_from_slice(&self.lyon_mesh.vertices);
                i.extend_from_slice(&self.lyon_mesh.indices);
                self.m58_reset_working();
                VertexBuffers { vertices: v, indices: i }
            } else {
                let m = VertexBuffers { vertices: self.lyon_mesh.vertices.as_slice().to_vec(), indices: self.lyon_mesh.indices.as_slice().to_vec() };
                self.m58_reset_working();
                m
            }
        } else {
            std::mem::replace(&mut self.lyon_mesh, empty_buffers())
        };
        self.mesh.push(Draw {
            draw_type: draw,
            mask_index_count: self
                .mask_index_count
                .unwrap_or(draw_mesh.indices.len() as u32),
            vertices: draw_mesh.vertices,
            indices: draw_mesh.indices,
        });
        self.mask_index_count = None;
    }
}

impl ShapeTessellator {
    /// WiiFlash Mission 147 (A3): one finished piece of a split path as a draw (moved, no copy: each piece is at most
    /// WIIFLASH_M114_SPLIT_BYTES of vertices and of indices); the draw-list slot is fallible as in M139.
    fn m147_push_piece(&mut self, draw_type: DrawType, mask: Option<u32>, piece: VertexBuffers<Vertex, u32>) {
        if piece.vertices.is_empty() || piece.indices.len() < 3 {
            return;
        }
        if self.mesh.try_reserve(1).is_err() {
            let b = piece.vertices.len() * std::mem::size_of::<Vertex>() + piece.indices.len() * 4;
            self.m139 = (self.m139.0 + 1, self.m139.1 + b, self.m139.2.max((self.mesh.len() + 1) * std::mem::size_of::<Draw>()));
            return;
        }
        m147_stats::PIECES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.mesh.push(Draw {
            draw_type,
            mask_index_count: mask.unwrap_or(piece.indices.len() as u32),
            vertices: piece.vertices,
            indices: piece.indices,
        });
    }

    fn m58_on() -> bool {
        WIIFLASH_M58_REUSE.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Empty the working buffers. Off: new empty buffers (original behaviour). On: clear them and keep the capacity
    /// of each Vec that is within the keep limit (a larger one is freed now).
    fn m58_reset_working(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        if !Self::m58_on() {
            self.lyon_mesh = empty_buffers();
            m58_stats::KEPT_BYTES.store(0, Relaxed);
            return;
        }
        let vb = self.lyon_mesh.vertices.capacity() * std::mem::size_of::<Vertex>();
        let ib = self.lyon_mesh.indices.capacity() * std::mem::size_of::<u32>();
        if vb > M58_KEEP_MAX_BYTES {
            self.lyon_mesh.vertices = Vec::new();
            m58_stats::DROPPED.fetch_add(1, Relaxed);
        } else {
            self.lyon_mesh.vertices.clear();
        }
        if ib > M58_KEEP_MAX_BYTES {
            self.lyon_mesh.indices = Vec::new();
            m58_stats::DROPPED.fetch_add(1, Relaxed);
        } else {
            self.lyon_mesh.indices.clear();
        }
        self.m58_start_cap = (self.lyon_mesh.vertices.capacity(), self.lyon_mesh.indices.capacity());
        let kept = self.m58_start_cap.0 * std::mem::size_of::<Vertex>() + self.m58_start_cap.1 * std::mem::size_of::<u32>();
        m58_stats::KEPT_BYTES.store(kept, Relaxed);
        m58_stats::KEPT_PEAK.fetch_max(kept, Relaxed);
    }

    fn m58_count_draw(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        let m = &self.lyon_mesh;
        m58_stats::DRAWS.fetch_add(1, Relaxed);
        if m.vertices.capacity() > self.m58_start_cap.0 || m.indices.capacity() > self.m58_start_cap.1 {
            m58_stats::GREW.fetch_add(1, Relaxed);
        }
        let b = m.vertices.len() * std::mem::size_of::<Vertex>() + m.indices.len() * std::mem::size_of::<u32>();
        m58_stats::MAX_DRAW_BYTES.fetch_max(b, Relaxed);
    }
}

impl Default for ShapeTessellator {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Mesh {
    pub draws: Pieces<Draw>,
    pub gradients: Vec<Gradient>,
}

pub struct Draw {
    pub draw_type: DrawType,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub mask_index_count: u32,
}

#[derive(Clone)] // WiiFlash Mission 147 (A3): the draw type of each piece of a split path
pub enum DrawType {
    Color,
    Gradient {
        matrix: [[f32; 3]; 3],
        gradient: usize,
    },
    Bitmap(Bitmap),
}

impl DrawType {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Color => "Color",
            Self::Gradient { .. } => "Gradient",
            Self::Bitmap { .. } => "Bitmap",
        }
    }
}

#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub struct Gradient {
    pub gradient_type: GradientType,
    pub repeat_mode: swf::GradientSpread,
    pub focal_point: swf::Fixed8,
    pub interpolation: swf::GradientInterpolation,
    pub records: Vec<GradientRecord>,
}

#[derive(Clone, Debug)]
pub struct Vertex {
    pub x: f32,
    pub y: f32,
    pub color: swf::Color,
}

#[derive(Clone, Debug)]
pub struct Bitmap {
    pub matrix: [[f32; 3]; 3],
    pub bitmap_id: u16,
    pub is_smoothed: bool,
    pub is_repeating: bool,
}

#[expect(clippy::many_single_char_names)]
fn swf_to_gl_matrix(m: crate::matrix::Matrix) -> [[f32; 3]; 3] {
    let tx = m.tx.get() as f32;
    let ty = m.ty.get() as f32;
    let det = m.a * m.d - m.c * m.b;
    let mut a = m.d / det;
    let mut b = -m.c / det;
    let mut c = -(tx * m.d - m.c * ty) / det;
    let mut d = -m.b / det;
    let mut e = m.a / det;
    let mut f = (tx * m.b - m.a * ty) / det;

    a *= 20.0 / 32768.0;
    b *= 20.0 / 32768.0;
    d *= 20.0 / 32768.0;
    e *= 20.0 / 32768.0;

    c /= 32768.0;
    f /= 32768.0;
    c += 0.5;
    f += 0.5;
    [[a, d, 0.0], [b, e, 0.0], [c, f, 1.0]]
}

#[expect(clippy::many_single_char_names)]
fn swf_bitmap_to_gl_matrix(
    m: crate::matrix::Matrix,
    bitmap_width: u32,
    bitmap_height: u32,
) -> [[f32; 3]; 3] {
    let bitmap_width = bitmap_width as f32;
    let bitmap_height = bitmap_height as f32;

    let tx = m.tx.get() as f32;
    let ty = m.ty.get() as f32;
    let det = m.a * m.d - m.c * m.b;
    let mut a = m.d / det;
    let mut b = -m.c / det;
    let mut c = -(tx * m.d - m.c * ty) / det;
    let mut d = -m.b / det;
    let mut e = m.a / det;
    let mut f = (tx * m.b - m.a * ty) / det;

    a *= 20.0 / bitmap_width;
    b *= 20.0 / bitmap_width;
    d *= 20.0 / bitmap_height;
    e *= 20.0 / bitmap_height;

    c /= bitmap_width;
    f /= bitmap_height;

    [[a, d, 0.0], [b, e, 0.0], [c, f, 1.0]]
}

/// WiiFlash Mission 142 (E5): the most points and verbs `ruffle_path_to_lyon_path` can push for these commands.
fn m142_path_counts(commands: &[DrawCommand]) -> (usize, usize) {
    let (mut pts, mut verbs) = (1usize, 1usize); // the final end/close (+ the closing point)
    for c in commands {
        let (p, v) = match c {
            DrawCommand::MoveTo(_) => (0, 1),
            DrawCommand::LineTo(_) => (1, 1),
            DrawCommand::QuadraticCurveTo { .. } => (2, 1),
            DrawCommand::CubicCurveTo { .. } => (3, 1),
        };
        // + a possible begin (1 point, 1 verb) before each drawing command
        pts = pts.saturating_add(p + 1);
        verbs = verbs.saturating_add(v + 1);
    }
    (pts, verbs)
}

/// WiiFlash Mission 142 (E5): both arrays reserved fallibly at once and released; the builder then asks for exactly
/// these sizes right after (single-threaded: the same blocks), so it never grows. Err(bytes) when refused.
fn m142_path_admit(commands: &[DrawCommand]) -> Result<(), usize> {
    let (pts, verbs) = m142_path_counts(commands);
    let mut a: Vec<lyon::math::Point> = Vec::new();
    let mut b: Vec<u8> = Vec::new(); // lyon_path::path::Verb is a private 6-variant enum (1 byte)
    if a.try_reserve_exact(pts).is_err() || b.try_reserve_exact(verbs).is_err() {
        return Err(pts * std::mem::size_of::<lyon::math::Point>() + verbs);
    }
    Ok(())
}

fn ruffle_path_to_lyon_path(commands: &[DrawCommand], is_closed: bool) -> Path {
    fn point(point: swf::Point<swf::Twips>) -> lyon::math::Point {
        lyon::math::Point::new(point.x.to_pixels() as f32, point.y.to_pixels() as f32)
    }

    // WiiFlash Mission 142 (E5): exact-capacity arrays (checked by m142_path_admit), no growth while building
    let mut builder = if crate::wiiflash_m142::TESS_ON.load(std::sync::atomic::Ordering::Relaxed) {
        let (pts, verbs) = m142_path_counts(commands);
        lyon::path::builder::NoAttributes::wrap(lyon::path::path::BuilderImpl::with_capacity(pts, verbs))
    } else {
        Path::builder()
    };
    let mut cursor = Some(swf::Point::ZERO);
    for command in commands {
        match command {
            DrawCommand::MoveTo(move_to) => {
                if cursor.is_none() {
                    builder.end(false);
                }
                cursor = Some(*move_to);
            }
            DrawCommand::LineTo(line_to) => {
                if let Some(cursor) = cursor.take() {
                    builder.begin(point(cursor));
                }
                builder.line_to(point(*line_to));
            }
            DrawCommand::QuadraticCurveTo { control, anchor } => {
                if let Some(cursor) = cursor.take() {
                    builder.begin(point(cursor));
                }
                builder.quadratic_bezier_to(point(*control), point(*anchor));
            }
            DrawCommand::CubicCurveTo {
                control_a,
                control_b,
                anchor,
            } => {
                if let Some(cursor) = cursor.take() {
                    builder.begin(point(cursor));
                }
                builder.cubic_bezier_to(point(*control_a), point(*control_b), point(*anchor));
            }
        }
    }

    if cursor.is_none() {
        if is_closed {
            builder.close();
        } else {
            builder.end(false);
        }
    }

    builder.build()
}

/// Converts a gradient to the uniforms used by the shader.
fn swf_gradient_to_uniforms(
    gradient_type: GradientType,
    gradient: &swf::Gradient,
    focal_point: swf::Fixed8,
) -> Gradient {
    Gradient {
        records: gradient.records.clone(),
        gradient_type,
        repeat_mode: gradient.spread,
        focal_point,
        interpolation: gradient.interpolation,
    }
}

struct RuffleVertexCtor {
    color: swf::Color,
}

impl FillVertexConstructor<Vertex> for RuffleVertexCtor {
    fn new_vertex(&mut self, vertex: FillVertex) -> Vertex {
        Vertex {
            x: vertex.position().x,
            y: vertex.position().y,
            color: self.color,
        }
    }
}

impl StrokeVertexConstructor<Vertex> for RuffleVertexCtor {
    fn new_vertex(&mut self, vertex: StrokeVertex) -> Vertex {
        Vertex {
            x: vertex.position().x,
            y: vertex.position().y,
            color: self.color,
        }
    }
}

/// WiiFlash Mission 147 (A3b): set by the caller just before it registers or regenerates a shape whose conversion was
/// refused (an empty DistilledShape): the refused bytes, reported by that tessellation as one left-out draw (M139).
pub static WIIFLASH_M147_PRE_REFUSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// WiiFlash Mission 147 (A3) counters: paths whose output was split into pieces, pieces made.
pub mod m147_stats {
    use std::sync::atomic::AtomicU32;
    pub static SPLIT_PATHS: AtomicU32 = AtomicU32::new(0);
    pub static PIECES: AtomicU32 = AtomicU32::new(0);
    pub fn line() -> String {
        use std::sync::atomic::Ordering::Relaxed;
        format!("shape chunks {} (split paths {}, pieces {})", crate::shape_utils::WIIFLASH_M147_SHAPE.load(Relaxed) as u8,
            SPLIT_PATHS.load(Relaxed), PIECES.load(Relaxed))
    }
}

/// WiiFlash Mission 147 (A3): the path events `ruffle_path_to_lyon_path(commands, is_closed).iter()` yields, made on the
/// fly from the commands (no lyon `Path`: its point and verb arrays were one more pair of contiguous blocks per path, and
/// M142 reserved them twice). Same builder logic: a MoveTo after drawing ends the open sub-path (not closed), the first
/// drawing command after a MoveTo begins one, the last open sub-path is closed (fills, closed strokes) or ended.
pub(crate) struct M147Events<I> {
    cmds: I,
    is_closed: bool,
    cursor: Option<swf::Point<swf::Twips>>,
    first: lyon::math::Point,
    current: lyon::math::Point,
    queued: Option<lyon::path::PathEvent>,
    finished: bool,
}

impl<I: Iterator<Item = DrawCommand>> M147Events<I> {
    pub(crate) fn new(cmds: I, is_closed: bool) -> Self {
        let z = lyon::math::Point::new(0.0, 0.0);
        Self { cmds, is_closed, cursor: Some(swf::Point::ZERO), first: z, current: z, queued: None, finished: false }
    }
    #[inline]
    fn point(p: swf::Point<swf::Twips>) -> lyon::math::Point {
        lyon::math::Point::new(p.x.to_pixels() as f32, p.y.to_pixels() as f32)
    }
    /// Begin event when a sub-path starts here (lyon builder `begin`: first = current = at).
    #[inline]
    fn begin(&mut self) -> Option<lyon::path::PathEvent> {
        let c = self.cursor.take()?;
        let at = Self::point(c);
        self.first = at;
        self.current = at;
        Some(lyon::path::PathEvent::Begin { at })
    }
    #[inline]
    fn emit(&mut self, b: Option<lyon::path::PathEvent>, e: lyon::path::PathEvent) -> Option<lyon::path::PathEvent> {
        match b {
            Some(b) => {
                self.queued = Some(e);
                Some(b)
            }
            None => Some(e),
        }
    }
}

impl<I: Iterator<Item = DrawCommand>> Iterator for M147Events<I> {
    type Item = lyon::path::PathEvent;
    fn next(&mut self) -> Option<lyon::path::PathEvent> {
        use lyon::path::PathEvent as E;
        if let Some(e) = self.queued.take() {
            return Some(e);
        }
        loop {
            match self.cmds.next() {
                Some(DrawCommand::MoveTo(m)) => {
                    let open = self.cursor.is_none();
                    self.cursor = Some(m);
                    if open {
                        // lyon `end(false)`; its iterator then moves the current point back to the sub-path's start
                        let e = E::End { last: self.current, first: self.first, close: false };
                        self.current = self.first;
                        return Some(e);
                    }
                }
                Some(DrawCommand::LineTo(t)) => {
                    let b = self.begin();
                    let to = Self::point(t);
                    let e = E::Line { from: self.current, to };
                    self.current = to;
                    return self.emit(b, e);
                }
                Some(DrawCommand::QuadraticCurveTo { control, anchor }) => {
                    let b = self.begin();
                    let (ctrl, to) = (Self::point(control), Self::point(anchor));
                    let e = E::Quadratic { from: self.current, ctrl, to };
                    self.current = to;
                    return self.emit(b, e);
                }
                Some(DrawCommand::CubicCurveTo { control_a, control_b, anchor }) => {
                    let b = self.begin();
                    let (ctrl1, ctrl2, to) = (Self::point(control_a), Self::point(control_b), Self::point(anchor));
                    let e = E::Cubic { from: self.current, ctrl1, ctrl2, to };
                    self.current = to;
                    return self.emit(b, e);
                }
                None => {
                    if self.finished {
                        return None;
                    }
                    self.finished = true;
                    if self.cursor.is_none() {
                        return Some(E::End { last: self.current, first: self.first, close: self.is_closed });
                    }
                    return None;
                }
            }
        }
    }
}

/// WiiFlash Mission 147 (A3, tests and PC tools): true when `M147Events` yields exactly the events of the lyon `Path`
/// that `ruffle_path_to_lyon_path` builds from the same commands.
pub fn wiiflash_m147_events_match(commands: &crate::shape_utils::PathCommands, is_closed: bool) -> bool {
    let v = commands.to_vec();
    let p = ruffle_path_to_lyon_path(&v, is_closed);
    p.iter().eq(M147Events::new(commands.iter(), is_closed))
}

/// WiiFlash Mission 153: the slot pages of a tessellation (counters, switch, `release`).
pub use lyon::tessellation::scratch as wiiflash_m153_scratch;

/// WiiFlash Mission 153 (B4/C2): Mission 147's chunk store in the tessellation's reused 4 KiB slots.
type M147Chunks<T> = lyon::tessellation::scratch::Slots<T>;

/// WiiFlash Mission 153 (C1): empty buffers without an allocation. `VertexBuffers::new()` reserves 512 vertices and 1,024
/// indices infallibly; its 4,096-byte index block was the FATAL of beta 1.52 (one per output piece).
fn empty_buffers() -> VertexBuffers<Vertex, u32> {
    VertexBuffers { vertices: Vec::new(), indices: Vec::new() }
}

/// WiiFlash Mission 147 (A3): splitting one path's output. M114 split long solid batches only BETWEEN paths, so one path
/// of 21,301 commands (FPAW2) still needed its whole mesh in one vertex and one index buffer (about 380 KiB each, grown
/// by doubling, then copied exactly), and the GX backend then needed blocks of the same size for its vertex buffer and
/// 16-bit indices. With this on, when the pending buffers would pass WIIFLASH_M114_SPLIT_BYTES (vertices or indices)
/// inside a path, they are finished as a piece (one draw, moved) and the path continues in new pending buffers: the
/// path's vertices from then on live in chunks (`gv`) and each triangle copies the vertices it uses into the current
/// piece (`rm`: piece generation + index there). Same triangles in the same order, same vertex values (a vertex used on
/// both sides of a piece boundary is in both pieces): the same pixels. Before the first split nothing changes (direct
/// mode: vertices go straight to the pending buffers, as M142).
#[derive(Default)]
struct M147Split {
    /// splitting allowed for this path
    on: bool,
    /// this path has been split (remap mode)
    split: bool,
    /// vertex id of the path's first vertex in the first pending buffers (direct-mode ids are base + k)
    base: u32,
    gv: M147Chunks<Vertex>,
    rm: M147Chunks<(u32, u32)>,
    piece_gen: u32,
    /// finished pieces of this path, in order (the first one also holds the paths batched before it)
    pieces: Vec<VertexBuffers<Vertex, u32>>,
    /// where this path started in the first piece (vertices, indices): the rollback point
    start: (usize, usize),
}
impl Copy for Vertex {} // Mission 147 (A3): the chunk store copies vertices
const M147_NONE: u32 = u32::MAX;
impl M147Split {
    fn begin_path(&mut self, on: bool) {
        self.on = on;
        self.split = false;
    }
    fn end_path(&mut self) {
        self.split = false;
        self.on = false;
        self.gv.clear_free();
        self.rm.clear_free();
        self.pieces = Vec::new();
    }
    fn max_vertices() -> usize {
        split_bytes() / std::mem::size_of::<Vertex>()
    }
    fn max_indices() -> usize {
        split_bytes() / std::mem::size_of::<u32>()
    }
}

/// WiiFlash Mission 142 (E1): the tessellation output as lyon's `BuffersBuilder` (same vertices, same indices, same
/// order, vertex offset 0) but with fallible growth: a refused vertex push returns `TooManyVertices` (lyon aborts the
/// geometry, which truncates back to its start), a refused index push sets `refused` (the caller rolls the path back).
/// Mission 147 (A3): with `M147Split::on`, the pending buffers are capped (see M147Split) and growth never asks for more
/// than the cap.
struct M142Builder<'l> {
    buffers: &'l mut VertexBuffers<Vertex, u32>,
    color: swf::Color,
    first_vertex: usize,
    first_index: usize,
    refused: bool,
    m147: &'l mut M147Split,
}

impl<'l> M142Builder<'l> {
    fn new(buffers: &'l mut VertexBuffers<Vertex, u32>, color: swf::Color, m147: &'l mut M147Split) -> Self {
        Self { buffers, color, first_vertex: 0, first_index: 0, refused: false, m147 }
    }
    #[inline]
    fn grow<T>(v: &mut Vec<T>, n: usize) -> bool {
        v.capacity() - v.len() >= n || v.try_reserve(n).is_ok()
    }
    /// Mission 147: growth that never passes `cap` elements (doubling below it, then exactly the cap).
    #[inline]
    fn grow_capped<T>(v: &mut Vec<T>, n: usize, cap: usize) -> bool {
        if v.capacity() - v.len() >= n {
            return true;
        }
        let want = (v.capacity() * 2).max(v.len() + n).max(8).min(cap.max(v.len() + n));
        v.try_reserve_exact(want - v.len()).is_ok()
    }
    /// Mission 147: the path's vertices so far go to the chunk store, the pending buffers become the first piece.
    fn m147_switch(&mut self) -> bool {
        let m = &mut *self.m147;
        for k in self.first_vertex..self.buffers.vertices.len() {
            if !m.gv.try_push(self.buffers.vertices[k]) || !m.rm.try_push((M147_NONE, 0)) {
                return false;
            }
        }
        m.base = self.first_vertex as u32;
        m.start = (self.first_vertex, self.first_index);
        m.split = true;
        self.m147_next_piece()
    }
    /// Mission 147: the pending buffers become a finished piece; new pending buffers (no vertex mapped in them yet).
    fn m147_next_piece(&mut self) -> bool {
        let m = &mut *self.m147;
        if m.pieces.len() == m.pieces.capacity() && m.pieces.try_reserve(1).is_err() {
            return false;
        }
        m.pieces.push(std::mem::replace(self.buffers, empty_buffers()));
        m.piece_gen = m.piece_gen.wrapping_add(1);
        if m.piece_gen == M147_NONE {
            m.piece_gen = 0;
        }
        true
    }
    #[inline]
    fn push_vertex(&mut self, x: f32, y: f32) -> Result<lyon::tessellation::VertexId, lyon::tessellation::GeometryBuilderError> {
        if self.refused {
            return Err(lyon::tessellation::GeometryBuilderError::TooManyVertices);
        }
        if self.m147.on && !self.m147.split && self.buffers.vertices.len() + 1 > M147Split::max_vertices() && !self.m147_switch() {
            self.refused = true;
            return Err(lyon::tessellation::GeometryBuilderError::TooManyVertices);
        }
        if self.m147.split {
            // remap mode: the vertex is kept in the chunk store; it enters a piece when a triangle uses it
            let m = &mut *self.m147;
            if !m.gv.try_push(Vertex { x, y, color: self.color }) || !m.rm.try_push((M147_NONE, 0)) {
                self.refused = true;
                return Err(lyon::tessellation::GeometryBuilderError::TooManyVertices);
            }
            let id = m.base as usize + m.gv.len() - 1;
            if id > u32::MAX as usize {
                return Err(lyon::tessellation::GeometryBuilderError::TooManyVertices);
            }
            return Ok(lyon::tessellation::VertexId(id as u32));
        }
        let ok = if self.m147.on {
            Self::grow_capped(&mut self.buffers.vertices, 1, M147Split::max_vertices())
        } else {
            Self::grow(&mut self.buffers.vertices, 1)
        };
        if !ok {
            self.refused = true;
            return Err(lyon::tessellation::GeometryBuilderError::TooManyVertices);
        }
        self.buffers.vertices.push(Vertex { x, y, color: self.color });
        let len = self.buffers.vertices.len();
        if len > u32::MAX as usize {
            return Err(lyon::tessellation::GeometryBuilderError::TooManyVertices);
        }
        Ok(lyon::tessellation::VertexId((len - 1) as u32))
    }
    /// Mission 147: a triangle in remap mode (its vertices copied into the current piece when not there yet).
    fn m147_triangle(&mut self, t: [u32; 3]) -> bool {
        let base = self.m147.base as usize;
        let ids = t.map(|v| v as usize - base);
        let piece_gen = self.m147.piece_gen;
        let need = ids.iter().filter(|&&i| self.m147.rm[i].0 != piece_gen).count();
        let mut need = need;
        if self.buffers.vertices.len() + need > M147Split::max_vertices() || self.buffers.indices.len() + 3 > M147Split::max_indices() {
            if !self.m147_next_piece() {
                return false;
            }
            need = 3;
        }
        let piece_gen = self.m147.piece_gen;
        if !Self::grow_capped(&mut self.buffers.indices, 3, M147Split::max_indices())
            || !Self::grow_capped(&mut self.buffers.vertices, need, M147Split::max_vertices())
        {
            return false;
        }
        for i in ids {
            let (g, local) = self.m147.rm[i];
            let local = if g == piece_gen {
                local
            } else {
                let l = self.buffers.vertices.len() as u32;
                self.buffers.vertices.push(self.m147.gv[i]);
                self.m147.rm[i] = (piece_gen, l);
                l
            };
            self.buffers.indices.push(local);
        }
        true
    }
}

impl lyon::tessellation::GeometryBuilder for M142Builder<'_> {
    fn begin_geometry(&mut self) {
        self.first_vertex = self.buffers.vertices.len();
        self.first_index = self.buffers.indices.len();
    }
    fn add_triangle(&mut self, a: lyon::tessellation::VertexId, b: lyon::tessellation::VertexId, c: lyon::tessellation::VertexId) {
        if self.refused {
            return;
        }
        if self.m147.on {
            if !self.m147.split && self.buffers.indices.len() + 3 > M147Split::max_indices() && !self.m147_switch() {
                self.refused = true;
                return;
            }
            if self.m147.split {
                if !self.m147_triangle([a.0, b.0, c.0]) {
                    self.refused = true;
                }
                return;
            }
            if !Self::grow_capped(&mut self.buffers.indices, 3, M147Split::max_indices()) {
                self.refused = true;
                return;
            }
        } else if !Self::grow(&mut self.buffers.indices, 3) {
            self.refused = true;
            return;
        }
        self.buffers.indices.push(a.0);
        self.buffers.indices.push(b.0);
        self.buffers.indices.push(c.0);
    }
    fn abort_geometry(&mut self) {
        if self.m147.split {
            // Mission 147: the caller rolls a split path back (the first piece holds its start)
            return;
        }
        self.buffers.vertices.truncate(self.first_vertex);
        self.buffers.indices.truncate(self.first_index);
    }
}

impl lyon::tessellation::FillGeometryBuilder for M142Builder<'_> {
    fn add_fill_vertex(&mut self, vertex: FillVertex) -> Result<lyon::tessellation::VertexId, lyon::tessellation::GeometryBuilderError> {
        let p = vertex.position();
        self.push_vertex(p.x, p.y)
    }
}

impl lyon::tessellation::StrokeGeometryBuilder for M142Builder<'_> {
    fn add_stroke_vertex(&mut self, vertex: StrokeVertex) -> Result<lyon::tessellation::VertexId, lyon::tessellation::GeometryBuilderError> {
        let p = vertex.position();
        self.push_vertex(p.x, p.y)
    }
}

/// WiiFlash Mission 142 (E1): either output builder (M142 fallible, or lyon's BuffersBuilder when switched off).
trait M142Out {
    fn as_fill(&mut self) -> &mut dyn lyon::tessellation::FillGeometryBuilder;
    fn as_stroke(&mut self) -> &mut dyn lyon::tessellation::StrokeGeometryBuilder;
    fn refused(&self) -> bool;
}
impl M142Out for M142Builder<'_> {
    fn as_fill(&mut self) -> &mut dyn lyon::tessellation::FillGeometryBuilder {
        self
    }
    fn as_stroke(&mut self) -> &mut dyn lyon::tessellation::StrokeGeometryBuilder {
        self
    }
    fn refused(&self) -> bool {
        self.refused
    }
}
impl M142Out for BuffersBuilder<'_, Vertex, u32, RuffleVertexCtor> {
    fn as_fill(&mut self) -> &mut dyn lyon::tessellation::FillGeometryBuilder {
        self
    }
    fn as_stroke(&mut self) -> &mut dyn lyon::tessellation::StrokeGeometryBuilder {
        self
    }
    fn refused(&self) -> bool {
        false
    }
}
