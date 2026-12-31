use super::{Activation, Object, object::ObjectWeak};
use crate::{
    display_object::{DisplayObject, TDisplayObject, TDisplayObjectContainer},
    string::{AvmString, WStr, WString},
};
use gc_arena::lock::Lock;
use gc_arena::{Collect, Gc, Mutation};
use ruffle_macros::istr;

#[derive(Clone, Debug, Collect)]
#[collect(no_drop)]
pub struct MovieClipPath<'gc> {
    /// The level that this path starts from
    level: i32,

    /// The elements of the path
    #[cfg(not(feature="wiiflash_lazy_clip_paths"))]
    path_segments: Box<[AvmString<'gc>]>,

    /// The unparsed, original path
    /// This wastes some memory, but saves having to re-build it when coercing to a string
    full_path: AvmString<'gc>,
}

impl<'gc> MovieClipPath<'gc> {
    /// Convert a path to a clip into a `MovieClipPath`
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    fn new_from_path(mc: &Mutation<'gc>, path: WString) -> Self {
        let mut level = 0;

        // Break up the path
        let mut parts = path.as_wstr().split(b'.');

        // Parse out the level id, to support multi-file movies
        if let Some(level_id) = parts
            .next()
            .and_then(|root| root.strip_prefix(WStr::from_units(b"_level")))
            .and_then(|s| s.parse::<i32>().ok())
        {
            level = level_id;
        }

        #[cfg(not(feature="wiiflash_lazy_clip_paths"))]
        let path_segments:Box<[_]>=parts.map(|s|AvmString::new(mc,s)).collect();
        #[cfg(not(feature="wiiflash_lazy_clip_paths"))]
        crate::wiiflash_profile::movie_path(path_segments.len() as u64);
        #[cfg(feature="wiiflash_lazy_clip_paths")]
        if crate::wiiflash_profile::enabled(){crate::wiiflash_profile::movie_path(parts.count() as u64);}
        Self {
            level,
            #[cfg(not(feature="wiiflash_lazy_clip_paths"))]
            path_segments,
            full_path: AvmString::new(mc, path),
        }
    }
}

/// True exactly when `display_object.path()` equals `path`, without building the string.
/// Mirrors `TDisplayObject::path`: `_level<depth>` at the root, then `.name` per level.
#[cfg(feature = "wiiflash_clip_ref_reuse")]
fn path_equals(display_object: DisplayObject<'_>, path: &WStr) -> bool {
    let mut end = path.len();
    let mut current = display_object;
    while let Some(parent) = current.avm1_parent() {
        let name_len = match current.name() {
            Some(name) => {
                let n = name.len();
                if end < n + 1 || path[end - n..end] != *name.as_wstr() {
                    return false;
                }
                n
            }
            None => 0,
        };
        if end < name_len + 1 || path.at(end - name_len - 1) != b'.' as u16 {
            return false;
        }
        end -= name_len + 1;
        current = parent;
    }
    // format!("_level{}", depth) without the allocation
    let depth = current.depth();
    let mut digits = [0u8; 16];
    let mut at = digits.len();
    let mut n = depth.unsigned_abs();
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if depth < 0 {
        at -= 1;
        digits[at] = b'-';
    }
    let prefix = WStr::from_units(b"_level");
    let number = WStr::from_units(&digits[at..]);
    end == prefix.len() + number.len()
        && path[..prefix.len()] == *prefix
        && path[prefix.len()..end] == *number
}

/// Represents a reference to a movie clip in AVM1
/// This consists of a string path which will be resolved to a target value when used
/// This also handles caching to maintain performance
#[derive(Copy, Clone, Debug, Collect)]
#[collect(no_drop)]
pub struct MovieClipReference<'gc>(Gc<'gc, MovieClipReferenceData<'gc>>);

