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
/// Mission 114 (O2): split long solid-colour batches into draws of about this many bytes (see `tessellate_shape`).
pub static WIIFLASH_M114_SPLIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub const WIIFLASH_M114_SPLIT_BYTES: usize = 128 << 10;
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
    mesh: Vec<Draw>,
    gradients: IndexSet<Gradient>,
    lyon_mesh: VertexBuffers<Vertex, u32>,
    mask_index_count: Option<u32>,
    is_stroke: bool,
}

const TESSELLATION_EPSILON: f32 = 0.0000001;

impl ShapeTessellator {
    pub fn new() -> Self {
        Self {
            m58_start_cap: (0, 0),
            fill_tess: FillTessellator::new(),
            stroke_tess: StrokeTessellator::new(),
            mesh: Vec::new(),
            gradients: IndexSet::new(),
            lyon_mesh: VertexBuffers::new(),
            mask_index_count: None,
            is_stroke: false,
        }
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
        self.mesh = Vec::new();
        self.gradients = IndexSet::new();
        self.m58_reset_working();

        for path in shape.paths {
            let (fill_style, lyon_path, next_is_stroke) = match &path {
                DrawPath::Fill {
                    style,
                    commands,
                    winding_rule: _,
                } => (*style, ruffle_path_to_lyon_path(commands, true), false),
                DrawPath::Stroke {
                    style,
                    commands,
                    is_closed,
                } => (
                    style.fill_style(),
                    ruffle_path_to_lyon_path(commands, *is_closed),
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
                let lim = WIIFLASH_M114_SPLIT_BYTES;
                if self.lyon_mesh.indices.len() * 4 >= lim || self.lyon_mesh.vertices.len() * std::mem::size_of::<Vertex>() >= lim {
                    self.flush_draw(DrawType::Color);
                    if self.is_stroke {
                        // the new pending draw holds strokes only
                        self.mask_index_count = Some(0);
                    }
                    m114_split_stats::SPLITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }

            let mut buffers_builder =
                BuffersBuilder::new(&mut self.lyon_mesh, RuffleVertexCtor { color });
            let result = match path {
                DrawPath::Fill { winding_rule, .. } => {
                    // Larger scales require more precise tessellation to avoid artifacts
                    let tolerance = FillOptions::DEFAULT_TOLERANCE / scale;
                    self.fill_tess.tessellate_path(
                        &lyon_path,
                        &FillOptions::default()
                            .with_fill_rule(winding_rule.into())
                            .with_tolerance(tolerance),
                        &mut buffers_builder,
                    )
                }
                DrawPath::Stroke { style, .. } => {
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
                    self.stroke_tess.tessellate_path(
                        &lyon_path,
                        &stroke_options,
                        &mut buffers_builder,
                    )
                }
            };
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
            let m = VertexBuffers { vertices: self.lyon_mesh.vertices.as_slice().to_vec(), indices: self.lyon_mesh.indices.as_slice().to_vec() };
            self.m58_reset_working();
            m
        } else {
            std::mem::replace(&mut self.lyon_mesh, VertexBuffers::new())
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
    fn m58_on() -> bool {
        WIIFLASH_M58_REUSE.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Empty the working buffers. Off: new empty buffers (original behaviour). On: clear them and keep the capacity
    /// of each Vec that is within the keep limit (a larger one is freed now).
    fn m58_reset_working(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        if !Self::m58_on() {
            self.lyon_mesh = VertexBuffers::new();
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
    pub draws: Vec<Draw>,
    pub gradients: Vec<Gradient>,
}

pub struct Draw {
    pub draw_type: DrawType,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub mask_index_count: u32,
}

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

fn ruffle_path_to_lyon_path(commands: &[DrawCommand], is_closed: bool) -> Path {
    fn point(point: swf::Point<swf::Twips>) -> lyon::math::Point {
        lyon::math::Point::new(point.x.to_pixels() as f32, point.y.to_pixels() as f32)
    }

    let mut builder = Path::builder();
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
