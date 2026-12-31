use crate::context::RenderContext;
use crate::drawing::Drawing;
use crate::font::FontAtlasGlyph;
use crate::prelude::*;
use ruffle_render::backend::null::NullBitmapSource;
use ruffle_render::backend::{RenderBackend, ShapeHandle};
use ruffle_render::transform::Transform;
use std::cell::{Ref, RefCell};

#[derive(Debug, Clone)]
enum SwfGlyphOrShape {
    Glyph(swf::Glyph),
    Shape {
        shape: swf::Shape,
        // Handle to registered shape, loaded lazily on first render of this glyph.
        handle: Option<ShapeHandle>,
    },
    Poisoned,
}

impl SwfGlyphOrShape {
    fn shape(&mut self) -> (&mut swf::Shape, &mut Option<ShapeHandle>) {
        if let Self::Glyph(_) = self
            && let Self::Glyph(glyph) = core::mem::replace(self, Self::Poisoned)
        {
            *self = Self::Shape {
                shape: ruffle_render::shape_utils::swf_glyph_to_shape(glyph),
                handle: None,
            };
        }

        match self {
            SwfGlyphOrShape::Shape { shape, handle } => (shape, handle),
            _ => unreachable!(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum GlyphRenderData {
    Shape(ShapeHandle),
    AtlasGlyph(FontAtlasGlyph),
}

impl GlyphRenderData {
    pub fn from_shape(shape_handle: ShapeHandle) -> Self {
        Self::Shape(shape_handle)
    }

    pub fn from_atlas(atlas_glyph: FontAtlasGlyph) -> Self {
        Self::AtlasGlyph(atlas_glyph)
    }
}

/// WiiFlash Mission 132 (C1): fonts with at least this many glyphs keep their outlines in the SWF (LazyGlyphs).
pub(crate) const LAZY_FONT_MIN_GLYPHS: usize = 512;

/// WiiFlash Mission 132 (C1): the glyph outlines of one large DefineFont2/3 tag, left in the SWF data and parsed per
/// glyph on first use (12 bytes per glyph until then).
#[derive(Debug)]
pub(crate) struct LazyGlyphs {
    tag: crate::tag_utils::SwfSlice,
    shape_off: Vec<u32>,
    bounds_off: Vec<u32>,
    cells: Vec<std::cell::OnceCell<Box<RefCell<SwfGlyphOrShape>>>>,
}

impl LazyGlyphs {
    pub(crate) fn new(tag: crate::tag_utils::SwfSlice, shape_off: Vec<u32>, bounds_off: Vec<u32>) -> Self {
        let cells = (0..shape_off.len()).map(|_| std::cell::OnceCell::new()).collect();
        Self { tag, shape_off, bounds_off, cells }
    }

    fn cell(&self, i: u32) -> &RefCell<SwfGlyphOrShape> {
        self.cells[i as usize].get_or_init(|| {
            let len = self.tag.len();
            let so = self.shape_off[i as usize] as usize;
            let shape_records = if so < len {
                self.tag.read_from(so as u64).read_glyph_shape_records().unwrap_or_else(|e| {
                    tracing::warn!("M132 lazy glyph {i}: outline not readable ({e}); empty glyph");
                    Vec::new()
                })
            } else {
                Vec::new()
            };
            let bo = self.bounds_off[i as usize] as usize;
            let bounds = if bo < len { self.tag.read_from(bo as u64).read_rectangle().ok() } else { None };
            Box::new(RefCell::new(SwfGlyphOrShape::Glyph(swf::Glyph { shape_records, code: 0, advance: 0, bounds })))
        })
    }
}

fn swf_hit_test(glyph: &RefCell<SwfGlyphOrShape>, point: Point<Twips>, local_matrix: &Matrix) -> bool {
    let mut glyph = glyph.borrow_mut();
    let (shape, _) = glyph.shape();
    shape.shape_bounds.contains(point) && ruffle_render::shape_utils::shape_hit_test(shape, point, local_matrix)
}

fn swf_register(glyph: &RefCell<SwfGlyphOrShape>, renderer: &mut dyn RenderBackend) -> Option<GlyphRenderData> {
    let mut glyph = glyph.borrow_mut();
    let (shape, handle) = glyph.shape();
    handle.get_or_insert_with(|| {
        // WiiFlash Mission #11: glyph outlines carry the reserved id 0xFFFF
        // (upstream: 0) so the Wii GX backend can apply edge antialiasing
        // to text. Backends that ignore the id are unaffected.
        let mut distilled: ruffle_render::shape_utils::DistilledShape = (&*shape).into();
        distilled.id = 0xFFFF;
        ruffle_render::backend::wiiflash_set_shape_origin(ruffle_render::backend::WIIFLASH_ORIGIN_GLYPH);
        renderer.register_shape(distilled, &NullBitmapSource)
    });
    handle.clone().map(GlyphRenderData::from_shape)
}

#[derive(Debug, Clone)]
enum GlyphShape {
    Swf(Box<RefCell<SwfGlyphOrShape>>),
    /// WiiFlash Mission 132 (C1): glyph `.1` of a large font, outline parsed on first use.
    Lazy(std::rc::Rc<LazyGlyphs>, u32),
    Drawing(Box<Drawing>),
    AtlasGlyph(FontAtlasGlyph),
    None,
}

impl GlyphShape {
    pub fn hit_test(&self, point: Point<Twips>, local_matrix: &Matrix) -> bool {
        match self {
            GlyphShape::Swf(glyph) => swf_hit_test(glyph, point, local_matrix),
            GlyphShape::Lazy(src, i) => swf_hit_test(src.cell(*i), point, local_matrix),
            GlyphShape::Drawing(drawing) => drawing.hit_test(point, local_matrix),
            GlyphShape::AtlasGlyph(_) => {
                // TODO Implement this.
                true
            }
            GlyphShape::None => false,
        }
    }

    pub fn register(&self, renderer: &mut dyn RenderBackend) -> Option<GlyphRenderData> {
        match self {
            GlyphShape::Swf(glyph) => swf_register(glyph, renderer),
            GlyphShape::Lazy(src, i) => swf_register(src.cell(*i), renderer),
            GlyphShape::Drawing(drawing) => drawing
                .register_or_replace_with_id(renderer, 0xFFFF) // WiiFlash M11: glyph marker
                .map(GlyphRenderData::from_shape),
            GlyphShape::AtlasGlyph(atlas_glyph) => atlas_glyph
                .atlas_handle(renderer)
                .as_ref()
                .map(|_| GlyphRenderData::from_atlas(atlas_glyph.clone())),
            GlyphShape::None => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Glyph {
    shape: GlyphShape,
    advance: Twips,

    // The character this glyph represents.
    character: char,
}

impl Glyph {
    /// Returns an empty glyph with zero advance.
    pub fn empty(character: char) -> Self {
        Self {
            shape: GlyphShape::None,
            advance: Twips::ZERO,
            character,
        }
    }

    pub fn whitespace(character: char, advance: Twips) -> Self {
        Self {
            shape: GlyphShape::None,
            advance,
            character,
        }
    }

    pub fn from_drawing(character: char, advance: Twips, drawing: Drawing) -> Self {
        Self {
            shape: GlyphShape::Drawing(Box::new(drawing)),
            advance,
            character,
        }
    }

    pub fn from_swf(character: char, mut swf_glyph: swf::Glyph) -> Self {
        // WiiFlash Mission #7: the reader grows the records with push(); trim the
        // unused capacity (kept for the whole session). Contents unchanged.
        swf_glyph.shape_records.shrink_to_fit();
        Self {
            advance: Twips::new(swf_glyph.advance.into()),
            shape: GlyphShape::Swf(Box::new(RefCell::new(SwfGlyphOrShape::Glyph(swf_glyph)))),
            character,
        }
    }

    /// WiiFlash Mission 132 (C1): glyph `index` of a large font whose outlines stay in the SWF.
    pub(crate) fn from_lazy(character: char, advance: u16, src: std::rc::Rc<LazyGlyphs>, index: u32) -> Self {
        Self { advance: Twips::new(advance.into()), shape: GlyphShape::Lazy(src, index), character }
    }

    pub fn from_atlas(character: char, atlas_glyph: FontAtlasGlyph, advance: Twips) -> Self {
        Self {
            shape: GlyphShape::AtlasGlyph(atlas_glyph),
            advance,
            character,
        }
    }

    pub fn glyph_render_data(&self, renderer: &mut dyn RenderBackend) -> Option<GlyphRenderData> {
        self.shape.register(renderer)
    }

    pub fn hit_test(&self, point: Point<Twips>, local_matrix: &Matrix) -> bool {
        self.shape.hit_test(point, local_matrix)
    }

    pub fn advance(&self) -> Twips {
        self.advance
    }

    pub fn character(&self) -> char {
        self.character
    }

    pub fn as_ref(&self) -> GlyphRef<'_> {
        GlyphRef::Direct(self)
    }

    pub fn rendered_at_baseline(&self) -> bool {
        match self.shape {
            GlyphShape::Swf(_) => true,
            GlyphShape::Lazy(..) => true,
            GlyphShape::Drawing(_) => true,
            GlyphShape::AtlasGlyph(_) => false,
            GlyphShape::None => false,
        }
    }

    pub fn renderable<'gc>(&self, context: &mut RenderContext<'_, 'gc>) -> bool {
        self.glyph_render_data(context.renderer).is_some()
    }

    pub fn render<'gc>(&self, context: &mut RenderContext<'_, 'gc>) {
        use ruffle_render::commands::CommandHandler;

        let Some(render_data) = self.glyph_render_data(context.renderer) else {
            return;
        };

        match render_data {
            GlyphRenderData::Shape(shape_handle) => {
                context
                    .commands
                    .render_shape(shape_handle, context.transform_stack.transform());
            }
            GlyphRenderData::AtlasGlyph(atlas_glyph) => {
                let handle = atlas_glyph.atlas_handle(context.renderer);
                let Some(handle) = handle else {
                    return;
                };

                context.transform_stack.push(&Transform {
                    matrix: Matrix::translate(atlas_glyph.tx(), atlas_glyph.ty()),
                    ..Default::default()
                });

                context.commands.render_bitmap(
                    handle,
                    context.transform_stack.transform(),
                    true,
                    ruffle_render::bitmap::PixelSnapping::Auto,
                    atlas_glyph.atlas_region(),
                );

                context.transform_stack.pop();
            }
        }
    }
}

pub enum GlyphRef<'a> {
    Direct(&'a Glyph),
    Ref(Ref<'a, Glyph>),
}

impl<'a> std::ops::Deref for GlyphRef<'a> {
    type Target = Glyph;

    fn deref(&self) -> &Self::Target {
        match self {
            GlyphRef::Direct(r) => r,
            GlyphRef::Ref(r) => r.deref(),
        }
    }
}
