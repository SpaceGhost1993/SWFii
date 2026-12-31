use crate::avm1::Object as Avm1Object;
use crate::avm2::{
    Activation as Avm2Activation, Avm2, ClassObject as Avm2ClassObject,
    StageObject as Avm2StageObject,
};
use crate::context::{RenderContext, UpdateContext};
use crate::display_object::{BoundsMode, DisplayObjectBase};
use crate::drawing::Drawing;
use crate::library::MovieLibrarySource;
use crate::prelude::*;
use crate::tag_utils::SwfMovie;
use crate::shape_cache::LazyShape;
use crate::tessellation_cache::TessellationCache;
use crate::vminterface::Instantiator;
use core::fmt;
use gc_arena::barrier::unlock;
use gc_arena::lock::Lock;
use gc_arena::{Collect, Gc, Mutation};
use ruffle_common::utils::HasPrefixField;
use ruffle_render::backend::ShapeHandle;
use ruffle_render::commands::CommandHandler;
use std::cell::{OnceCell, RefCell, RefMut};

#[derive(Clone, Collect, Copy)]
#[collect(no_drop)]
pub struct Graphic<'gc>(Gc<'gc, GraphicData<'gc>>);

impl fmt::Debug for Graphic<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Graphic")
            .field("ptr", &Gc::as_ptr(self.0))
            .finish()
    }
}

#[derive(Clone, Collect, HasPrefixField)]
#[collect(no_drop)]
#[repr(C, align(8))]
pub struct GraphicData<'gc> {
    base: DisplayObjectBase<'gc>,
    shared: Lock<Gc<'gc, GraphicShared<'gc>>>,
    class: Lock<Option<Avm2ClassObject<'gc>>>,
    avm2_object: Lock<Option<Avm2StageObject<'gc>>>,
    /// This is lazily allocated on demand, to make `GraphicData` smaller in the common case.
    #[collect(require_static)]
    drawing: OnceCell<Box<RefCell<Drawing>>>,
}

impl<'gc> Graphic<'gc> {
    /// Construct a `Graphic` from it's associated `Shape` tag.
    pub fn from_swf_tag(
        context: &mut UpdateContext<'gc>,
        swf_shape: swf::Shape,
        movie: SwfMovie<'gc>,
    ) -> Self {
        Self::from_swf_tag_lazy(context, swf_shape, None, movie)
    }

    /// WiiFlash Mission #7: like `from_swf_tag`, but when `tag` (the DefineShape
    /// tag body inside the movie data, and the tag version) is given, the parsed
    /// records are not kept for the whole session: they are re-parsed from the
    /// tag bytes when needed and held by the bounded `shape_cache`.
    pub fn from_swf_tag_lazy(
        context: &mut UpdateContext<'gc>,
        swf_shape: swf::Shape,
        tag: Option<(crate::tag_utils::SwfSlice, u8)>,
        movie: SwfMovie<'gc>,
    ) -> Self {
        let id = swf_shape.id;
        let shape_bounds = swf_shape.shape_bounds;
        let edge_bounds = swf_shape.edge_bounds;
        let has_records = !swf_shape.shape.is_empty();
        let shape = match tag {
            Some((slice, version)) => LazyShape::from_tag(swf_shape, slice, version),
            None => LazyShape::owned(swf_shape),
        };
        let shared = GraphicShared {
            id,
            shape_bounds,
            edge_bounds,
            shape,
            has_records,
            movie,
            scaled_handle: RefCell::new(TessellationCache::new()),
        };

        Graphic(Gc::new(
            context.gc(),
            GraphicData {
                base: Default::default(),
                shared: Lock::new(Gc::new(context.gc(), shared)),
                class: Lock::new(None),
                avm2_object: Lock::new(None),
                drawing: OnceCell::new(),
            },
        ))
    }