#[derive(Clone, Debug, Collect)]
#[collect(no_drop)]
struct MovieClipReferenceData<'gc> {
    /// The path to the target clip
    path: MovieClipPath<'gc>,

    /// A weak reference to the target stage object that `path` points to
    /// This is used for fast-path resolving when possible, as well as for re-generating `path` (in the case the target object is renamed)
    /// If this is `None` then we have previously missed the cache, due to the target object being removed and re-created, causing us to fall back to the slow path resolution
    cached_object: Lock<Option<ObjectWeak<'gc>>>,

    /// WiiFlash Mission 97: display-tree path epoch at which `path` was last known equal to the cached clip's live path
    /// (0 = never).
    #[collect(require_static)]
    wiiflash_m97_epoch: std::cell::Cell<u64>,
}

impl<'gc> MovieClipReference<'gc> {
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn try_from_stage_object(
        activation: &mut Activation<'_, 'gc>,
        object: Object<'gc>,
    ) -> Option<Self> {
        // We can't use as_display_object here as we explicitly don't want to convert `SuperObjects`
        let display_object = object.as_display_object_no_super()?;
        // Mission 19: most pushes of a clip value can share the clip's last reference.
        // It is only reused when a new one would be indistinguishable: same target
        // object, a live cached target, and a stored path equal to the current path
        // (checked against the live parent chain, so renames and reparenting are seen).
        #[cfg(feature = "wiiflash_clip_ref_reuse")]
        if let DisplayObject::MovieClip(mc) = display_object {
            let cached = display_object.object1()?;
            if let Some(existing) = mc.avm1_self_ref()
                && existing.same_as_new_reference(activation, cached, display_object)
            {
                crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_CLIP_REF_REUSED);
                return Some(existing);
            }
            crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_CLIP_REF_NEW);
            let mc_ref = MovieClipReferenceData {
                path: MovieClipPath::new_from_path(activation.gc(), mc.path()),
                cached_object: Some(cached.as_weak()).into(),
                // the path was just built from the live tree
                wiiflash_m97_epoch: std::cell::Cell::new(crate::display_object::wiiflash_m97_path::now()),
            };
            let reference = Self(Gc::new(activation.gc(), mc_ref));
            mc.set_avm1_self_ref(activation.gc(), reference);
            return Some(reference);
        }
        let (path, cached) = if let DisplayObject::MovieClip(mc) = display_object {
            (mc.path(), display_object.object1()?)
        } else if activation.swf_version() <= 5 {
            let display_object = Self::process_swf5_references(activation, display_object)?;

            (display_object.path(), display_object.object1()?)
        } else {
            return None;
        };

        let mc_ref = MovieClipReferenceData {
            path: MovieClipPath::new_from_path(activation.gc(), path),
            cached_object: Some(cached.as_weak()).into(),
            wiiflash_m97_epoch: std::cell::Cell::new(0),
        };
        Some(Self(Gc::new(activation.gc(), mc_ref)))
    }

    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn from_path(gc: &'gc Mutation<'gc>, path: &WStr) -> Self {
        let mc_ref = MovieClipReferenceData {
            path: MovieClipPath::new_from_path(gc, path.to_owned()),
            cached_object: None.into(),
            wiiflash_m97_epoch: std::cell::Cell::new(0),
        };
        Self(Gc::new(gc, mc_ref))
    }

    /// Would a reference made now for this clip be identical to this one?
    #[cfg(feature = "wiiflash_clip_ref_reuse")]
    fn same_as_new_reference(
        self,
        activation: &Activation<'_, 'gc>,
        cached: Object<'gc>,
        display_object: DisplayObject<'gc>,
    ) -> bool {
        self.0
            .cached_object
            .get()
            .and_then(|c| c.upgrade(activation.gc()))
            .is_some_and(|c| Object::ptr_eq(c, cached))
            && self.wiiflash_m97_path_still_equal(display_object)
    }

    /// Mission 97: `path_equals(display_object, stored path)`, skipping the walk while no name / parent / depth / movie
    /// has changed anywhere since the last time it was found equal (or since this reference was built from the live path).
    #[inline]
    fn wiiflash_m97_path_still_equal(self, display_object: DisplayObject<'gc>) -> bool {
        use crate::display_object::wiiflash_m97_path as ep;
        use std::sync::atomic::Ordering::Relaxed;
        if !ep::ON.load(Relaxed) {
            return path_equals(display_object, self.0.path.full_path.as_wstr());
        }
        let now = ep::now();
        if self.0.wiiflash_m97_epoch.get() == now {
            ep::SKIPPED.store(ep::SKIPPED.load(Relaxed).wrapping_add(1), Relaxed); // Mission 109: plain load + store (one thread)
            return true;
        }
        ep::WALKED.store(ep::WALKED.load(Relaxed).wrapping_add(1), Relaxed); // Mission 109: plain load + store (one thread)
        let equal = path_equals(display_object, self.0.path.full_path.as_wstr());
        self.0.wiiflash_m97_epoch.set(if equal { now } else { 0 });
        equal
    }

    /// Handle the logic of swfv5 DisplayObjects
    fn process_swf5_references(
        activation: &mut Activation<'_, 'gc>,
        mut display_object: DisplayObject<'gc>,
    ) -> Option<DisplayObject<'gc>> {
        // In swfv5 paths resolve to the first MovieClip parent if the target isn't a movieclip
        if activation.swf_version() <= 5 {
            while display_object.as_movie_clip().is_none() {
                #[allow(clippy::question_mark)]
                if let Some(p) = display_object.avm1_parent() {
                    display_object = p;
                } else {
                    // Somehow we have gotten an object that has no MovieClip up the chain
                    return None;
                }
            }
        }

        Some(display_object)
    }

    /// Resolve this reference to an object
    /// First tuple param indicates if this path came from the cache or not
    pub fn resolve_reference(
        self,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<(bool, Object<'gc>, DisplayObject<'gc>)> {
        // Check if we can re-use the cached `DisplayObject`, if we can then take this fast path
        if let Some(cache) = self
            .0
            .cached_object
            .get()
            .and_then(|c| c.upgrade(activation.gc()))
            && let Some(display_object) = cache.as_display_object_no_super()
        {
            // We have to fallback to manual path-walking if the object is removed
            // Mission 110 (O3): a cached clip that is no longer attached to the stage (some ancestor was taken off the
            // display list without the clip being marked removed) is only reachable through this weak pointer, so
            // whether it is still returned here depended on whether the garbage collector had freed it yet. Diagnostic
            // counter (PC) + switch m110-gc-off.txt: with the fix on, such a clip is treated like a removed one.
            // Mission 110: diagnostic only (the detached-reference hypothesis was disproven: 0 hits on SM63 title and gameplay).
            // Mission 140 (B): the parent walk to the stage ran on every cached clip reference although its result was
            // never used; it now runs only for the PC diagnostic counters (WIIFLASH_M110_GC_DIAG).
            if crate::wiiflash_m110::GC_DIAG.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = crate::wiiflash_m110::detached(display_object, activation.context.stage.into());
            }
            if !display_object.avm1_removed() {
                let display_object = Self::process_swf5_references(activation, display_object)?;

                // Note that there is a bug here but this *is* how it works in Flash:
                // If we are using the cached DisplayObject, we return it's path, which can be changed by modifying `_name`
                // However, if we remove and re-create the clip, the stored path (the original path) will differ from the path of the cached object (the modified path)
                // Essentially, changes to `_name` are reverted after the clip is re-created

                return Some((true, cache, display_object));
            }
        }

        // We missed the cache, switch to always use the slow-path
        crate::wiiflash_profile::hot(crate::wiiflash_profile::HOT_CLIP_REF_PATH);
        self.0.cached_object.take();

        // Either the GcWeak ref is gone, or the clip can't be used (not on stage etc.)
        // Here we manually parse the path, in order to find the target display object
        // This is different to how paths resolve in activation in two ways:
        // 1: We only handle slash-paths to display objects, other path type and paths to variables are *not* valid here
        // 2: We only interact with the DisplayObject tree, not scopes, if you shadow a display object in a path this needs to still resolve to the correct object, e.g:
        // var _level0 = 123;
        // trace(this.child);
        // Should correctly find the child. As `this` is Value::MovieClip("_level0.child"), we don't want to try and find `123.child`!

        // Get the level
        let mut start = Some(activation.get_or_create_level(self.0.path.level));

        // Keep traversing to find the target DisplayObject
        // The retained original path is immutable. Split exactly as the old
        // constructor did, skipping the same first level component; preserve
        // empty and wide-character segments. Cached-object and rename/recreate
        // logic above is deliberately unchanged.
        #[cfg(not(feature="wiiflash_lazy_clip_paths"))]
        let segments=self.0.path.path_segments.iter().map(|s|s.as_wstr());
        #[cfg(feature="wiiflash_lazy_clip_paths")]
        let segments=self.0.path.full_path.as_wstr().split(b'.').skip(1);
        for part in segments {
            if let Some(s) = start
                && let Some(con) = s.as_container()
            {
                #[cfg(feature = "wiiflash_child_probe")]
                crate::wiiflash_profile::child_probe::site(4);
                start = con.child_by_name(part, activation.is_case_sensitive());
            }
        }

        if let Some(start) = start {
            let display_object = Self::process_swf5_references(activation, start)?;

            Some((
                false,
                display_object.object1_or_bare(activation.gc()),
                display_object,
            ))
        } else {
            None
        }
    }

    /// Convert this reference to an `Object`
    pub fn coerce_to_object(self, activation: &mut Activation<'_, 'gc>) -> Option<Object<'gc>> {
        let (_, object, _) = self.resolve_reference(activation)?;
        Some(object)
    }

    /// Convert this reference to a `String`
    #[cfg_attr(feature="wiiflash_alloc_origins",track_caller)]
    pub fn coerce_to_string(self, activation: &mut Activation<'_, 'gc>) -> AvmString<'gc> {
        match self.resolve_reference(activation) {
            // Couldn't find the reference
            None => istr!(""),
            // Found the reference, cached, we can't re-use `self.path` sadly, it would be quicker if we could
            // But if the clip has been re-named, since being created then `mc.path() != path`
            Some((true, _, dobj)) => AvmString::new(activation.gc(), dobj.path()),
            // Found the reference, un-cached, so our cached path must be correct
            Some((false, _, _)) => self.0.path.full_path,
        }
    }

    /// Mission 19: `a.coerce_to_string() == b.coerce_to_string()`, with the same resolutions in
    /// the same order, but no garbage-collected strings.
    #[cfg(feature = "wiiflash_clip_eq")]
    pub fn same_string_as(self, other: Self, activation: &mut Activation<'_, 'gc>) -> bool {
        let a = self.resolve_reference(activation);
        let b = other.resolve_reference(activation);
        match (a, b) {
            (None, None) => true,
            (Some((true, _, x)), Some((true, _, y))) if DisplayObject::ptr_eq(x, y) => true,
            (Some((true, _, x)), Some((true, _, y))) => x.path() == y.path(),
            (Some((false, _, _)), Some((false, _, _))) => self.0.path.full_path == other.0.path.full_path,
            (Some((true, _, x)), Some((false, _, _))) => path_equals(x, other.0.path.full_path.as_wstr()),
            (Some((false, _, _)), Some((true, _, y))) => path_equals(y, self.0.path.full_path.as_wstr()),
            (None, Some((true, _, y))) => y.path().is_empty(),
            (Some((true, _, x)), None) => x.path().is_empty(),
            (None, Some((false, _, _))) => other.0.path.full_path.is_empty(),
            (Some((false, _, _)), None) => self.0.path.full_path.is_empty(),
        }
    }

    /// Get the path used for this reference
    pub fn path(self) -> AvmString<'gc> {
        self.0.path.full_path
    }
}
