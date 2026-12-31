//! WiiFlash Mission #7 (project-local overlay addition): bounded cache of parsed
//! DefineShape records.
//!
//! Upstream keeps every `swf::Shape` parsed at preload for the whole session
//! (about 10-13x the size of the DefineShape tags on a 64-bit host). The parsed
//! records are only needed to tessellate a shape (first draw, or a scale change
//! beyond 2x) and for shape-accurate hit tests. A `LazyShape` keeps a reference
//! to the tag bytes inside the movie data Ruffle already holds and re-parses on
//! demand; recently parsed shapes stay in this FIFO cache up to a byte budget.
//! Parsing is deterministic, so a re-parsed shape equals the original.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use ruffle_common::tag_utils::SwfSlice;

/// Default budget for parsed shapes kept alive by the cache.
pub const DEFAULT_BUDGET_BYTES: usize = 4 << 20;
const MAX_ENTRIES: usize = 8192;

thread_local! {
    static CACHE: RefCell<VecDeque<(Rc<swf::Shape>, usize)>> = const { RefCell::new(VecDeque::new()) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
    static BUDGET: Cell<usize> = const { Cell::new(DEFAULT_BUDGET_BYTES) };
    static PARSES: Cell<usize> = const { Cell::new(0) };
    static REPARSES: Cell<usize> = const { Cell::new(0) };
}

/// Approximate heap bytes owned by a parsed shape.
/// WiiFlash Mission 133 (M1, switch: ruffle_core::shape_cache::M133_EXACT_ESTIMATE): every heap block is counted as the
/// allocator holds it (newlib: 8-byte header, 8-byte granularity, 16-byte minimum), plus the Rc block and each
/// gradient's record vector. The 1.32 estimate (element bytes only) undercounted about 1.8x on the Wii (M132 memory
/// profile of Snail Bob 2: 7.3 MB of parsed shapes under a 4 MiB budget), so the cache held far more than its budget.
pub fn estimate_bytes(s: &swf::Shape) -> usize {
    use std::mem::size_of;
    if !M133_EXACT_ESTIMATE.load(std::sync::atomic::Ordering::Relaxed) {
        return estimate_bytes_m132(s);
    }
    fn blk(bytes: usize) -> usize {
        if bytes == 0 { 0 } else { ((bytes + 8 + 7) & !7).max(16) }
    }
    fn fills(v: &[swf::FillStyle], cap: usize) -> usize {
        let mut n = blk(cap * size_of::<swf::FillStyle>());
        for f in v {
            n += grad(f);
        }
        n
    }
    fn grad(f: &swf::FillStyle) -> usize {
        match f {
            swf::FillStyle::LinearGradient(g) | swf::FillStyle::RadialGradient(g) | swf::FillStyle::FocalGradient { gradient: g, .. } => {
                blk(g.records.capacity() * size_of::<swf::GradientRecord>())
            }
            _ => 0,
        }
    }
    fn lines(v: &[swf::LineStyle], cap: usize) -> usize {
        let mut n = blk(cap * size_of::<swf::LineStyle>());
        for l in v {
            n += grad(l.fill_style());
        }
        n
    }
    let mut n = blk(2 * size_of::<usize>() + size_of::<swf::Shape>()) // the Rc block
        + blk(s.shape.capacity() * size_of::<swf::ShapeRecord>())
        + fills(&s.styles.fill_styles, s.styles.fill_styles.capacity())
        + lines(&s.styles.line_styles, s.styles.line_styles.capacity());
    for r in &s.shape {
        if let swf::ShapeRecord::StyleChange(c) = r {
            n += blk(size_of::<swf::StyleChangeData>());
            if let Some(st) = &c.new_styles {
                n += fills(&st.fill_styles, st.fill_styles.capacity()) + lines(&st.line_styles, st.line_styles.capacity());
            }
        }
    }
    n
}

/// WiiFlash Mission 133 (M1): true = the allocator-exact estimate above; false = the 1.32 estimate (rollback switch
/// m133-shapeest-off.txt, set by the frontend).
pub static M133_EXACT_ESTIMATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn estimate_bytes_m132(s: &swf::Shape) -> usize {
    use std::mem::size_of;
    let mut n = s.shape.capacity() * size_of::<swf::ShapeRecord>()
        + s.styles.fill_styles.capacity() * size_of::<swf::FillStyle>()
        + s.styles.line_styles.capacity() * size_of::<swf::LineStyle>();
    for r in &s.shape {
        if let swf::ShapeRecord::StyleChange(c) = r {
            n += size_of::<swf::StyleChangeData>();
            if let Some(st) = &c.new_styles {
                n += st.fill_styles.capacity() * size_of::<swf::FillStyle>()
                    + st.line_styles.capacity() * size_of::<swf::LineStyle>();
            }
        }
    }
    n
}

fn insert(rc: Rc<swf::Shape>) {
    let n = estimate_bytes(&rc);
    let budget = BUDGET.with(|b| b.get());
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        c.push_back((rc, n));
        BYTES.with(|b| b.set(b.get() + n));
        // FIFO eviction; the newest entry always stays (it is in use right now).
        while c.len() > 1 && (BYTES.with(|b| b.get()) > budget || c.len() > MAX_ENTRIES) {
            if let Some((_, m)) = c.pop_front() {
                BYTES.with(|b| b.set(b.get() - m));
            }
        }
    });
}