    /// WiiFlash Mission 148 (E2): a Graphic from the DefineShape header only (`head.shape` empty); `has_records` = the tag
    /// holds at least one record. The records are read from `tag` when the shape is drawn (shape_cache).
    pub fn wiiflash_from_swf_tag_head(
        context: &mut UpdateContext<'gc>,
        head: swf::Shape,
        has_records: bool,
        tag: crate::tag_utils::SwfSlice,
        version: u8,
        movie: SwfMovie<'gc>,
    ) -> Self {
        let shared = GraphicShared {
            id: head.id,
            shape_bounds: head.shape_bounds,
            edge_bounds: head.edge_bounds,
            shape: LazyShape::wiiflash_from_tag_head(tag, version),
            has_records,
            movie,
            scaled_handle: RefCell::new(TessellationCache::new()),
        };
        Graphic(Gc::new(
            context.gc(),
            GraphicData {
                base: Default::default(),
                shared: Lock::new(Gc::new(context.gc(), shared)),
                class: Lock::new(None),
                avm2_object: Lock::new(None),
                drawing: OnceCell::new(),
            },
        ))
    }

    /// Construct an empty `Graphic`.
    pub fn empty(context: &mut UpdateContext<'gc>) -> Self {
        let shared = GraphicShared {
            id: 0,
            shape_bounds: Default::default(),
            edge_bounds: Default::default(),
            shape: LazyShape::owned(swf::Shape {
                version: 32,
                id: 0,
                shape_bounds: Default::default(),
                edge_bounds: Default::default(),
                flags: swf::ShapeFlag::empty(),
                styles: swf::ShapeStyles {
                    fill_styles: Vec::new(),
                    line_styles: Vec::new(),
                },
                shape: Vec::new(),
            }),
            has_records: false,
            movie: *context.root_swf,
            scaled_handle: RefCell::new(TessellationCache::new()),
        };

        Graphic(Gc::new(
            context.gc(),
            GraphicData {
                base: Default::default(),
                shared: Lock::new(Gc::new(context.gc(), shared)),
                class: Lock::new(None),
                avm2_object: Lock::new(None),
                drawing: OnceCell::new(),
            },
        ))
    }

    pub fn instantiate(self, mc: &Mutation<'gc>) -> Self {
        Self(Gc::new(mc, (*self.0).clone()))
    }

