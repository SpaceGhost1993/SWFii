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
pub fn estimate_bytes(s: &swf::Shape) -> usize {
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

impl LazyShape {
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
        match self {
            LazyShape::Owned(rc) => rc.clone(),
            LazyShape::Swf { tag, version, parsed } => {
                if let Some(rc) = parsed.borrow().upgrade() {
                    return rc;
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
                rc
            }
        }
    }
}