/// WiiFlash Mission 94: drop the oldest cached shapes until at most `bytes` remain (memory pressure). Shapes in use
/// keep their own `Rc`; a dropped shape is parsed again from its tag on its next use (deterministic, same records).
/// Returns the bytes released from the cache's account.
pub fn trim_to(bytes: usize) -> usize {
    let mut released = 0;
    let mut dropped = Vec::new();
    CACHE.with(|c| {
        if let Ok(mut c) = c.try_borrow_mut() {
            while BYTES.with(|b| b.get()) > bytes {
                let Some((rc, m)) = c.pop_front() else { break };
                BYTES.with(|b| b.set(b.get() - m));
                released += m;
                dropped.push(rc);
            }
        }
    });
    drop(dropped);
    released
}

/// WiiFlash Mission 94: re-parses on demand and their time (microseconds), cumulative, wrapping. Read from the frontend
/// (Measure Gameplay) on the player thread.
pub static M94_REPARSE_US: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static M94_REPARSE_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn budget() -> usize {
    BUDGET.with(|b| b.get())
}

/// Drop every cached shape (frontend: game unloaded).
pub fn clear() {
    let old = CACHE.with(|c| std::mem::take(&mut *c.borrow_mut()));
    BYTES.with(|b| b.set(0));
    drop(old);
}

pub fn set_budget(bytes: usize) {
    BUDGET.with(|b| b.set(bytes.max(64 << 10)));
}

/// (bytes cached, entries, budget, parses at definition, re-parses on demand)
pub fn stats() -> (usize, usize, usize, usize, usize) {
    (
        BYTES.with(|b| b.get()),
        // try_borrow: also called from the out-of-memory hook, possibly during insert()
        CACHE.try_with(|c| c.try_borrow().map(|c| c.len()).unwrap_or(0)).unwrap_or(0),
        BUDGET.with(|b| b.get()),
        PARSES.with(|p| p.get()),
        REPARSES.with(|p| p.get()),
    )
}

pub fn reset_stats() {
    PARSES.with(|p| p.set(0));
    REPARSES.with(|p| p.set(0));
}

fn compact(s: &mut swf::Shape) {
    s.shape.shrink_to_fit();
    s.styles.fill_styles.shrink_to_fit();
    s.styles.line_styles.shrink_to_fit();
}