    pub fn drawing_mut(&self) -> RefMut<'_, Drawing> {
        crate::wiiflash_m111::bump(); // Mission 111: bounds epoch
        self.0.drawing.get_or_init(Default::default).borrow_mut()
    }

    pub fn set_avm2_class(self, mc: &Mutation<'gc>, class: Avm2ClassObject<'gc>) {
        unlock!(Gc::write(mc, self.0), GraphicData, class).set(Some(class));
    }

    fn set_shared(self, mc: &Mutation<'gc>, shared: Gc<'gc, GraphicShared<'gc>>) {
        unlock!(Gc::write(mc, self.0), GraphicData, shared).set(shared);
    }

    /// Returns the best shape handle for the current scale, tessellating if necessary.
    ///
    /// Shapes are not tessellated when they are defined: the first draw tessellates
    /// at the scale it is drawn at.
    fn get_or_retessellate_handle(
        self,
        context: &mut RenderContext<'_, 'gc>,
        current_scale: f32,
    ) -> ShapeHandle {
        // Since graphics are created from a shared shape, we may be able to reuse a
        // cached tessellation from another instance at a similar scale.
        let shared = self.0.shared.get();

        let hit = {
            let mut cache = shared.scaled_handle.borrow_mut();
            // Found a cached handle at a similar scale; reuse it.
            cache.find_near_and_touch(current_scale).or_else(|| {
                // WiiFlash Mission 54: the backend's tessellation ignores the scale, so a new tessellation would be an
                // identical copy of the cached one: reuse that instead.
                let h = if context.renderer.wiiflash_scale_independent_shapes() { cache.mru() } else { None };
                if h.is_some() {
                    ruffle_render::backend::WIIFLASH_M54_SCALE_SHARES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                h
            })
        };
        if let Some(handle) = hit {
            // WiiFlash Mission 54: geometry freed by the backend's idle eviction is rebuilt from the same parsed
            // shape into the same handle (same tessellation input, so the same vertices and indices).
            if !context.renderer.wiiflash_shape_resident(&handle) {
                let library = context
                    .library
                    .library_for_movie(shared.movie)
                    .expect("Graphic's movie has a library");
                if ruffle_render::shape_utils::WIIFLASH_M147_SHAPE.load(std::sync::atomic::Ordering::Relaxed) {
                    // WiiFlash Mission 147 (A3b/A3c): converted fallibly (from the tag when the records are not
                    // cached); refused = the backend keeps what it has and schedules the next try
                    let _s = crate::wiiflash_profile::scope(crate::wiiflash_profile::TESS);
                    let renderer = &mut context.renderer;
                    // WiiFlash Mission 152 (B4): again at once for a BitmapData.draw (the backend bounds the tries)
                    for _ in 0..4 {
                        shared.shape.wiiflash_convert(|r| match r {
                            Ok(d) => renderer.wiiflash_regenerate_shape(&handle, d, &MovieLibrarySource { library }),
                            Err(bytes) => renderer.wiiflash_shape_build_refused(&handle, bytes),
                        });
                        if !ruffle_render::backend::wiiflash_m152_in_draw() || renderer.wiiflash_shape_resident(&handle) {
                            break;
                        }
                    }
                    return handle;
                }
                let (parsed, ok) = shared.shape.get_m138();
                // WiiFlash Mission 138 (B): a refused re-parse is not regenerated into the handle (it stays evicted:
                // nothing drawn this frame, rebuilt at the next draw) instead of becoming an empty resident shape
                if ok {
                    let _s = crate::wiiflash_profile::scope(crate::wiiflash_profile::TESS);
                    context.renderer.wiiflash_regenerate_shape(&handle, (&*parsed).into(), &MovieLibrarySource { library });
                }
            }
            return handle;
        }
        ruffle_render::backend::wiiflash_set_shape_origin(if shared.scaled_handle.borrow().len() == 0 {
            ruffle_render::backend::WIIFLASH_ORIGIN_STATIC
        } else {
            ruffle_render::backend::WIIFLASH_ORIGIN_STATIC_VARIANT
        });

        // Tessellate at the current scale
        let library = context
            .library
            .library_for_movie(shared.movie)
            .expect("Graphic's movie has a library");
        let new_handle = if ruffle_render::shape_utils::WIIFLASH_M147_SHAPE.load(std::sync::atomic::Ordering::Relaxed) {
            // WiiFlash Mission 147 (A3b/A3c): converted fallibly (from the tag when the records are not cached); a refused
            // conversion is registered empty and incomplete (one left-out draw): cached like any handle and rebuilt by the
            // backend's retry schedule (M134 E1, gated by M147 B1), never a FATAL and never an uncached stand-in that is
            // converted again at every draw
            let _s = crate::wiiflash_profile::scope(crate::wiiflash_profile::TESS);
            let (id, bounds) = (shared.id, shared.shape_bounds.clone());
            let renderer = &mut context.renderer;
            shared.shape.wiiflash_convert(|r| match r {
                Ok(d) => renderer.register_shape_with_scale(d, &MovieLibrarySource { library }, current_scale),
                Err(bytes) => {
                    ruffle_render::tessellator::WIIFLASH_M147_PRE_REFUSED.store(bytes.max(1), std::sync::atomic::Ordering::Relaxed);
                    renderer.register_shape_with_scale(
                        ruffle_render::shape_utils::DistilledShape::wiiflash_empty(id, bounds),
                        &MovieLibrarySource { library },
                        current_scale,
                    )
                }
            })
        } else {
            let (parsed, m138_ok) = shared.shape.get_m138();
            let _s=crate::wiiflash_profile::scope(crate::wiiflash_profile::TESS);
            let new_handle = context.renderer.register_shape_with_scale(
                (&*parsed).into(),
                &MovieLibrarySource { library },
                current_scale,
            );

            drop(_s);
            // WiiFlash Mission 138 (B): an empty stand-in for a refused re-parse is drawn once, never cached
            if !m138_ok {
                return new_handle;
            }
            new_handle
        };
        {
            let mut cache = shared.scaled_handle.borrow_mut();
            tracing::debug!(
                "Graphic id={} retessellated: new_scale={:.2}, cache_size={}",
                shared.id,
                current_scale,
                cache.len()
            );
            cache.insert(current_scale, new_handle.clone());
        }
        // WiiFlash Mission 152 (B4): registered incomplete inside a BitmapData.draw: completed now (cache hit above)
        if ruffle_render::backend::wiiflash_m152_in_draw() && !context.renderer.wiiflash_shape_resident(&new_handle) {
            return self.get_or_retessellate_handle(context, current_scale);
        }

        new_handle
    }
}

