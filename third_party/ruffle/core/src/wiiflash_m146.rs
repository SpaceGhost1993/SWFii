//! WiiFlash Mission 146 (A): localized display-list invalidation for the M112 lookup cache.
//!
//! M112-M145: every `raw_container_mut` of ANY container and every depth/name/parent change of ANY display object bumped
//! one global display-list epoch, and every cached answer for a clip receiver (CHILD, DISPLAY, and PROTO/ABSENT with
//! `clip`) died with it (SM63: ~24 bumps per update, ~340 k stale misses per owner replay).
//!
//! What such an answer really depends on (`stage_object::wiiflash_m112_get_property`; path-like names `_root`,
//! `_parent`, `_global`, `_levelN`, `_flash*` are never recorded): the receiver's own property map (layout version,
//! checked on every hit) and the receiver's OWN child list with its children's names (CHILD hits also re-check the
//! child's current name). So with `LOC` on:
//! * a child-list change of a MovieClip/Avm1Button gives the clip's AVM1 object a new layout version
//!   (`wiiflash_m112_touch`: unique across all maps and all time, so wrap-around and address reuse stay safe as in
//!   M112). If that object is borrowed at that moment, or the container has no AVM1 side (Stage, LoaderDisplay), the
//!   global epoch is bumped as before (conservative fallback);
//! * a rename gives the PARENT's AVM1 object a new version (the parent's lookups see the child's name); unparented
//!   objects are in nobody's child list, so their names steer no cached answer;
//! * a depth change needs nothing of its own: no cached answer reads a child's depth field. `ChildContainer::get_name`
//!   scans the render list, or (pending removals) sorts the depth-list KEYS; both are container data, changed only
//!   under `raw_container_mut` (every `set_depth` of a parented object is part of such an operation: replace/insert/
//!   swap at depth, `queue_removal` inside the parent's borrow, button/timeline child placement);
//! * a movie replacement still bumps the global epoch (rare; conservative);
//! * a parent change needs nothing of its own: it only happens together with child-list changes of the old and the new
//!   parent, which bump those.
//! The hit path is unchanged (no extra load or compare). Off (m146-loc-off.txt / PC WIIFLASH_M146_LOC_OFF): M145.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use gc_arena::Mutation;

/// Localized invalidation on/off (set once at startup).
pub static LOC: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn loc() -> bool {
    LOC.load(Relaxed)
}

pub const C_N: usize = 46;
pub const NAMES: [&str; C_N] = [
    "container changes: owner version bumped",
    "container changes: owner busy -> global epoch",
    "container changes: no AVM1 object (nothing cached)",
    "container changes: Stage/Loader -> global epoch",
    "renames: parent version bumped",
    "renames: parent busy -> global epoch",
    "renames: unparented (nothing cached)",
    "depth changes: in a list (container change covers it)",
    "depth changes: unparented (nothing cached)",
    "parent changes (covered by the container changes)",
    "movie replaced -> global epoch",
    "global epoch bumps (all causes, both modes)",
    "stale (PC): display-list epoch",
    "stale (PC): receiver layout version",
    "stale (PC): prototype level version",
    "stale (PC): free epoch (absent)",
    "stale (PC): child renamed / not a display object",
    "stale (PC): other",
    "container changes in M145 mode",
    "renames/depth/parent changes in M145 mode",
    "site hints (PC): hits",
    "site hints: filled",
    "site hints: check failed (other index/key/flags)",
    "site hints: name not an own key at fill",
    "site hints: site resting (skipped)",
    "site hints: refused (case-insensitive/super)",
    "variable hints (PC): hits",
    "variable hints: filled",
    "variable hints: check failed",
    "variable hints: not a plain own key of the first level at fill",
    "variable hints: site resting (skipped)",
    "variable hints: refused (this/path/case-insensitive)",
    "variable hints verify: compared",
    "variable hints verify: DIFFERENCES",
    "set hints (PC): hits",
    "set hints: filled",
    "set hints: check failed",
    "set hints: not a plain own key at fill",
    "set hints: site resting (skipped)",
    "set hints: (reserved)",
    "hint tables made (hot streams)",
    "hint tables refused (hint cap/memory)",
    "button-mode cache: hits (no handler, no activation made)",
    "button-mode cache: filled",
    "handler epoch bumps",
    "button-mode cache verify (PC): DIFFERENCES",
];
pub const C_TOUCH: usize = 0;
pub const C_BUSY: usize = 1;
pub const C_NOOBJ: usize = 2;
pub const C_STAGE: usize = 3;
pub const R_TOUCH: usize = 4;
pub const R_BUSY: usize = 5;
pub const R_UNPARENTED: usize = 6;
pub const D_GLOBAL: usize = 7;
pub const D_UNPARENTED: usize = 8;
pub const P_CHANGE: usize = 9;
pub const MOVIE: usize = 10;
pub const GLOBAL: usize = 11;
pub const S_DL: usize = 12;
pub const S_VER: usize = 13;
pub const S_PROTO: usize = 14;
pub const S_FE: usize = 15;
pub const S_CHILD: usize = 16;
pub const S_OTHER: usize = 17;
pub const OLD_CONTAINER: usize = 18;
pub const OLD_BASE: usize = 19;
pub const H_HIT: usize = 20;
pub const H_FILL: usize = 21;
pub const H_FAIL: usize = 22;
pub const H_NOT_OWN: usize = 23;
pub const H_REST: usize = 24;
pub const H_REFUSED: usize = 25;
pub const V_HIT: usize = 26;
pub const V_FILL: usize = 27;
pub const V_FAIL: usize = 28;
pub const V_NOT_OWN: usize = 29;
pub const V_REST: usize = 30;
pub const V_REFUSED: usize = 31;
pub const V_VERIFY: usize = 32;
pub const V_DIFF: usize = 33;
pub const W_HIT: usize = 34;
pub const W_FILL: usize = 35;
pub const W_FAIL: usize = 36;
pub const W_NOT_OWN: usize = 37;
pub const W_REST: usize = 38;
pub const H_MADE: usize = 40;
pub const H_BUDGET: usize = 41;
pub const BM_HIT: usize = 42;
pub const BM_FILL: usize = 43;
pub const BM_EPOCH: usize = 44;
pub const BM_DIFF: usize = 45;