/// Parsed shape records of a Graphic: either owned (shapes not backed by a
/// DefineShape tag of the movie data) or re-parseable from the tag bytes.
pub enum LazyShape {
    Owned(Rc<swf::Shape>),
    Swf { tag: SwfSlice, version: u8, parsed: RefCell<Weak<swf::Shape>> },
}

/// WiiFlash Mission 148 (E2): a large DefineShape (tag body >= swf::read::M115_COUNT_MIN) is registered at preload from
/// its header only: no record list (FPAW2: one 9,860 KiB block per preload), and a record list refused at preload no
/// longer loses the shape for the whole session (the tag error dropped its character). The first draw converts it from
/// the tag (Mission 147 A3c, fallible, retried). Needs WIIFLASH_M147_SHAPE. Switch m148-off.txt; PC
/// WIIFLASH_M148_SHAPEHEAD_OFF.
pub static WIIFLASH_M148_SHAPE_HEAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// [0] large shapes registered from the header, [1] shapes registered from the header after a refused parse,
/// [2] KiB of tag bodies registered this way
pub static WIIFLASH_M148_HEAD_STATS: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];

impl LazyShape {
    /// WiiFlash Mission 148 (E2): a shape known only from its tag (nothing parsed or cached).
    pub fn wiiflash_from_tag_head(tag: SwfSlice, version: u8) -> Self {
        LazyShape::Swf { tag, version, parsed: RefCell::new(Weak::new()) }
    }

    pub fn owned(mut s: swf::Shape) -> Self {
        compact(&mut s);
        LazyShape::Owned(Rc::new(s))
    }

    /// `tag` must hold exactly the DefineShape tag body `s` was parsed from,
    /// read with tag version `version`. Falls back to keeping `s` if the bytes
    /// do not reproduce it (checked on the PC profiling build only).
    pub fn from_tag(mut s: swf::Shape, tag: SwfSlice, version: u8) -> Self {
        compact(&mut s);
        PARSES.with(|p| p.set(p.get() + 1));
        if tag.is_empty() {
            return LazyShape::Owned(Rc::new(s));
        }
        #[cfg(feature = "wiiflash_verify_shapes")]
        {
            match tag.read_from(0).read_define_shape(version) {
                Ok(mut again) => {
                    compact(&mut again);
                    if again != s {
                        tracing::error!("WiiFlash lazy shape: re-parse of shape {} differs; keeping it parsed", s.id);
                        return LazyShape::Owned(Rc::new(s));
                    }
                }
                Err(e) => {
                    tracing::error!("WiiFlash lazy shape: re-parse of shape {} failed ({e}); keeping it parsed", s.id);
                    return LazyShape::Owned(Rc::new(s));
                }
            }
        }
        let rc = Rc::new(s);
        let parsed = RefCell::new(Rc::downgrade(&rc));
        insert(rc); // likely drawn soon: keep it cached
        LazyShape::Swf { tag, version, parsed }
    }

    pub fn get(&self) -> Rc<swf::Shape> {
        self.get_m138().0
    }