impl<'gc> TDisplayObject<'gc> for Graphic<'gc> {
    fn base(self) -> Gc<'gc, DisplayObjectBase<'gc>> {
        HasPrefixField::as_prefix_gc(self.0)
    }

    fn id(self) -> CharacterId {
        self.0.shared.get().id
    }

    fn self_bounds(self, mode: BoundsMode) -> Rectangle<Twips> {
        let include_strokes = mode.includes_strokes();

        if let Some(drawing) = self.0.drawing.get() {
            drawing.borrow().self_bounds(include_strokes)
        } else if include_strokes {
            self.0.shared.get().shape_bounds
        } else {
            self.0.shared.get().edge_bounds
        }
    }

    fn construct_frame(self, context: &mut UpdateContext<'gc>) {
        if self.movie().is_action_script_3() && self.object2().is_none() {
            let class_object = self
                .0
                .class
                .get()
                .unwrap_or_else(|| context.avm2.classes().shape);

            let mut activation = Avm2Activation::from_nothing(context);

            match Avm2StageObject::for_display_object_childless(
                &mut activation,
                self.into(),
                class_object,
            ) {
                Ok(object) => self.set_object2(activation.context, object),
                Err(err) => {
                    Avm2::uncaught_error(
                        &mut activation,
                        Some(self.into()),
                        err,
                        "Error running AVM2 construction for shape",
                    );
                }
            }

            self.on_construction_complete(context);
        }
    }

    fn replace_with(self, context: &mut UpdateContext<'gc>, id: CharacterId) {
        crate::wiiflash_m111::bump(); // Mission 111: bounds epoch
        // Static assets like Graphics can replace themselves via a PlaceObject tag with PlaceObjectAction::Replace.
        // This does not create a new instance, but instead swaps out the underlying static data to point to the new art.
        if let Some(new_graphic) = context
            .library
            .library_for_movie_mut(self.movie())
            .get_graphic(id)
        {
            self.set_shared(context.gc(), new_graphic.0.shared.get());
        } else {
            tracing::warn!("PlaceObject: expected Graphic at character ID {}", id);
        }
        self.invalidate_cached_bitmap();
    }

    fn render_self(self, context: &mut RenderContext<'_, 'gc>) {
        if !context.is_offscreen
            && !self
                .world_bounds(BoundsMode::Engine)
                .intersects(&context.stage.view_bounds())
        {
            // Off-screen; culled
            return;
        }

        if let Some(drawing) = self.0.drawing.get() {
            drawing.borrow().render(context);
        } else if self.0.shared.get().has_records {
            let transform = context.transform_stack.transform();

            // Calculate the current scale from the transform, to determine if
            // we can reuse a cached tessellation or need to retessellate.
            let matrix = &transform.matrix;
            let scale_x = f32::abs(matrix.a + matrix.c);
            let scale_y = f32::abs(matrix.b + matrix.d);
            let current_scale = ((scale_x * scale_x + scale_y * scale_y) / 2.0).sqrt();

            let handle = self.get_or_retessellate_handle(context, current_scale);

            context.commands.render_shape(handle, transform)
        }
    }

    fn hit_test_shape(
        self,
        _context: &mut UpdateContext<'gc>,
        point: Point<Twips>,
        options: HitTestOptions,
    ) -> bool {
        // Transform point to local coordinates and test.
        if !options.contains(HitTestOptions::SKIP_INVISIBLE) || self.visible() {
            use crate::wiiflash_profile::hit_probe as hp;
            hp::count(hp::NODE_GRAPHIC, 1);
            // WiiFlash Mission 32: same test as `world_bounds(Engine).contains(point)` and
            // `global_to_local_matrix()`, walking the parents once.
            let without_own_scroll_rect = hp::timed(hp::T_MATRIX, || self.local_to_global_matrix_without_own_scroll_rect());
            if !hp::timed(hp::T_BOUNDS, || self.world_bounds_contain(&without_own_scroll_rect, BoundsMode::Engine, point)) {
                hp::count(hp::BOUNDS_REJECT, 1);
                return false;
            }
            let Some(local_matrix) = hp::timed(hp::T_INVERSE, || self.local_to_global_matrix_from(without_own_scroll_rect).inverse()) else {
                return false;
            };
            hp::count(hp::INVERSE, 1);
            let point = local_matrix * point;
            if let Some(drawing) = self.0.drawing.get() {
                hp::count(hp::DRAWING, 1);
                if hp::timed(hp::T_DRAWING, || drawing.borrow().hit_test(point, &local_matrix)) {
                    return true;
                }
            } else {
                let shape = self.0.shared.get().shape.get();
                hp::count(hp::SHAPE, 1);
                hp::count(hp::SHAPE_RECORDS, shape.shape.len() as u64);
                let hit = hp::timed(hp::T_SHAPE, || ruffle_render::shape_utils::shape_hit_test(&shape, point, &local_matrix));
                if hit { hp::count(hp::SHAPE_HITS, 1); }
                return hit;
            }
        }

        false
    }

    fn post_instantiation(
        self,
        context: &mut UpdateContext<'gc>,
        _init_object: Option<Avm1Object<'gc>>,
        _instantiated_by: Instantiator,
        _run_frame: bool,
    ) {
        if self.movie().is_action_script_3() {
            self.set_default_instance_name(context);
        }
    }

    fn movie(self) -> SwfMovie<'gc> {
        self.0.shared.get().movie
    }

    fn object1(self) -> Option<Avm1Object<'gc>> {
        None
    }

    fn object2(self) -> Option<Avm2StageObject<'gc>> {
        self.0.avm2_object.get()
    }

    fn set_object2(self, context: &mut UpdateContext<'gc>, to: Avm2StageObject<'gc>) {
        let mc = context.gc();
        unlock!(Gc::write(mc, self.0), GraphicData, avm2_object).set(Some(to));
    }

    fn as_drawing(&self) -> Option<RefMut<'_, Drawing>> {
        Some(self.drawing_mut())
    }
}

/// Data shared between all instances of a Graphic.
#[derive(Collect)]
#[collect(no_drop)]
struct GraphicShared<'gc> {
    movie: SwfMovie<'gc>,
    id: CharacterId,

    /// WiiFlash Mission #7: parsed on demand (see `crate::shape_cache`).
    #[collect(require_static)]
    shape: LazyShape,

    #[collect(require_static)]
    has_records: bool,

    #[collect(require_static)]
    shape_bounds: Rectangle<Twips>,

    #[collect(require_static)]
    edge_bounds: Rectangle<Twips>,

    #[collect(require_static)]
    scaled_handle: RefCell<TessellationCache>,
}