/// Mission 146 (H): exact cache of "this clip's AVM1 object has no button handler" (`is_button_mode`'s
/// `wiiflash_may_have_button_handler` filter = false), so mouse picking does not build an activation and walk the
/// prototype chain for every clip every frame. The filter's answer depends only on: which maps in the prototype chain
/// may hold a handler-like key (`PropertyMap` flag, set when such a key is inserted), the chain itself (`__proto__`
/// values), `super` natives (never on a clip's chain) and, once some display object was named like a handler, the
/// clip's children names. A clip stores the global HANDLER EPOCH at which its filter said no. The epoch is bumped by:
/// inserting a handler-like or `__proto__`/`__resolve` key into any map; any write/replacement/removal of a
/// `__proto__`/`__resolve` entry; generic mutable access (`get_mut`, `iter_mut`) and removals of such keys; the first
/// handler-like display-object name (after which the cache is not used at all: children names would matter).
/// Switch m146-button-off.txt / WIIFLASH_M146_BUTTON_OFF.
pub static BUTTON: AtomicBool = AtomicBool::new(true);
pub static HEPOCH: AtomicU32 = AtomicU32::new(1);
#[inline(always)]
pub fn handler_epoch() -> u32 {
    HEPOCH.load(Relaxed)
}
#[inline]
pub fn handler_epoch_bump() {
    let e = HEPOCH.load(Relaxed).wrapping_add(1);
    // 0 means "nothing cached": skip it on wrap-around (every stored epoch is then older than the current one).
    HEPOCH.store(if e == 0 { 1 } else { e }, Relaxed);
    count(BM_EPOCH);
}

/// Mission 146 (B2): per-site GetMember index hints on/off (m146-site-off.txt / PC WIIFLASH_M146_SITE_OFF).
///
/// Every GetMember op of a predecoded stream (plain, or the GetMember inside a fused Push+GetMember / Push+GetVariable
/// +Push+GetMember head) owns one `Cell<u32>` in its stream (`Stream::hints`). It remembers only the INDEX at which the
/// member name was last found as an own key of the receiver's property map: no object, no pointer, no version. A hint
/// is used only after re-checking, on the receiver itself, everything the uncached lookup would decide at that level:
/// not a `super` object, case-sensitive lookup (SWF 7+: one entry per name), the key at that index is exactly the name,
/// the property is visible to this SWF version and has no getter function. Then the uncached lookup returns that same
/// entry's data (own properties come before clip children, display properties and prototypes). Anything else runs the
/// normal (M112) path. So it serves different receivers with the same layout (the M112 cache keys on the object).
/// State (u16): low 12 bits = index + 1 (0 = empty; maps of 4,095+ entries get no hint); high 4 bits = consecutive
/// failures; at `REST_AT` the site rests for `REST_RUNS` executions (low bits count down) and then tries again.
pub static SITE: AtomicBool = AtomicBool::new(true);
#[inline(always)]
pub fn site_on() -> bool {
    SITE.load(Relaxed)
}
pub type Hint = std::cell::Cell<u16>;
pub const IDX: u16 = 0x0fff;
pub const SHIFT: u16 = 12;
pub const REST_AT: u16 = 8;
pub const REST_RUNS: u16 = 4095;