    /// WiiFlash Mission 138 (B): `get`, plus false when the re-parse was refused for lack of memory (the shape returned
    /// is then empty and must not be kept: tessellations of it are not cached, the next draw tries again).
    /// WiiFlash Mission 147 (A3b/A3c): the shape converted for the renderer, fallibly: from the cached parsed records
    /// when they are alive, otherwise straight from the tag (no parsed record list is made or cached: the list of a large
    /// shape is one contiguous block). `f` gets the paths, or Err(bytes) when memory was refused (the caller registers
    /// the shape incomplete; it is retried later). With M147 off: Ruffle/M138 parse + infallible conversion, where a
    /// refused re-parse gives Err.
    pub fn wiiflash_convert<R>(&self, f: impl FnOnce(Result<ruffle_render::shape_utils::DistilledShape<'_>, usize>) -> R) -> R {
        use ruffle_render::shape_utils::{DistilledShape, WiiflashShapeSource, WIIFLASH_M147_SHAPE};
        let on = WIIFLASH_M147_SHAPE.load(std::sync::atomic::Ordering::Relaxed);
        match self {
            LazyShape::Owned(rc) => f(if on { DistilledShape::wiiflash_try_from(rc) } else { Ok((&**rc).into()) }),
            LazyShape::Swf { tag, version, parsed } => {
                let cached = parsed.borrow().upgrade();
                if let Some(rc) = cached {
                    return f(if on { DistilledShape::wiiflash_try_from(&rc) } else { Ok((&*rc).into()) });
                }
                if !on {
                    let (rc, ok) = self.get_m138();
                    return f(if ok { Ok((&*rc).into()) } else { Err(64 << 10) });
                }
                let _tag = crate::memtag::scope(crate::memtag::SHAPE_DEFS);
                let _s = crate::wiiflash_profile::scope(crate::wiiflash_profile::SHAPE);
                let mut reader = tag.read_from(0);
                match reader.wiiflash_read_define_shape_head(*version) {
                    Ok((head, cursor)) => match WiiflashShapeSource::new(head, cursor) {
                        Ok(src) => f(DistilledShape::wiiflash_try_from_source(&src)),
                        Err(b) => f(Err(b)),
                    },
                    Err(e) => {
                        tracing::error!("WiiFlash lazy shape: header read failed ({e})");
                        f(Err(1))
                    }
                }
            }
        }
    }

    pub fn get_m138(&self) -> (Rc<swf::Shape>, bool) {
        match self {
            LazyShape::Owned(rc) => (rc.clone(), true),
            LazyShape::Swf { tag, version, parsed } => {
                if let Some(rc) = parsed.borrow().upgrade() {
                    return (rc, true);
                }
                let _tag = crate::memtag::scope(crate::memtag::SHAPE_DEFS);
                let _s = crate::wiiflash_profile::scope(crate::wiiflash_profile::SHAPE);
                REPARSES.with(|p| p.set(p.get() + 1));
                let m94_t0 = std::time::Instant::now();
                let s = match tag.read_from(0).read_define_shape(*version) {
                    Ok(mut s) => {
                        compact(&mut s);
                        s
                    }
                    Err(e) if swf::read::wiiflash_m138_is_memory(&e) => {
                        // WiiFlash Mission 138 (B): memory refused: nothing this time, NOT kept (the next draw parses
                        // again) instead of the FATAL of an infallible record list.
                        tracing::error!("WiiFlash lazy shape: re-parse refused for lack of memory; drawing nothing this time");
                        return (Rc::new(swf::Shape {
                            version: *version,
                            id: 0,
                            shape_bounds: Default::default(),
                            edge_bounds: Default::default(),
                            flags: swf::ShapeFlag::empty(),
                            styles: swf::ShapeStyles { fill_styles: Vec::new(), line_styles: Vec::new() },
                            shape: Vec::new(),
                        }), false);
                    }
                    Err(e) => {
                        // Cannot happen for bytes that parsed at definition time.
                        tracing::error!("WiiFlash lazy shape: re-parse failed ({e}); drawing nothing");
                        swf::Shape {
                            version: *version,
                            id: 0,
                            shape_bounds: Default::default(),
                            edge_bounds: Default::default(),
                            flags: swf::ShapeFlag::empty(),
                            styles: swf::ShapeStyles { fill_styles: Vec::new(), line_styles: Vec::new() },
                            shape: Vec::new(),
                        }
                    }
                };
                let rc = Rc::new(s);
                *parsed.borrow_mut() = Rc::downgrade(&rc);
                insert(rc.clone());
                M94_REPARSE_US.fetch_add(m94_t0.elapsed().as_micros() as u32, std::sync::atomic::Ordering::Relaxed);
                M94_REPARSE_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                (rc, true)
            }
        }
    }
}