#[allow(clippy::declare_interior_mutable_const)]
const Z: AtomicU32 = AtomicU32::new(0);
pub static C: [AtomicU32; C_N] = [Z; C_N];

/// Plain load + store (one thread runs ActionScript on the Wii; the PC counters are diagnostics).
#[inline(always)]
pub fn count(i: usize) {
    C[i].store(C[i].load(Relaxed).wrapping_add(1), Relaxed);
}

/// PC-only count (nothing on the Wii).
#[inline(always)]
pub fn diag(i: usize) {
    #[cfg(not(target_os = "rvl-ios"))]
    count(i);
    #[cfg(target_os = "rvl-ios")]
    let _ = i;
}

/// The global display-list epoch (M112), counted.
#[inline(always)]
pub fn global() {
    count(GLOBAL);
    crate::wiiflash_m112::bump_dl();
}

/// A MovieClip/Avm1Button child list is about to change (`raw_container_mut`). `owner` = the container's AVM1 object.
#[inline]
pub fn container_changed<'gc>(owner: Option<crate::avm1::Object<'gc>>, mc: &Mutation<'gc>) {
    if !loc() {
        count(OLD_CONTAINER);
        global();
        return;
    }
    match owner {
        Some(o) => {
            if o.wiiflash_m146_touch(mc) {
                count(C_TOUCH);
            } else {
                count(C_BUSY);
                global();
            }
        }
        None => count(C_NOOBJ),
    }
}

/// A container without an AVM1 side (Stage, LoaderDisplay) changes its child list.
#[inline]
pub fn other_container_changed() {
    if loc() {
        count(C_STAGE);
    } else {
        count(OLD_CONTAINER);
    }
    global();
}

/// `DisplayObject::set_name`: the parent's lookups see this child's name.
#[inline]
pub fn renamed<'gc>(parent: Option<crate::display_object::DisplayObject<'gc>>, mc: &Mutation<'gc>) {
    use crate::display_object::TDisplayObject;
    if !loc() {
        count(OLD_BASE);
        global();
        return;
    }
    match parent {
        None => count(R_UNPARENTED),
        Some(p) => match p.object1() {
            Some(o) if o.wiiflash_m146_touch(mc) => count(R_TOUCH),
            Some(_) => {
                count(R_BUSY);
                global();
            }
            // A parent without an AVM1 object has no cached answers keyed on it.
            None => count(R_TOUCH),
        },
    }
}

/// `DisplayObjectBase::set_depth`.
#[inline]
pub fn depth_changed(in_list: bool) {
    if !loc() {
        count(OLD_BASE);
        global();
    } else if in_list {
        count(D_GLOBAL);
    } else {
        count(D_UNPARENTED);
    }
}

/// `DisplayObjectBase::set_parent_ignoring_orphan_list`.
#[inline]
pub fn parent_changed() {
    if !loc() {
        count(OLD_BASE);
        global();
    } else {
        count(P_CHANGE);
    }
}

/// `MovieClip::replace_with_movie` (both modes).
#[inline]
pub fn movie_replaced() {
    count(MOVIE);
    global();
}

pub fn peek() -> [u32; C_N] {
    std::array::from_fn(|i| C[i].load(Relaxed))
}

/// Harness / export line.
pub fn line() -> String {
    let c = peek();
    let parts: Vec<String> = NAMES.iter().zip(c.iter()).filter(|(_, v)| **v != 0).map(|(n, v)| format!("{n} {v}")).collect();
    format!("localized invalidation {}, site hints {} (tables {} KiB, peak {} KiB, cap {} KiB): {}", if loc() { "on" } else { "off" }, if site_on() { "on" } else { "off" },
        crate::avm1::wiiflash_m143::HINT_LIVE.load(Relaxed) >> 10, crate::avm1::wiiflash_m143::HINT_PEAK.load(Relaxed) >> 10, crate::avm1::wiiflash_m143::HINT_CAP >> 10, parts.join(", "))
}

/// Mission 146 (B1): the PC-only site census (re-exported: `avm1` is private).
#[cfg(not(target_os = "rvl-ios"))]
pub use crate::avm1::wiiflash_m146_census as census;
